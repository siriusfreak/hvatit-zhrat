package rpc

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"runtime/debug"
	"strings"
	"sync/atomic"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/auth"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// The interceptor chain of the API (NewGRPCServer), outermost first:
//
//  1. logging: one line per call (method, code, duration_ms, user);
//  2. recovery: a panic becomes INTERNAL and is logged with its stack;
//  3. auth and the access gate: the Bearer token of metadata "authorization" is checked — an OpenID Connect
//     access token (internal/auth; its subject resolved to the diary user by internal/accounts, where only
//     GetMe creates the account, the contract's "first call after a login"), or with HZ_AUTH=local a device
//     session token (internal/accounts, local.go) — the Caller put into the context; a pending or blocked
//     account may only call what it needs to get access or leave.
//
// Streams get the same, plus an end: at the token's expiry (UNAUTHENTICATED: refresh and subscribe again),
// when the server starts stopping (UNAVAILABLE: reconnect), and with HZ_AUTH=local — whose sessions have no
// expiry — when the session ends or the person loses access, which the stream checks every sessionRecheck.

// Russian messages of the gate; the reason for the app is in the hz-reason trailer.
const (
	msgSignIn          = "Нужно войти"
	msgTokenExpired    = "Сеанс истёк — войдите снова"
	msgSignInAgain     = "Не удалось проверить вход — войдите снова"
	msgAuthUnavailable = "Сервер входа сейчас недоступен — попробуйте через минуту"
	msgAccountDown     = "Сервер не смог проверить аккаунт — попробуйте ещё раз"
	msgPending         = "Аккаунт ждёт одобрения администратора."
	msgPendingBot      = "Аккаунт ждёт одобрения администратора. Быстрее всего — привязать Telegram: ключ даёт команда /app в боте."
	msgBlocked         = "Доступ закрыт администратором."
	msgNoAccount       = "Аккаунта нет — войдите снова"
	msgAccountDeleted  = "Аккаунт удалён. Чтобы начать с чистого листа, войдите снова."
	msgTooManyAccounts = "Аккаунт сегодня уже удаляли и заводили заново слишком часто. Попробуйте завтра."
	msgStopping        = "Сервер перезапускается — переподключитесь"
	msgPanic           = "ошибка сервера, попробуйте ещё раз"
	msgSessionUnknown  = "Этот вход больше не действует — войдите снова по приглашению"
	msgSessionEnded    = "Сеанс на этом устройстве завершён — чтобы войти снова, нужно новое приглашение"
	msgSessionBlocked  = "Доступ закрыт администратором — вход на этом устройстве завершён"
)

// sessionRecheck is how often an open stream of HZ_AUTH=local checks its session again.
const sessionRecheck = 30 * time.Second

// publicPrefixes are the services that work without a token.
var publicPrefixes = []string{
	"/" + hzv1.AuthService_ServiceDesc.ServiceName + "/",
	"/grpc.health.v1.Health/",
	"/grpc.reflection.v1.ServerReflection/",
	"/grpc.reflection.v1alpha.ServerReflection/",
}

// openMethods are what an account that is not approved (pending or blocked) may still call: see itself,
// set its zone and consent, link Telegram, register the phone, read the news, delete itself, sign out.
var openMethods = map[string]bool{
	hzv1.AccountService_GetMe_FullMethodName:             true,
	hzv1.AccountService_UpdateMe_FullMethodName:          true,
	hzv1.AccountService_LinkTelegram_FullMethodName:      true,
	hzv1.AccountService_SetConsent_FullMethodName:        true,
	hzv1.AccountService_RegisterDevice_FullMethodName:    true,
	hzv1.AccountService_DeleteAccount_FullMethodName:     true,
	hzv1.AccountService_ListAnnouncements_FullMethodName: true,
	hzv1.AccountService_SignOut_FullMethodName:           true,
}

func isPublicMethod(method string) bool {
	for _, p := range publicPrefixes {
		if strings.HasPrefix(method, p) {
			return true
		}
	}
	return false
}

var (
	errTokenExpired   = errors.New("the access token expired")
	errServerStopping = errors.New("the server is stopping")
)

