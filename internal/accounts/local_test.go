package accounts

import (
	"context"
	"errors"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

func TestInviteCodes(t *testing.T) {
	seen := map[string]bool{}
	for range 2000 {
		c, err := NewInviteCode()
		if err != nil {
			t.Fatal(err)
		}
		if len(c) != 12 || strings.Trim(c, crockford) != "" {
			t.Fatalf("code %q: 12 characters of Crockford's alphabet", c)
		}
		if seen[c] {
			t.Fatalf("a repeated code after %d draws: %q", len(seen), c)
		}
		seen[c] = true
	}
	if got := FormatInviteCode("K7QM3XPV9DNA"); got != "K7QM-3XPV-9DNA" {
		t.Fatalf("format %q", got)
	}
	for in, want := range map[string]string{
		"K7QM-3XPV-9DNA": "K7QM3XPV9DNA", "k7qm 3xpv 9dna": "K7QM3XPV9DNA", " K7QM–3XPV—9DNA\n": "K7QM3XPV9DNA",
		"О1IL-0000-0000": "011100000000", // a Cyrillic О, and I and L as 1
		"К7QМ-3ХРV-9DNА": "K7QM3XPV9DNA", // Cyrillic look-alikes from a Russian keyboard
		"https://food.example.org/join#code=K7QM-3XPV-9DNA":                                   "K7QM3XPV9DNA",
		"ru.siriusfrk.hvatit:/join?server=https%3A%2F%2Ffood.example.org&code=K7QM-3XPV-9DNA": "K7QM3XPV9DNA",
	} {
		if got, ok := NormalizeInviteCode(in); !ok || got != want {
			t.Errorf("NormalizeInviteCode(%q) = %q %v, want %q", in, got, ok, want)
		}
	}
	for _, bad := range []string{"", "K7QM-3XPV", "K7QM-3XPV-9DNA-1", "K7QM-3XPV-9DNU", "K7QM-3XPV-9DN!", "HZ7K-3MQ9"} {
		if got, ok := NormalizeInviteCode(bad); ok {
			t.Errorf("NormalizeInviteCode(%q) = %q, want refused", bad, got)
		}
	}
	// The Telegram import key keeps its 8 characters.
	if got, ok := NormalizeCode("hz7k-3mq9"); !ok || got != "HZ7K3MQ9" {
		t.Errorf("NormalizeCode %q %v", got, ok)
	}
	if got := JoinURL("https://food.example.org/", "K7QM-3XPV-9DNA"); got != "https://food.example.org/join#code=K7QM-3XPV-9DNA" {
		t.Errorf("JoinURL %q", got)
	}
}

func TestSessionTokens(t *testing.T) {
	tok, hash, err := NewSessionToken()
	if err != nil {
		t.Fatal(err)
	}
	if !strings.HasPrefix(tok, "hzs_") || len(tok) != len("hzs_")+43 || len(hash) != 32 {
		t.Fatalf("token %q (%d bytes of hash)", tok, len(hash))
	}
	if h, ok := SessionTokenHash(tok); !ok || string(h) != string(hash) {
		t.Fatal("the hash of a good token")
	}
	other, _, _ := NewSessionToken()
	if other == tok {
		t.Fatal("two tokens alike")
	}
	for _, bad := range []string{"", "hzs_", "hzs_short", tok[:len(tok)-1], "HZS_" + tok[4:], "Bearer " + tok, tok + "=", "eyJ.a.b"} {
		if _, ok := SessionTokenHash(bad); ok {
			t.Errorf("SessionTokenHash(%q) accepted", bad)
		}
	}
}

// redeemOK redeems an invite and removes a new person after the test.
func redeemOK(t *testing.T, svc *Service, store *postgres.Store, ctx context.Context, r RedeemRequest) Redemption {
	t.Helper()
	res, err := svc.RedeemInvite(ctx, r)
	if err != nil {
		t.Fatalf("RedeemInvite(%q): %v", r.Code, err)
	}
	if res.Created {
		t.Cleanup(func() { _, _ = store.DeleteUserData(context.Background(), res.Account.UserID) })
	}
	return res
}

func createInvite(t *testing.T, svc *Service, store *postgres.Store, ctx context.Context, p InviteParams) (postgres.Invite, string) {
	t.Helper()
	inv, code, err := svc.CreateInvite(ctx, p)
	if err != nil {
		t.Fatalf("CreateInvite: %v", err)
	}
	t.Cleanup(func() { _ = store.RevokeInvite(context.Background(), inv.ID, time.Now()) })
	return inv, code
}

func TestLocalLogin(t *testing.T) {
	svc, store, ctx, now := testService(t, Policy{})

	inv, code := createInvite(t, svc, store, ctx, InviteParams{DisplayName: "  Аня\tПетрова ", Admin: true})
	if !inv.Admin || inv.DisplayName != "Аня Петрова" || !inv.ExpiresAt.Equal(now.Add(InviteTTL)) || len(code) != len("XXXX-XXXX-XXXX") {
		t.Fatalf("invite %+v code %q", inv, code)
	}
	res := redeemOK(t, svc, store, ctx, RedeemRequest{Code: strings.ToLower(code), InstallationID: "inst-1", DeviceName: "iPhone Ани",
		Platform: "ios", ClientIP: "203.0.113.5"})
	a := res.Account
	if !res.Created || a.UserID >= 0 || !a.IsAdmin || a.Access != domain.AccessApproved || a.DisplayName != "Аня Петрова" ||
		!strings.HasPrefix(a.Sub, "local:") || !strings.HasPrefix(res.Token, SessionTokenPrefix) {
		t.Fatalf("redeemed %+v", res)
	}

	got, hash, err := svc.ResolveSession(ctx, res.Token)
	if err != nil || got.UserID != a.UserID || got.Sub != a.Sub || !got.IsAdmin || got.Access != domain.AccessApproved || len(hash) != 32 {
		t.Fatalf("ResolveSession: %+v %v", got, err)
	}
	if _, _, err := svc.ResolveSession(ctx, "hzs_"+strings.Repeat("A", 43)); !errors.Is(err, ErrSessionInvalid) {
		t.Fatalf("a token nobody issued: %v", err)
	}
	if _, _, err := svc.ResolveSession(ctx, "eyJhbGciOiJSUzI1NiJ9.e30.sig"); !errors.Is(err, ErrSessionInvalid) {
		t.Fatalf("a JWT: %v", err)
	}

	// The code worked once.
	if _, err := svc.RedeemInvite(ctx, RedeemRequest{Code: code}); !errors.Is(err, ErrInviteInvalid) {
		t.Fatalf("a used code: %v", err)
	}

	// A second phone of the same person: the name they chose stays, the session is theirs.
	_, code2 := createInvite(t, svc, store, ctx, InviteParams{ForUserID: a.UserID, TTL: time.Hour})
	res2 := redeemOK(t, svc, store, ctx, RedeemRequest{Code: code2, DisplayName: "Другое имя", Platform: "android"})
	if res2.Created || res2.Account.UserID != a.UserID || res2.Account.DisplayName != "Аня Петрова" {
		t.Fatalf("a second device: %+v", res2)
	}

	// Sign out ends that one session only.
	if err := svc.SignOut(ctx, hash); err != nil {
		t.Fatal(err)
	}
	if _, _, err := svc.ResolveSession(ctx, res.Token); !errors.Is(err, ErrSessionEnded) {
		t.Fatalf("after sign-out: %v", err)
	}
	if _, _, err := svc.ResolveSession(ctx, res2.Token); err != nil {
		t.Fatalf("the other device keeps its session: %v", err)
	}

	// Expired and revoked codes.
	_, short := createInvite(t, svc, store, ctx, InviteParams{TTL: time.Hour})
	*now = now.Add(time.Hour)
	if _, err := svc.RedeemInvite(ctx, RedeemRequest{Code: short}); !errors.Is(err, ErrInviteInvalid) {
		t.Fatalf("an expired code: %v", err)
	}
	revoked, rcode := createInvite(t, svc, store, ctx, InviteParams{})
	if err := svc.RevokeInvite(ctx, revoked.ID); err != nil {
		t.Fatal(err)
	}
	if _, err := svc.RedeemInvite(ctx, RedeemRequest{Code: rcode}); !errors.Is(err, ErrInviteInvalid) {
		t.Fatalf("a revoked code: %v", err)
	}
	if err := svc.RevokeInvite(ctx, inv.ID); !errors.Is(err, ErrInviteUsed) {
		t.Fatalf("revoking a used invite: %v", err)
	}
	if err := svc.RevokeInvite(ctx, -5); !errors.Is(err, ErrInviteNotFound) {
		t.Fatalf("revoking nothing: %v", err)
	}

	list, err := svc.ListInvites(ctx, true)
	if err != nil {
		t.Fatal(err)
	}
	found := false
	for _, l := range list {
		found = found || (l.ID == inv.ID && l.UsedByUserID == a.UserID)
	}
	if !found {
		t.Fatal("ListInvites(include_used) shows the used invite and who used it")
	}
}

func TestCreateInviteChecks(t *testing.T) {
	svc, store, ctx, _ := testService(t, Policy{})
	for _, ttl := range []time.Duration{time.Minute, 721 * time.Hour, -time.Hour} {
		if _, _, err := svc.CreateInvite(ctx, InviteParams{TTL: ttl}); !errors.Is(err, ErrInviteTTL) {
			t.Errorf("ttl %v: %v", ttl, err)
		}
	}
	if _, _, err := svc.CreateInvite(ctx, InviteParams{ForUserID: -987654321987}); !errors.Is(err, ErrInviteUserUnknown) {
		t.Fatalf("an invite for nobody: %v", err)
	}
	blocked := telegramUser(t, store, ctx, "blocked")
	if err := store.SetAccess(ctx, blocked, domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}
	if _, _, err := svc.CreateInvite(ctx, InviteParams{ForUserID: blocked}); !errors.Is(err, ErrInviteUserBlocked) {
		t.Fatalf("an invite for a blocked person: %v", err)
	}

	// Blocked after the invite was made: refused at redemption, the invite stays for later.
	tg := telegramUser(t, store, ctx, "Борис")
	inv, code := createInvite(t, svc, store, ctx, InviteParams{ForUserID: tg})
	if err := store.SetAccess(ctx, tg, domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}
	if _, err := svc.RedeemInvite(ctx, RedeemRequest{Code: code}); !errors.Is(err, ErrInviteUserBlocked) {
		t.Fatalf("blocked meanwhile: %v", err)
	}
	if err := store.SetAccess(ctx, tg, domain.AccessApproved); err != nil {
		t.Fatal(err)
	}
	res := redeemOK(t, svc, store, ctx, RedeemRequest{Code: code})
	if res.Created || res.Account.UserID != tg || res.Account.IsAdmin {
		t.Fatalf("a Telegram user's first login, by invite %d: %+v", inv.ID, res)
	}
}

// The limit of wrong codes: per client address (an IPv6 /56 counts as one), for the whole server — where it
// holds back only the clients that already erred — only wrong codes count, and it lifts after the window.
func TestRedeemLimits(t *testing.T) {
	svc, store, ctx, now := testService(t, Policy{})
	svc.SetRedeemLimits(3, 5, time.Minute)
	_, good := createInvite(t, svc, store, ctx, InviteParams{})
	wrong := func(ip string) error {
		_, err := svc.RedeemInvite(ctx, RedeemRequest{Code: "0000-0000-0000", ClientIP: ip})
		return err
	}
	for i := range 3 {
		if err := wrong("198.51.100.7"); !errors.Is(err, ErrInviteInvalid) {
			t.Fatalf("wrong code %d: %v", i, err)
		}
	}
	// At the client's limit even the right code waits: the limit is checked before any code is looked at.
	if _, err := svc.RedeemInvite(ctx, RedeemRequest{Code: good, ClientIP: "198.51.100.7"}); !errors.Is(err, ErrInviteLimit) {
		t.Fatalf("over the client's limit: %v", err)
	}
	// One IPv6 client rotating through its /56 (its /64s too) is one client.
	if err := wrong("2001:db8:1:2::1"); !errors.Is(err, ErrInviteInvalid) {
		t.Fatal(err)
	}
	if err := wrong("2001:db8:1:7f::ffff"); !errors.Is(err, ErrInviteInvalid) {
		t.Fatal(err)
	}
	// 5 wrong codes on the server now: the clients that erred wait, even with the right code…
	if _, err := svc.RedeemInvite(ctx, RedeemRequest{Code: good, ClientIP: "2001:db8:1:ab::1"}); !errors.Is(err, ErrInviteLimit) {
		t.Fatalf("over the server's limit, a client that erred: %v", err)
	}
	// …a client without a wrong code is judged (and its first wrong one makes it wait too): wrong codes from
	// many addresses cannot lock everybody out.
	if err := wrong("192.0.2.1"); !errors.Is(err, ErrInviteInvalid) {
		t.Fatalf("over the server's limit, a new client: %v", err)
	}
	if err := wrong("192.0.2.1"); !errors.Is(err, ErrInviteLimit) {
		t.Fatalf("over the server's limit, after its first wrong code: %v", err)
	}
	_, other := createInvite(t, svc, store, ctx, InviteParams{})
	if r := redeemOK(t, svc, store, ctx, RedeemRequest{Code: other, ClientIP: "192.0.2.77"}); !r.Created {
		t.Fatal("a new client's right code works while the server is over its count")
	}
	*now = now.Add(time.Minute)
	res := redeemOK(t, svc, store, ctx, RedeemRequest{Code: good, ClientIP: "198.51.100.7"})
	if !res.Created {
		t.Fatal("after the window the right code works")
	}
	// A right code costs nothing: after it, the client still has its three tries.
	for i := range 3 {
		if err := wrong("198.51.100.7"); !errors.Is(err, ErrInviteInvalid) {
			t.Fatalf("wrong code %d after a right one: %v", i, err)
		}
	}

	// Calls at the same time cannot slip past the limit.
	*now = now.Add(time.Minute)
	svc.SetRedeemLimits(5, 100, time.Minute)
	var wg sync.WaitGroup
	var mu sync.Mutex
	counts := map[error]int{}
	for range 20 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			err := wrong("203.0.113.9")
			mu.Lock()
			counts[err]++
			mu.Unlock()
		}()
	}
	wg.Wait()
	if counts[ErrInviteInvalid] != 5 || counts[ErrInviteLimit] != 15 {
		t.Fatalf("20 attempts at once with a limit of 5: %v", counts)
	}
}

