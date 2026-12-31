package rpc

import (
	"bytes"
	"context"
	"crypto/rand"
	"crypto/rsa"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/go-jose/go-jose/v4"
	"github.com/jackc/pgx/v5"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/credentials/insecure"
	healthpb "google.golang.org/grpc/health/grpc_health_v1"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"
	"google.golang.org/grpc/test/bufconn"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/auth"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/feedback"
	"github.com/siriusfreak/hvatit-zhrat/internal/storage/objects"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

const coreIssuer = "https://keycloak.example/auth/realms/master"

// coreRealm is a Keycloak stand-in: a JWKS endpoint and a signer for access tokens of client hvatit.
type coreRealm struct {
	srv    *httptest.Server
	signer jose.Signer
}

func newCoreRealm(t *testing.T) *coreRealm {
	t.Helper()
	key, err := rsa.GenerateKey(rand.Reader, 2048)
	if err != nil {
		t.Fatal(err)
	}
	jwk := jose.JSONWebKey{Key: &key.PublicKey, KeyID: "k1", Algorithm: "RS256", Use: "sig"}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		_ = json.NewEncoder(w).Encode(jose.JSONWebKeySet{Keys: []jose.JSONWebKey{jwk}})
	}))
	t.Cleanup(srv.Close)
	signer, err := jose.NewSigner(jose.SigningKey{Algorithm: jose.RS256, Key: jose.JSONWebKey{Key: key, KeyID: "k1"}}, nil)
	if err != nil {
		t.Fatal(err)
	}
	return &coreRealm{srv: srv, signer: signer}
}

func (r *coreRealm) token(t *testing.T, sub string, exp time.Duration, roles ...string) string {
	t.Helper()
	return r.tokenAt(t, sub, time.Now(), exp, roles...)
}

// tokenAt is a token issued at iat (whole seconds, as Keycloak's) that expires exp after now.
func (r *coreRealm) tokenAt(t *testing.T, sub string, iat time.Time, exp time.Duration, roles ...string) string {
	t.Helper()
	b, _ := json.Marshal(map[string]any{
		"iss": coreIssuer, "aud": []string{"hvatit", "account"}, "azp": "hvatit", "sub": sub, "typ": "Bearer",
		"exp": time.Now().Add(exp).Unix(), "iat": iat.Unix(),
		"name": "Тестовый Человек", "preferred_username": "tester", "email": "tester@example.org",
		"realm_access": map[string]any{"roles": roles},
	})
	obj, err := r.signer.Sign(b)
	if err != nil {
		t.Fatal(err)
	}
	s, _ := obj.CompactSerialize()
	return s
}

// coreHooks records what the API asked the bot to send.
type coreHooks struct {
	mu          sync.Mutex
	newAccounts chan int64
	announced   []string
	access      chan int64
	linked      chan coreLinked
	feedback    chan feedback.Notice
}

// coreLinked is one NotifyLinked: whose diary, and the login it was bound to.
type coreLinked struct {
	tgUserID int64
	login    string
}

func newCoreHooks() *coreHooks {
	return &coreHooks{newAccounts: make(chan int64, 8), access: make(chan int64, 8), linked: make(chan coreLinked, 8),
		feedback: make(chan feedback.Notice, 8)}
}

func (f *coreHooks) NotifyLinked(_ context.Context, tgUserID int64, login string) error {
	f.linked <- coreLinked{tgUserID: tgUserID, login: login}
	return nil
}

func (f *coreHooks) NotifyAdminsNewAccount(_ context.Context, who accounts.Newcomer) error {
	f.newAccounts <- who.UserID
	return nil
}

func (f *coreHooks) Announce(_ context.Context, text string) (int, int, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.announced = append(f.announced, text)
	return 3, 1, nil
}

func (f *coreHooks) NotifyAdminsFeedback(_ context.Context, n feedback.Notice) error {
	f.feedback <- n
	return nil
}

func (f *coreHooks) NotifyAccessChanged(_ context.Context, userID int64, _ domain.Access) error {
	f.access <- userID
	return nil
}

// coreLogBuf collects log lines from several goroutines.
type coreLogBuf struct {
	mu sync.Mutex
	b  bytes.Buffer
}

func (s *coreLogBuf) Write(p []byte) (int, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.b.Write(p)
}

func (s *coreLogBuf) lines() []map[string]any {
	s.mu.Lock()
	defer s.mu.Unlock()
	var out []map[string]any
	for _, l := range strings.Split(s.b.String(), "\n") {
		var m map[string]any
		if json.Unmarshal([]byte(l), &m) == nil {
			out = append(out, m)
		}
	}
	return out
}

type coreServer struct {
	lis    *bufconn.Listener
	conn   *grpc.ClientConn
	store  *postgres.Store
	realm  *coreRealm
	hooks  *coreHooks
	logs   *coreLogBuf
	deps   *Deps
	gate   *gate
	cancel context.CancelFunc
	skew   *atomic.Int64 // added to the server's clock (Deps.Now), in nanoseconds
}

// now is the server's clock.
func (ts *coreServer) now() time.Time { return ts.deps.Now() }

// advance moves the server's clock forward.
func (ts *coreServer) advance(d time.Duration) { ts.skew.Add(int64(d)) }

func coreStore(t *testing.T) *postgres.Store {
	t.Helper()
	dsn := os.Getenv("FOODBOT_TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("FOODBOT_TEST_DATABASE_URL is not set")
	}
	store, err := postgres.NewStore(context.Background(), dsn)
	if err != nil {
		t.Fatalf("NewStore: %v", err)
	}
	t.Cleanup(func() { _ = store.Close() })
	return store
}

// startCoreServer runs the real NewGRPCServer over bufconn. authOn=false is HZ_AUTH=off with devUserID.
func startCoreServer(t *testing.T, authOn bool, devUserID int64, adminTG ...int64) *coreServer {
	t.Helper()
	return startCoreServerWith(t, authOn, devUserID, nil, adminTG...)
}

// startCoreServerWith is startCoreServer with admission limits of its own (nil: the defaults).
func startCoreServerWith(t *testing.T, authOn bool, devUserID int64, limits *admissionLimits, adminTG ...int64) *coreServer {
	t.Helper()
	mode := AuthModeOff
	if authOn {
		mode = AuthModeOIDC
	}
	return startModeServer(t, mode, devUserID, ServerOptions{admission: limits}, nil, adminTG...)
}