// sessionGone ends a stream whose device session ended (status: the answer) or whose person lost access
// (access: the gate's answer to it, given in the handler's goroutine, which owns the trailer).
type sessionGone struct {
	status error
	access domain.Access
}

func (e sessionGone) Error() string {
	if e.status != nil {
		return "the device session ended: " + e.status.Error()
	}
	return "the person's access is " + string(e.access)
}

// callLog is filled by the auth interceptor for the logging one, which runs outside it.
type callLog struct{ userID atomic.Int64 }

type callLogKey struct{}

type accountsKey struct{}

// withAccounts hands the gate's accounts service to the handlers. There is one per server, so what it keeps
// in memory (deleted logins, notices to the administrators) is the same for the gate and AccountService.
func withAccounts(ctx context.Context, a *accounts.Service) context.Context {
	if a == nil {
		return ctx
	}
	return context.WithValue(ctx, accountsKey{}, a)
}

// accountsFrom is the gate's accounts service, or nil outside a call that passed the gate.
func accountsFrom(ctx context.Context) *accounts.Service {
	a, _ := ctx.Value(accountsKey{}).(*accounts.Service)
	return a
}

// gate holds what the interceptors need.
type gate struct {
	d         *Deps
	checker   *auth.Checker // set only with AuthModeOIDC
	acc       *accounts.Service
	devUserID int64
	shutdown  context.Context // nil = never
	log       *slog.Logger
	// recheck is how often a stream of HZ_AUTH=local checks its session; 0 = sessionRecheck.
	recheck time.Duration
}

// --- logging ---

func (g *gate) logUnary(ctx context.Context, req any, info *grpc.UnaryServerInfo, handler grpc.UnaryHandler) (any, error) {
	start := time.Now()
	cl := &callLog{}
	resp, err := handler(context.WithValue(ctx, callLogKey{}, cl), req)
	g.logCall(ctx, info.FullMethod, err, time.Since(start), cl)
	return resp, err
}

func (g *gate) logStream(srv any, ss grpc.ServerStream, info *grpc.StreamServerInfo, handler grpc.StreamHandler) error {
	start := time.Now()
	cl := &callLog{}
	err := handler(srv, &callerStream{ServerStream: ss, ctx: context.WithValue(ss.Context(), callLogKey{}, cl)})
	g.logCall(ss.Context(), info.FullMethod, err, time.Since(start), cl)
	return err
}

func (g *gate) logCall(ctx context.Context, method string, err error, took time.Duration, cl *callLog) {
	code := codeOf(err)
	level := slog.LevelInfo
	switch code {
	case codes.Internal, codes.Unknown, codes.DataLoss, codes.Unimplemented:
		level = slog.LevelError
	case codes.Unavailable, codes.DeadlineExceeded, codes.ResourceExhausted:
		level = slog.LevelWarn
	case codes.OK:
		if isPublicMethod(method) && !strings.HasPrefix(method, publicPrefixes[0]) {
			level = slog.LevelDebug // kubelet's health checks every few seconds, grpcurl's reflection
		}
	}
	attrs := []any{"method", method, "code", code.String(), "duration_ms", took.Milliseconds(), "user", cl.userID.Load()}
	if err != nil {
		attrs = append(attrs, "err", status.Convert(err).Message())
	}
	g.log.Log(ctx, level, "rpc", attrs...)
}

// codeOf is the status code of a handler's error; a bare context error counts as what it means.
func codeOf(err error) codes.Code {
	switch {
	case err == nil:
		return codes.OK
	case errors.Is(err, context.Canceled):
		if _, ok := status.FromError(err); !ok {
			return codes.Canceled
		}
	case errors.Is(err, context.DeadlineExceeded):
		if _, ok := status.FromError(err); !ok {
			return codes.DeadlineExceeded
		}
	}
	return status.Code(err)
}

// --- recovery ---