func TestClientKey(t *testing.T) {
	for in, want := range map[string]string{
		"203.0.113.5":          "203.0.113.5",
		"::ffff:203.0.113.5":   "203.0.113.5",
		"2001:db8:1:2:3:4:5:6": "2001:db8:1::/56",
		"2001:db8:1:1ff::1":    "2001:db8:1:100::/56",
		"":                     "unknown",
		"bufconn":              "bufconn",
	} {
		if got := clientKey(in); got != want {
			t.Errorf("clientKey(%q) = %q, want %q", in, got, want)
		}
	}
}

// A Telegram id of TELEGRAM_ADMIN_USERS is always let in with a device session too (an access set back to
// pending is approved again); an administrator by invite is not. A block ends the sessions of either: it is
// how a lost phone is cut off.
func TestSessionOfASeedAdmin(t *testing.T) {
	svc, store, ctx, _ := testService(t, Policy{})
	tg := telegramUser(t, store, ctx, "seed")
	seed := New(store, nil, Policy{AdminTGIDs: []int64{tg}}, svc.log)
	_, code := createInvite(t, seed, store, ctx, InviteParams{ForUserID: tg})
	res := redeemOK(t, seed, store, ctx, RedeemRequest{Code: code})
	if err := store.SetAccess(ctx, tg, domain.AccessPending); err != nil {
		t.Fatal(err)
	}
	a, _, err := seed.ResolveSession(ctx, res.Token)
	if err != nil || a.Access != domain.AccessApproved || !a.IsAdmin {
		t.Fatalf("a seed admin: %+v %v", a, err)
	}
	if err := store.SetAccess(ctx, tg, domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}
	if _, _, err := seed.ResolveSession(ctx, res.Token); !errors.Is(err, ErrSessionBlocked) || !errors.Is(err, ErrSessionEnded) {
		t.Fatalf("a seed admin's session after a block: %v", err)
	}

	_, adminCode := createInvite(t, svc, store, ctx, InviteParams{Admin: true})
	byInvite := redeemOK(t, svc, store, ctx, RedeemRequest{Code: adminCode})
	if err := store.SetAccess(ctx, byInvite.Account.UserID, domain.AccessPending); err != nil {
		t.Fatal(err)
	}
	if a, _, err := svc.ResolveSession(ctx, byInvite.Token); err != nil || a.Access != domain.AccessPending || !a.IsAdmin {
		t.Fatalf("an administrator by invite, set pending: %+v %v", a, err)
	}
	if err := store.SetAccess(ctx, byInvite.Account.UserID, domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}
	if _, _, err := svc.ResolveSession(ctx, byInvite.Token); !errors.Is(err, ErrSessionBlocked) {
		t.Fatalf("an administrator by invite, blocked: %v", err)
	}
	if err := store.SetAccess(ctx, byInvite.Account.UserID, domain.AccessApproved); err != nil {
		t.Fatal(err)
	}
	if _, _, err := svc.ResolveSession(ctx, byInvite.Token); !errors.Is(err, ErrSessionEnded) || errors.Is(err, ErrSessionBlocked) {
		t.Fatalf("unblocked, the session stays ended: %v", err)
	}
}