// startModeServer runs the real NewGRPCServer over bufconn in an auth mode. opts.ApproveRole, AdminRole,
// DevUserID and Shutdown are filled in; edit changes the Deps before the server is built.
func startModeServer(t *testing.T, mode AuthMode, devUserID int64, opts ServerOptions, edit func(*Deps), adminTG ...int64) *coreServer {
	t.Helper()
	store := coreStore(t)
	realm := newCoreRealm(t)
	hooks := newCoreHooks()
	logs := &coreLogBuf{}
	skew := &atomic.Int64{}
	objs, err := objects.New(objects.Config{Endpoint: "127.0.0.1:1", AccessKey: "a", SecretKey: "b", Bucket: "foodbot"})
	if err != nil {
		t.Fatal(err)
	}
	d := &Deps{
		Store:         store,
		Objects:       objs,
		Log:           slog.New(slog.NewJSONHandler(logs, &slog.HandlerOptions{Level: slog.LevelDebug})),
		Version:       "test-1",
		PublicBaseURL: "https://hvatit.example",
		TelegramBot:   "hvatit_bot",
		AdminTGIDs:    adminTG,
		Auth:          AuthSettings{Mode: mode, Enabled: mode != AuthModeOff, Issuer: coreIssuer, ClientID: "hvatit", Scopes: auth.DefaultScopes},
		Telegram:      hooks,
		System:        SystemInfo{LLMProvider: "claude", ReasoningModel: "claude-sonnet-5-5", VisionModel: "claude-sonnet-5-5", VoiceEnabled: true},
		Now:           func() time.Time { return time.Now().Add(time.Duration(skew.Load())) },
	}
	if edit != nil {
		edit(d)
	}
	var checker *auth.Checker
	if mode == AuthModeOIDC {
		checker = auth.New(context.Background(), coreIssuer, "hvatit", realm.srv.URL)
	}
	shutdown, cancel := context.WithCancel(context.Background())
	opts.ApproveRole, opts.AdminRole, opts.DevUserID, opts.Shutdown = "hvatit", "hvatit-admin", devUserID, shutdown
	s, hs, err := NewGRPCServer(d, checker, opts)
	if err != nil {
		t.Fatal(err)
	}
	lis := bufconn.Listen(1 << 20)
	go func() { _ = s.Serve(lis) }()
	t.Cleanup(func() {
		cancel()
		StopGracefully(s, hs, 2*time.Second)
	})
	conn, err := grpc.NewClient("passthrough:///bufnet",
		grpc.WithContextDialer(func(ctx context.Context, _ string) (net.Conn, error) { return lis.DialContext(ctx) }),
		grpc.WithTransportCredentials(insecure.NewCredentials()))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = conn.Close() })
	g := &gate{d: d, checker: checker, devUserID: devUserID, shutdown: shutdown, log: d.Log}
	return &coreServer{lis: lis, conn: conn, store: store, realm: realm, hooks: hooks, logs: logs, deps: d, gate: g, cancel: cancel, skew: skew}
}

func coreCtx(t *testing.T, tok string) context.Context {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	t.Cleanup(cancel)
	return metadata.AppendToOutgoingContext(ctx, "authorization", "Bearer "+tok)
}

// coreGateRefused reports whether the call was stopped by authentication or the access gate (and not by the
// handler behind it, which belongs to another service and may answer anything).
func coreGateRefused(err error, trailer metadata.MD) bool {
	switch status.Code(err) {
	case codes.Unauthenticated:
		return true
	case codes.PermissionDenied:
		r := coreReason(trailer)
		return r == "PENDING_APPROVAL" || r == "BLOCKED"
	}
	return false
}

func coreReason(md metadata.MD) string {
	if v := md.Get("hz-reason"); len(v) > 0 {
		return v[0]
	}
	return ""
}

// coreCleanupSub deletes the account of a subject (and its user) after the test.
func coreCleanupSub(t *testing.T, store *postgres.Store, sub string) {
	t.Cleanup(func() {
		if acc, err := store.AccountBySub(context.Background(), sub); err == nil {
			_, _ = store.DeleteUserData(context.Background(), acc.UserID)
		}
	})
}

func coreSub(prefix string) string { return fmt.Sprintf("%s-%d", prefix, time.Now().UnixNano()) }

func TestGRPCPublicServices(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()

	cfg, err := hzv1.NewAuthServiceClient(ts.conn).GetAuthConfig(ctx, &hzv1.GetAuthConfigRequest{})
	if err != nil {
		t.Fatalf("GetAuthConfig without a token: %v", err)
	}
	if !cfg.GetEnabled() || cfg.GetIssuer() != coreIssuer || cfg.GetClientId() != "hvatit" ||
		strings.Join(cfg.GetScopes(), " ") != "openid profile email offline_access" {
		t.Fatalf("auth config %+v", cfg)
	}
	info, err := hzv1.NewAuthServiceClient(ts.conn).GetServerInfo(ctx, &hzv1.GetServerInfoRequest{AppVersion: "1.0.0 (1) ios"})
	if err != nil {
		t.Fatal(err)
	}
	if info.GetServerVersion() != "test-1" || info.GetApiRevision() != 4 || info.GetMinAppRevision() != 1 || !info.GetWaterContainers() || !info.GetFeedback() ||
		info.GetPrivacyUrl() != "https://hvatit.example/privacy" || info.GetSupportUrl() != "https://hvatit.example/support" ||
		info.GetTelegramBot() != "hvatit_bot" || info.GetAuthMode() != hzv1.AuthMode_AUTH_MODE_OIDC ||
		info.GetInstanceName() != "Хватит жрать" || !info.GetVoice() || info.GetWebSearch() {
		t.Fatalf("server info %+v", info)
	}
	if cfg.GetMode() != hzv1.AuthMode_AUTH_MODE_OIDC {
		t.Fatalf("auth config mode %v", cfg.GetMode())
	}
	h, err := healthpb.NewHealthClient(ts.conn).Check(ctx, &healthpb.HealthCheckRequest{})
	if err != nil || h.GetStatus() != healthpb.HealthCheckResponse_SERVING {
		t.Fatalf("health: %v %v", h, err)
	}
	h, err = healthpb.NewHealthClient(ts.conn).Check(ctx, &healthpb.HealthCheckRequest{Service: "hvatit.v1.AccountService"})
	if err != nil || h.GetStatus() != healthpb.HealthCheckResponse_SERVING {
		t.Fatalf("health of a service: %v %v", h, err)
	}
}