func (g *gate) recoverUnary(ctx context.Context, req any, info *grpc.UnaryServerInfo, handler grpc.UnaryHandler) (resp any, err error) {
	defer func() {
		if r := recover(); r != nil {
			g.log.ErrorContext(ctx, "rpc: panic", "method", info.FullMethod, "panic", fmt.Sprint(r), "stack", string(debug.Stack()))
			resp, err = nil, status.Error(codes.Internal, msgPanic)
		}
	}()
	return handler(ctx, req)
}

func (g *gate) recoverStream(srv any, ss grpc.ServerStream, info *grpc.StreamServerInfo, handler grpc.StreamHandler) (err error) {
	defer func() {
		if r := recover(); r != nil {
			g.log.ErrorContext(ss.Context(), "rpc: panic", "method", info.FullMethod, "panic", fmt.Sprint(r), "stack", string(debug.Stack()))
			err = status.Error(codes.Internal, msgPanic)
		}
	}()
	return handler(srv, ss)
}

// --- auth and access ---

func (g *gate) authUnary(ctx context.Context, req any, info *grpc.UnaryServerInfo, handler grpc.UnaryHandler) (any, error) {
	ctx, _, err := g.admit(ctx, info.FullMethod)
	if err != nil {
		return nil, err
	}
	return handler(ctx, req)
}

func (g *gate) authStream(srv any, ss grpc.ServerStream, info *grpc.StreamServerInfo, handler grpc.StreamHandler) error {
	ctx, caller, err := g.admit(ss.Context(), info.FullMethod)
	if err != nil {
		return err
	}
	ctx, cancel := context.WithCancelCause(ctx)
	defer cancel(nil)
	if g.shutdown != nil {
		stop := context.AfterFunc(g.shutdown, func() { cancel(errServerStopping) })
		defer stop()
	}
	if caller != nil && !caller.TokenExp.IsZero() {
		t := time.AfterFunc(time.Until(caller.TokenExp), func() { cancel(errTokenExpired) })
		defer t.Stop()
	}
	if caller != nil && len(caller.Session) > 0 {
		go g.watchSession(ctx, cancel, *caller, info.FullMethod)
	}
	err = handler(srv, &callerStream{ServerStream: ss, ctx: ctx})
	var gone sessionGone
	switch cause := context.Cause(ctx); {
	case errors.Is(cause, errTokenExpired):
		return status.Error(codes.Unauthenticated, msgTokenExpired)
	case errors.Is(cause, errServerStopping):
		return status.Error(codes.Unavailable, msgStopping)
	case errors.As(cause, &gone) && gone.status != nil:
		return gone.status
	case errors.As(cause, &gone):
		return g.accessRefused(ctx, gone.access)
	}
	return err
}

// watchSession checks a stream's device session every recheck until the stream ends, and ends the stream
// when the session has ended (UNAUTHENTICATED, as a call would get) or the person may no longer call the
// method (PERMISSION_DENIED with BLOCKED or PENDING_APPROVAL). A failed check (the database is away for a
// moment) leaves the stream alone: the next one decides.
func (g *gate) watchSession(ctx context.Context, cancel context.CancelCauseFunc, c Caller, method string) {
	every := g.recheck
	if every <= 0 {
		every = sessionRecheck
	}
	t := time.NewTicker(every)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-t.C:
		}
		a, err := g.acc.CheckSession(ctx, c.Session)
		var gone sessionGone
		switch {
		case ctx.Err() != nil:
			return
		case err != nil:
			if gone.status = sessionError(err); gone.status == nil {
				g.log.WarnContext(ctx, "rpc: stream's session not checked", "method", method, "user", c.UserID, "err", err)
				continue
			}
		case !openMethods[method] && a.Access != domain.AccessApproved:
			gone.access = a.Access
		default:
			continue
		}
		g.log.InfoContext(ctx, "rpc: stream ended with its session", "method", method, "user", c.UserID, "why", gone.Error())
		cancel(gone)
		return
	}
}

// sessionError is the answer to a session that is no more (nil for an error of another kind).
func sessionError(err error) error {
	switch {
	case errors.Is(err, accounts.ErrSessionBlocked):
		return status.Error(codes.Unauthenticated, msgSessionBlocked)
	case errors.Is(err, accounts.ErrSessionEnded):
		return status.Error(codes.Unauthenticated, msgSessionEnded)
	case errors.Is(err, accounts.ErrSessionInvalid):
		return status.Error(codes.Unauthenticated, msgSessionUnknown)
	}
	return nil
}

