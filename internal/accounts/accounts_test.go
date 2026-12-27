package accounts

import (
	"context"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/storage/objects"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// These tests need a real Postgres (FOODBOT_TEST_DATABASE_URL, see internal/store/postgres).
func testService(t *testing.T, policy Policy) (*Service, *postgres.Store, context.Context, *time.Time) {
	t.Helper()
	dsn := os.Getenv("FOODBOT_TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("FOODBOT_TEST_DATABASE_URL is not set")
	}
	ctx := context.Background()
	store, err := postgres.NewStore(ctx, dsn)
	if err != nil {
		t.Fatalf("NewStore: %v", err)
	}
	t.Cleanup(func() { _ = store.Close() })
	svc := New(store, nil, policy, slog.New(slog.NewTextHandler(io.Discard, nil)))
	now := time.Now().Truncate(time.Microsecond) // Postgres keeps microseconds; Linux clocks have nanoseconds
	svc.SetClock(func() time.Time { return now })
	return svc, store, ctx, &now
}

var uniqN struct {
	sync.Mutex
	n int64
}

func uniq(prefix string) string {
	uniqN.Lock()
	defer uniqN.Unlock()
	uniqN.n++
	return fmt.Sprintf("%s-%d-%d", prefix, time.Now().UnixNano(), uniqN.n)
}

// telegramUser makes an approved Telegram user and deletes them with everything after the test.
func telegramUser(t *testing.T, store *postgres.Store, ctx context.Context, name string) int64 {
	t.Helper()
	uniqN.Lock()
	uniqN.n++
	id := 5_000_000_000 + time.Now().UnixNano()%1_000_000_000 + uniqN.n
	uniqN.Unlock()
	if err := store.EnsureUserApproved(ctx, domain.User{TGUserID: id, Username: "tg_" + name, FirstName: name}); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _, _ = store.DeleteUserData(context.Background(), id) })
	return id
}

func identity(roles ...string) Identity {
	return Identity{Sub: uniq("sub"), Issuer: "https://keycloak.example/realms/master", Name: "Анна Петрова",
		Username: "anna", Email: "anna@example.org", Roles: roles}
}

func resolve(t *testing.T, svc *Service, ctx context.Context, id Identity) Account {
	t.Helper()
	acc, err := svc.ResolveOrCreate(ctx, id)
	if err != nil {
		t.Fatalf("ResolveOrCreate: %v", err)
	}
	t.Cleanup(func() {
		if row, err := svc.store.AccountBySub(context.Background(), id.Sub); err == nil {
			_, _ = svc.store.DeleteUserData(context.Background(), row.UserID)
		}
	})
	return acc
}