func TestGRPCUnauthenticated(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	acct := hzv1.NewAccountServiceClient(ts.conn)
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()

	if _, err := acct.GetMe(ctx, &hzv1.GetMeRequest{}); status.Code(err) != codes.Unauthenticated {
		t.Fatalf("no token: %v", err)
	}
	if _, err := hzv1.NewProfileServiceClient(ts.conn).GetProfile(ctx, &hzv1.GetProfileRequest{}); status.Code(err) != codes.Unauthenticated {
		t.Fatalf("no token, another service: %v", err)
	}
	if _, err := acct.GetMe(coreCtx(t, "garbage"), &hzv1.GetMeRequest{}); status.Code(err) != codes.Unauthenticated {
		t.Fatalf("garbage token: %v", err)
	}
	if _, err := acct.GetMe(coreCtx(t, ts.realm.token(t, coreSub("expired"), -time.Minute)), &hzv1.GetMeRequest{}); status.Code(err) != codes.Unauthenticated {
		t.Fatalf("expired token: %v", err)
	}
	basic := metadata.AppendToOutgoingContext(ctx, "authorization", "Basic dXNlcjpwYXNz")
	if _, err := acct.GetMe(basic, &hzv1.GetMeRequest{}); status.Code(err) != codes.Unauthenticated {
		t.Fatalf("not a bearer: %v", err)
	}

	// Keycloak unreachable before the keys were ever fetched: "try later", never "sign in again".
	down := startCoreServer(t, true, 0)
	down.realm.srv.Close()
	_, err := hzv1.NewAccountServiceClient(down.conn).GetMe(coreCtx(t, down.realm.token(t, coreSub("down"), time.Hour)), &hzv1.GetMeRequest{})
	if status.Code(err) != codes.Unavailable {
		t.Fatalf("Keycloak down: %v", err)
	}
}

// A new account without the approve role waits: it may see itself, link Telegram or delete itself,
// everything else is PERMISSION_DENIED with hz-reason PENDING_APPROVAL. The admins hear about it.
func TestGRPCAccessGate(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	sub := coreSub("pending")
	coreCleanupSub(t, ts.store, sub)
	tok := ts.realm.token(t, sub, time.Hour)
	acct := hzv1.NewAccountServiceClient(ts.conn)

	me, err := acct.GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{})
	if err != nil {
		t.Fatalf("GetMe of a pending account: %v", err)
	}
	m := me.GetMe()
	if m.GetUserId() >= 0 || m.GetAccess() != hzv1.Access_ACCESS_PENDING || m.GetSub() != sub || m.GetIsAdmin() ||
		m.GetDisplayName() != "Тестовый Человек" || m.GetUsername() != "tester" || m.GetEmail() != "tester@example.org" ||
		m.GetTelegramLinked() || m.GetAiConsent() || m.GetCreatedAt() == nil {
		t.Fatalf("me %+v", m)
	}
	select {
	case id := <-ts.hooks.newAccounts:
		if id != m.GetUserId() {
			t.Fatalf("admins told about %d, the account is %d", id, m.GetUserId())
		}
	case <-time.After(5 * time.Second):
		t.Fatal("the admins were not told about the new account")
	}

	var trailer metadata.MD
	_, err = hzv1.NewProfileServiceClient(ts.conn).GetProfile(coreCtx(t, tok), &hzv1.GetProfileRequest{}, grpc.Trailer(&trailer))
	if status.Code(err) != codes.PermissionDenied || coreReason(trailer) != "PENDING_APPROVAL" {
		t.Fatalf("a pending account on a gated method: %v, hz-reason %q", err, coreReason(trailer))
	}
	if _, err := acct.ListAnnouncements(coreCtx(t, tok), &hzv1.ListAnnouncementsRequest{}); err != nil {
		t.Fatalf("news are open to a pending account: %v", err)
	}
	// Reports are for approved accounts only (ADR-0006 F3): a pending one is shown the support contact instead.
	trailer = nil
	_, err = hzv1.NewFeedbackServiceClient(ts.conn).SubmitFeedback(coreCtx(t, tok),
		&hzv1.SubmitFeedbackRequest{ClientFeedbackId: "pending-1", Text: "впустите"}, grpc.Trailer(&trailer))
	if status.Code(err) != codes.PermissionDenied || coreReason(trailer) != "PENDING_APPROVAL" {
		t.Fatalf("a pending account's report: %v, hz-reason %q", err, coreReason(trailer))
	}

	if err := ts.store.SetAccess(context.Background(), m.GetUserId(), domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}
	trailer = nil
	_, err = hzv1.NewProfileServiceClient(ts.conn).GetProfile(coreCtx(t, tok), &hzv1.GetProfileRequest{}, grpc.Trailer(&trailer))
	if status.Code(err) != codes.PermissionDenied || coreReason(trailer) != "BLOCKED" {
		t.Fatalf("blocked: %v, hz-reason %q", err, coreReason(trailer))
	}
	if me, err := acct.GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{}); err != nil || me.GetMe().GetAccess() != hzv1.Access_ACCESS_BLOCKED {
		t.Fatalf("a blocked account still sees itself: %v %v", me, err)
	}

	if err := ts.store.SetAccess(context.Background(), m.GetUserId(), domain.AccessApproved); err != nil {
		t.Fatal(err)
	}
	trailer = nil
	_, err = hzv1.NewProfileServiceClient(ts.conn).GetProfile(coreCtx(t, tok), &hzv1.GetProfileRequest{}, grpc.Trailer(&trailer))
	if coreGateRefused(err, trailer) {
		t.Fatalf("an approved account passes the gate: %v, hz-reason %q", err, coreReason(trailer))
	}

	// One access log line per call, with the user.
	found := false
	for _, l := range ts.logs.lines() {
		if l["msg"] == "rpc" && l["method"] == hzv1.AccountService_GetMe_FullMethodName && l["code"] == "OK" {
			if _, ok := l["duration_ms"]; ok && l["user"] == float64(m.GetUserId()) {
				found = true
			}
		}
	}
	if !found {
		t.Fatalf("no access log line for GetMe with the user id: %v", ts.logs.lines())
	}
}