// accessRefused is the gate's answer to an account that is not approved: BLOCKED or PENDING_APPROVAL, the
// latter pointing at the bot only where there is one.
func (g *gate) accessRefused(ctx context.Context, access domain.Access) error {
	if access == domain.AccessBlocked {
		return StatusReason(ctx, codes.PermissionDenied, hzv1.Reason_REASON_BLOCKED, msgBlocked)
	}
	msg := msgPending
	if g.d != nil && g.d.TelegramBot != "" {
		msg = msgPendingBot
	}
	return StatusReason(ctx, codes.PermissionDenied, hzv1.Reason_REASON_PENDING_APPROVAL, msg)
}

// admit authenticates the call, puts the Caller into the context and applies the access gate. A public
// method passes without a caller (nil), with the accounts service in its context (RedeemInvite).
func (g *gate) admit(ctx context.Context, method string) (context.Context, *Caller, error) {
	if isPublicMethod(method) {
		return withAccounts(ctx, g.acc), nil, nil
	}
	c, err := g.caller(ctx, method)
	if err != nil {
		return ctx, nil, err
	}
	if cl, ok := ctx.Value(callLogKey{}).(*callLog); ok {
		cl.userID.Store(c.UserID)
	}
	ctx = withAccounts(WithCaller(ctx, c), g.acc)
	if !openMethods[method] && c.Access != domain.AccessApproved {
		return ctx, nil, g.accessRefused(ctx, c.Access)
	}
	return ctx, &c, nil
}

// caller resolves who calls: the dev user without login, the device session's person with HZ_AUTH=local,
// else the OIDC token's subject. Only GetMe may create the subject's account.
func (g *gate) caller(ctx context.Context, method string) (Caller, error) {
	switch g.d.Auth.mode() {
	case AuthModeOff:
		a, err := g.acc.ResolveDev(ctx, g.devUserID)
		if err != nil {
			g.log.ErrorContext(ctx, "rpc: dev account", "err", err)
			return Caller{}, status.Error(codes.Unavailable, msgAccountDown)
		}
		return callerOf(a, nil, time.Time{}), nil
	case AuthModeLocal:
		return g.sessionCaller(ctx)
	}
	raw, ok := bearerToken(ctx)
	if !ok {
		return Caller{}, status.Error(codes.Unauthenticated, msgSignIn)
	}
	cl, err := g.checker.Check(ctx, raw)
	if err != nil {
		switch {
		case errors.Is(err, auth.ErrUnavailable):
			g.log.WarnContext(ctx, "rpc: token not checked, the identity provider's keys are unavailable", "err", err)
			return Caller{}, status.Error(codes.Unavailable, msgAuthUnavailable)
		case errors.Is(err, auth.ErrExpired):
			return Caller{}, status.Error(codes.Unauthenticated, msgTokenExpired)
		default:
			g.log.InfoContext(ctx, "rpc: token refused", "err", err)
			return Caller{}, status.Error(codes.Unauthenticated, msgSignInAgain)
		}
	}
	id := accounts.Identity{
		Sub: cl.Subject, Issuer: g.checker.Config().Issuer, Name: cl.Name, Username: cl.Username, Email: cl.Email,
		Roles: cl.Roles, IssuedAt: cl.IssuedAt,
	}
	resolve := g.acc.Resolve
	if method == hzv1.AccountService_GetMe_FullMethodName {
		resolve = g.acc.ResolveOrCreate
	}
	a, err := resolve(ctx, id)
	switch {
	case errors.Is(err, accounts.ErrAccountDeleted):
		// A call of the session that deleted the account (an upload or a sync still on its way): the app
		// signs out; a new login starts a new account.
		return Caller{}, status.Error(codes.Unauthenticated, msgAccountDeleted)
	case errors.Is(err, accounts.ErrNoAccount):
		return Caller{}, status.Error(codes.Unauthenticated, msgNoAccount)
	case errors.Is(err, accounts.ErrTooManyAccounts):
		g.log.WarnContext(ctx, "rpc: account remade too often, refused", "sub", cl.Subject)
		return Caller{}, StatusReason(ctx, codes.ResourceExhausted, hzv1.Reason_REASON_LIMIT, msgTooManyAccounts)
	case err != nil:
		g.log.ErrorContext(ctx, "rpc: resolve account", "err", err)
		return Caller{}, status.Error(codes.Unavailable, msgAccountDown)
	}
	if a.Created && a.Access == domain.AccessPending {
		g.notifyNewAccount(accounts.Newcomer{UserID: a.UserID, Name: a.DisplayName, Email: a.Email,
			EmailVerified: cl.EmailVerified, Username: a.Username}, a.Sub)
	}
	return callerOf(a, cl.Roles, cl.Expiry), nil
}

