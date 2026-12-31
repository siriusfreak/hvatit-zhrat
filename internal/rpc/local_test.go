package rpc

import (
	"context"
	"fmt"
	"net"
	"net/netip"
	"strings"
	"testing"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/peer"
	"google.golang.org/grpc/status"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// startLocalServer is a server of HZ_AUTH=local over bufconn: no identity provider, no Telegram bot, an
// OpenAI-compatible model, an operator of its own.
func startLocalServer(t *testing.T, opts ServerOptions) *coreServer {
	t.Helper()
	return startModeServer(t, AuthModeLocal, 0, opts, func(d *Deps) {
		d.TelegramBot = ""
		d.Site = SiteInfo{InstanceName: "Семейный дневник", OperatorName: "Иван Иванов", Contact: "food@example.org"}
		d.System.AIProvider = "OpenAI-совместимая модель (llm.example.org)"
		d.System.WebSearch = true
	})
}

// localInvite makes an invite straight in the database, as `foodbot invite` does.
func localInvite(t *testing.T, ts *coreServer, p accounts.InviteParams) (postgres.Invite, string) {
	t.Helper()
	acc := accounts.New(ts.store, nil, accounts.Policy{}, ts.deps.Log)
	acc.SetClock(ts.deps.Now)
	inv, code, err := acc.CreateInvite(context.Background(), p)
	if err != nil {
		t.Fatalf("CreateInvite: %v", err)
	}
	t.Cleanup(func() { _ = ts.store.RevokeInvite(context.Background(), inv.ID, time.Now()) })
	return inv, code
}

// redeemAs presents an invite code from the client address xff ("" = none) and removes a new person after
// the test.
func redeemAs(t *testing.T, ts *coreServer, req *hzv1.RedeemInviteRequest, xff string) (*hzv1.RedeemInviteResponse, metadata.MD, error) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	t.Cleanup(cancel)
	if xff != "" {
		ctx = metadata.AppendToOutgoingContext(ctx, "x-forwarded-for", xff)
	}
	var trailer metadata.MD
	resp, err := hzv1.NewAuthServiceClient(ts.conn).RedeemInvite(ctx, req, grpc.Trailer(&trailer))
	if err == nil && resp.GetMe().GetUserId() < 0 {
		id := resp.GetMe().GetUserId()
		t.Cleanup(func() { _, _ = ts.store.DeleteUserData(context.Background(), id) })
	}
	return resp, trailer, err
}

func mustRedeem(t *testing.T, ts *coreServer, code, name string) *hzv1.RedeemInviteResponse {
	t.Helper()
	resp, _, err := redeemAs(t, ts, &hzv1.RedeemInviteRequest{Code: code, DisplayName: name, InstallationId: coreSub("inst"),
		DeviceName: "Телефон " + name, Platform: hzv1.Platform_PLATFORM_ANDROID}, "")
	if err != nil {
		t.Fatalf("RedeemInvite(%s): %v", code, err)
	}
	return resp
}