func TestGRPCRolesAndAdmin(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	sub := coreSub("admin")
	coreCleanupSub(t, ts.store, sub)
	tok := ts.realm.token(t, sub, time.Hour, "hvatit-admin")
	admin := hzv1.NewAdminServiceClient(ts.conn)

	me, err := hzv1.NewAccountServiceClient(ts.conn).GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{})
	if err != nil || !me.GetMe().GetIsAdmin() || me.GetMe().GetAccess() != hzv1.Access_ACCESS_APPROVED {
		t.Fatalf("admin role: %v %v", me, err)
	}
	select {
	case id := <-ts.hooks.newAccounts:
		t.Fatalf("an approved account needs no approval notice (got one for %d)", id)
	case <-time.After(200 * time.Millisecond):
	}

	st, err := admin.GetSystemStatus(coreCtx(t, tok), &hzv1.GetSystemStatusRequest{})
	if err != nil {
		t.Fatal(err)
	}
	if st.GetStorageUp() || st.GetLlmProvider() != "claude" || st.GetReasoningModel() != "claude-sonnet-5-5" ||
		!st.GetVoiceEnabled() || st.GetServerVersion() != "test-1" {
		t.Fatalf("status %+v", st)
	}

	// An approved non-admin is refused by the admin service.
	userSub := coreSub("user")
	coreCleanupSub(t, ts.store, userSub)
	userTok := ts.realm.token(t, userSub, time.Hour, "hvatit")
	userMe, err := hzv1.NewAccountServiceClient(ts.conn).GetMe(coreCtx(t, userTok), &hzv1.GetMeRequest{})
	if err != nil || userMe.GetMe().GetAccess() != hzv1.Access_ACCESS_APPROVED || userMe.GetMe().GetIsAdmin() {
		t.Fatalf("approve role: %v %v", userMe, err)
	}
	if _, err := admin.ListUsers(coreCtx(t, userTok), &hzv1.ListUsersRequest{}); status.Code(err) != codes.PermissionDenied {
		t.Fatalf("non-admin: %v", err)
	}

	users, err := admin.ListUsers(coreCtx(t, tok), &hzv1.ListUsersRequest{Limit: 500})
	if err != nil {
		t.Fatal(err)
	}
	var row *hzv1.UserUsage
	for _, u := range users.GetUsers() {
		if u.GetUserId() == userMe.GetMe().GetUserId() {
			row = u
		}
	}
	if row == nil || !row.GetAppAccount() || row.GetTelegram() || row.GetUsername() != "tester" {
		t.Fatalf("the app account in ListUsers: %+v", row)
	}

	// Blocking an app-only user sends nothing to Telegram; a Telegram user hears about it.
	if _, err := admin.SetAccess(coreCtx(t, tok), &hzv1.SetAccessRequest{UserId: userMe.GetMe().GetUserId(), Access: hzv1.Access_ACCESS_BLOCKED}); err != nil {
		t.Fatal(err)
	}
	tgID := 6_000_000_000 + time.Now().UnixNano()%1_000_000
	if _, _, err := ts.store.EnsureUser(context.Background(), domain.User{TGUserID: tgID, FirstName: "Тг"}); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _, _ = ts.store.DeleteUserData(context.Background(), tgID) })
	res, err := admin.SetAccess(coreCtx(t, tok), &hzv1.SetAccessRequest{UserId: tgID, Access: hzv1.Access_ACCESS_APPROVED})
	if err != nil || res.GetUser().GetAccess() != hzv1.Access_ACCESS_APPROVED || !res.GetUser().GetTelegram() {
		t.Fatalf("approve a Telegram user: %v %v", res, err)
	}
	select {
	case id := <-ts.hooks.access:
		if id != tgID {
			t.Fatalf("notified %d, want %d", id, tgID)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("the Telegram user was not told about the approval")
	}
	select {
	case id := <-ts.hooks.access:
		t.Fatalf("an app-only user must not be messaged in Telegram (got %d)", id)
	default:
	}
	if _, err := admin.SetAccess(coreCtx(t, tok), &hzv1.SetAccessRequest{UserId: me.GetMe().GetUserId(), Access: hzv1.Access_ACCESS_BLOCKED}); status.Code(err) != codes.FailedPrecondition {
		t.Fatalf("own access: %v", err)
	}
	if _, err := admin.SetAccess(coreCtx(t, tok), &hzv1.SetAccessRequest{UserId: 42, Access: hzv1.Access_ACCESS_BLOCKED}); status.Code(err) != codes.NotFound {
		t.Fatalf("unknown user: %v", err)
	}

	pub, err := admin.PublishAnnouncement(coreCtx(t, tok), &hzv1.PublishAnnouncementRequest{Text: "  Обновление!\r\nСкачайте новую версию. ", Telegram: true})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		_ = coreDeleteAnnouncement(pub.GetAnnouncement().GetId())
	})
	if pub.GetTelegramSent() != 3 || pub.GetTelegramFailed() != 1 || pub.GetAnnouncement().GetText() != "Обновление!\nСкачайте новую версию." {
		t.Fatalf("publish %+v", pub)
	}
	list, err := hzv1.NewAccountServiceClient(ts.conn).ListAnnouncements(coreCtx(t, tok), &hzv1.ListAnnouncementsRequest{AfterId: pub.GetAnnouncement().GetId() - 1})
	if err != nil || len(list.GetAnnouncements()) == 0 || list.GetAnnouncements()[0].GetId() != pub.GetAnnouncement().GetId() {
		t.Fatalf("the app sees the announcement: %v %v", list, err)
	}
	if _, err := admin.PublishAnnouncement(coreCtx(t, tok), &hzv1.PublishAnnouncementRequest{Text: "   "}); status.Code(err) != codes.InvalidArgument {
		t.Fatalf("empty announcement: %v", err)
	}
}

// coreDeleteAnnouncement removes a test announcement: the store has no delete for them (nobody needs one).
func coreDeleteAnnouncement(id int64) error {
	ctx := context.Background()
	conn, err := pgx.Connect(ctx, os.Getenv("FOODBOT_TEST_DATABASE_URL"))
	if err != nil {
		return err
	}
	defer conn.Close(ctx)
	_, err = conn.Exec(ctx, `DELETE FROM announcements WHERE id = $1`, id)
	return err
}

func coreAccounts(ts *coreServer) *accounts.Service {
	return accounts.New(ts.store, nil, accounts.Policy{ApproveRole: "hvatit", AdminRole: "hvatit-admin", AdminTGIDs: ts.deps.AdminTGIDs}, ts.deps.Log)
}

func TestGRPCDevMode(t *testing.T) {
	devID := -(8_000_000_000 + time.Now().UnixNano()%1_000_000)
	ts := startCoreServer(t, false, devID)
	t.Cleanup(func() { _, _ = ts.store.DeleteUserData(context.Background(), devID) })
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()

	cfg, err := hzv1.NewAuthServiceClient(ts.conn).GetAuthConfig(ctx, &hzv1.GetAuthConfigRequest{})
	if err != nil || cfg.GetEnabled() {
		t.Fatalf("dev server: login off: %v %v", cfg, err)
	}
	me, err := hzv1.NewAccountServiceClient(ts.conn).GetMe(ctx, &hzv1.GetMeRequest{})
	if err != nil {
		t.Fatal(err)
	}
	m := me.GetMe()
	if m.GetUserId() != devID || m.GetAccess() != hzv1.Access_ACCESS_APPROVED || !m.GetAiConsent() || !m.GetIsAdmin() {
		t.Fatalf("dev user %+v", m)
	}
	if _, err := hzv1.NewAdminServiceClient(ts.conn).GetSystemStatus(ctx, &hzv1.GetSystemStatusRequest{}); err != nil {
		t.Fatalf("the dev user is an admin: %v", err)
	}
}