// sessionCaller is the caller of HZ_AUTH=local: the person of the device session whose token is the Bearer.
// A session has no expiry (TokenExp stays zero); one that ended, or that nobody issued, signs the app out.
func (g *gate) sessionCaller(ctx context.Context) (Caller, error) {
	raw, ok := bearerToken(ctx)
	if !ok {
		return Caller{}, status.Error(codes.Unauthenticated, msgSignIn)
	}
	a, hash, err := g.acc.ResolveSession(ctx, raw)
	if err != nil {
		if end := sessionError(err); end != nil {
			if errors.Is(err, accounts.ErrSessionInvalid) {
				g.log.InfoContext(ctx, "rpc: session token refused")
			}
			return Caller{}, end
		}
		g.log.ErrorContext(ctx, "rpc: resolve session", "err", err)
		return Caller{}, status.Error(codes.Unavailable, msgAccountDown)
	}
	c := callerOf(a, nil, time.Time{})
	c.Session = hash
	return c, nil
}

// notifyNewAccount tells the admins in Telegram (✅/❌ buttons, handled by the bot) that an account waits:
// once a day per login and a few an hour in all (accounts.AllowAdminNotice); the rest wait in /pending all
// the same. In the background: a slow Telegram must not delay the person's first call.
func (g *gate) notifyNewAccount(who accounts.Newcomer, sub string) {
	hooks := g.d.Telegram
	if hooks == nil {
		g.log.Info("rpc: new account waits for approval (no Telegram to tell the admins)", "user", who.UserID)
		return
	}
	if ok, why := g.acc.AllowAdminNotice(sub); !ok {
		g.log.Warn("rpc: new account waits for approval, admins not told now", "user", who.UserID, "why", why)
		return
	}
	go func() {
		ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
		defer cancel()
		if err := hooks.NotifyAdminsNewAccount(ctx, who); err != nil {
			g.log.Warn("rpc: notify admins of a new account", "user", who.UserID, "err", err)
		}
	}()
}

func callerOf(a accounts.Account, roles []string, exp time.Time) Caller {
	return Caller{
		UserID:   a.UserID,
		Sub:      a.Sub,
		Name:     a.DisplayName,
		Username: a.Username,
		Email:    a.Email,
		Access:   a.Access,
		IsAdmin:  a.IsAdmin,
		Roles:    roles,
		Timezone: a.Timezone,
		TokenExp: exp,
		Consent:  a.Consent,
	}
}

// bearerToken reads "authorization: Bearer <token>" from the call's metadata.
func bearerToken(ctx context.Context) (string, bool) {
	md, ok := metadata.FromIncomingContext(ctx)
	if !ok {
		return "", false
	}
	for _, v := range md.Get("authorization") {
		scheme, token, found := strings.Cut(strings.TrimSpace(v), " ")
		if found && strings.EqualFold(scheme, "bearer") && strings.TrimSpace(token) != "" {
			return strings.TrimSpace(token), true
		}
	}
	return "", false
}

// callerStream is a server stream with another context (the Caller in it, and the stream's own end).
type callerStream struct {
	grpc.ServerStream
	ctx context.Context
}

func (s *callerStream) Context() context.Context { return s.ctx }
