package rpc

import (
	"context"
	"errors"
	"io"
	"os"
	"strings"
	"testing"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/diary"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// Security regression (major): an administrator — one made by an invite, whom another can block — made an
// invite for someone else's user id and redeemed it: a session as that person, their diary and Health data
// included, and with a TELEGRAM_ADMIN_USERS id an administrator nobody can block. A device invite from the app
// is for the administrator's own account only; the operator's command line makes anyone's.
func TestLocalDeviceInvitesAreOwn(t *testing.T) {
	seed := 600_000_000 + time.Now().UnixNano()%100_000_000 // a Telegram id of TELEGRAM_ADMIN_USERS
	ts := startModeServer(t, AuthModeLocal, 0, ServerOptions{}, func(d *Deps) { d.TelegramBot = "" }, seed)
	ctx := context.Background()
	if err := ts.store.EnsureUserApproved(ctx, domain.User{TGUserID: seed, FirstName: "Владелец"}); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _, _ = ts.store.DeleteUserData(context.Background(), seed) })

	_, adminCode := localInvite(t, ts, accounts.InviteParams{Admin: true})
	helper := mustRedeem(t, ts, adminCode, "Помощник")
	_, plainCode := localInvite(t, ts, accounts.InviteParams{})
	vera := mustRedeem(t, ts, plainCode, "Вера")
	admc := hzv1.NewAdminServiceClient(ts.conn)
	helperCtx := coreCtx(t, helper.GetSessionToken())

	for name, target := range map[string]int64{"a person": vera.GetMe().GetUserId(), "the configured administrator": seed} {
		_, err := admc.CreateInvite(helperCtx, &hzv1.CreateInviteRequest{ForUserId: target})
		if status.Code(err) != codes.PermissionDenied || !strings.Contains(status.Convert(err).Message(), "foodbot invite --for-user") {
			t.Errorf("a device invite for %s: %v", name, err)
		}
		if _, err := admc.CreateInvite(helperCtx, &hzv1.CreateInviteRequest{ForUserId: target, Admin: true}); status.Code(err) != codes.PermissionDenied {
			t.Errorf("an admin device invite for %s: %v", name, err)
		}
	}
	open, err := admc.ListInvites(helperCtx, &hzv1.ListInvitesRequest{})
	if err != nil {
		t.Fatal(err)
	}
	for _, inv := range open.GetInvites() {
		if inv.GetForUserId() == vera.GetMe().GetUserId() || inv.GetForUserId() == seed {
			t.Fatalf("a refused invite was stored: %+v", inv)
		}
	}
	// Their own second phone they may.
	own, err := admc.CreateInvite(helperCtx, &hzv1.CreateInviteRequest{ForUserId: helper.GetMe().GetUserId()})
	if err != nil {
		t.Fatalf("an administrator's own second phone: %v", err)
	}
	if phone2 := mustRedeem(t, ts, own.GetCode(), ""); phone2.GetMe().GetUserId() != helper.GetMe().GetUserId() {
		t.Fatalf("own second phone: %+v", phone2.GetMe())
	}
	// The operator may, for anyone (the way back after a sign-out or a lost phone).
	_, back := localInvite(t, ts, accounts.InviteParams{ForUserID: vera.GetMe().GetUserId()})
	if again := mustRedeem(t, ts, back, ""); again.GetMe().GetUserId() != vera.GetMe().GetUserId() || again.GetMe().GetIsAdmin() {
		t.Fatalf("the operator's device invite: %+v", again.GetMe())
	}

	// Nor can an administrator by invite close the configured one's access (it would only end their sessions).
	_, err = admc.SetAccess(helperCtx, &hzv1.SetAccessRequest{UserId: seed, Access: hzv1.Access_ACCESS_BLOCKED})
	if status.Code(err) != codes.FailedPrecondition || !strings.Contains(status.Convert(err).Message(), "TELEGRAM_ADMIN_USERS") {
		t.Fatalf("blocking the configured administrator: %v", err)
	}
	if u, err := ts.store.GetUser(ctx, seed); err != nil || u.Access != domain.AccessApproved {
		t.Fatalf("the configured administrator stays: %+v %v", u, err)
	}
}