func TestGRPCAccountService(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	sub := coreSub("acct")
	coreCleanupSub(t, ts.store, sub)
	tok := ts.realm.tokenAt(t, sub, time.Now().Add(-time.Minute), time.Hour, "hvatit")
	acct := hzv1.NewAccountServiceClient(ts.conn)

	// Only GetMe makes the account ("the first call after a Keycloak login"); anything else before it is
	// refused and creates nothing.
	if _, err := acct.UpdateMe(coreCtx(t, tok), &hzv1.UpdateMeRequest{Timezone: "Europe/Berlin"}); status.Code(err) != codes.Unauthenticated {
		t.Fatalf("UpdateMe before GetMe: %v", err)
	}
	if _, err := ts.store.AccountBySub(context.Background(), sub); !errors.Is(err, postgres.ErrAccountNotFound) {
		t.Fatalf("a call before GetMe must not create the account: %v", err)
	}
	if _, err := acct.GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{}); err != nil {
		t.Fatal(err)
	}

	if _, err := acct.UpdateMe(coreCtx(t, tok), &hzv1.UpdateMeRequest{Timezone: "Mars/Olympus_Mons"}); status.Code(err) != codes.InvalidArgument {
		t.Fatalf("unknown zone: %v", err)
	}
	if _, err := acct.UpdateMe(coreCtx(t, tok), &hzv1.UpdateMeRequest{Timezone: "Europe/Berlin", AutoConfirmSet: true, AutoConfirmHours: 73}); status.Code(err) != codes.InvalidArgument {
		t.Fatalf("73 hours: %v", err)
	}
	me, err := acct.UpdateMe(coreCtx(t, tok), &hzv1.UpdateMeRequest{Timezone: "Europe/Berlin", DisplayName: "  Аня  ", AutoConfirmSet: true, AutoConfirmHours: 12})
	if err != nil {
		t.Fatal(err)
	}
	if m := me.GetMe(); m.GetTimezone() != "Europe/Berlin" || m.GetDisplayName() != "Аня" || m.GetAutoConfirmHours() != 12 {
		t.Fatalf("after UpdateMe: %+v", m)
	}
	c, err := acct.SetConsent(coreCtx(t, tok), &hzv1.SetConsentRequest{AiPhotos: true})
	if err != nil || !c.GetMe().GetAiConsent() {
		t.Fatalf("consent: %v %v", c, err)
	}
	if _, err := acct.RegisterDevice(coreCtx(t, tok), &hzv1.RegisterDeviceRequest{Platform: hzv1.Platform_PLATFORM_ANDROID, InstallationId: coreSub("inst"), PushToken: "fcm-1", AppVersion: "1.0.0 (1)"}); err != nil {
		t.Fatalf("RegisterDevice: %v", err)
	}
	if _, err := acct.RegisterDevice(coreCtx(t, tok), &hzv1.RegisterDeviceRequest{InstallationId: "x"}); status.Code(err) != codes.InvalidArgument {
		t.Fatalf("no platform: %v", err)
	}
	devs, err := ts.store.DevicesOf(context.Background(), me.GetMe().GetUserId())
	if err != nil || len(devs) != 1 || devs[0].Platform != "android" || devs[0].PushToken != "fcm-1" {
		t.Fatalf("devices %+v %v", devs, err)
	}

	if _, err := acct.DeleteAccount(coreCtx(t, tok), &hzv1.DeleteAccountRequest{}); status.Code(err) != codes.InvalidArgument {
		t.Fatalf("delete without confirm: %v", err)
	}
	old := me.GetMe().GetUserId()
	if _, err := acct.DeleteAccount(coreCtx(t, tok), &hzv1.DeleteAccountRequest{Confirm: true}); err != nil {
		t.Fatal(err)
	}
	deletedAt := time.Now()
	if _, err := ts.store.GetUser(context.Background(), old); !errors.Is(err, postgres.ErrUserNotFound) {
		t.Fatalf("the user is gone: %v", err)
	}
	// The session that deleted the account brings nothing back: an upload or a sync on its way, GetMe too.
	if _, err := hzv1.NewProfileServiceClient(ts.conn).GetProfile(coreCtx(t, tok), &hzv1.GetProfileRequest{}); status.Code(err) != codes.Unauthenticated {
		t.Fatalf("another call of the old session: %v", err)
	}
	if _, err := acct.GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{}); status.Code(err) != codes.Unauthenticated ||
		!strings.Contains(status.Convert(err).Message(), "Аккаунт удалён") {
		t.Fatalf("GetMe of the old session: %v", err)
	}
	if _, err := ts.store.AccountBySub(context.Background(), sub); !errors.Is(err, postgres.ErrAccountNotFound) {
		t.Fatalf("nothing came back: %v", err)
	}
	// Keycloak keeps the login: a new one makes a fresh, empty account.
	again, err := acct.GetMe(coreCtx(t, ts.realm.tokenAt(t, sub, deletedAt.Add(time.Second), time.Hour, "hvatit")), &hzv1.GetMeRequest{})
	if err != nil || again.GetMe().GetUserId() == old || again.GetMe().GetAiConsent() {
		t.Fatalf("after deletion: %v %v", again, err)
	}
}

// A blocked account cannot lift its block by deleting itself: signing in again, with the approve role,
// finds the same blocked record, without the diary, the name or the e-mail.
func TestGRPCDeletedBlockedAccountStaysBlocked(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	sub := coreSub("blocked")
	coreCleanupSub(t, ts.store, sub)
	acct := hzv1.NewAccountServiceClient(ts.conn)
	tok := ts.realm.tokenAt(t, sub, time.Now().Add(-time.Minute), time.Hour, "hvatit")
	me, err := acct.GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{})
	if err != nil || me.GetMe().GetAccess() != hzv1.Access_ACCESS_APPROVED {
		t.Fatalf("approved by role: %v %v", me, err)
	}
	if err := ts.store.SetAccess(context.Background(), me.GetMe().GetUserId(), domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}
	if _, err := acct.DeleteAccount(coreCtx(t, tok), &hzv1.DeleteAccountRequest{Confirm: true}); err != nil {
		t.Fatalf("a blocked account may delete itself: %v", err)
	}
	fresh := ts.realm.tokenAt(t, sub, time.Now().Add(time.Second), time.Hour, "hvatit")
	again, err := acct.GetMe(coreCtx(t, fresh), &hzv1.GetMeRequest{})
	if err != nil {
		t.Fatal(err)
	}
	m := again.GetMe()
	if m.GetAccess() != hzv1.Access_ACCESS_BLOCKED || m.GetUserId() != me.GetMe().GetUserId() ||
		m.GetDisplayName() != postgres.DeletedAccountName || m.GetEmail() != "" || m.GetUsername() != "" || m.GetAiConsent() {
		t.Fatalf("after deleting a blocked account: %+v", m)
	}
	var trailer metadata.MD
	_, err = hzv1.NewProfileServiceClient(ts.conn).GetProfile(coreCtx(t, fresh), &hzv1.GetProfileRequest{}, grpc.Trailer(&trailer))
	if status.Code(err) != codes.PermissionDenied || coreReason(trailer) != "BLOCKED" {
		t.Fatalf("still blocked: %v %q", err, coreReason(trailer))
	}
}

