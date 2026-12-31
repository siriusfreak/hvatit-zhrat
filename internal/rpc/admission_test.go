package rpc

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/binary"
	"errors"
	"net"
	"runtime"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"golang.org/x/net/http2"
	"golang.org/x/net/http2/hpack"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/mem"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// rawCodec sends bytes as they are: requests no well-behaved client would build.
type rawCodec struct{}

func (rawCodec) Marshal(v any) (mem.BufferSlice, error) {
	return mem.BufferSlice{mem.SliceBuffer(v.([]byte))}, nil
}
func (rawCodec) Unmarshal(mem.BufferSlice, any) error { return nil }
func (rawCodec) Name() string                         { return "proto" }

// forgedToken looks like a JWS (it passes the tap) but no key of the realm signed it.
func forgedToken() string {
	enc := base64.RawURLEncoding.EncodeToString
	return enc([]byte(`{"alg":"RS256","kid":"made-up"}`)) + "." + enc([]byte(`{"sub":"x","exp":4102444800}`)) + "." + enc(bytes.Repeat([]byte{7}, 256))
}

// heapPeak runs f and reports how far the live heap rose above where it was, sampled while f runs.
func heapPeak(f func()) uint64 {
	runtime.GC()
	var before runtime.MemStats
	runtime.ReadMemStats(&before)
	var peak atomic.Uint64
	done := make(chan struct{})
	var wg sync.WaitGroup
	wg.Add(1)
	go func() {
		defer wg.Done()
		for {
			var m runtime.MemStats
			runtime.ReadMemStats(&m)
			if m.HeapAlloc > peak.Load() {
				peak.Store(m.HeapAlloc)
			}
			select {
			case <-done:
				return
			case <-time.After(2 * time.Millisecond):
			}
		}
	}()
	f()
	close(done)
	wg.Wait()
	if p := peak.Load(); p > before.HeapAlloc {
		return p - before.HeapAlloc
	}
	return 0
}

// Security regression (critical): requests were read and decoded before authentication, so 12 MiB of
// `0a 00` sent to ImportWorkouts by anyone became six million structs (~860 MiB) before UNAUTHENTICATED.
// Now an anonymous request is answered before its body is touched: one without a token at the transport's
// tap, one with a forged token by the auth interceptor, which runs before the read.
func TestAdmissionAnonymousRequestIsNotDecoded(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	bomb := bytes.Repeat([]byte{0x0a, 0x00}, 3<<20) // 6 MiB: 3 145 728 empty workouts
	call := func(ctx context.Context, body []byte) error {
		var out []byte
		return ts.conn.Invoke(ctx, hzv1.ActivityService_ImportWorkouts_FullMethodName, body, &out, grpc.ForceCodecV2(rawCodec{}))
	}
	for name, base := range map[string]context.Context{
		"no token":     context.Background(),
		"forged token": metadata.AppendToOutgoingContext(context.Background(), "authorization", "Bearer "+forgedToken()),
	} {
		ctx, cancel := context.WithTimeout(base, 20*time.Second)
		var err error
		grew := heapPeak(func() { err = call(ctx, bomb) })
		cancel()
		if status.Code(err) != codes.Unauthenticated {
			t.Fatalf("%s: %v", name, err)
		}
		if grew > 64<<20 {
			t.Errorf("%s: the heap grew by %d MiB for a request nobody may make", name, grew>>20)
		}
		// A body that is not even protobuf: refused for the login, never for the body (it is not read).
		ctx, cancel = context.WithTimeout(base, 10*time.Second)
		err = call(ctx, []byte{0x0a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff})
		cancel()
		if status.Code(err) != codes.Unauthenticated {
			t.Fatalf("%s, a malformed body: %v", name, err)
		}
	}
}