// Security regression (major): an administrator could make a device invite — a session as that person — for
// anyone. Only for themselves; the command line (CreatedBy 0, the operator) for anyone.
func TestDeviceInvitesOfOthers(t *testing.T) {
	svc, store, ctx, _ := testService(t, Policy{})
	_, adminCode := createInvite(t, svc, store, ctx, InviteParams{Admin: true})
	admin := redeemOK(t, svc, store, ctx, RedeemRequest{Code: adminCode})
	tg := telegramUser(t, store, ctx, "Фёдор")
	for _, p := range []InviteParams{
		{ForUserID: tg, CreatedBy: admin.Account.UserID},
		{ForUserID: tg, CreatedBy: admin.Account.UserID, Admin: true},
		{ForUserID: -987654321987, CreatedBy: admin.Account.UserID},
	} {
		if _, _, err := svc.CreateInvite(ctx, p); !errors.Is(err, ErrInviteNotYours) {
			t.Errorf("%+v: %v", p, err)
		}
	}
	if _, _, err := svc.CreateInvite(ctx, InviteParams{ForUserID: admin.Account.UserID, CreatedBy: admin.Account.UserID}); err != nil {
		t.Fatalf("one's own second phone: %v", err)
	}
	inv, _ := createInvite(t, svc, store, ctx, InviteParams{ForUserID: tg})
	if inv.ForUserID != tg || inv.CreatedBy != 0 {
		t.Fatalf("the operator's: %+v", inv)
	}
}