// One login deleting and remaking its account in a loop: no account comes back without a new token, the
// administrators hear about it once, and after recreateLimit deletions a day there is no new account.
func TestGRPCDeletionLoop(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	sub := coreSub("loop")
	coreCleanupSub(t, ts.store, sub)
	acct := hzv1.NewAccountServiceClient(ts.conn)
	iat := ts.now().Add(-time.Minute)
	var created []int64
	for i := 0; ; i++ {
		tok := ts.realm.tokenAt(t, sub, iat, time.Hour)
		var trailer metadata.MD
		me, err := acct.GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{}, grpc.Trailer(&trailer))
		if status.Code(err) == codes.ResourceExhausted {
			if coreReason(trailer) != "LIMIT" || i != 3 {
				t.Fatalf("refused at round %d: %v %q", i, err, coreReason(trailer))
			}
			break
		}
		if err != nil || me.GetMe().GetAccess() != hzv1.Access_ACCESS_PENDING {
			t.Fatalf("round %d: %v %v", i, me, err)
		}
		created = append(created, me.GetMe().GetUserId())
		if _, err := acct.DeleteAccount(coreCtx(t, tok), &hzv1.DeleteAccountRequest{Confirm: true}); err != nil {
			t.Fatal(err)
		}
		// The same token again: refused, nothing created.
		if _, err := acct.GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{}); status.Code(err) != codes.Unauthenticated {
			t.Fatalf("round %d, the deleting token: %v", i, err)
		}
		// A minute later the app refreshes its token: issued after the deletion, it may make a new account.
		ts.advance(time.Minute)
		iat = ts.now().Add(-time.Second)
	}
	if len(created) != 3 {
		t.Fatalf("accounts made: %v", created)
	}
	// One notice about this login, not one per account.
	select {
	case <-ts.hooks.newAccounts:
	case <-time.After(5 * time.Second):
		t.Fatal("the admins were not told about the first account")
	}
	select {
	case id := <-ts.hooks.newAccounts:
		t.Fatalf("a second notice about the same login (user %d)", id)
	case <-time.After(300 * time.Millisecond):
	}
}

// Many wrong keys at once over one connection: the limit of five wrong keys holds for all of them.
func TestGRPCLinkBurst(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	sub := coreSub("burst")
	coreCleanupSub(t, ts.store, sub)
	tok := ts.realm.token(t, sub, time.Hour)
	acct := hzv1.NewAccountServiceClient(ts.conn)
	if _, err := acct.GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{}); err != nil {
		t.Fatal(err)
	}
	const calls = 40
	var wg sync.WaitGroup
	var mu sync.Mutex
	got := map[string]int{}
	for i := range calls {
		wg.Add(1)
		go func() {
			defer wg.Done()
			var trailer metadata.MD
			_, err := acct.LinkTelegram(coreCtx(t, tok), &hzv1.LinkTelegramRequest{Code: fmt.Sprintf("ZZZZ-%04d", i)}, grpc.Trailer(&trailer))
			mu.Lock()
			got[status.Code(err).String()+"/"+coreReason(trailer)]++
			mu.Unlock()
		}()
	}
	wg.Wait()
	if got["NotFound/LINK_CODE_INVALID"] != 5 || got["ResourceExhausted/LIMIT"] != calls-5 {
		t.Fatalf("40 wrong keys at once: %v", got)
	}
}

func TestGRPCLinkTelegram(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	ctx := context.Background()
	tg := 6_100_000_000 + time.Now().UnixNano()%1_000_000
	if err := ts.store.EnsureUserApproved(ctx, domain.User{TGUserID: tg, Username: "vera_tg", FirstName: "Вера"}); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _, _ = ts.store.DeleteUserData(context.Background(), tg) })

	sub := coreSub("link")
	coreCleanupSub(t, ts.store, sub)
	tok := ts.realm.token(t, sub, time.Hour)
	acct := hzv1.NewAccountServiceClient(ts.conn)
	me, err := acct.GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{})
	if err != nil {
		t.Fatal(err)
	}
	meal := domain.MealEntry{TGUserID: me.GetMe().GetUserId(), EatenAt: time.Now(), Description: "каша", Source: domain.SourceText,
		Confidence: domain.ConfidenceHigh, Items: []domain.MealItem{{Name: "каша", Grams: 200, Kcal: 220}}}
	meal.SumTotals()
	if _, err := ts.store.InsertMeal(ctx, meal); err != nil {
		t.Fatal(err)
	}

	var trailer metadata.MD
	_, err = acct.LinkTelegram(coreCtx(t, tok), &hzv1.LinkTelegramRequest{Code: "ZZZZ-ZZZZ"}, grpc.Trailer(&trailer))
	if status.Code(err) != codes.NotFound || coreReason(trailer) != "LINK_CODE_INVALID" {
		t.Fatalf("wrong key: %v %q", err, coreReason(trailer))
	}

	code, _, err := coreAccounts(ts).CreateLinkCode(ctx, tg)
	if err != nil {
		t.Fatal(err)
	}
	trailer = nil
	_, err = acct.LinkTelegram(coreCtx(t, tok), &hzv1.LinkTelegramRequest{Code: code}, grpc.Trailer(&trailer))
	st := status.Convert(err)
	if st.Code() != codes.FailedPrecondition || coreReason(trailer) != "NEEDS_CONFIRM" || !strings.Contains(st.Message(), "1 приём пищи") {
		t.Fatalf("needs confirm: %v %q", err, coreReason(trailer))
	}
	var preview *hzv1.LinkPreview
	for _, d := range st.Details() {
		if p, ok := d.(*hzv1.LinkPreview); ok {
			preview = p
		}
	}
	if preview == nil || preview.GetAppMeals() != 1 || preview.GetTelegramName() != "Вера (@vera_tg)" {
		t.Fatalf("preview detail %+v", st.Details())
	}

	res, err := acct.LinkTelegram(coreCtx(t, tok), &hzv1.LinkTelegramRequest{Code: strings.ToLower(code), Confirm: true})
	if err != nil {
		t.Fatalf("confirmed link: %v", err)
	}
	m := res.GetMe()
	if !res.GetLinked() || m.GetUserId() != tg || !m.GetTelegramLinked() || m.GetTelegramUsername() != "vera_tg" ||
		m.GetAccess() != hzv1.Access_ACCESS_APPROVED || res.GetPreview().GetAppMeals() != 1 {
		t.Fatalf("linked: %+v", res)
	}
	// From now on the token is the Telegram user, approved: the gate opens.
	trailer = nil
	_, err = hzv1.NewProfileServiceClient(ts.conn).GetProfile(coreCtx(t, tok), &hzv1.GetProfileRequest{}, grpc.Trailer(&trailer))
	if coreGateRefused(err, trailer) {
		t.Fatalf("after linking: %v %q", err, coreReason(trailer))
	}

	// Brute force: five wrong keys, then RESOURCE_EXHAUSTED + LIMIT.
	other := coreSub("brute")
	coreCleanupSub(t, ts.store, other)
	otherTok := ts.realm.token(t, other, time.Hour)
	if _, err := acct.GetMe(coreCtx(t, otherTok), &hzv1.GetMeRequest{}); err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 5; i++ {
		_, _ = acct.LinkTelegram(coreCtx(t, otherTok), &hzv1.LinkTelegramRequest{Code: fmt.Sprintf("AAAA-AAA%d", i)})
	}
	trailer = nil
	_, err = acct.LinkTelegram(coreCtx(t, otherTok), &hzv1.LinkTelegramRequest{Code: "AAAA-AAAA"}, grpc.Trailer(&trailer))
	if status.Code(err) != codes.ResourceExhausted || coreReason(trailer) != "LIMIT" {
		t.Fatalf("rate limit: %v %q", err, coreReason(trailer))
	}
}