// The whole local login: the first administrator from the command line, people from the app's invites,
// sessions per device, sign-out, and the codes that no longer work.
func TestLocalLoginEndToEnd(t *testing.T) {
	ts := startLocalServer(t, ServerOptions{})
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	authc := hzv1.NewAuthServiceClient(ts.conn)

	cfg, err := authc.GetAuthConfig(ctx, &hzv1.GetAuthConfigRequest{})
	if err != nil || !cfg.GetEnabled() || cfg.GetMode() != hzv1.AuthMode_AUTH_MODE_LOCAL || cfg.GetIssuer() != "" || cfg.GetClientId() != "" ||
		len(cfg.GetScopes()) != 0 {
		t.Fatalf("auth config of a local server: %+v %v", cfg, err)
	}
	info, err := authc.GetServerInfo(ctx, &hzv1.GetServerInfoRequest{})
	if err != nil || info.GetAuthMode() != hzv1.AuthMode_AUTH_MODE_LOCAL || info.GetInstanceName() != "Семейный дневник" ||
		info.GetOperatorName() != "Иван Иванов" || info.GetContact() != "food@example.org" ||
		info.GetAiProvider() != "OpenAI-совместимая модель (llm.example.org)" || info.GetTelegramBot() != "" ||
		!info.GetVoice() || !info.GetWebSearch() {
		t.Fatalf("server info: %+v %v", info, err)
	}

	// The first administrator: `foodbot invite --admin`.
	_, adminCode := localInvite(t, ts, accounts.InviteParams{DisplayName: "Иван", Admin: true})
	admin, _, err := redeemAs(t, ts, &hzv1.RedeemInviteRequest{Code: strings.ToLower(strings.ReplaceAll(adminCode, "-", " ")),
		InstallationId: coreSub("inst"), DeviceName: "iPhone Ивана", Platform: hzv1.Platform_PLATFORM_IOS}, "")
	if err != nil {
		t.Fatalf("RedeemInvite: %v", err)
	}
	am := admin.GetMe()
	if !strings.HasPrefix(admin.GetSessionToken(), "hzs_") || am.GetUserId() >= 0 || !am.GetIsAdmin() ||
		am.GetAccess() != hzv1.Access_ACCESS_APPROVED || am.GetDisplayName() != "Иван" || !strings.HasPrefix(am.GetSub(), "local:") {
		t.Fatalf("the first administrator: %+v", admin)
	}
	adminCtx := coreCtx(t, admin.GetSessionToken())
	me, err := hzv1.NewAccountServiceClient(ts.conn).GetMe(adminCtx, &hzv1.GetMeRequest{})
	if err != nil || me.GetMe().GetUserId() != am.GetUserId() || !me.GetMe().GetIsAdmin() {
		t.Fatalf("GetMe with the session: %+v %v", me, err)
	}
	var trailer metadata.MD
	_, err = hzv1.NewProfileServiceClient(ts.conn).GetProfile(adminCtx, &hzv1.GetProfileRequest{}, grpc.Trailer(&trailer))
	if coreGateRefused(err, trailer) {
		t.Fatalf("an approved person passes the gate: %v %q", err, coreReason(trailer))
	}

	// The administrator invites Boris from the app.
	admc := hzv1.NewAdminServiceClient(ts.conn)
	inv, err := admc.CreateInvite(adminCtx, &hzv1.CreateInviteRequest{DisplayName: "Борис"})
	if err != nil {
		t.Fatalf("CreateInvite: %v", err)
	}
	t.Cleanup(func() { _ = ts.store.RevokeInvite(context.Background(), inv.GetInvite().GetId(), time.Now()) })
	code := inv.GetCode()
	if _, ok := accounts.NormalizeInviteCode(code); !ok || len(code) != 14 || inv.GetJoinUrl() != "https://hvatit.example/join#code="+code ||
		inv.GetInvite().GetDisplayName() != "Борис" || inv.GetInvite().GetAdmin() ||
		inv.GetInvite().GetExpiresAt().AsTime().Sub(inv.GetInvite().GetCreatedAt().AsTime()) != 168*time.Hour {
		t.Fatalf("invite: %+v", inv)
	}
	spare, err := admc.CreateInvite(adminCtx, &hzv1.CreateInviteRequest{DisplayName: "Запасное", TtlHours: 2})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = ts.store.RevokeInvite(context.Background(), spare.GetInvite().GetId(), time.Now()) })
	for _, bad := range []int32{-1, 721} {
		if _, err := admc.CreateInvite(adminCtx, &hzv1.CreateInviteRequest{TtlHours: bad}); status.Code(err) != codes.InvalidArgument {
			t.Errorf("ttl %d: %v", bad, err)
		}
	}
	// A device invite of anyone but oneself is refused before anything is looked up (no telling who exists).
	if _, err := admc.CreateInvite(adminCtx, &hzv1.CreateInviteRequest{ForUserId: -987654321987}); status.Code(err) != codes.PermissionDenied {
		t.Errorf("an invite for nobody: %v", err)
	}
	if _, err := admc.RevokeInvite(adminCtx, &hzv1.RevokeInviteRequest{InviteId: spare.GetInvite().GetId()}); err != nil {
		t.Fatalf("RevokeInvite: %v", err)
	}
	open, err := admc.ListInvites(adminCtx, &hzv1.ListInvitesRequest{})
	if err != nil {
		t.Fatal(err)
	}
	if !hasInvite(open.GetInvites(), inv.GetInvite().GetId()) || hasInvite(open.GetInvites(), spare.GetInvite().GetId()) {
		t.Fatal("open invites: Boris' is there, the revoked one is not")
	}

	boris := mustRedeem(t, ts, code, "Боря")
	bm := boris.GetMe()
	if bm.GetIsAdmin() || bm.GetDisplayName() != "Боря" || bm.GetAccess() != hzv1.Access_ACCESS_APPROVED {
		t.Fatalf("Boris: %+v", bm)
	}
	borisCtx := coreCtx(t, boris.GetSessionToken())
	if _, err := hzv1.NewAdminServiceClient(ts.conn).ListUsers(borisCtx, &hzv1.ListUsersRequest{}); status.Code(err) != codes.PermissionDenied {
		t.Fatalf("Boris is no administrator: %v", err)
	}
	if _, err := hzv1.NewAdminServiceClient(ts.conn).CreateInvite(borisCtx, &hzv1.CreateInviteRequest{}); status.Code(err) != codes.PermissionDenied {
		t.Fatalf("nor may he invite: %v", err)
	}
	all, err := admc.ListInvites(adminCtx, &hzv1.ListInvitesRequest{IncludeUsed: true})
	if err != nil {
		t.Fatal(err)
	}
	var used *hzv1.Invite
	for _, i := range all.GetInvites() {
		if i.GetId() == inv.GetInvite().GetId() {
			used = i
		}
	}
	if used == nil || used.GetUsedAt() == nil || used.GetUsedByUserId() != bm.GetUserId() || !hasInvite(all.GetInvites(), spare.GetInvite().GetId()) {
		t.Fatalf("all invites show who used which: %+v", used)
	}
	if _, err := admc.RevokeInvite(adminCtx, &hzv1.RevokeInviteRequest{InviteId: inv.GetInvite().GetId()}); status.Code(err) != codes.FailedPrecondition {
		t.Fatalf("revoking a used invite: %v", err)
	}

	// Codes that no longer work: used, revoked, expired — one answer for all.
	for name, c := range map[string]string{"used": code, "revoked": spare.GetCode(), "wrong": "0000-0000-0000"} {
		if _, _, err := redeemAs(t, ts, &hzv1.RedeemInviteRequest{Code: c}, ""); status.Code(err) != codes.NotFound {
			t.Errorf("a %s code: %v", name, err)
		}
	}
	if _, _, err := redeemAs(t, ts, &hzv1.RedeemInviteRequest{Code: "  "}, ""); status.Code(err) != codes.InvalidArgument {
		t.Errorf("no code: %v", err)
	}
	_, soon := localInvite(t, ts, accounts.InviteParams{TTL: time.Hour})
	ts.advance(time.Hour)
	if _, _, err := redeemAs(t, ts, &hzv1.RedeemInviteRequest{Code: soon}, ""); status.Code(err) != codes.NotFound {
		t.Errorf("an expired code: %v", err)
	}

	// A second phone of the administrator, by an invite for their own id.
	second, err := admc.CreateInvite(adminCtx, &hzv1.CreateInviteRequest{ForUserId: am.GetUserId()})
	if err != nil {
		t.Fatal(err)
	}
	phone2 := mustRedeem(t, ts, second.GetCode(), "")
	if phone2.GetMe().GetUserId() != am.GetUserId() || !phone2.GetMe().GetIsAdmin() || phone2.GetSessionToken() == admin.GetSessionToken() {
		t.Fatalf("the second phone: %+v", phone2)
	}

	// Sign out ends one session: that phone is signed out, the other works on.
	acct := hzv1.NewAccountServiceClient(ts.conn)
	if _, err := acct.SignOut(coreCtx(t, phone2.GetSessionToken()), &hzv1.SignOutRequest{}); err != nil {
		t.Fatalf("SignOut: %v", err)
	}
	if _, err := acct.GetMe(coreCtx(t, phone2.GetSessionToken()), &hzv1.GetMeRequest{}); status.Code(err) != codes.Unauthenticated {
		t.Fatalf("after sign-out: %v", err)
	}
	if _, err := acct.GetMe(adminCtx, &hzv1.GetMeRequest{}); err != nil {
		t.Fatalf("the first phone stays signed in: %v", err)
	}

	// A new device of someone else is the operator's: the administrator would get into Boris' diary.
	if _, err := admc.CreateInvite(adminCtx, &hzv1.CreateInviteRequest{ForUserId: bm.GetUserId()}); status.Code(err) != codes.PermissionDenied ||
		!strings.Contains(status.Convert(err).Message(), fmt.Sprintf("foodbot invite --for-user %d", bm.GetUserId())) {
		t.Fatalf("a device invite for another person: %v", err)
	}

	// Blocked: every session of Boris ends — a lost phone is cut off this way — and the app is told why.
	if _, err := admc.SetAccess(adminCtx, &hzv1.SetAccessRequest{UserId: bm.GetUserId(), Access: hzv1.Access_ACCESS_BLOCKED}); err != nil {
		t.Fatal(err)
	}
	trailer = nil
	_, err = hzv1.NewProfileServiceClient(ts.conn).GetProfile(borisCtx, &hzv1.GetProfileRequest{}, grpc.Trailer(&trailer))
	if status.Code(err) != codes.Unauthenticated || status.Convert(err).Message() != msgSessionBlocked.RU {
		t.Fatalf("a blocked person's session: %v", err)
	}
	if _, err := acct.GetMe(borisCtx, &hzv1.GetMeRequest{}); status.Code(err) != codes.Unauthenticated {
		t.Fatalf("a blocked person is signed out: %v", err)
	}
	// Unblocking does not bring the session back; the operator's invite for him does (the command line).
	if _, err := admc.SetAccess(adminCtx, &hzv1.SetAccessRequest{UserId: bm.GetUserId(), Access: hzv1.Access_ACCESS_APPROVED}); err != nil {
		t.Fatal(err)
	}
	if _, err := acct.GetMe(borisCtx, &hzv1.GetMeRequest{}); status.Code(err) != codes.Unauthenticated ||
		status.Convert(err).Message() != msgSessionEnded.RU {
		t.Fatalf("unblocked, the old session stays ended: %v", err)
	}
	_, back := localInvite(t, ts, accounts.InviteParams{ForUserID: bm.GetUserId()})
	boris2 := mustRedeem(t, ts, back, "")
	if boris2.GetMe().GetUserId() != bm.GetUserId() || boris2.GetMe().GetDisplayName() != "Боря" {
		t.Fatalf("back in his own diary: %+v", boris2.GetMe())
	}

	// The session tokens are the only Bearer here: no token, a forged one, a JWS.
	for name, tok := range map[string]string{
		"forged": "hzs_" + strings.Repeat("A", 43), "garbage": "garbage", "jwt": ts.realm.token(t, coreSub("jwt"), time.Hour),
	} {
		if _, err := acct.GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{}); status.Code(err) != codes.Unauthenticated {
			t.Errorf("%s token: %v", name, err)
		}
	}
	if _, err := acct.GetMe(ctx, &hzv1.GetMeRequest{}); status.Code(err) != codes.Unauthenticated {
		t.Errorf("no token: %v", err)
	}
}