// Security regression (critical): every request type has its own bound, checked before decoding, so a
// signed-in person cannot make the server decode 6 million workouts either; real requests still pass.
func TestAdmissionRequestCaps(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	sub := coreSub("caps")
	coreCleanupSub(t, ts.store, sub)
	tok := ts.realm.token(t, sub, time.Hour, "hvatit")
	if _, err := hzv1.NewAccountServiceClient(ts.conn).GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{}); err != nil {
		t.Fatal(err)
	}
	var out []byte
	var err error
	var trailer metadata.MD
	grew := heapPeak(func() {
		err = ts.conn.Invoke(coreCtx(t, tok), hzv1.ActivityService_ImportWorkouts_FullMethodName,
			bytes.Repeat([]byte{0x0a, 0x00}, 3<<20), &out, grpc.ForceCodecV2(rawCodec{}), grpc.Trailer(&trailer))
	})
	if status.Code(err) != codes.ResourceExhausted {
		t.Fatalf("6 MiB of workouts: %v", err)
	}
	// REASON_LIMIT: the app's queues give such a request back instead of sending it again and again.
	if got := trailer.Get("hz-reason"); len(got) != 1 || got[0] != "LIMIT" {
		t.Errorf("a refusal by size has hz-reason %v, want LIMIT", got)
	}
	if grew > 64<<20 {
		t.Errorf("the heap grew by %d MiB for a refused request", grew>>20)
	}
	// The largest real ImportWorkouts (200 workouts) is far below the bound and decodes as before.
	ws := make([]*hzv1.HealthWorkout, 200)
	for i := range ws {
		ws[i] = &hzv1.HealthWorkout{ExternalId: "hk-" + strconv.Itoa(i) + strings.Repeat("x", 60)}
	}
	_, err = hzv1.NewActivityServiceClient(ts.conn).ImportWorkouts(coreCtx(t, tok), &hzv1.ImportWorkoutsRequest{Workouts: ws})
	if status.Code(err) == codes.ResourceExhausted {
		t.Fatalf("a real request refused as too large: %v", err)
	}

	for _, c := range []struct {
		v    any
		want int
	}{
		{&hzv1.UploadPhotoRequest{}, photoRequestCap}, {&hzv1.SubmitVoiceRequest{}, audioRequestCap},
		{&hzv1.TranscribeRequest{}, audioRequestCap}, {&hzv1.AddReceiptRequest{}, pdfRequestCap},
		{&hzv1.ImportWorkoutsRequest{}, smallRequestCap}, {&hzv1.GetMeRequest{}, smallRequestCap},
		{&hzv1.SubmitFeedbackRequest{}, feedbackRequestCap},
	} {
		if got := requestCap(c.v); got != c.want {
			t.Errorf("requestCap(%T) = %d, want %d", c.v, got, c.want)
		}
	}
	if bigRequests[hzv1.FeedbackService_SubmitFeedback_FullMethodName] != feedbackRequestCap || feedbackRequestCap != 2<<20+256<<10 {
		t.Errorf("SubmitFeedback's bound: %d", feedbackRequestCap)
	}
	if MaxRecvMsgSize != audioRequestCap || MaxRecvMsgSize >= 24<<20 {
		t.Errorf("MaxRecvMsgSize %d", MaxRecvMsgSize)
	}
}

// h2Stream is one stream of a raw HTTP/2 client: requests no gRPC client would send.
type h2Stream struct {
	t        *testing.T
	conn     net.Conn
	fr       *http2.Framer
	settings map[http2.SettingID]uint32
}

func dialH2(t *testing.T, ts *coreServer) *h2Stream {
	t.Helper()
	conn, err := ts.lis.Dial()
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = conn.Close() })
	if _, err := conn.Write([]byte(http2.ClientPreface)); err != nil {
		t.Fatal(err)
	}
	fr := http2.NewFramer(conn, conn)
	fr.ReadMetaHeaders = hpack.NewDecoder(4096, nil)
	if err := fr.WriteSettings(); err != nil {
		t.Fatal(err)
	}
	h := &h2Stream{t: t, conn: conn, fr: fr, settings: map[http2.SettingID]uint32{}}
	return h
}

