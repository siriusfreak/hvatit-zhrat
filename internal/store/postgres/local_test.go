package postgres

import (
	"context"
	"errors"
	"slices"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// newInvite stores an invite and removes it after the test (the users it names clean up by themselves).
func newInvite(t *testing.T, s *Store, ctx context.Context, n NewInvite) Invite {
	t.Helper()
	if n.CodeHash == nil {
		n.CodeHash = codeHash(uniq("invite"))
	}
	if n.CreatedAt.IsZero() {
		n.CreatedAt = time.Now()
	}
	if n.ExpiresAt.IsZero() {
		n.ExpiresAt = n.CreatedAt.Add(168 * time.Hour)
	}
	inv, err := s.InsertInvite(ctx, n)
	if err != nil {
		t.Fatalf("InsertInvite: %v", err)
	}
	t.Cleanup(func() { _, _ = s.pool.Exec(context.Background(), `DELETE FROM invites WHERE id = $1`, inv.ID) })
	return inv
}

// redeem spends an invite for a new device and cleans up a new person after the test.
func redeem(t *testing.T, s *Store, ctx context.Context, hash []byte, now time.Time, install string) (Redeemed, []byte, error) {
	t.Helper()
	token := codeHash(uniq("token"))
	res, err := s.RedeemInvite(ctx, Redemption{
		CodeHash: hash, Now: now, NewSub: uniq("local"), DisplayName: "Аня", TokenHash: token,
		InstallationID: install, DeviceName: "iPhone Ани", Platform: "ios", KeepSessions: 3,
	})
	if err == nil && res.Created {
		t.Cleanup(func() { _, _ = s.DeleteUserData(context.Background(), res.Account.UserID) })
	}
	return res, token, err
}

func TestInvites(t *testing.T) {
	s, ctx := testStore(t)
	now := time.Now()
	author := appUser(t, s, ctx, domain.AccessApproved)

	open := newInvite(t, s, ctx, NewInvite{DisplayName: "Аня", Admin: true, CreatedBy: author.UserID, CreatedAt: now})
	if open.ID == 0 || open.DisplayName != "Аня" || !open.Admin || open.CreatedBy != author.UserID || open.ForUserID != 0 ||
		!open.UsedAt.IsZero() || !open.RevokedAt.IsZero() || !open.ExpiresAt.After(now) {
		t.Fatalf("invite %+v", open)
	}
	if _, err := s.InsertInvite(ctx, NewInvite{CodeHash: open.CodeHash, CreatedAt: now, ExpiresAt: now.Add(time.Hour)}); !errors.Is(err, ErrInviteTaken) {
		t.Fatalf("the same code twice: %v", err)
	}
	if _, err := s.InsertInvite(ctx, NewInvite{CodeHash: codeHash(uniq("x")), ForUserID: -987654321987, CreatedAt: now, ExpiresAt: now.Add(time.Hour)}); !errors.Is(err, ErrUserNotFound) {
		t.Fatalf("an invite for nobody: %v", err)
	}
	expired := newInvite(t, s, ctx, NewInvite{CreatedAt: now.Add(-2 * time.Hour), ExpiresAt: now.Add(-time.Hour)})
	revoked := newInvite(t, s, ctx, NewInvite{CreatedAt: now})
	if err := s.RevokeInvite(ctx, revoked.ID, now); err != nil {
		t.Fatal(err)
	}
	if err := s.RevokeInvite(ctx, revoked.ID, now.Add(time.Minute)); err != nil {
		t.Fatalf("revoking twice is no error: %v", err)
	}
	if got, _ := s.InviteByID(ctx, revoked.ID); !got.RevokedAt.Equal(now.Truncate(time.Microsecond)) && got.RevokedAt.Sub(now).Abs() > time.Millisecond {
		t.Fatalf("the first revocation stays: %v", got.RevokedAt)
	}
	if err := s.RevokeInvite(ctx, -1, now); !errors.Is(err, ErrInviteNotFound) {
		t.Fatalf("unknown invite: %v", err)
	}
	if got, err := s.InviteByHash(ctx, open.CodeHash); err != nil || got.ID != open.ID {
		t.Fatalf("by hash: %+v %v", got, err)
	}
	if _, err := s.InviteByHash(ctx, codeHash("nope")); !errors.Is(err, ErrInviteNotFound) {
		t.Fatalf("unknown hash: %v", err)
	}

	ids := func(list []Invite) []int64 {
		var out []int64
		for _, inv := range list {
			out = append(out, inv.ID)
		}
		return out
	}
	live, err := s.ListInvites(ctx, false, now, 500)
	if err != nil {
		t.Fatal(err)
	}
	if got := ids(live); !slices.Contains(got, open.ID) || slices.Contains(got, expired.ID) || slices.Contains(got, revoked.ID) {
		t.Fatalf("open invites only: %v", got)
	}
	all, err := s.ListInvites(ctx, true, now, 500)
	if err != nil {
		t.Fatal(err)
	}
	if got := ids(all); !slices.Contains(got, open.ID) || !slices.Contains(got, expired.ID) || !slices.Contains(got, revoked.ID) {
		t.Fatalf("all invites: %v", got)
	}
}

func TestRedeemInvite(t *testing.T) {
	s, ctx := testStore(t)
	now := time.Now()
	inv := newInvite(t, s, ctx, NewInvite{DisplayName: "Аня", Admin: true, CreatedAt: now})

	res, token, err := redeem(t, s, ctx, inv.CodeHash, now, "inst-1")
	if err != nil {
		t.Fatalf("RedeemInvite: %v", err)
	}
	a := res.Account
	if !res.Created || a.UserID >= 0 || a.Issuer != LocalIssuer || !a.Admin || a.Access != domain.AccessApproved ||
		a.DisplayName != "Аня" || a.LastSeenAt.IsZero() {
		t.Fatalf("a new approved administrator: %+v", res)
	}
	if res.Invite.UsedByUserID != a.UserID || res.Invite.UsedAt.IsZero() {
		t.Fatalf("the invite is spent: %+v", res.Invite)
	}
	ses, err := s.SessionByHash(ctx, token)
	if err != nil || ses.Account.UserID != a.UserID || ses.Account.Sub != a.Sub || !ses.RevokedAt.IsZero() ||
		ses.DeviceName != "iPhone Ани" || ses.Platform != "ios" || ses.InstallationID != "inst-1" {
		t.Fatalf("session %+v %v", ses, err)
	}
	if _, _, err := redeem(t, s, ctx, inv.CodeHash, now, "inst-2"); !errors.Is(err, ErrInviteSpent) {
		t.Fatalf("a used invite: %v", err)
	}
	if _, _, err := redeem(t, s, ctx, codeHash("nope"), now, ""); !errors.Is(err, ErrInviteNotFound) {
		t.Fatalf("an unknown code: %v", err)
	}
	expired := newInvite(t, s, ctx, NewInvite{CreatedAt: now.Add(-2 * time.Hour), ExpiresAt: now.Add(-time.Second)})
	if _, _, err := redeem(t, s, ctx, expired.CodeHash, now, ""); !errors.Is(err, ErrInviteSpent) {
		t.Fatalf("an expired invite: %v", err)
	}
	revoked := newInvite(t, s, ctx, NewInvite{CreatedAt: now})
	if err := s.RevokeInvite(ctx, revoked.ID, now); err != nil {
		t.Fatal(err)
	}
	if _, _, err := redeem(t, s, ctx, revoked.CodeHash, now, ""); !errors.Is(err, ErrInviteSpent) {
		t.Fatalf("a revoked invite: %v", err)
	}

	// A second device of the same person, then the first one again: its old session ends.
	second := newInvite(t, s, ctx, NewInvite{ForUserID: a.UserID, CreatedAt: now})
	res2, token2, err := redeem(t, s, ctx, second.CodeHash, now.Add(time.Second), "inst-2")
	if err != nil || res2.Created || res2.Account.UserID != a.UserID || res2.Account.Sub != a.Sub {
		t.Fatalf("a device of an existing person: %+v %v", res2, err)
	}
	again := newInvite(t, s, ctx, NewInvite{ForUserID: a.UserID, CreatedAt: now})
	_, token3, err := redeem(t, s, ctx, again.CodeHash, now.Add(2*time.Second), "inst-1")
	if err != nil {
		t.Fatal(err)
	}
	if ses, _ := s.SessionByHash(ctx, token); ses.RevokedAt.IsZero() {
		t.Fatal("the installation signed in anew: its old session ends")
	}
	for _, tok := range [][]byte{token2, token3} {
		if ses, err := s.SessionByHash(ctx, tok); err != nil || !ses.RevokedAt.IsZero() {
			t.Fatalf("live session: %+v %v", ses, err)
		}
	}

	// At most KeepSessions live sessions (3): a fourth and fifth device end the oldest ones.
	for i := range 2 {
		more := newInvite(t, s, ctx, NewInvite{ForUserID: a.UserID, CreatedAt: now})
		if _, _, err := redeem(t, s, ctx, more.CodeHash, now.Add(time.Duration(3+i)*time.Second), uniq("inst")); err != nil {
			t.Fatal(err)
		}
	}
	if n := count(t, s, ctx, `SELECT COUNT(*) FROM sessions WHERE tg_user_id = $1 AND revoked_at IS NULL`, a.UserID); n != 3 {
		t.Fatalf("%d live sessions, want 3", n)
	}
	if ses, _ := s.SessionByHash(ctx, token2); ses.RevokedAt.IsZero() {
		t.Fatal("the oldest live session ends first")
	}

	// Touch and revoke.
	later := now.Add(time.Hour)
	if err := s.TouchSession(ctx, token3, later); err != nil {
		t.Fatal(err)
	}
	if ses, _ := s.SessionByHash(ctx, token3); ses.LastSeenAt.Sub(later).Abs() > time.Millisecond || ses.Account.LastSeenAt.Sub(later).Abs() > time.Millisecond {
		t.Fatalf("touched: %+v", ses)
	}
	if err := s.RevokeSession(ctx, token3, later); err != nil {
		t.Fatal(err)
	}
	if ses, _ := s.SessionByHash(ctx, token3); ses.RevokedAt.IsZero() {
		t.Fatal("revoked")
	}
	if _, err := s.SessionByHash(ctx, codeHash("nope")); !errors.Is(err, ErrSessionNotFound) {
		t.Fatalf("unknown session: %v", err)
	}
}

// A device for someone the administrator blocked meanwhile: refused, and the invite stays unused (it works
// again once they are unblocked). A Telegram user without a login gets one from the invite.
func TestRedeemInviteForBlockedAndTelegramUsers(t *testing.T) {
	s, ctx := testStore(t)
	now := time.Now()
	blocked := appUser(t, s, ctx, domain.AccessBlocked)
	inv := newInvite(t, s, ctx, NewInvite{ForUserID: blocked.UserID, CreatedAt: now})
	if _, _, err := redeem(t, s, ctx, inv.CodeHash, now, ""); !errors.Is(err, ErrUserBlocked) {
		t.Fatalf("blocked: %v", err)
	}
	if got, _ := s.InviteByID(ctx, inv.ID); !got.UsedAt.IsZero() {
		t.Fatal("a refused invite stays unused")
	}

	tg := seedUser(t, s, ctx)
	t.Cleanup(func() { cleanupUser(s, tg) })
	if err := s.SetAccess(ctx, tg, domain.AccessApproved); err != nil {
		t.Fatal(err)
	}
	inv = newInvite(t, s, ctx, NewInvite{ForUserID: tg, Admin: true, CreatedAt: now})
	res, _, err := redeem(t, s, ctx, inv.CodeHash, now, "")
	if err != nil || res.Created || res.Account.UserID != tg || res.Account.Issuer != LocalIssuer || !res.Account.Admin ||
		res.Account.DisplayName != "test" {
		t.Fatalf("a Telegram user's first login: %+v %v", res, err)
	}
}

// Deleting a person ends their sessions and takes their invites: those for them, the one they joined with and
// those they made that nobody used. Invites they made that others used stay, without the author.
func TestDeleteUserDataTakesSessionsAndInvites(t *testing.T) {
	s, ctx := testStore(t)
	now := time.Now()
	inv := newInvite(t, s, ctx, NewInvite{DisplayName: "Аня", CreatedAt: now})
	res, token, err := redeem(t, s, ctx, inv.CodeHash, now, "inst")
	if err != nil {
		t.Fatal(err)
	}
	u := res.Account.UserID
	forThem := newInvite(t, s, ctx, NewInvite{ForUserID: u, CreatedAt: now})
	theirsOpen := newInvite(t, s, ctx, NewInvite{CreatedBy: u, CreatedAt: now})
	theirsUsed := newInvite(t, s, ctx, NewInvite{CreatedBy: u, CreatedAt: now})
	other, _, err := redeem(t, s, ctx, theirsUsed.CodeHash, now, "")
	if err != nil {
		t.Fatal(err)
	}

	if _, err := s.DeleteAccountData(ctx, u, res.Account.Sub); err != nil {
		t.Fatal(err)
	}
	if _, err := s.SessionByHash(ctx, token); !errors.Is(err, ErrSessionNotFound) {
		t.Fatalf("the session must go: %v", err)
	}
	if n := count(t, s, ctx, `SELECT COUNT(*) FROM sessions WHERE tg_user_id = $1`, u); n != 0 {
		t.Fatalf("%d sessions left", n)
	}
	for _, id := range []int64{inv.ID, forThem.ID, theirsOpen.ID} {
		if _, err := s.InviteByID(ctx, id); !errors.Is(err, ErrInviteNotFound) {
			t.Errorf("invite %d must go: %v", id, err)
		}
	}
	kept, err := s.InviteByID(ctx, theirsUsed.ID)
	if err != nil || kept.CreatedBy != 0 || kept.UsedByUserID != other.Account.UserID {
		t.Fatalf("someone else's invite stays without its author: %+v %v", kept, err)
	}
}

// A Telegram link carries the login's sessions and invites into the Telegram user.
func TestMergeMovesSessionsAndInvites(t *testing.T) {
	s, ctx := testStore(t)
	now := time.Now()
	inv := newInvite(t, s, ctx, NewInvite{DisplayName: "Аня", Admin: true, CreatedAt: now})
	res, token, err := redeem(t, s, ctx, inv.CodeHash, now, "inst")
	if err != nil {
		t.Fatal(err)
	}
	from := res.Account
	pending := newInvite(t, s, ctx, NewInvite{ForUserID: from.UserID, CreatedAt: now})
	made := newInvite(t, s, ctx, NewInvite{CreatedBy: from.UserID, CreatedAt: now})

	into := seedUser(t, s, ctx)
	t.Cleanup(func() { _, _ = s.DeleteUserData(context.Background(), into) })
	hash := codeHash(uniq("merge"))
	if err := s.InsertLinkCode(ctx, into, hash, now, now.Add(15*time.Minute), 3); err != nil {
		t.Fatal(err)
	}
	if err := s.MergeUsers(ctx, MergeParams{From: from.UserID, Into: into, Sub: from.Sub, CodeHash: hash, Now: now}); err != nil {
		t.Fatalf("MergeUsers: %v", err)
	}
	ses, err := s.SessionByHash(ctx, token)
	if err != nil || ses.Account.UserID != into || ses.Account.Sub != from.Sub || !ses.Account.Admin {
		t.Fatalf("the session belongs to the Telegram user now, the login stays an administrator: %+v %v", ses, err)
	}
	for _, c := range []struct {
		id   int64
		want func(Invite) bool
	}{
		{inv.ID, func(i Invite) bool { return i.UsedByUserID == into }},
		{pending.ID, func(i Invite) bool { return i.ForUserID == into }},
		{made.ID, func(i Invite) bool { return i.CreatedBy == into }},
	} {
		if got, err := s.InviteByID(ctx, c.id); err != nil || !c.want(got) {
			t.Errorf("invite %d not moved: %+v %v", c.id, got, err)
		}
	}
}

// A block ends every session of the person and drops their devices' push registrations; a sign-out does
// that for its own device; other access changes leave the sessions alone.
func TestSessionsEndWithBlockAndSignOut(t *testing.T) {
	s, ctx := testStore(t)
	now := time.Now()
	inv := newInvite(t, s, ctx, NewInvite{CreatedAt: now})
	first, tok1, err := redeem(t, s, ctx, inv.CodeHash, now, uniq("inst"))
	if err != nil {
		t.Fatal(err)
	}
	user := first.Account.UserID
	second := newInvite(t, s, ctx, NewInvite{ForUserID: user, CreatedAt: now})
	inst2 := uniq("inst")
	if _, _, err := redeem(t, s, ctx, second.CodeHash, now, inst2); err != nil {
		t.Fatal(err)
	}
	sessions, err := s.ListSessions(ctx, user, false, 10)
	if err != nil || len(sessions) != 2 {
		t.Fatalf("two live sessions: %+v %v", sessions, err)
	}
	for _, ses := range sessions {
		if err := s.UpsertDevice(ctx, Device{InstallationID: ses.InstallationID, UserID: user, Platform: "ios", PushToken: "p-" + ses.InstallationID}, 10); err != nil {
			t.Fatal(err)
		}
	}
	// Someone else's device on an installation id of the same name is not touched.
	other := appUser(t, s, ctx, domain.AccessApproved)
	if err := s.UpsertDevice(ctx, Device{InstallationID: uniq("inst-other"), UserID: other.UserID, Platform: "android"}, 10); err != nil {
		t.Fatal(err)
	}

	if err := s.RevokeSession(ctx, tok1, now); err != nil {
		t.Fatal(err)
	}
	ds, _ := s.DevicesOf(ctx, user)
	if len(ds) != 1 || ds[0].InstallationID != inst2 {
		t.Fatalf("after a sign-out the other device stays: %+v", ds)
	}
	if err := s.SetAccess(ctx, user, domain.AccessPending); err != nil {
		t.Fatal(err)
	}
	if live, _ := s.ListSessions(ctx, user, false, 10); len(live) != 1 {
		t.Fatalf("pending ends no session: %+v", live)
	}
	if err := s.SetAccess(ctx, user, domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}
	if live, _ := s.ListSessions(ctx, user, false, 10); len(live) != 0 {
		t.Fatalf("a block ends every session: %+v", live)
	}
	if all, _ := s.ListSessions(ctx, user, true, 10); len(all) != 2 || all[0].RevokedAt.IsZero() || all[1].RevokedAt.IsZero() ||
		all[0].Name != "Аня" || all[0].DeviceName != "iPhone Ани" {
		t.Fatalf("both are listed as ended: %+v", all)
	}
	if ds, _ := s.DevicesOf(ctx, user); len(ds) != 0 {
		t.Fatalf("a block drops the devices: %+v", ds)
	}
	if ds, _ := s.DevicesOf(ctx, other.UserID); len(ds) != 1 {
		t.Fatalf("someone else's device stays: %+v", ds)
	}
	if err := s.SetAccess(ctx, -987654321987, domain.AccessBlocked); !errors.Is(err, ErrUserNotFound) {
		t.Fatalf("blocking nobody: %v", err)
	}
	if err := s.SetAccess(ctx, user, domain.AccessApproved); err != nil {
		t.Fatal(err)
	}
	ses, err := s.SessionByHash(ctx, tok1)
	if err != nil || ses.RevokedAt.IsZero() {
		t.Fatalf("unblocking brings no session back: %+v %v", ses, err)
	}
}

// The operator ends a person's sessions without a block (`foodbot sessions --revoke-all`).
func TestRevokeSessions(t *testing.T) {
	s, ctx := testStore(t)
	now := time.Now()
	inv := newInvite(t, s, ctx, NewInvite{CreatedAt: now})
	r, tok, err := redeem(t, s, ctx, inv.CodeHash, now, uniq("inst"))
	if err != nil {
		t.Fatal(err)
	}
	if n, err := s.RevokeSessions(ctx, r.Account.UserID, now); err != nil || n != 1 {
		t.Fatalf("RevokeSessions: %d %v", n, err)
	}
	if n, err := s.RevokeSessions(ctx, r.Account.UserID, now); err != nil || n != 0 {
		t.Fatalf("again: %d %v", n, err)
	}
	if ses, _ := s.SessionByHash(ctx, tok); ses.RevokedAt.IsZero() {
		t.Fatal("the session ended")
	}
	if u, _ := s.GetUser(ctx, r.Account.UserID); u.Access != domain.AccessApproved {
		t.Fatalf("the access stays: %v", u.Access)
	}
	if _, err := s.RevokeSessions(ctx, -987654321987, now); !errors.Is(err, ErrUserNotFound) {
		t.Fatalf("nobody's: %v", err)
	}
	live, err := s.ListSessions(ctx, 0, false, 1000)
	if err != nil {
		t.Fatal(err)
	}
	for _, l := range live {
		if l.UserID == r.Account.UserID {
			t.Fatalf("an ended session among the live ones: %+v", l)
		}
	}
}

// consentStore is a store on a database of its own: ReconcileAIConsent touches every user, and the other
// tests consent on the shared one all the time.
func consentStore(t *testing.T) (*Store, context.Context) {
	t.Helper()
	own, _, ctx := feedStore(t)
	return own, ctx
}

// The AI consent belongs to the provider the consent screen named: the same one keeps the first time,
// another one is a new consent, and a server that starts with another provider withdraws the old consents
// (those from before providers were recorded are taken as given for the provider of that start).
func TestAIConsentFollowsTheProvider(t *testing.T) {
	s, ctx := consentStore(t)
	t0 := time.Now().Add(-time.Hour).Truncate(time.Microsecond)
	t1 := t0.Add(time.Minute)
	ids := make([]int64, 4)
	for i := range ids {
		ids[i] = int64(-(1000 + i))
		if _, err := s.pool.Exec(ctx, `INSERT INTO users (tg_user_id, first_name, access) VALUES ($1, 'c', 'approved')`, ids[i]); err != nil {
			t.Fatal(err)
		}
	}
	consentOf := func(id int64) (time.Time, string) {
		t.Helper()
		var at *time.Time
		var p *string
		if err := s.pool.QueryRow(ctx, `SELECT ai_consent_at, ai_consent_provider FROM users WHERE tg_user_id = $1`, id).Scan(&at, &p); err != nil {
			t.Fatal(err)
		}
		var tt time.Time
		var pp string
		if at != nil {
			tt = *at
		}
		if p != nil {
			pp = *p
		}
		return tt, pp
	}
	claude, openai := "Anthropic (Claude)", "OpenAI-совместимая модель (api.openai.com)"
	if err := s.SetConsent(ctx, ids[0], true, t0, claude); err != nil {
		t.Fatal(err)
	}
	if err := s.SetConsent(ctx, ids[0], true, t1, claude); err != nil {
		t.Fatal(err)
	}
	if at, p := consentOf(ids[0]); !at.Equal(t0) || p != claude {
		t.Fatalf("the same provider keeps the first time: %v %q", at, p)
	}
	if err := s.SetConsent(ctx, ids[1], true, t0, openai); err != nil {
		t.Fatal(err)
	}
	if err := s.SetConsent(ctx, ids[1], true, t1, claude); err != nil {
		t.Fatal(err)
	}
	if at, p := consentOf(ids[1]); !at.Equal(t1) || p != claude {
		t.Fatalf("another provider is a new consent: %v %q", at, p)
	}
	// ids[2] consented before providers were recorded; ids[3] for another provider; then a withdrawal.
	if _, err := s.pool.Exec(ctx, `UPDATE users SET ai_consent_at = $2 WHERE tg_user_id = $1`, ids[2], t0); err != nil {
		t.Fatal(err)
	}
	if err := s.SetConsent(ctx, ids[3], true, t0, openai); err != nil {
		t.Fatal(err)
	}

	attributed, withdrawn, err := s.ReconcileAIConsent(ctx, claude)
	if err != nil || attributed != 1 || withdrawn != 1 {
		t.Fatalf("reconcile: %d %d %v", attributed, withdrawn, err)
	}
	for i, want := range []string{claude, claude, claude, ""} {
		at, p := consentOf(ids[i])
		if p != want || at.IsZero() != (want == "") {
			t.Errorf("user %d: %v %q, want %q", i, at, p, want)
		}
	}
	if a, w, err := s.ReconcileAIConsent(ctx, claude); err != nil || a != 0 || w != 0 {
		t.Fatalf("again: %d %d %v", a, w, err)
	}
	// Rolling back to an OpenAI-compatible server asks everybody again.
	if _, w, err := s.ReconcileAIConsent(ctx, openai); err != nil || w != 3 {
		t.Fatalf("another provider: %d %v", w, err)
	}
	if err := s.SetConsent(ctx, ids[0], false, time.Time{}, ""); err != nil {
		t.Fatal(err)
	}
	if at, p := consentOf(ids[0]); !at.IsZero() || p != "" {
		t.Fatalf("withdrawn: %v %q", at, p)
	}
	if _, _, err := s.ReconcileAIConsent(ctx, ""); err == nil {
		t.Fatal("no provider")
	}
}