// Security regression: a fresh login (pending, no data at all) that is handed someone's key (a link from
// the bot fills it in, and the app asks for the preview by itself) is not bound to that diary until it
// confirms. The confirmed link is reported to the Telegram user with the login it went to.
func TestGRPCLinkTelegramNeedsConfirmAlways(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	ctx := context.Background()
	tg := 6_200_000_000 + time.Now().UnixNano()%1_000_000
	if err := ts.store.EnsureUserApproved(ctx, domain.User{TGUserID: tg, Username: "kot_tg", FirstName: "Кот"}); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _, _ = ts.store.DeleteUserData(context.Background(), tg) })
	sub := coreSub("fresh")
	coreCleanupSub(t, ts.store, sub)
	tok := ts.realm.token(t, sub, time.Hour)
	acct := hzv1.NewAccountServiceClient(ts.conn)
	me, err := acct.GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{})
	if err != nil || me.GetMe().GetAccess() != hzv1.Access_ACCESS_PENDING {
		t.Fatalf("a fresh login: %+v %v", me, err)
	}
	appUser := me.GetMe().GetUserId()
	code, _, err := coreAccounts(ts).CreateLinkCode(ctx, tg)
	if err != nil {
		t.Fatal(err)
	}

	var trailer metadata.MD
	res, err := acct.LinkTelegram(coreCtx(t, tok), &hzv1.LinkTelegramRequest{Code: code}, grpc.Trailer(&trailer))
	st := status.Convert(err)
	if st.Code() != codes.FailedPrecondition || coreReason(trailer) != "NEEDS_CONFIRM" || res.GetLinked() ||
		!strings.Contains(st.Message(), "«Кот (@kot_tg)»") {
		t.Fatalf("the preview of an empty account: %+v %v %q", res, err, coreReason(trailer))
	}
	if row, err := ts.store.AccountBySub(ctx, sub); err != nil || row.UserID != appUser || row.Access != domain.AccessPending {
		t.Fatalf("bound without a confirmation: %+v %v", row, err)
	}
	select {
	case n := <-ts.hooks.linked:
		t.Fatalf("a preview told Telegram about a link: %+v", n)
	case <-time.After(100 * time.Millisecond):
	}

	res, err = acct.LinkTelegram(coreCtx(t, tok), &hzv1.LinkTelegramRequest{Code: code, Confirm: true})
	if err != nil || !res.GetLinked() || res.GetMe().GetUserId() != tg {
		t.Fatalf("the confirmed link: %+v %v", res, err)
	}
	select {
	case n := <-ts.hooks.linked:
		if n.tgUserID != tg || !strings.Contains(n.login, "tester@example.org") {
			t.Fatalf("the notice: %+v", n)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("the Telegram user was not told about the link")
	}
}

// Security regression: a DeleteAccount whose caller was resolved as the app-only user a moment before the
// person's own LinkTelegram committed answered OK, deleted nothing and left the login linked. Now it says
// so (FAILED_PRECONDITION + NEEDS_CONFIRM) and the app asks again, knowing the Telegram diary goes too.
func TestGRPCDeleteAccountAfterALinkCommitted(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	ctx := context.Background()
	tg := 6_300_000_000 + time.Now().UnixNano()%1_000_000
	if err := ts.store.EnsureUserApproved(ctx, domain.User{TGUserID: tg, Username: "race_tg", FirstName: "Гонка"}); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _, _ = ts.store.DeleteUserData(context.Background(), tg) })
	sub := coreSub("delrace")
	coreCleanupSub(t, ts.store, sub)
	tok := ts.realm.token(t, sub, time.Hour)
	me, err := hzv1.NewAccountServiceClient(ts.conn).GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{})
	if err != nil {
		t.Fatal(err)
	}
	stale := Caller{UserID: me.GetMe().GetUserId(), Sub: sub, Access: domain.AccessPending}
	code, _, err := coreAccounts(ts).CreateLinkCode(ctx, tg)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := coreAccounts(ts).LinkTelegram(ctx, accountOfCaller(stale), code, true); err != nil {
		t.Fatal(err)
	}

	_, err = NewAccountServer(ts.deps).DeleteAccount(WithCaller(ctx, stale), &hzv1.DeleteAccountRequest{Confirm: true})
	if status.Code(err) != codes.FailedPrecondition {
		t.Fatalf("a deletion that met a committed link: %v", err)
	}
	if row, err := ts.store.AccountBySub(ctx, sub); err != nil || row.UserID != tg {
		t.Fatalf("nothing may be deleted, the login stays linked: %+v %v", row, err)
	}
	// Asked again (the gate now resolves the Telegram user), it deletes; a repeat after that is OK.
	linked := Caller{UserID: tg, Sub: sub, Access: domain.AccessApproved}
	for i := 0; i < 2; i++ {
		if _, err := NewAccountServer(ts.deps).DeleteAccount(WithCaller(ctx, linked), &hzv1.DeleteAccountRequest{Confirm: true}); err != nil {
			t.Fatalf("deletion %d: %v", i+1, err)
		}
	}
	if _, err := ts.store.AccountBySub(ctx, sub); !errors.Is(err, postgres.ErrAccountNotFound) {
		t.Fatalf("the login must be gone: %v", err)
	}
}