// The operator's view and revocation of sessions (`foodbot sessions`).
func TestOperatorSessions(t *testing.T) {
	svc, store, ctx, _ := testService(t, Policy{})
	_, code := createInvite(t, svc, store, ctx, InviteParams{DisplayName: "Галя"})
	res := redeemOK(t, svc, store, ctx, RedeemRequest{Code: code, DeviceName: "Pixel Гали", Platform: "android", InstallationID: "inst-g"})
	list, err := svc.ListSessions(ctx, res.Account.UserID)
	if err != nil || len(list) != 1 || list[0].DeviceName != "Pixel Гали" || list[0].Platform != "android" || list[0].Name != "Галя" ||
		!list[0].RevokedAt.IsZero() {
		t.Fatalf("ListSessions: %+v %v", list, err)
	}
	if n, err := svc.RevokeSessions(ctx, res.Account.UserID); err != nil || n != 1 {
		t.Fatalf("RevokeSessions: %d %v", n, err)
	}
	if _, _, err := svc.ResolveSession(ctx, res.Token); !errors.Is(err, ErrSessionEnded) {
		t.Fatalf("after the operator ended it: %v", err)
	}
	if list, _ := svc.ListSessions(ctx, res.Account.UserID); len(list) != 1 || list[0].RevokedAt.IsZero() {
		t.Fatalf("one person's list shows the ended ones: %+v", list)
	}
	if _, err := svc.RevokeSessions(ctx, -987654321987); !errors.Is(err, ErrInviteUserUnknown) {
		t.Fatalf("nobody: %v", err)
	}
}