// open sends the headers of a gRPC call and the start of a message that declares `declared` bytes.
func (h *h2Stream) open(id uint32, method, token string, declared uint32, sent int) {
	h.t.Helper()
	var hb bytes.Buffer
	enc := hpack.NewEncoder(&hb)
	for _, f := range [][2]string{{":method", "POST"}, {":scheme", "http"}, {":path", method}, {":authority", "bufnet"},
		{"content-type", "application/grpc"}, {"te", "trailers"}} {
		_ = enc.WriteField(hpack.HeaderField{Name: f[0], Value: f[1]})
	}
	if token != "" {
		_ = enc.WriteField(hpack.HeaderField{Name: "authorization", Value: "Bearer " + token})
	}
	if err := h.fr.WriteHeaders(http2.HeadersFrameParam{StreamID: id, BlockFragment: hb.Bytes(), EndHeaders: true}); err != nil {
		h.t.Fatal(err)
	}
	msg := make([]byte, 5+sent)
	binary.BigEndian.PutUint32(msg[1:5], declared)
	for off := 0; off < len(msg); off += 16 << 10 {
		if err := h.fr.WriteData(id, false, msg[off:min(off+16<<10, len(msg))]); err != nil {
			h.t.Fatal(err)
		}
	}
}

// h2End is how a stream ended: a grpc-status in the trailers, or a reset.
type h2End struct {
	grpcStatus string
	reset      bool
	windowUp   uint32 // the WINDOW_UPDATE the server granted the stream before
}

// wait reads frames until stream id ends or the deadline passes (ok false).
func (h *h2Stream) wait(id uint32, within time.Duration) (h2End, bool) {
	h.t.Helper()
	_ = h.conn.SetReadDeadline(time.Now().Add(within))
	var end h2End
	for {
		f, err := h.fr.ReadFrame()
		if err != nil {
			return end, false
		}
		switch f := f.(type) {
		case *http2.SettingsFrame:
			if !f.IsAck() {
				_ = f.ForeachSetting(func(s http2.Setting) error { h.settings[s.ID] = s.Val; return nil })
				_ = h.fr.WriteSettingsAck()
			}
		case *http2.PingFrame:
			if !f.IsAck() {
				_ = h.fr.WritePing(true, f.Data)
			}
		case *http2.WindowUpdateFrame:
			if f.StreamID == id {
				end.windowUp += f.Increment
			}
		case *http2.RSTStreamFrame:
			if f.StreamID == id {
				end.reset = true
				return end, true
			}
		case *http2.MetaHeadersFrame:
			if f.StreamID == id {
				for _, hf := range f.Fields {
					if hf.Name == "grpc-status" {
						end.grpcStatus = hf.Value
					}
				}
				if f.StreamEnded() {
					return end, true
				}
			}
		case *http2.GoAwayFrame:
			return end, false
		}
	}
}

// Security regression (high): an anonymous client opened streams to SubmitVoice, declared 23 MiB, sent all
// but the last byte and waited — the server kept every frame (no stream cap, no read deadline, the body
// buffered before authentication), 746 MiB in two seconds. Now such a stream is refused as it arrives,
// before the server invites a byte more of its body.
func TestAdmissionAnonymousSlowBodyIsRefusedAtOnce(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	h := dialH2(t, ts)
	for i, token := range []string{"", "not-a-token"} {
		id := uint32(2*i + 1)
		h.open(id, hzv1.CaptureService_SubmitVoice_FullMethodName, token, 23<<20, 32<<10)
		end, ok := h.wait(id, 5*time.Second)
		if !ok || end.grpcStatus != strconv.Itoa(int(codes.Unauthenticated)) {
			t.Fatalf("token %q: the stream must end with UNAUTHENTICATED at once: %+v %v", token, end, ok)
		}
		if end.windowUp > 0 {
			t.Fatalf("token %q: the server asked for %d more bytes of a body nobody may send", token, end.windowUp)
		}
	}
	if got := h.settings[http2.SettingMaxConcurrentStreams]; got != maxConcurrentStreams {
		t.Errorf("MAX_CONCURRENT_STREAMS %d, want %d", got, maxConcurrentStreams)
	}
	if got := h.settings[http2.SettingInitialWindowSize]; got != streamWindow {
		t.Errorf("INITIAL_WINDOW_SIZE %d, want a static %d", got, streamWindow)
	}
}