func TestResolve(t *testing.T) {
	svc, store, ctx, now := testService(t, Policy{ApproveRole: "hvatit", AdminRole: "hvatit-admin"})

	// Only GetMe (ResolveOrCreate) makes an account; any other call of an unknown login is refused.
	id := identity()
	if _, err := svc.Resolve(ctx, id); !errors.Is(err, ErrNoAccount) {
		t.Fatalf("an unknown login on another call: %v", err)
	}
	if _, err := store.AccountBySub(ctx, id.Sub); !errors.Is(err, postgres.ErrAccountNotFound) {
		t.Fatalf("nothing may be created by it: %v", err)
	}
	acc := resolve(t, svc, ctx, id)
	if !acc.Created || acc.UserID >= 0 || acc.Access != domain.AccessPending || acc.IsAdmin || acc.Consent {
		t.Fatalf("first sight without roles: %+v", acc)
	}
	if acc.DisplayName != "Анна Петрова" || acc.Username != "anna" || acc.Email != "anna@example.org" {
		t.Fatalf("names: %+v", acc)
	}
	again, err := svc.Resolve(ctx, id)
	if err != nil || again.Created || again.UserID != acc.UserID {
		t.Fatalf("second call: %+v %v", again, err)
	}

	// The approve role, given in Keycloak later, approves a pending account on its next call.
	id.Roles = []string{"hvatit"}
	if again, _ = svc.Resolve(ctx, id); again.Access != domain.AccessApproved {
		t.Fatalf("pending + role: %+v", again)
	}

	if a := resolve(t, svc, ctx, identity("hvatit")); !a.Created || a.Access != domain.AccessApproved || a.IsAdmin {
		t.Fatalf("approve role: %+v", a)
	}
	if a := resolve(t, svc, ctx, identity("hvatit-admin")); a.Access != domain.AccessApproved || !a.IsAdmin {
		t.Fatalf("admin role: %+v", a)
	}

	// A block is the administrator's word: the approve role does not lift it, the admin role does.
	blocked := identity()
	b := resolve(t, svc, ctx, blocked)
	if err := store.SetAccess(ctx, b.UserID, domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}
	blocked.Roles = []string{"hvatit"}
	if b, _ = svc.Resolve(ctx, blocked); b.Access != domain.AccessBlocked {
		t.Fatalf("blocked + approve role: %+v", b)
	}
	// Keycloak's new e-mail is not taken into a blocked account's record.
	blocked.Email = "other@example.org"
	if b, _ = svc.Resolve(ctx, blocked); b.Email != "anna@example.org" {
		t.Fatalf("a blocked account keeps its record: %+v", b)
	}
	blocked.Roles = []string{"hvatit-admin"}
	if b, _ = svc.Resolve(ctx, blocked); b.Access != domain.AccessApproved || !b.IsAdmin {
		t.Fatalf("blocked + admin role: %+v", b)
	}

	// last_seen_at is written at most every five minutes, unless Keycloak's username or e-mail changed.
	row0, _ := store.AccountBySub(ctx, id.Sub)
	*now = now.Add(time.Minute)
	if _, err := svc.Resolve(ctx, id); err != nil {
		t.Fatal(err)
	}
	if row, _ := store.AccountBySub(ctx, id.Sub); !row.LastSeenAt.Equal(row0.LastSeenAt) {
		t.Fatalf("touched within five minutes: %v → %v", row0.LastSeenAt, row.LastSeenAt)
	}
	id.Email = "anna.new@example.org"
	if a, _ := svc.Resolve(ctx, id); a.Email != "anna.new@example.org" {
		t.Fatalf("a new e-mail is taken at once: %+v", a)
	}
	if row, _ := store.AccountBySub(ctx, id.Sub); row.Email != "anna.new@example.org" {
		t.Fatalf("e-mail stored: %+v", row)
	}
}

func TestResolveDev(t *testing.T) {
	svc, store, ctx, _ := testService(t, Policy{})
	devID := -(7_000_000_000 + time.Now().UnixNano()%1_000_000)
	t.Cleanup(func() { _, _ = store.DeleteUserData(context.Background(), devID) })
	acc, err := svc.ResolveDev(ctx, devID)
	if err != nil {
		t.Fatal(err)
	}
	if acc.UserID != devID || acc.Access != domain.AccessApproved || !acc.Consent || !acc.IsAdmin {
		t.Fatalf("dev: %+v", acc)
	}
}

