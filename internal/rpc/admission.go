package rpc

import (
	"context"
	"errors"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"golang.org/x/sync/semaphore"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/encoding"
	"google.golang.org/grpc/mem"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"
	"google.golang.org/grpc/tap"
	"google.golang.org/protobuf/proto"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/feedback"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/pdftext"
	"github.com/siriusfreak/hvatit-zhrat/internal/photos"
	"github.com/siriusfreak/hvatit-zhrat/internal/speech/whisper"
)

// Request admission: what a call may cost the server before its handler runs. grpc-go reads and decodes a
// unary request before any interceptor sees the call, under one size limit for every method, so on its own
// an anonymous client could make the server buffer and decode tens of MiB per stream (repeated fields turn
// 2 bytes into a 136-byte struct) and hold it as long as it liked. Here:
//
//   - the caller is known before a byte of the body is read: every unary handler is wrapped
//     (admitService) so the interceptor chain — logging, recovery, auth and the access gate — runs first
//     and the request is read and decoded inside it. A call without a valid token, or of an account that
//     may not call the method, costs a header frame and nothing else;
//   - before that, the transport's tap turns away a method that needs a login when the call carries no
//     Bearer token that could be one (a JWS with OIDC, a session token with HZ_AUTH=local): no goroutine,
//     no body;
//   - every request type has its own bound (requestCap), checked by the codec before anything is decoded;
//   - request bodies are received a few at a time per class of caller (anonymous, not approved, approved)
//     and per login, and one that does not arrive in time ends the call (a stream held open with all but
//     its last byte); the four methods with large bodies (photo, voice, PDF) hold a byte budget for as long
//     as their handlers run;
//   - flow control is static, so a call waiting for its turn holds at most 64 KiB of its body, and a
//     connection carries at most maxConcurrentStreams calls.

// Bounds of one request message, before anything is allocated for it.
const (
	requestSlack    = 64 << 10 // the small fields next to a large one
	photoRequestCap = photos.MaxBytes + requestSlack
	audioRequestCap = whisper.MaxBytes + requestSlack
	pdfRequestCap   = pdftext.MaxBytes + requestSlack
	// feedbackRequestCap: a report with its screenshot and diagnostics (ADR-0006 F4). The app bounds its
	// diagnostics to 96 KB on the wire (hz-core MAX_WIRE_DIAGNOSTICS; 200 lines of Cyrillic are ~140 KB) and the
	// text is ≤ 4000 characters (16 KB): 256 KB leaves room for an older app that sends them all.
	feedbackRequestCap = feedback.MaxScreenshotBytes + 256<<10
	// smallRequestCap bounds every other request: the largest real ones (200 workouts, 500 weighings, an
	// edited meal) are tens of KB.
	smallRequestCap = 256 << 10
	// MaxRecvMsgSize is the transport's bound for any message: the largest of the caps above.
	MaxRecvMsgSize = max(photoRequestCap, audioRequestCap, pdfRequestCap)
)

// Transport settings (NewGRPCServer).
const (
	// maxConcurrentStreams per connection (Envoy opens another connection beyond it).
	maxConcurrentStreams = 128
	// streamWindow is the static receive window of a stream: what a client may send before the server
	// reads. Reading a message grants its whole length at once, so large uploads are not slowed by it.
	streamWindow = 64 << 10
	// connWindow is the static receive window of a connection.
	connWindow = 1 << 20
)

// bigRequests are the methods whose requests may be large, with their bounds.
var bigRequests = map[string]int{
	hzv1.CaptureService_UploadPhoto_FullMethodName:     photoRequestCap,
	hzv1.CaptureService_SubmitVoice_FullMethodName:     audioRequestCap,
	hzv1.CaptureService_Transcribe_FullMethodName:      audioRequestCap,
	hzv1.ReceiptService_AddReceipt_FullMethodName:      pdfRequestCap,
	hzv1.FeedbackService_SubmitFeedback_FullMethodName: feedbackRequestCap,
}