// Security regression (high): a signed-in caller that declares a large message and stops sending holds
// its turn only until the read times out, and then the call ends.
func TestAdmissionStalledBodyIsCut(t *testing.T) {
	lim := defaultAdmission
	lim.ReadTimeout = 300 * time.Millisecond
	ts := startCoreServerWith(t, true, 0, &lim)
	sub := coreSub("stall")
	coreCleanupSub(t, ts.store, sub)
	tok := ts.realm.token(t, sub, time.Hour, "hvatit")
	if _, err := hzv1.NewAccountServiceClient(ts.conn).GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{}); err != nil {
		t.Fatal(err)
	}
	h := dialH2(t, ts)
	start := time.Now()
	h.open(1, hzv1.DiaryService_GetDay_FullMethodName, tok, 200<<10, 1<<10)
	end, ok := h.wait(1, 5*time.Second)
	if !ok || (!end.reset && end.grpcStatus == "") {
		t.Fatalf("a stalled body must end the call: %+v %v", end, ok)
	}
	if took := time.Since(start); took > 3*time.Second {
		t.Fatalf("the call ended only after %v", took)
	}
	if end.grpcStatus == strconv.Itoa(int(codes.OK)) {
		t.Fatalf("a call without its body succeeded: %+v", end)
	}
}