func TestLinkCodes(t *testing.T) {
	svc, store, ctx, now := testService(t, Policy{})
	tg := telegramUser(t, store, ctx, "Пётр")
	if _, _, err := svc.CreateLinkCode(ctx, -5); err == nil {
		t.Fatal("app-only users get no keys")
	}
	code, expires, err := svc.CreateLinkCode(ctx, tg)
	if err != nil {
		t.Fatal(err)
	}
	if len(code) != 9 || code[4] != '-' || !expires.Equal(now.Add(15*time.Minute)) {
		t.Fatalf("code %q expires %v", code, expires)
	}

	// Typed carelessly, from another account: it still works, once — after the confirmation.
	acc := resolve(t, svc, ctx, identity())
	typed := strings.ToLower(strings.ReplaceAll(code, "-", " "))
	_, err = svc.LinkTelegram(ctx, acc, typed, false)
	var nc *NeedsConfirmError
	if !errors.As(err, &nc) || nc.Preview.TelegramName != "Пётр (@tg_Пётр)" || !nc.Preview.App.Empty() {
		t.Fatalf("the preview of an empty account: %v", err)
	}
	res, err := svc.LinkTelegram(ctx, acc, typed, true)
	if err != nil || res.UserID != tg || !res.Merged || res.Preview.TelegramName != "Пётр (@tg_Пётр)" {
		t.Fatalf("link: %+v %v", res, err)
	}
	if row, _ := store.AccountBySub(ctx, acc.Sub); row.UserID != tg || row.Access != domain.AccessApproved {
		t.Fatalf("the account is the Telegram user now, with their access: %+v", row)
	}

	// The answer was lost and the app repeats the same call (or asks for the preview again): success,
	// nothing changes.
	acc.UserID, acc.Access = tg, domain.AccessApproved
	for _, confirm := range []bool{true, false} {
		if res, err := svc.LinkTelegram(ctx, acc, code, confirm); err != nil || res.UserID != tg || res.Merged {
			t.Fatalf("repeat of a done link (confirm %v): %+v %v", confirm, res, err)
		}
	}
	// Another account cannot reuse the key.
	other := resolve(t, svc, ctx, identity())
	if _, err := svc.LinkTelegram(ctx, other, code, true); !errors.Is(err, ErrLinkCodeInvalid) {
		t.Fatalf("a used key: %v", err)
	}

	// Expiry: 15 minutes.
	tg2 := telegramUser(t, store, ctx, "Ира")
	code2, _, err := svc.CreateLinkCode(ctx, tg2)
	if err != nil {
		t.Fatal(err)
	}
	*now = now.Add(16 * time.Minute)
	if _, err := svc.LinkTelegram(ctx, other, code2, true); !errors.Is(err, ErrLinkCodeInvalid) {
		t.Fatalf("an expired key: %v", err)
	}
}

func TestLinkRateLimit(t *testing.T) {
	svc, store, ctx, now := testService(t, Policy{})
	tg := telegramUser(t, store, ctx, "Оля")
	code, _, err := svc.CreateLinkCode(ctx, tg)
	if err != nil {
		t.Fatal(err)
	}
	acc := resolve(t, svc, ctx, identity())
	// Five wrong keys (two of them malformed) …
	for _, wrong := range []string{"AAAA-AAAA", "BBBB-BBBB", "nonsense", "CCCC-CCCC", "123"} {
		if _, err := svc.LinkTelegram(ctx, acc, wrong, false); !errors.Is(err, ErrLinkCodeInvalid) {
			t.Fatalf("%q: %v", wrong, err)
		}
	}
	// … and even the right one is refused for ten minutes.
	if _, err := svc.LinkTelegram(ctx, acc, code, false); !errors.Is(err, ErrLinkLimit) {
		t.Fatalf("sixth attempt: %v", err)
	}
	// The window passes; the key (15 minutes) is still alive and works.
	*now = now.Add(10*time.Minute + time.Second)
	if res, err := svc.LinkTelegram(ctx, acc, code, true); err != nil || res.UserID != tg {
		t.Fatalf("after the window: %+v %v", res, err)
	}
}