func hasInvite(list []*hzv1.Invite, id int64) bool {
	for _, i := range list {
		if i.GetId() == id {
			return true
		}
	}
	return false
}

// Deleting the account ends every session of the person and takes their invites with it.
func TestLocalDeleteAccount(t *testing.T) {
	ts := startLocalServer(t, ServerOptions{})
	_, code := localInvite(t, ts, accounts.InviteParams{})
	anna := mustRedeem(t, ts, code, "Аня")
	annaID := anna.GetMe().GetUserId()

	// Two more devices of Anna's from the operator: one in use, one invite still open.
	pending, pendingCode := localInvite(t, ts, accounts.InviteParams{ForUserID: annaID})
	second := mustRedeem(t, ts, func() string {
		_, c := localInvite(t, ts, accounts.InviteParams{ForUserID: annaID})
		return c
	}(), "")

	acct := hzv1.NewAccountServiceClient(ts.conn)
	if _, err := acct.UpdateMe(coreCtx(t, anna.GetSessionToken()), &hzv1.UpdateMeRequest{Timezone: "Europe/Berlin"}); err != nil {
		t.Fatal(err)
	}
	if _, err := acct.DeleteAccount(coreCtx(t, anna.GetSessionToken()), &hzv1.DeleteAccountRequest{Confirm: true}); err != nil {
		t.Fatalf("DeleteAccount: %v", err)
	}
	for _, tok := range []string{anna.GetSessionToken(), second.GetSessionToken()} {
		if _, err := acct.GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{}); status.Code(err) != codes.Unauthenticated {
			t.Fatalf("a session of the deleted account: %v", err)
		}
	}
	if _, err := ts.store.GetUser(context.Background(), annaID); err == nil {
		t.Fatal("the user is gone")
	}
	if _, err := ts.store.InviteByID(context.Background(), pending.ID); err == nil {
		t.Fatal("the invite for the deleted person is gone")
	}
	if _, _, err := redeemAs(t, ts, &hzv1.RedeemInviteRequest{Code: pendingCode}, ""); status.Code(err) != codes.NotFound {
		t.Fatalf("its code: %v", err)
	}
}