// requestCap is the largest encoded request of a message type.
func requestCap(v any) int {
	switch v.(type) {
	case *hzv1.UploadPhotoRequest:
		return photoRequestCap
	case *hzv1.SubmitVoiceRequest, *hzv1.TranscribeRequest:
		return audioRequestCap
	case *hzv1.AddReceiptRequest:
		return pdfRequestCap
	case *hzv1.SubmitFeedbackRequest:
		return feedbackRequestCap
	}
	return smallRequestCap
}

// Russian messages of admission.
var (
	msgTooLarge    = i18n.T("Запрос слишком большой для сервера — его не принять", "The request is too large for the server — it can't be accepted")
	msgBusy        = i18n.T("Сервер сейчас занят — попробуйте через минуту", "The server is busy right now — try again in a minute")
	msgReadTimeout = i18n.T("Запрос шёл слишком долго — проверьте связь и попробуйте ещё раз", "The request took too long — check your connection and try again")
)

// capCodec is the proto codec with a bound per request type, checked before anything is decoded. A request
// over its bound is left empty and marked (refused): grpc-go would turn a codec error into INTERNAL and send
// that status itself, so read answers RESOURCE_EXHAUSTED instead, before any handler sees the message.
type capCodec struct{ encoding.CodecV2 }

// refused holds the requests capCodec did not decode, until read takes them out (the same call).
var refused sync.Map

func (c capCodec) Unmarshal(data mem.BufferSlice, v any) error {
	if n, limit := data.Len(), requestCap(v); n > limit {
		refused.Store(v, n)
		return nil
	}
	return c.CodecV2.Unmarshal(data, v)
}

// callerClass is whose call it is, for the turns of admission.
type callerClass int

const (
	classAnonymous  callerClass = iota // public methods, before any login
	classUnapproved                    // pending or blocked accounts: the open methods, all small
	classApproved
	classCount
)

// admissionLimits are the numbers of admission; tests shrink them.
type admissionLimits struct {
	Reads          [classCount]int // request bodies received at once, per class of caller
	ReadsPerLogin  int             // request bodies of one login received at once
	ReadTimeout    time.Duration   // a request body of an ordinary method must arrive within this
	BigReadTimeout time.Duration   // the same for a method with a large body
	WaitTimeout    time.Duration   // the longest wait for a turn; RESOURCE_EXHAUSTED after it
	MaxWaiting     int             // calls waiting for a turn at once; more are refused at once
	BigBytes       int64           // bytes the calls with large bodies hold at once (photos, voice, PDF)
	BigPerLogin    int             // calls with large bodies of one login at once
}

// defaultAdmission: a request body can be MaxRecvMsgSize, so the turns bound what bodies in flight hold —
// (2+2+6) × 20 MiB at worst — and BigBytes what the large-body handlers hold while they run.
var defaultAdmission = admissionLimits{
	Reads:          [classCount]int{2, 2, 6},
	ReadsPerLogin:  2,
	ReadTimeout:    20 * time.Second,
	BigReadTimeout: 3 * time.Minute,
	WaitTimeout:    30 * time.Second,
	MaxWaiting:     512,
	BigBytes:       96 << 20,
	BigPerLogin:    2,
}

// admission holds the turns. One per server.
type admission struct {
	lim  admissionLimits
	mode AuthMode // AuthModeOff: every call is the dev user, the tap lets everything through

	reads   [classCount]chan struct{}
	big     *semaphore.Weighted
	waiting atomic.Int64

	mu     sync.Mutex
	logins map[string]*loginTurns
}

// loginTurns are the turns of one login; they go when the login has no call in admission.
type loginTurns struct {
	reads chan struct{}
	big   chan struct{}
	refs  int
}

func newAdmission(lim admissionLimits, mode AuthMode) *admission {
	a := &admission{lim: lim, mode: mode, big: semaphore.NewWeighted(lim.BigBytes), logins: map[string]*loginTurns{}}
	for c := range a.reads {
		a.reads[c] = make(chan struct{}, max(lim.Reads[c], 1))
	}
	return a
}