func TestLinkNeedsConfirm(t *testing.T) {
	svc, store, ctx, now := testService(t, Policy{AdminTGIDs: []int64{}})
	tg := telegramUser(t, store, ctx, "Вера")
	for i := 0; i < 2; i++ {
		meal := domain.MealEntry{TGUserID: tg, EatenAt: now.Add(-time.Duration(i+1) * 24 * time.Hour), Description: "суп",
			Source: domain.SourceText, Confidence: domain.ConfidenceMedium, Items: []domain.MealItem{{Name: "суп", Grams: 300, Kcal: 150}}}
		meal.SumTotals()
		if _, err := store.InsertMeal(ctx, meal); err != nil {
			t.Fatal(err)
		}
	}
	acc := resolve(t, svc, ctx, identity())
	meal := domain.MealEntry{TGUserID: acc.UserID, EatenAt: *now, Description: "каша", Source: domain.SourceText,
		Confidence: domain.ConfidenceHigh, Items: []domain.MealItem{{Name: "каша", Grams: 200, Kcal: 220}}}
	meal.SumTotals()
	if _, err := store.InsertMeal(ctx, meal); err != nil {
		t.Fatal(err)
	}
	if _, err := store.AddWaterAt(ctx, acc.UserID, 300, *now, 0); err != nil {
		t.Fatal(err)
	}
	code, _, err := svc.CreateLinkCode(ctx, tg)
	if err != nil {
		t.Fatal(err)
	}

	_, err = svc.LinkTelegram(ctx, acc, code, false)
	var nc *NeedsConfirmError
	if !errors.As(err, &nc) {
		t.Fatalf("the account has data: want NeedsConfirmError, got %v", err)
	}
	p := nc.Preview
	if p.App.Meals != 1 || p.App.Water != 1 || p.TelegramMeals != 2 || p.TelegramName != "Вера (@tg_Вера)" ||
		p.TelegramSince.After(now.Add(-47*time.Hour)) {
		t.Fatalf("preview %+v", p)
	}
	if row, _ := store.AccountBySub(ctx, acc.Sub); row.UserID != acc.UserID {
		t.Fatal("nothing may change before the confirmation")
	}

	res, err := svc.LinkTelegram(ctx, acc, code, true)
	if err != nil || res.UserID != tg || res.Preview.App.Meals != 1 {
		t.Fatalf("confirmed: %+v %v", res, err)
	}
	if c, _ := store.UserDataCounts(ctx, tg); c.Meals != 3 || c.Water != 1 {
		t.Fatalf("the Telegram diary has everything: %+v", c)
	}
	if svc.IsAdmin(tg, nil) {
		t.Fatal("not an admin")
	}
}

func TestLinkRefusals(t *testing.T) {
	svc, store, ctx, _ := testService(t, Policy{})

	// A blocked Telegram user's diary cannot be imported.
	blocked := telegramUser(t, store, ctx, "Блок")
	code, _, err := svc.CreateLinkCode(ctx, blocked)
	if err != nil {
		t.Fatal(err)
	}
	if err := store.SetAccess(ctx, blocked, domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}
	acc := resolve(t, svc, ctx, identity())
	if _, err := svc.LinkTelegram(ctx, acc, code, true); !errors.Is(err, ErrTelegramBlocked) {
		t.Fatalf("blocked Telegram user: %v", err)
	}

	// A blocked account cannot buy access with a key.
	tg := telegramUser(t, store, ctx, "Тим")
	code, _, _ = svc.CreateLinkCode(ctx, tg)
	if _, err := svc.LinkTelegram(ctx, Account{UserID: acc.UserID, Sub: acc.Sub, Access: domain.AccessBlocked}, code, true); !errors.Is(err, ErrAccountBlocked) {
		t.Fatalf("blocked account: %v", err)
	}

	// Linked once, the account cannot take a second Telegram user, nor that user a second account.
	if _, err := svc.LinkTelegram(ctx, acc, code, true); err != nil {
		t.Fatal(err)
	}
	linked := Account{UserID: tg, Sub: acc.Sub, Access: domain.AccessApproved}
	tg3 := telegramUser(t, store, ctx, "Яна")
	code3, _, _ := svc.CreateLinkCode(ctx, tg3)
	if _, err := svc.LinkTelegram(ctx, linked, code3, true); !errors.Is(err, ErrAlreadyLinked) {
		t.Fatalf("second Telegram user: %v", err)
	}
	code4, _, _ := svc.CreateLinkCode(ctx, tg)
	other := resolve(t, svc, ctx, identity())
	if _, err := svc.LinkTelegram(ctx, other, code4, true); !errors.Is(err, ErrAlreadyLinked) {
		t.Fatalf("a Telegram user with an account: %v", err)
	}
}

// fakeS3 answers the availability probe and DELETEs, and remembers what was deleted.
type fakeS3 struct {
	mu      sync.Mutex
	deleted []string
}

func (f *fakeS3) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	switch r.Method {
	case http.MethodHead:
		w.WriteHeader(http.StatusOK)
	case http.MethodDelete:
		f.mu.Lock()
		f.deleted = append(f.deleted, strings.TrimPrefix(r.URL.Path, "/foodbot/"))
		f.mu.Unlock()
		w.WriteHeader(http.StatusNoContent)
	default:
		http.Error(w, "unexpected", http.StatusBadRequest)
	}
}