// Brute force: wrong codes are limited per client (the x-forwarded-for of the proxy in front) and, for the
// clients that already erred, for the whole server; the limit holds back even the right code. A client that
// sent no wrong code gets in even then: wrong codes from many addresses cannot lock the server's sign-in.
func TestLocalRedeemLimits(t *testing.T) {
	ts := startLocalServer(t, ServerOptions{redeem: &redeemLimits{perClient: 3, global: 5, window: time.Minute}})
	_, good := localInvite(t, ts, accounts.InviteParams{})
	wrong := &hzv1.RedeemInviteRequest{Code: "0000-0000-0000"}
	for i := range 3 {
		if _, _, err := redeemAs(t, ts, wrong, "198.51.100.1"); status.Code(err) != codes.NotFound {
			t.Fatalf("wrong code %d: %v", i, err)
		}
	}
	_, trailer, err := redeemAs(t, ts, &hzv1.RedeemInviteRequest{Code: good}, "198.51.100.1")
	if status.Code(err) != codes.ResourceExhausted || coreReason(trailer) != "LIMIT" {
		t.Fatalf("over the client's limit: %v %q", err, coreReason(trailer))
	}
	// The proxy's own hop is skipped: the client is the last public address.
	if _, _, err := redeemAs(t, ts, wrong, "192.0.2.9, 10.0.0.2"); status.Code(err) != codes.NotFound {
		t.Fatal(err)
	}
	if _, _, err := redeemAs(t, ts, wrong, "192.0.2.10"); status.Code(err) != codes.NotFound {
		t.Fatal(err)
	}
	// Five wrong codes on the server: a client that erred waits for the window, even with the right code…
	if _, _, err := redeemAs(t, ts, &hzv1.RedeemInviteRequest{Code: good}, "192.0.2.10"); status.Code(err) != codes.ResourceExhausted {
		t.Fatalf("over the server's limit, a client that erred: %v", err)
	}
	// …one that did not gets in.
	if resp, _, err := redeemAs(t, ts, &hzv1.RedeemInviteRequest{Code: good}, "203.0.113.50"); err != nil || resp.GetSessionToken() == "" {
		t.Fatalf("over the server's limit, a client without wrong codes: %v", err)
	}
	// IPv6 clients are counted by their /56: its /64s are one client.
	ts.advance(time.Minute)
	_, other := localInvite(t, ts, accounts.InviteParams{})
	for i := range 3 {
		if _, _, err := redeemAs(t, ts, wrong, fmt.Sprintf("2001:db8:0:%x::1", i)); status.Code(err) != codes.NotFound {
			t.Fatalf("IPv6 wrong code %d: %v", i, err)
		}
	}
	if _, _, err := redeemAs(t, ts, &hzv1.RedeemInviteRequest{Code: other}, "2001:db8:0:ff::1"); status.Code(err) != codes.ResourceExhausted {
		t.Fatalf("the same /56 is one client: %v", err)
	}
	ts.advance(time.Minute)
	if resp, _, err := redeemAs(t, ts, &hzv1.RedeemInviteRequest{Code: other}, "2001:db8:0:ff::1"); err != nil || resp.GetSessionToken() == "" {
		t.Fatalf("after the window: %v", err)
	}
}