// classOf is the class and login of the caller the auth interceptor put into ctx.
func classOf(ctx context.Context) (callerClass, string) {
	c, ok := CallerFrom(ctx)
	switch {
	case !ok:
		return classAnonymous, ""
	case c.Access == domain.AccessApproved:
		return classApproved, c.Sub
	default:
		return classUnapproved, c.Sub
	}
}

func (a *admission) login(sub string) *loginTurns {
	a.mu.Lock()
	defer a.mu.Unlock()
	l := a.logins[sub]
	if l == nil {
		l = &loginTurns{reads: make(chan struct{}, max(a.lim.ReadsPerLogin, 1)), big: make(chan struct{}, max(a.lim.BigPerLogin, 1))}
		a.logins[sub] = l
	}
	l.refs++
	return l
}

func (a *admission) unlogin(sub string, l *loginTurns) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if l.refs--; l.refs <= 0 {
		delete(a.logins, sub)
	}
}

var errReadTimeout = errors.New("the request body did not arrive in time")

// wait takes a turn of ch, waiting at most WaitTimeout and refusing at once while too many calls wait.
func (a *admission) wait(ctx context.Context, ch chan struct{}) error {
	select {
	case ch <- struct{}{}:
		return nil
	default:
	}
	if a.waiting.Add(1) > int64(a.lim.MaxWaiting) {
		a.waiting.Add(-1)
		return status.Error(codes.ResourceExhausted, say(ctx, msgBusy))
	}
	defer a.waiting.Add(-1)
	t := time.NewTimer(a.lim.WaitTimeout)
	defer t.Stop()
	select {
	case ch <- struct{}{}:
		return nil
	case <-ctx.Done():
		return status.FromContextError(ctx.Err()).Err()
	case <-t.C:
		return status.Error(codes.ResourceExhausted, say(ctx, msgBusy))
	}
}

// ticket is what a call holds through its handler: the budget of a large body.
type ticket struct {
	a     *admission
	held  int64
	sub   string
	login *loginTurns
}

// shrink keeps n bytes of the budget (what the decoded request really is) and gives the rest back.
func (t *ticket) shrink(n int64) {
	if t == nil || t.held == 0 {
		return
	}
	n = max(n, requestSlack)
	if n < t.held {
		t.a.big.Release(t.held - n)
		t.held = n
	}
}

func (t *ticket) done() {
	if t == nil {
		return
	}
	if t.held > 0 {
		t.a.big.Release(t.held)
		t.held = 0
	}
	if t.login != nil {
		<-t.login.big
		t.a.unlogin(t.sub, t.login)
		t.login = nil
	}
}

// enter admits a call to its handler: a method with a large body takes a turn of its login and its bound of
// the byte budget, held until done (shrunk to the real size once the body is read). Others hold nothing.
func (a *admission) enter(ctx context.Context, method string) (*ticket, error) {
	limit, isBig := bigRequests[method]
	if !isBig {
		return nil, nil
	}
	_, sub := classOf(ctx)
	t := &ticket{a: a, sub: sub, login: a.login(sub)}
	if err := a.wait(ctx, t.login.big); err != nil {
		a.unlogin(sub, t.login)
		return nil, err
	}
	wctx, cancel := context.WithTimeout(ctx, a.lim.WaitTimeout)
	defer cancel()
	if a.waiting.Add(1) > int64(a.lim.MaxWaiting) {
		a.waiting.Add(-1)
		t.done()
		return nil, status.Error(codes.ResourceExhausted, say(ctx, msgBusy))
	}
	err := a.big.Acquire(wctx, int64(limit))
	a.waiting.Add(-1)
	if err != nil {
		t.done()
		if ctx.Err() != nil {
			return nil, status.FromContextError(ctx.Err()).Err()
		}
		return nil, status.Error(codes.ResourceExhausted, say(ctx, msgBusy))
	}
	t.held = int64(limit)
	return t, nil
}