func TestDeleteAccount(t *testing.T) {
	svc, store, ctx, now := testService(t, Policy{})
	fake := &fakeS3{}
	srv := httptest.NewServer(fake)
	defer srv.Close()
	u, _ := url.Parse(srv.URL)
	objs, err := objects.New(objects.Config{Endpoint: u.Host, AccessKey: "a", SecretKey: "b", Bucket: "foodbot", Region: "us-east-1"})
	if err != nil {
		t.Fatal(err)
	}
	if err := objs.EnsureBucket(ctx); err != nil {
		t.Fatal(err)
	}
	svc.objs = objs

	// A linked Telegram user: deleting the account deletes the Telegram diary too.
	tg := telegramUser(t, store, ctx, "Лена")
	code, _, _ := svc.CreateLinkCode(ctx, tg)
	acc := resolve(t, svc, ctx, identity())
	if _, err := svc.LinkTelegram(ctx, acc, code, true); err != nil {
		t.Fatal(err)
	}
	meal := domain.MealEntry{TGUserID: tg, EatenAt: *now, Description: "салат", Source: domain.SourcePhoto,
		Confidence: domain.ConfidenceHigh, ImageKeys: []string{fmt.Sprintf("meals/%d/a.jpg", tg), fmt.Sprintf("meals/%d/b.jpg", tg)},
		Items: []domain.MealItem{{Name: "салат", Grams: 150, Kcal: 120}}}
	meal.SumTotals()
	if _, err := store.InsertMeal(ctx, meal); err != nil {
		t.Fatal(err)
	}

	keys, err := svc.DeleteAccount(ctx, tg, acc.Sub)
	if err != nil {
		t.Fatal(err)
	}
	slices.Sort(keys)
	if len(keys) != 2 {
		t.Fatalf("keys %v", keys)
	}
	if _, err := store.GetUser(ctx, tg); !errors.Is(err, postgres.ErrUserNotFound) {
		t.Fatalf("the Telegram diary is gone: %v", err)
	}
	if _, err := store.AccountBySub(ctx, acc.Sub); !errors.Is(err, postgres.ErrAccountNotFound) {
		t.Fatalf("the account is gone: %v", err)
	}
	deleted, failed := svc.PurgePhotos(ctx, tg, keys)
	fake.mu.Lock()
	got := slices.Clone(fake.deleted)
	fake.mu.Unlock()
	slices.Sort(got)
	if deleted != 2 || failed != 0 || !slices.Equal(got, keys) {
		t.Fatalf("purge: deleted %d failed %d, storage saw %v, want %v", deleted, failed, got, keys)
	}

	// The tokens of the session that deleted the account bring nothing back, GetMe included …
	old := Identity{Sub: acc.Sub, Issuer: "x", Username: "anna", IssuedAt: now.Add(-time.Minute)}
	if _, err := svc.Resolve(ctx, old); !errors.Is(err, ErrAccountDeleted) {
		t.Fatalf("an upload with the old token: %v", err)
	}
	if _, err := svc.ResolveOrCreate(ctx, old); !errors.Is(err, ErrAccountDeleted) {
		t.Fatalf("GetMe with the old token: %v", err)
	}
	old.IssuedAt = now.Truncate(time.Second) // issued in the second of the deletion: counts as older
	if _, err := svc.ResolveOrCreate(ctx, old); !errors.Is(err, ErrAccountDeleted) {
		t.Fatalf("GetMe with a token of the same second: %v", err)
	}
	// … a new login does: a new, empty, pending account.
	fresh := Identity{Sub: acc.Sub, Issuer: "x", Username: "anna", IssuedAt: now.Add(time.Second)}
	again, err := svc.ResolveOrCreate(ctx, fresh)
	if err != nil || !again.Created || again.UserID >= 0 || again.Access != domain.AccessPending {
		t.Fatalf("after deletion: %+v %v", again, err)
	}
	_, _ = store.DeleteUserData(ctx, again.UserID)

	// Without storage the photos stay and are counted as failed.
	svc.objs = nil
	if d, f := svc.PurgePhotos(ctx, 1, []string{"x"}); d != 0 || f != 1 {
		t.Fatalf("no storage: %d %d", d, f)
	}
}