// Security regression: RegisterDevice let any login, pending or blocked, move other users' installations
// and push tokens to itself and add rows without end. Now a blocked login is refused, a pending one keeps
// two installations, tokens are bounded, and another user's installation stays theirs (the answer does not
// tell either way).
func TestGRPCRegisterDeviceBounds(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	ctx := context.Background()
	acct := hzv1.NewAccountServiceClient(ts.conn)
	login := func(prefix string, roles ...string) (string, int64) {
		sub := coreSub(prefix)
		coreCleanupSub(t, ts.store, sub)
		tok := ts.realm.token(t, sub, time.Hour, roles...)
		me, err := acct.GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{})
		if err != nil {
			t.Fatal(err)
		}
		return tok, me.GetMe().GetUserId()
	}
	register := func(tok, inst, push string) error {
		_, err := acct.RegisterDevice(coreCtx(t, tok), &hzv1.RegisterDeviceRequest{Platform: hzv1.Platform_PLATFORM_IOS,
			InstallationId: inst, PushToken: push, AppVersion: "1.0.0 (1)"})
		return err
	}
	victimTok, victim := login("victim", "hvatit")
	instV := coreSub("inst-victim")
	if err := register(victimTok, instV, "apns-victim"); err != nil {
		t.Fatal(err)
	}

	pendingTok, pending := login("pending")
	if err := register(pendingTok, instV, "apns-attacker"); err != nil {
		t.Fatalf("a refused takeover answers like a success: %v", err)
	}
	if ds, _ := ts.store.DevicesOf(ctx, victim); len(ds) != 1 || ds[0].InstallationID != instV || ds[0].PushToken != "apns-victim" {
		t.Fatalf("the victim's installation moved: %+v", ds)
	}
	for i := range 4 {
		if err := register(pendingTok, coreSub(fmt.Sprintf("inst-p%d", i)), ""); err != nil {
			t.Fatal(err)
		}
	}
	if ds, _ := ts.store.DevicesOf(ctx, pending); len(ds) != maxDevicesPending {
		t.Fatalf("a pending login keeps %d installations, has %d", maxDevicesPending, len(ds))
	}
	if err := register(pendingTok, coreSub("inst-big"), strings.Repeat("x", 4096)); status.Code(err) != codes.InvalidArgument {
		t.Fatalf("a 4 KB push token: %v", err)
	}

	blockedTok, blocked := login("blocked")
	if err := ts.store.SetAccess(ctx, blocked, domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}
	var trailer metadata.MD
	_, err := acct.RegisterDevice(coreCtx(t, blockedTok), &hzv1.RegisterDeviceRequest{Platform: hzv1.Platform_PLATFORM_IOS,
		InstallationId: coreSub("inst-b")}, grpc.Trailer(&trailer))
	if status.Code(err) != codes.PermissionDenied || coreReason(trailer) != "BLOCKED" {
		t.Fatalf("a blocked login: %v %q", err, coreReason(trailer))
	}
}

// Streams end at the token's expiry (UNAUTHENTICATED) and when the server stops (UNAVAILABLE).
func TestGRPCStreamEnds(t *testing.T) {
	ts := startCoreServer(t, true, 0)
	sub := coreSub("stream")
	coreCleanupSub(t, ts.store, sub)
	ts.gate.acc = coreAccounts(ts)
	// The account exists (the app called GetMe first); a stream never makes one.
	if _, err := ts.gate.acc.ResolveOrCreate(context.Background(), accounts.Identity{Sub: sub, Issuer: coreIssuer, Roles: []string{"hvatit"}}); err != nil {
		t.Fatal(err)
	}

	wait := func(ss grpc.ServerStream) error { <-ss.Context().Done(); return ss.Context().Err() }
	info := &grpc.StreamServerInfo{FullMethod: hzv1.CaptureService_WatchDrafts_FullMethodName, IsServerStream: true}

	tok := ts.realm.token(t, sub, 2*time.Second, "hvatit")
	ctx := metadata.NewIncomingContext(context.Background(), metadata.Pairs("authorization", "Bearer "+tok))
	start := time.Now()
	ran := false
	err := ts.gate.authStream(nil, &coreStream{ctx: ctx}, info, func(_ any, ss grpc.ServerStream) error {
		ran = true
		if c, ok := CallerFrom(ss.Context()); !ok || c.TokenExp.IsZero() {
			t.Errorf("the handler sees the caller with the token's expiry: %+v", c)
		}
		if accountsFrom(ss.Context()) != ts.gate.acc {
			t.Error("the handler sees the gate's accounts service")
		}
		return wait(ss)
	})
	if !ran || status.Code(err) != codes.Unauthenticated || time.Since(start) > 5*time.Second {
		t.Fatalf("token expiry: ran %v, %v after %v", ran, err, time.Since(start))
	}

	tok = ts.realm.token(t, sub, time.Hour, "hvatit")
	ctx = metadata.NewIncomingContext(context.Background(), metadata.Pairs("authorization", "Bearer "+tok))
	go func() { time.Sleep(100 * time.Millisecond); ts.cancel() }()
	err = ts.gate.authStream(nil, &coreStream{ctx: ctx}, info, func(_ any, ss grpc.ServerStream) error { return wait(ss) })
	if status.Code(err) != codes.Unavailable {
		t.Fatalf("server stopping: %v", err)
	}
}

type coreStream struct {
	grpc.ServerStream
	ctx context.Context
}

func (f *coreStream) Context() context.Context { return f.ctx }

func TestGRPCRecoverPanics(t *testing.T) {
	logs := &coreLogBuf{}
	g := &gate{log: slog.New(slog.NewJSONHandler(logs, nil))}
	_, err := g.recoverUnary(context.Background(), nil, &grpc.UnaryServerInfo{FullMethod: "/x/Y"}, func(context.Context, any) (any, error) {
		panic("boom")
	})
	if status.Code(err) != codes.Internal {
		t.Fatalf("panic → %v", err)
	}
	err = g.recoverStream(nil, &coreStream{ctx: context.Background()}, &grpc.StreamServerInfo{FullMethod: "/x/Z"}, func(any, grpc.ServerStream) error {
		panic(errors.New("stream boom"))
	})
	if status.Code(err) != codes.Internal {
		t.Fatalf("stream panic → %v", err)
	}
	lines := logs.lines()
	if len(lines) != 2 || lines[0]["panic"] != "boom" || !strings.Contains(fmt.Sprint(lines[0]["stack"]), "recoverUnary") {
		t.Fatalf("panics are logged with the stack: %v", lines)
	}
}

func TestGRPCHelpers(t *testing.T) {
	if codeOf(context.Canceled) != codes.Canceled || codeOf(fmt.Errorf("x: %w", context.DeadlineExceeded)) != codes.DeadlineExceeded ||
		codeOf(status.Error(codes.NotFound, "x")) != codes.NotFound || codeOf(nil) != codes.OK {
		t.Fatal("codeOf")
	}
	for in, want := range map[string]string{"Bearer abc": "abc", "bearer  abc ": "abc", "Basic abc": "", "Bearer": "", "": ""} {
		ctx := metadata.NewIncomingContext(context.Background(), metadata.Pairs("authorization", in))
		if got, ok := bearerToken(ctx); got != want || ok != (want != "") {
			t.Errorf("bearerToken(%q) = %q %v", in, got, ok)
		}
	}
	if accountPlural(1, "a", "b", "c") != "a" || accountPlural(3, "a", "b", "c") != "b" || accountPlural(12, "a", "b", "c") != "c" ||
		accountPlural(21, "a", "b", "c") != "a" || accountPlural(25, "a", "b", "c") != "c" {
		t.Fatal("plural")
	}
	if clipBytes(" абв ", 4) != "аб" || clipBytes("abc", 10) != "abc" {
		t.Fatalf("clipBytes %q", clipBytes(" абв ", 4))
	}
}