// startLocalDrafts is startLocalServer with the drafts service (for WatchDrafts) and a quick session check.
func startLocalDrafts(t *testing.T) *coreServer {
	t.Helper()
	return startModeServer(t, AuthModeLocal, 0, ServerOptions{sessionRecheck: 50 * time.Millisecond}, func(d *Deps) {
		d.TelegramBot = ""
		d.Drafts = diary.New(d.Store, nil, nil, nil, diary.Options{FakeAgent: true, DatabaseURL: os.Getenv("FOODBOT_TEST_DATABASE_URL")}, d.Log)
	})
}

// watchUntilSynced opens WatchDrafts with a session token and reads its snapshot.
func watchUntilSynced(t *testing.T, ts *coreServer, token string) hzv1.CaptureService_WatchDraftsClient {
	t.Helper()
	w, err := hzv1.NewCaptureServiceClient(ts.conn).WatchDrafts(coreCtx(t, token), &hzv1.WatchDraftsRequest{})
	if err != nil {
		t.Fatal(err)
	}
	for {
		r, err := w.Recv()
		if err != nil {
			t.Fatalf("before synced: %v", err)
		}
		if r.GetSynced() {
			return w
		}
	}
}

// streamEnd reads until the stream ends (heartbeats only come every 30 s) and returns its status.
func streamEnd(t *testing.T, w hzv1.CaptureService_WatchDraftsClient) error {
	t.Helper()
	done := make(chan error, 1)
	go func() {
		for {
			if _, err := w.Recv(); err != nil {
				done <- err
				return
			}
		}
	}()
	select {
	case err := <-done:
		if errors.Is(err, io.EOF) {
			return nil
		}
		return err
	case <-time.After(5 * time.Second):
		t.Fatal("the stream is still open")
		return nil
	}
}

// Security regression (major): a WatchDrafts stream kept delivering the person's drafts after its own session
// had signed out, and after the person was blocked — sessions have no expiry to end it. A stream checks its
// session every sessionRecheck and ends as a call would be answered.
func TestLocalStreamEndsWithItsSession(t *testing.T) {
	ts := startLocalDrafts(t)
	ctx := context.Background()
	_, adminCode := localInvite(t, ts, accounts.InviteParams{Admin: true})
	admin := mustRedeem(t, ts, adminCode, "Иван")
	_, code := localInvite(t, ts, accounts.InviteParams{})
	gleb := mustRedeem(t, ts, code, "Глеб")
	_, code2 := localInvite(t, ts, accounts.InviteParams{ForUserID: gleb.GetMe().GetUserId()})
	glebTablet := mustRedeem(t, ts, code2, "")

	// Signed out on that device: its stream ends UNAUTHENTICATED; the tablet's goes on.
	phone := watchUntilSynced(t, ts, gleb.GetSessionToken())
	tablet := watchUntilSynced(t, ts, glebTablet.GetSessionToken())
	if _, err := hzv1.NewAccountServiceClient(ts.conn).SignOut(coreCtx(t, gleb.GetSessionToken()), &hzv1.SignOutRequest{}); err != nil {
		t.Fatal(err)
	}
	if err := streamEnd(t, phone); status.Code(err) != codes.Unauthenticated || status.Convert(err).Message() != msgSessionEnded.RU {
		t.Fatalf("the signed-out device's stream: %v", err)
	}

	// Set back to pending: the tablet's stream ends PERMISSION_DENIED with the reason in the trailer.
	if err := ts.store.SetAccess(ctx, gleb.GetMe().GetUserId(), domain.AccessPending); err != nil {
		t.Fatal(err)
	}
	err := streamEnd(t, tablet)
	if status.Code(err) != codes.PermissionDenied || coreReason(tablet.Trailer()) != "PENDING_APPROVAL" ||
		strings.Contains(status.Convert(err).Message(), "/app") {
		t.Fatalf("a pending person's stream: %v %q (no bot here, so no /app either)", err, coreReason(tablet.Trailer()))
	}

	// Blocked: the block ended the sessions, and the stream says why.
	if err := ts.store.SetAccess(ctx, gleb.GetMe().GetUserId(), domain.AccessApproved); err != nil {
		t.Fatal(err)
	}
	tablet = watchUntilSynced(t, ts, glebTablet.GetSessionToken())
	if _, err := hzv1.NewAdminServiceClient(ts.conn).SetAccess(coreCtx(t, admin.GetSessionToken()),
		&hzv1.SetAccessRequest{UserId: gleb.GetMe().GetUserId(), Access: hzv1.Access_ACCESS_BLOCKED}); err != nil {
		t.Fatal(err)
	}
	if err := streamEnd(t, tablet); status.Code(err) != codes.Unauthenticated || status.Convert(err).Message() != msgSessionBlocked.RU {
		t.Fatalf("a blocked person's stream: %v", err)
	}
	// The administrator's own stream is untouched by all of it.
	mine := watchUntilSynced(t, ts, admin.GetSessionToken())
	time.Sleep(200 * time.Millisecond)
	if _, err := hzv1.NewAccountServiceClient(ts.conn).GetMe(coreCtx(t, admin.GetSessionToken()), &hzv1.GetMeRequest{}); err != nil {
		t.Fatal(err)
	}
	_ = mine.CloseSend()
}