// A retry that races the original call (the app repeats after a network error): every call with the same
// key from the same account succeeds, and the data moves once.
func TestLinkConcurrentRepeats(t *testing.T) {
	svc, store, ctx, now := testService(t, Policy{})
	tg := telegramUser(t, store, ctx, "Гонка")
	acc := resolve(t, svc, ctx, identity())
	meal := domain.MealEntry{TGUserID: acc.UserID, EatenAt: *now, Description: "суп", Source: domain.SourceText,
		Confidence: domain.ConfidenceHigh, Items: []domain.MealItem{{Name: "суп", Grams: 300, Kcal: 150}}}
	meal.SumTotals()
	if _, err := store.InsertMeal(ctx, meal); err != nil {
		t.Fatal(err)
	}
	code, _, err := svc.CreateLinkCode(ctx, tg)
	if err != nil {
		t.Fatal(err)
	}
	var wg sync.WaitGroup
	errs := make(chan error, 4)
	for i := 0; i < 4; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			res, err := svc.LinkTelegram(ctx, acc, code, true)
			if err == nil && res.UserID != tg {
				err = fmt.Errorf("linked to %d", res.UserID)
			}
			errs <- err
		}()
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		if err != nil {
			t.Fatalf("a concurrent repeat failed: %v", err)
		}
	}
	if c, _ := store.UserDataCounts(ctx, tg); c.Meals != 1 {
		t.Fatalf("the meal must be moved exactly once, the Telegram diary has %d", c.Meals)
	}
	// A late repeat that still carries the account as it was before the link (resolved a moment earlier).
	if res, err := svc.LinkTelegram(ctx, acc, code, true); err != nil || res.UserID != tg {
		t.Fatalf("a late repeat with the stale account: %+v %v", res, err)
	}
}

// A blocked account that deletes itself and signs in again is still blocked, the approve role
// notwithstanding: its block outlives the deletion, without the diary, the name or the e-mail.
func TestDeleteBlockedAccount(t *testing.T) {
	svc, store, ctx, now := testService(t, Policy{ApproveRole: "hvatit", AdminRole: "hvatit-admin"})
	id := identity("hvatit")
	acc := resolve(t, svc, ctx, id)
	if acc.Access != domain.AccessApproved {
		t.Fatalf("approved by role: %+v", acc)
	}
	meal := domain.MealEntry{TGUserID: acc.UserID, EatenAt: *now, Description: "торт", Source: domain.SourcePhoto,
		Confidence: domain.ConfidenceHigh, ImageKeys: []string{fmt.Sprintf("meals/%d/cake.jpg", acc.UserID)},
		Items: []domain.MealItem{{Name: "торт", Grams: 120, Kcal: 480}}}
	meal.SumTotals()
	if _, err := store.InsertMeal(ctx, meal); err != nil {
		t.Fatal(err)
	}
	if err := store.SetAccess(ctx, acc.UserID, domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}

	keys, err := svc.DeleteAccount(ctx, acc.UserID, acc.Sub)
	if err != nil || len(keys) != 1 {
		t.Fatalf("delete: %v %v", keys, err)
	}
	if c, _ := store.UserDataCounts(ctx, acc.UserID); !c.Empty() {
		t.Fatalf("the diary must be gone: %+v", c)
	}
	// A new login, with the role: the same, blocked, nameless record — and no new account.
	id.IssuedAt = now.Add(time.Minute)
	for _, f := range []func(context.Context, Identity) (Account, error){svc.ResolveOrCreate, svc.Resolve} {
		again, err := f(ctx, id)
		if err != nil || again.Created || again.UserID != acc.UserID || again.Access != domain.AccessBlocked ||
			again.DisplayName != postgres.DeletedAccountName || again.Email != "" || again.Username != "" {
			t.Fatalf("after deleting a blocked account: %+v %v", again, err)
		}
	}
	// Only an administrator lifts it, as before.
	if err := store.SetAccess(ctx, acc.UserID, domain.AccessApproved); err != nil {
		t.Fatal(err)
	}
	if again, err := svc.Resolve(ctx, id); err != nil || again.Access != domain.AccessApproved {
		t.Fatalf("unblocked: %+v %v", again, err)
	}
}