// read receives and decodes the request of an admitted call: an ordinary method takes a turn of its class
// and login for it; any body must arrive within its time, or the call ends.
func (a *admission) read(ctx context.Context, method string, t *ticket, dec func(any) error, v any) error {
	timeout := a.lim.ReadTimeout
	if _, isBig := bigRequests[method]; isBig {
		timeout = a.lim.BigReadTimeout
	} else {
		release, err := a.readTurn(ctx)
		if err != nil {
			return err
		}
		defer release()
	}
	stop := watchRead(ctx, timeout)
	err := dec(v)
	_, over := refused.LoadAndDelete(v)
	if stop() {
		return status.Error(codes.DeadlineExceeded, say(ctx, msgReadTimeout))
	}
	if err != nil {
		return err
	}
	if over {
		return tooLarge(ctx)
	}
	if m, ok := v.(proto.Message); ok {
		t.shrink(int64(proto.Size(m)))
	}
	return nil
}

// readTurn takes a turn to receive a request body: one of the login's, then one of its class's.
func (a *admission) readTurn(ctx context.Context) (func(), error) {
	class, sub := classOf(ctx)
	var l *loginTurns
	if sub != "" {
		l = a.login(sub)
		if err := a.wait(ctx, l.reads); err != nil {
			a.unlogin(sub, l)
			return nil, err
		}
	}
	if err := a.wait(ctx, a.reads[class]); err != nil {
		if l != nil {
			<-l.reads
			a.unlogin(sub, l)
		}
		return nil, err
	}
	return func() {
		<-a.reads[class]
		if l != nil {
			<-l.reads
			a.unlogin(sub, l)
		}
	}, nil
}

// abortKey holds the stream's own cancel (put there by the tap): a read that takes too long ends the call.
type abortKey struct{}

// watchRead cuts the call when the read is not over in time; stop reports whether it did.
func watchRead(ctx context.Context, timeout time.Duration) (stop func() bool) {
	abort, _ := ctx.Value(abortKey{}).(context.CancelCauseFunc)
	if abort == nil || timeout <= 0 {
		return func() bool { return false }
	}
	var fired atomic.Bool
	timer := time.AfterFunc(timeout, func() {
		fired.Store(true)
		abort(errReadTimeout)
	})
	return func() bool {
		timer.Stop()
		return fired.Load()
	}
}

// tap runs in the connection's own goroutine as a stream arrives, before anything of its body is read: it
// gives the stream a context the admission can end, and turns away a method that needs a login when the
// call carries no Bearer token that could be one. The full check (signature, issuer, audience, expiry; or
// the session in the database) is the auth interceptor's.
func (a *admission) tap(ctx context.Context, info *tap.Info) (context.Context, error) {
	if a.mode != AuthModeOff && strings.HasPrefix(info.FullMethodName, "/hvatit.v1.") && !isPublicMethod(info.FullMethodName) &&
		!plausibleBearer(info.Header, a.mode) {
		lctx := metadata.NewIncomingContext(ctx, info.Header)
		if len(info.Header.Get("authorization")) == 0 {
			return nil, status.Error(codes.Unauthenticated, say(lctx, msgSignIn))
		}
		return nil, status.Error(codes.Unauthenticated, say(lctx, msgSignInAgain))
	}
	ctx, cancel := context.WithCancelCause(ctx)
	return context.WithValue(ctx, abortKey{}, cancel), nil
}