// A signed-out device keeps no push registration; a block drops those of every device of the person.
func TestLocalSessionEndDropsDevices(t *testing.T) {
	ts := startLocalServer(t, ServerOptions{})
	ctx := context.Background()
	_, code := localInvite(t, ts, accounts.InviteParams{})
	inst := coreSub("inst-a")
	resp, _, err := redeemAs(t, ts, &hzv1.RedeemInviteRequest{Code: code, DisplayName: "Дина", InstallationId: inst,
		Platform: hzv1.Platform_PLATFORM_IOS}, "")
	if err != nil {
		t.Fatal(err)
	}
	user := resp.GetMe().GetUserId()
	_, code2 := localInvite(t, ts, accounts.InviteParams{ForUserID: user})
	inst2 := coreSub("inst-b")
	resp2, _, err := redeemAs(t, ts, &hzv1.RedeemInviteRequest{Code: code2, InstallationId: inst2, Platform: hzv1.Platform_PLATFORM_ANDROID}, "")
	if err != nil {
		t.Fatal(err)
	}
	acct := hzv1.NewAccountServiceClient(ts.conn)
	for tok, id := range map[string]string{resp.GetSessionToken(): inst, resp2.GetSessionToken(): inst2} {
		if _, err := acct.RegisterDevice(coreCtx(t, tok), &hzv1.RegisterDeviceRequest{Platform: hzv1.Platform_PLATFORM_IOS,
			InstallationId: id, PushToken: "push-" + id}); err != nil {
			t.Fatal(err)
		}
	}
	if ds, _ := ts.store.DevicesOf(ctx, user); len(ds) != 2 {
		t.Fatalf("two devices: %+v", ds)
	}
	if _, err := acct.SignOut(coreCtx(t, resp.GetSessionToken()), &hzv1.SignOutRequest{}); err != nil {
		t.Fatal(err)
	}
	ds, _ := ts.store.DevicesOf(ctx, user)
	if len(ds) != 1 || ds[0].InstallationID != inst2 {
		t.Fatalf("after signing out on the first: %+v", ds)
	}
	if err := ts.store.SetAccess(ctx, user, domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}
	if ds, _ := ts.store.DevicesOf(ctx, user); len(ds) != 0 {
		t.Fatalf("after the block: %+v", ds)
	}
	if _, err := acct.GetMe(coreCtx(t, resp2.GetSessionToken()), &hzv1.GetMeRequest{}); status.Code(err) != codes.Unauthenticated {
		t.Fatalf("the second device after the block: %v", err)
	}
}