// Deleting and remaking an account over and over is cut off after recreateLimit deletions a day.
func TestRecreateLimit(t *testing.T) {
	svc, store, ctx, now := testService(t, Policy{})
	id := identity()
	t.Cleanup(func() {
		if row, err := store.AccountBySub(context.Background(), id.Sub); err == nil {
			_, _ = store.DeleteUserData(context.Background(), row.UserID)
		}
	})
	for i := range recreateLimit {
		id.IssuedAt = now.Add(time.Second)
		acc, err := svc.ResolveOrCreate(ctx, id)
		if err != nil || !acc.Created {
			t.Fatalf("account %d: %+v %v", i+1, acc, err)
		}
		if _, err := svc.DeleteAccount(ctx, acc.UserID, id.Sub); err != nil {
			t.Fatal(err)
		}
		*now = now.Add(time.Hour)
	}
	id.IssuedAt = now.Add(time.Second)
	if _, err := svc.ResolveOrCreate(ctx, id); !errors.Is(err, ErrTooManyAccounts) {
		t.Fatalf("one more: %v", err)
	}
	if _, err := store.AccountBySub(ctx, id.Sub); !errors.Is(err, postgres.ErrAccountNotFound) {
		t.Fatalf("nothing may be created: %v", err)
	}
	// A day after the first deletion there is room for one again.
	*now = now.Add(21 * time.Hour)
	id.IssuedAt = now.Add(time.Second)
	if acc, err := svc.ResolveOrCreate(ctx, id); err != nil || !acc.Created {
		t.Fatalf("a day later: %+v %v", acc, err)
	}
}

// Many wrong keys at once from one account: the limit of five holds for all of them together.
func TestLinkRateLimitConcurrent(t *testing.T) {
	svc, store, ctx, now := testService(t, Policy{})
	tg := telegramUser(t, store, ctx, "Залп")
	code, _, err := svc.CreateLinkCode(ctx, tg)
	if err != nil {
		t.Fatal(err)
	}
	acc := resolve(t, svc, ctx, identity())
	const calls = 40
	var wg sync.WaitGroup
	var mu sync.Mutex
	got := map[error]int{}
	for i := range calls {
		wg.Add(1)
		go func() {
			defer wg.Done()
			_, err := svc.LinkTelegram(ctx, acc, fmt.Sprintf("ZZZZ-%04d", i%10000), false)
			mu.Lock()
			got[err]++
			mu.Unlock()
		}()
	}
	wg.Wait()
	if got[ErrLinkCodeInvalid] != linkAttemptsMax || got[ErrLinkLimit] != calls-linkAttemptsMax {
		t.Fatalf("40 wrong keys at once: %v", got)
	}
	// The right key is refused too until the window passes.
	if _, err := svc.LinkTelegram(ctx, acc, code, false); !errors.Is(err, ErrLinkLimit) {
		t.Fatalf("right key at the limit: %v", err)
	}
	*now = now.Add(linkAttemptsWindow + time.Second)
	var nc *NeedsConfirmError
	if _, err := svc.LinkTelegram(ctx, acc, code, false); !errors.As(err, &nc) {
		t.Fatalf("after the window, the preview: %v", err)
	}
	if res, err := svc.LinkTelegram(ctx, acc, code, true); err != nil || res.UserID != tg {
		t.Fatalf("after the window: %+v %v", res, err)
	}
}

// Right keys and refusals for other reasons count nothing: only wrong keys use up the limit.
func TestLinkOnlyWrongKeysCount(t *testing.T) {
	svc, store, ctx, _ := testService(t, Policy{})
	acc := resolve(t, svc, ctx, identity())
	blocked := telegramUser(t, store, ctx, "Стоп")
	code, _, err := svc.CreateLinkCode(ctx, blocked)
	if err != nil {
		t.Fatal(err)
	}
	if err := store.SetAccess(ctx, blocked, domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}
	for i := range linkAttemptsMax + 2 {
		if _, err := svc.LinkTelegram(ctx, acc, code, true); !errors.Is(err, ErrTelegramBlocked) {
			t.Fatalf("attempt %d: %v", i+1, err)
		}
	}
	tg := telegramUser(t, store, ctx, "Ок")
	good, _, err := svc.CreateLinkCode(ctx, tg)
	if err != nil {
		t.Fatal(err)
	}
	if res, err := svc.LinkTelegram(ctx, acc, good, true); err != nil || res.UserID != tg {
		t.Fatalf("a right key after refusals that were no typos: %+v %v", res, err)
	}
}