// plausibleBearer reports an "authorization: Bearer <token>" header whose token has the form of the mode:
// with OIDC a JWS compact serialization (three base64url parts, of a size an access token has), with
// HZ_AUTH=local a session token ("hzs_" and 43 base64url characters). Nothing is decoded or verified here.
func plausibleBearer(md metadata.MD, mode AuthMode) bool {
	for _, v := range md.Get("authorization") {
		scheme, tok, ok := strings.Cut(strings.TrimSpace(v), " ")
		if !ok || !strings.EqualFold(scheme, "bearer") {
			continue
		}
		tok = strings.TrimSpace(tok)
		if mode == AuthModeLocal {
			if _, ok := accounts.SessionTokenHash(tok); ok {
				return true
			}
			continue
		}
		if len(tok) < 16 || len(tok) > 16<<10 || strings.Count(tok, ".") != 2 {
			continue
		}
		good := true
		for _, part := range strings.Split(tok, ".") {
			if part == "" || strings.IndexFunc(part, func(r rune) bool {
				return !(r >= 'A' && r <= 'Z' || r >= 'a' && r <= 'z' || r >= '0' && r <= '9' || r == '-' || r == '_' || r == '=')
			}) >= 0 {
				good = false
				break
			}
		}
		if good {
			return true
		}
	}
	return false
}

// admitService returns desc with every unary handler wrapped so that the interceptor chain runs before the
// request is read — it gets a nil request; none of ours looks at it — and the read is admitted (enter,
// read). Streams are admitted by admitStream.
func (a *admission) admitService(desc *grpc.ServiceDesc) *grpc.ServiceDesc {
	out := *desc
	out.Methods = make([]grpc.MethodDesc, len(desc.Methods))
	for i, m := range desc.Methods {
		full := "/" + desc.ServiceName + "/" + m.MethodName
		orig := m.Handler
		out.Methods[i] = grpc.MethodDesc{MethodName: m.MethodName, Handler: func(srv any, ctx context.Context, dec func(any) error, chain grpc.UnaryServerInterceptor) (any, error) {
			run := func(ctx context.Context, _ any) (any, error) {
				t, err := a.enter(ctx, full)
				if err != nil {
					return nil, err
				}
				defer t.done()
				return orig(srv, ctx, func(v any) error { return a.read(ctx, full, t, dec, v) }, nil)
			}
			if chain == nil {
				return run(ctx, nil)
			}
			return chain(ctx, nil, &grpc.UnaryServerInfo{Server: srv, FullMethod: full}, run)
		}}
	}
	return &out
}

// admitStream is the last stream interceptor: the one request of a server stream (WatchDrafts, health's
// Watch) is admitted like a unary one. A stream the client keeps sending on (only gRPC reflection) waits
// in RecvMsg for its next message, which is no body in flight: it is bounded by the codec's caps alone.
func (a *admission) admitStream(srv any, ss grpc.ServerStream, info *grpc.StreamServerInfo, handler grpc.StreamHandler) error {
	if info.IsClientStream {
		return handler(srv, cappedStream{ss})
	}
	return handler(srv, &admittedStream{ServerStream: ss, a: a, method: info.FullMethod})
}

// cappedStream answers a message capCodec refused with RESOURCE_EXHAUSTED (and forgets it).
type cappedStream struct{ grpc.ServerStream }

func (s cappedStream) RecvMsg(m any) error {
	err := s.ServerStream.RecvMsg(m)
	if _, over := refused.LoadAndDelete(m); over && err == nil {
		return tooLarge(s.Context())
	}
	return err
}

// tooLarge is the answer to a request over its method's cap: RESOURCE_EXHAUSTED with REASON_LIMIT, so that a
// client knows that sending it again changes nothing (a queued report is given back to the person, not retried).
func tooLarge(ctx context.Context) error {
	return StatusReason(ctx, codes.ResourceExhausted, hzv1.Reason_REASON_LIMIT, say(ctx, msgTooLarge))
}

type admittedStream struct {
	grpc.ServerStream
	a      *admission
	method string
}

func (s *admittedStream) RecvMsg(m any) error {
	return s.a.read(s.Context(), s.method, nil, s.ServerStream.RecvMsg, m)
}

// admittingRegistrar registers services with their unary handlers admitted (admitService).
type admittingRegistrar struct {
	s *grpc.Server
	a *admission
}

func (r admittingRegistrar) RegisterService(desc *grpc.ServiceDesc, impl any) {
	r.s.RegisterService(r.a.admitService(desc), impl)
}