// The modes tell the app what they are, and the parts of another mode answer FAILED_PRECONDITION.
func TestAuthModes(t *testing.T) {
	oidc := startCoreServer(t, true, 0)
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	if _, err := hzv1.NewAuthServiceClient(oidc.conn).RedeemInvite(ctx, &hzv1.RedeemInviteRequest{Code: "K7QM-3XPV-9DNA"}); status.Code(err) != codes.FailedPrecondition {
		t.Fatalf("RedeemInvite with OIDC: %v", err)
	}
	sub := coreSub("oidc-admin")
	coreCleanupSub(t, oidc.store, sub)
	tok := oidc.realm.token(t, sub, time.Hour, "hvatit-admin")
	if _, err := hzv1.NewAccountServiceClient(oidc.conn).GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{}); err != nil {
		t.Fatal(err)
	}
	admc := hzv1.NewAdminServiceClient(oidc.conn)
	if _, err := admc.CreateInvite(coreCtx(t, tok), &hzv1.CreateInviteRequest{}); status.Code(err) != codes.FailedPrecondition {
		t.Fatalf("CreateInvite with OIDC: %v", err)
	}
	if _, err := admc.ListInvites(coreCtx(t, tok), &hzv1.ListInvitesRequest{}); status.Code(err) != codes.FailedPrecondition {
		t.Fatalf("ListInvites with OIDC: %v", err)
	}
	if _, err := admc.RevokeInvite(coreCtx(t, tok), &hzv1.RevokeInviteRequest{InviteId: 1}); status.Code(err) != codes.FailedPrecondition {
		t.Fatalf("RevokeInvite with OIDC: %v", err)
	}
	if _, err := hzv1.NewAccountServiceClient(oidc.conn).SignOut(coreCtx(t, tok), &hzv1.SignOutRequest{}); err != nil {
		t.Fatalf("SignOut with OIDC is OK: %v", err)
	}

	devID := -(9_000_000_000 + time.Now().UnixNano()%1_000_000_000)
	dev := startCoreServer(t, false, devID)
	t.Cleanup(func() { _, _ = dev.store.DeleteUserData(context.Background(), devID) })
	authc := hzv1.NewAuthServiceClient(dev.conn)
	cfg, err := authc.GetAuthConfig(ctx, &hzv1.GetAuthConfigRequest{})
	if err != nil || cfg.GetEnabled() || cfg.GetMode() != hzv1.AuthMode_AUTH_MODE_OFF || cfg.GetIssuer() != "" {
		t.Fatalf("dev auth config: %+v %v", cfg, err)
	}
	if info, err := authc.GetServerInfo(ctx, &hzv1.GetServerInfoRequest{}); err != nil || info.GetAuthMode() != hzv1.AuthMode_AUTH_MODE_OFF {
		t.Fatalf("dev server info: %+v %v", info, err)
	}
	if _, err := authc.RedeemInvite(ctx, &hzv1.RedeemInviteRequest{Code: "K7QM-3XPV-9DNA"}); status.Code(err) != codes.FailedPrecondition {
		t.Fatalf("RedeemInvite in dev: %v", err)
	}
	if _, err := hzv1.NewAccountServiceClient(dev.conn).SignOut(ctx, &hzv1.SignOutRequest{}); err != nil {
		t.Fatalf("SignOut in dev: %v", err)
	}
}