// Security regression (LinkTelegram merged on the app's automatic preview call): an approved account
// without a single meal but with weighings and steps from Apple Health, an uploaded photo and an open
// draft is not bound to the key's Telegram diary by a call without confirm. The preview names all of it,
// and only confirm = true moves it.
func TestLinkNeverBindsWithoutConfirm(t *testing.T) {
	svc, store, ctx, now := testService(t, Policy{ApproveRole: "hvatit"})
	attacker := telegramUser(t, store, ctx, "Чужой")
	victim := resolve(t, svc, ctx, identity("hvatit"))
	if victim.Access != domain.AccessApproved {
		t.Fatalf("approved by role: %+v", victim)
	}
	for i, kg := range []float64{71.2, 71.0} {
		if _, _, err := store.AddWeight(ctx, victim.UserID, postgres.WeightEntry{
			MeasuredAt: now.Add(-time.Duration(i+1) * 24 * time.Hour), Kg: kg, Source: "apple_health", ExternalID: uniq("hk"),
		}); err != nil {
			t.Fatal(err)
		}
	}
	if err := store.UpsertDailyActivity(ctx, victim.UserID, []postgres.DailyActivity{{Day: *now, Source: "apple_health", Steps: 12345}}); err != nil {
		t.Fatal(err)
	}
	key := fmt.Sprintf("meals/%d/%s.jpg", victim.UserID, uniq("photo"))
	if _, _, err := store.UploadInsert(ctx, postgres.Upload{UserID: victim.UserID, ClientPhotoID: uniq("cp"), SHA256: uniq("sha"),
		ObjectKey: key, Mime: "image/jpeg", Width: 10, Height: 10}); err != nil {
		t.Fatal(err)
	}
	if _, _, err := store.DraftInsert(ctx, postgres.NewDraft{UserID: victim.UserID, Origin: "camera",
		Inputs: []postgres.DraftInput{{Kind: "photos", ImageKeys: []string{key}, At: *now}}, ImageKeys: []string{key}}); err != nil {
		t.Fatal(err)
	}
	code, _, err := svc.CreateLinkCode(ctx, attacker)
	if err != nil {
		t.Fatal(err)
	}

	// The app's preview call as the key is filled in from a link: nothing is bound.
	_, err = svc.LinkTelegram(ctx, victim, code, false)
	var nc *NeedsConfirmError
	if !errors.As(err, &nc) {
		t.Fatalf("a call without confirm must only preview: %v", err)
	}
	p := nc.Preview.App
	if p.Weights != 2 || p.StepDays != 1 || p.Photos != 1 || p.Drafts != 1 || p.Meals != 0 || p.Empty() {
		t.Fatalf("the preview must count everything that would move: %+v", p)
	}
	if row, _ := store.AccountBySub(ctx, victim.Sub); row.UserID != victim.UserID {
		t.Fatalf("the login moved to %d without a confirmation", row.UserID)
	}
	if c, _ := store.UserDataCounts(ctx, attacker); c.Weights != 0 || c.Photos != 0 || c.Drafts != 0 || c.StepDays != 0 {
		t.Fatalf("nothing of the account may reach the Telegram diary: %+v", c)
	}

	// The explicit «Перенести данные» moves it all.
	res, err := svc.LinkTelegram(ctx, victim, code, true)
	if err != nil || res.UserID != attacker || !res.Merged {
		t.Fatalf("confirmed: %+v %v", res, err)
	}
	if c, _ := store.UserDataCounts(ctx, attacker); c.Weights != 2 || c.Photos != 1 || c.Drafts != 1 || c.StepDays != 1 {
		t.Fatalf("after the confirmation: %+v", c)
	}
}