// The turns: per login, per class, a bounded number of waiters and a bounded wait; the byte budget of the
// large bodies shrinks to what a request really is.
func TestAdmissionTurns(t *testing.T) {
	lim := admissionLimits{Reads: [classCount]int{1, 1, 2}, ReadsPerLogin: 1, ReadTimeout: time.Second,
		BigReadTimeout: time.Second, WaitTimeout: 150 * time.Millisecond, MaxWaiting: 1, BigBytes: 2 * audioRequestCap, BigPerLogin: 1}
	a := newAdmission(lim, AuthModeOIDC)
	anna := WithCaller(context.Background(), Caller{UserID: 1, Sub: "anna", Access: domain.AccessApproved})
	boris := WithCaller(context.Background(), Caller{UserID: 2, Sub: "boris", Access: domain.AccessApproved})
	cyril := WithCaller(context.Background(), Caller{UserID: 3, Sub: "cyril", Access: domain.AccessApproved})
	pending := WithCaller(context.Background(), Caller{UserID: -4, Sub: "pending", Access: domain.AccessPending})

	release, err := a.readTurn(anna)
	if err != nil {
		t.Fatal(err)
	}
	// Anna's second read waits for her first: past the wait, RESOURCE_EXHAUSTED.
	if _, err := a.readTurn(anna); status.Code(err) != codes.ResourceExhausted {
		t.Fatalf("a second read of one login: %v", err)
	}
	// Boris takes the second turn of the approved; Cyril waits and is the only waiter allowed.
	releaseB, err := a.readTurn(boris)
	if err != nil {
		t.Fatal(err)
	}
	waited := make(chan error, 1)
	go func() {
		r, err := a.readTurn(cyril)
		if r != nil {
			r()
		}
		waited <- err
	}()
	time.Sleep(30 * time.Millisecond)
	if _, err := a.readTurn(WithCaller(context.Background(), Caller{UserID: 5, Sub: "dmitry", Access: domain.AccessApproved})); status.Code(err) != codes.ResourceExhausted {
		t.Fatalf("a second waiter: %v", err)
	}
	releaseB()
	if err := <-waited; err != nil {
		t.Fatalf("the waiter gets the freed turn: %v", err)
	}
	// Another class is not held up by the approved ones.
	releaseP, err := a.readTurn(pending)
	if err != nil {
		t.Fatal(err)
	}
	releaseP()
	release()
	if len(a.logins) != 0 {
		t.Errorf("turns of logins without calls are kept: %d", len(a.logins))
	}

	// Large bodies: one per login, the budget held through the handler and shrunk to the real size.
	t1, err := a.enter(anna, hzv1.CaptureService_SubmitVoice_FullMethodName)
	if err != nil || t1.held != audioRequestCap {
		t.Fatalf("enter: %+v %v", t1, err)
	}
	if _, err := a.enter(anna, hzv1.CaptureService_Transcribe_FullMethodName); status.Code(err) != codes.ResourceExhausted {
		t.Fatalf("a second large body of one login: %v", err)
	}
	t1.shrink(1 << 20)
	t2, err := a.enter(boris, hzv1.CaptureService_SubmitVoice_FullMethodName)
	if err != nil {
		t.Fatalf("the budget given back by shrink: %v", err)
	}
	t1.done()
	t2.done()
	if !a.big.TryAcquire(lim.BigBytes) {
		t.Fatal("the budget must be whole again")
	}
	if tk, err := a.enter(anna, hzv1.DiaryService_GetDay_FullMethodName); tk != nil || err != nil {
		t.Fatalf("an ordinary method holds nothing: %+v %v", tk, err)
	}

	// A read that does not finish in time ends the stream's context and the call.
	ctx, cancel := context.WithCancelCause(anna)
	defer cancel(nil)
	ctx = context.WithValue(ctx, abortKey{}, cancel)
	a.lim.ReadTimeout = 50 * time.Millisecond
	err = a.read(ctx, hzv1.DiaryService_GetDay_FullMethodName, nil, func(any) error {
		<-ctx.Done()
		return status.FromContextError(ctx.Err()).Err()
	}, &hzv1.GetDayRequest{})
	if status.Code(err) != codes.DeadlineExceeded || !errors.Is(context.Cause(ctx), errReadTimeout) {
		t.Fatalf("a stalled read: %v (cause %v)", err, context.Cause(ctx))
	}
}

func TestPlausibleBearer(t *testing.T) {
	for tok, want := range map[string]bool{
		"Bearer " + forgedToken():  true,
		"bearer  " + forgedToken(): true,
		"Bearer garbage":           false,
		"Basic dXNlcjpwYXNz":       false,
		"Bearer a.b.c":             false, // too short to be a token
		"Bearer " + strings.Repeat("a", 20) + ".." + strings.Repeat("b", 20):   false,
		"Bearer " + strings.Repeat("a", 20) + ".<>." + strings.Repeat("b", 20): false,
	} {
		if got := plausibleBearer(metadata.Pairs("authorization", tok), AuthModeOIDC); got != want {
			t.Errorf("plausibleBearer(%q) = %v, want %v", tok, got, want)
		}
	}
	if plausibleBearer(metadata.MD{}, AuthModeOIDC) {
		t.Error("no header")
	}
	// HZ_AUTH=local: a session token is the form, a JWS is not (and the other way round).
	session, _, err := accounts.NewSessionToken()
	if err != nil {
		t.Fatal(err)
	}
	for tok, want := range map[string]bool{
		"Bearer " + session:                     true,
		"Bearer " + session[:20]:                false,
		"Bearer " + forgedToken():               false,
		"Bearer hzs_" + strings.Repeat("!", 43): false,
	} {
		if got := plausibleBearer(metadata.Pairs("authorization", tok), AuthModeLocal); got != want {
			t.Errorf("local: plausibleBearer(%q) = %v, want %v", tok, got, want)
		}
	}
	if plausibleBearer(metadata.Pairs("authorization", "Bearer "+session), AuthModeOIDC) {
		t.Error("a session token is not an OIDC access token")
	}
}