func TestClientIP(t *testing.T) {
	at := func(addr string, xff ...string) context.Context {
		ctx := context.Background()
		if addr != "" {
			tcp, err := net.ResolveTCPAddr("tcp", addr)
			if err != nil {
				t.Fatal(err)
			}
			ctx = peer.NewContext(ctx, &peer.Peer{Addr: tcp})
		}
		if len(xff) > 0 {
			ctx = metadata.NewIncomingContext(ctx, metadata.Pairs("x-forwarded-for", strings.Join(xff, ", ")))
		}
		return ctx
	}
	for name, c := range map[string]struct {
		ctx  context.Context
		want string
	}{
		"a client on the internet":            {at("203.0.113.7:5555"), "203.0.113.7"},
		"its own x-forwarded-for is not read": {at("203.0.113.7:5555", "198.51.100.1"), "203.0.113.7"},
		"behind Envoy":                        {at("[fd00::12]:443", "198.51.100.1"), "198.51.100.1"},
		"behind two proxies":                  {at("10.0.0.5:443", "198.51.100.1, 172.18.0.3"), "198.51.100.1"},
		"a made-up hop before the real one":   {at("127.0.0.1:443", "6.6.6.6, 198.51.100.1"), "198.51.100.1"},
		"a LAN client behind the proxy":       {at("127.0.0.1:443", "192.168.1.20"), "192.168.1.20"},
		"a proxy without the header":          {at("172.18.0.3:443"), "172.18.0.3"},
		"IPv4 in IPv6":                        {at("[::ffff:203.0.113.7]:5555"), "203.0.113.7"},
		"nothing known":                       {context.Background(), ""},
		"garbage in the header":               {at("127.0.0.1:443", "not-an-ip"), "127.0.0.1"},
		// Every hop private: what the nearest proxy saw, not what the client wrote before it.
		"a LAN client with a made-up hop": {at("127.0.0.1:443", "10.9.9.9, 192.168.1.20"), "192.168.1.20"},
	} {
		if got := clientIP(c.ctx, nil); got != c.want {
			t.Errorf("%s: clientIP = %q, want %q", name, got, c.want)
		}
	}

	// TRUSTED_PROXIES: only those proxies' x-forwarded-for is read; a LAN client is a client.
	caddy := []netip.Prefix{netip.MustParsePrefix("172.18.0.2/32"), netip.MustParsePrefix("::1/128")}
	for name, c := range map[string]struct {
		ctx  context.Context
		want string
	}{
		"behind the proxy":                      {at("172.18.0.2:443", "198.51.100.1"), "198.51.100.1"},
		"a LAN client behind it":                {at("172.18.0.2:443", "6.6.6.6, 192.168.1.20"), "192.168.1.20"},
		"another private peer is the client":    {at("172.18.0.9:443", "198.51.100.1"), "172.18.0.9"},
		"loopback outside the list is a client": {at("127.0.0.1:443", "198.51.100.1"), "127.0.0.1"},
		"every hop the proxy's":                 {at("[::1]:443", "172.18.0.2"), "172.18.0.2"},
	} {
		if got := clientIP(c.ctx, caddy); got != c.want {
			t.Errorf("trusted, %s: clientIP = %q, want %q", name, got, c.want)
		}
	}
	// "none": the peer is always the client.
	none := []netip.Prefix{}
	if got := clientIP(at("127.0.0.1:443", "198.51.100.1"), none); got != "127.0.0.1" {
		t.Errorf("no proxies: %q", got)
	}
	if got := clientIP(metadata.NewIncomingContext(context.Background(), metadata.Pairs("x-forwarded-for", "198.51.100.1")), none); got != "" {
		t.Errorf("no proxies and no peer address: %q", got)
	}
}

// An invite for a person who was blocked after it was made is refused at redemption, with BLOCKED.
func TestLocalRedeemForBlockedPerson(t *testing.T) {
	ts := startLocalServer(t, ServerOptions{})
	_, code := localInvite(t, ts, accounts.InviteParams{})
	p := mustRedeem(t, ts, code, "Петя")
	_, again := localInvite(t, ts, accounts.InviteParams{ForUserID: p.GetMe().GetUserId()})
	if err := ts.store.SetAccess(context.Background(), p.GetMe().GetUserId(), domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}
	_, trailer, err := redeemAs(t, ts, &hzv1.RedeemInviteRequest{Code: again}, "")
	if status.Code(err) != codes.PermissionDenied || coreReason(trailer) != "BLOCKED" {
		t.Fatalf("an invite of a blocked person: %v %q", err, coreReason(trailer))
	}
}