// An AI consent counts only for the provider it was given for (Policy.AIProvider, as GetServerInfo names it);
// one from before providers were recorded counts until the start attributes it.
func TestConsentOfAnotherProvider(t *testing.T) {
	svc, store, ctx, now := testService(t, Policy{})
	_, code := createInvite(t, svc, store, ctx, InviteParams{})
	res := redeemOK(t, svc, store, ctx, RedeemRequest{Code: code})
	on := New(store, nil, Policy{AIProvider: "Anthropic (Claude)"}, svc.log)
	for provider, want := range map[string]bool{"Anthropic (Claude)": true, "OpenAI-совместимая модель (api.openai.com)": false, "": true} {
		if err := store.SetConsent(ctx, res.Account.UserID, true, *now, provider); err != nil {
			t.Fatal(err)
		}
		a, _, err := on.ResolveSession(ctx, res.Token)
		if err != nil || a.Consent != want {
			t.Errorf("a consent for %q on Claude: %+v %v, want consent %v", provider, a, err, want)
		}
		if a, _, err := svc.ResolveSession(ctx, res.Token); err != nil || !a.Consent {
			t.Errorf("without a provider to compare, a consent for %q counts: %+v %v", provider, a, err)
		}
	}
	if err := store.SetConsent(ctx, res.Account.UserID, false, time.Time{}, ""); err != nil {
		t.Fatal(err)
	}
	if a, _, _ := on.ResolveSession(ctx, res.Token); a.Consent {
		t.Fatal("withdrawn")
	}
}