// The pending message points at the bot's /app only on a server that has a bot (ADR-0002 O8).
func TestPendingMessageNamesTheBotOnlyWithOne(t *testing.T) {
	for _, bot := range []string{"hvatit_bot", ""} {
		ts := startModeServer(t, AuthModeOIDC, 0, ServerOptions{}, func(d *Deps) { d.TelegramBot = bot })
		sub := coreSub("pending")
		coreCleanupSub(t, ts.store, sub)
		tok := ts.realm.token(t, sub, time.Hour)
		if _, err := hzv1.NewAccountServiceClient(ts.conn).GetMe(coreCtx(t, tok), &hzv1.GetMeRequest{}); err != nil {
			t.Fatal(err)
		}
		var trailer metadata.MD
		_, err := hzv1.NewProfileServiceClient(ts.conn).GetProfile(coreCtx(t, tok), &hzv1.GetProfileRequest{}, grpc.Trailer(&trailer))
		msg := status.Convert(err).Message()
		if status.Code(err) != codes.PermissionDenied || coreReason(trailer) != "PENDING_APPROVAL" || strings.Contains(msg, "/app") != (bot != "") {
			t.Errorf("bot %q: %v %q", bot, err, coreReason(trailer))
		}
	}
}

// The AI consent is recorded for the provider the consent screen named (GetServerInfo.ai_provider): the
// same provider keeps the time it was first given, another one makes it a new consent. (Withdrawing the
// consents of another provider at the start is postgres.ReconcileAIConsent, tested on a database of its own:
// it touches every user.)
func TestSetConsentRecordsTheProvider(t *testing.T) {
	ts := startModeServer(t, AuthModeLocal, 0, ServerOptions{}, func(d *Deps) {
		d.System.AIProvider = "OpenAI-совместимая модель (llm.example.org)"
		d.Drafts = diary.New(d.Store, nil, nil, nil, diary.Options{FakeAgent: true, DatabaseURL: os.Getenv("FOODBOT_TEST_DATABASE_URL"),
			AIProvider: d.System.AIProvider}, d.Log)
	})
	_, code := localInvite(t, ts, accounts.InviteParams{})
	p := mustRedeem(t, ts, code, "Женя")
	acct := hzv1.NewAccountServiceClient(ts.conn)
	if r, err := acct.SetConsent(coreCtx(t, p.GetSessionToken()), &hzv1.SetConsentRequest{AiPhotos: true}); err != nil || !r.GetMe().GetAiConsent() {
		t.Fatalf("consent: %+v %v", r, err)
	}
	ctx := context.Background()
	id := p.GetMe().GetUserId()
	first, err := ts.store.MeView(ctx, id)
	if err != nil || first.ConsentAt.IsZero() {
		t.Fatalf("consent stored: %+v %v", first, err)
	}
	later := first.ConsentAt.Add(time.Hour)
	if err := ts.store.SetConsent(ctx, id, true, later, ts.deps.System.AIProvider); err != nil {
		t.Fatal(err)
	}
	if m, _ := ts.store.MeView(ctx, id); !m.ConsentAt.Equal(first.ConsentAt) {
		t.Fatalf("the RPC recorded another provider than GetServerInfo names: %v → %v", first.ConsentAt, m.ConsentAt)
	}
	if err := ts.store.SetConsent(ctx, id, true, later, "Anthropic (Claude)"); err != nil {
		t.Fatal(err)
	}
	if m, _ := ts.store.MeView(ctx, id); !m.ConsentAt.Equal(later) {
		t.Fatalf("a consent for another provider is a new one: %v", m.ConsentAt)
	}
	// This server runs on another provider than the consent names: no consent — the app asks again, and the
	// AI calls are refused — until the person agrees to this one.
	tok := coreCtx(t, p.GetSessionToken())
	if me, err := acct.GetMe(tok, &hzv1.GetMeRequest{}); err != nil || me.GetMe().GetAiConsent() {
		t.Fatalf("a consent for another provider shows as given: %+v %v", me, err)
	}
	var trailer metadata.MD
	_, err = hzv1.NewCaptureServiceClient(ts.conn).SubmitText(tok, &hzv1.SubmitTextRequest{Text: "плов"}, grpc.Trailer(&trailer))
	if status.Code(err) != codes.FailedPrecondition || coreReason(trailer) != "CONSENT_REQUIRED" {
		t.Fatalf("an AI call with a consent for another provider: %v %q", err, coreReason(trailer))
	}
	if r, err := acct.SetConsent(tok, &hzv1.SetConsentRequest{AiPhotos: true}); err != nil || !r.GetMe().GetAiConsent() {
		t.Fatalf("consenting to this one: %+v %v", r, err)
	}
}
