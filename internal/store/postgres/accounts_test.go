package postgres

import (
	"context"
	"crypto/sha256"
	"errors"
	"fmt"
	"slices"
	"sort"
	"sync"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// uniq makes test identifiers that do not collide between runs on the same database.
func uniq(prefix string) string { return fmt.Sprintf("%s-%d", prefix, time.Now().UnixNano()) }

func codeHash(code string) []byte {
	h := sha256.Sum256([]byte(code))
	return h[:]
}

// appUser makes an app-only user with an account and removes it (and its tables without a foreign key)
// when the test ends.
func appUser(t *testing.T, s *Store, ctx context.Context, access domain.Access) AccountRow {
	t.Helper()
	sub := uniq("sub")
	acc, created, err := s.CreateAppAccount(ctx, NewAppAccount{
		Sub: sub, Issuer: "https://keycloak.example/realms/master", Username: "anna", DisplayName: uniq("Анна"),
		Email: "anna@example.org", Access: access,
	})
	if err != nil || !created {
		t.Fatalf("CreateAppAccount: created=%v err=%v", created, err)
	}
	t.Cleanup(func() { cleanupUser(s, acc.UserID) })
	return acc
}

func cleanupUser(s *Store, id int64) {
	ctx := context.Background()
	for _, q := range []string{
		`DELETE FROM water_entries WHERE tg_user_id = $1`,
		`DELETE FROM day_adjustments WHERE tg_user_id = $1`,
		`DELETE FROM sync_tombstones WHERE tg_user_id = $1`,
		`DELETE FROM users WHERE tg_user_id = $1`,
	} {
		_, _ = s.pool.Exec(ctx, q, id)
	}
}

func mustExec(t *testing.T, s *Store, ctx context.Context, q string, args ...any) {
	t.Helper()
	if _, err := s.pool.Exec(ctx, q, args...); err != nil {
		t.Fatalf("%s: %v", q, err)
	}
}

func count(t *testing.T, s *Store, ctx context.Context, q string, args ...any) int {
	t.Helper()
	var n int
	if err := s.pool.QueryRow(ctx, q, args...).Scan(&n); err != nil {
		t.Fatalf("%s: %v", q, err)
	}
	return n
}

func seedMeal(t *testing.T, s *Store, ctx context.Context, userID int64, at time.Time, keys ...string) int64 {
	t.Helper()
	m := domain.MealEntry{
		TGUserID: userID, EatenAt: at, Description: "овсянка", Source: domain.SourcePhoto,
		Confidence: domain.ConfidenceHigh, ImageKeys: keys,
		Items: []domain.MealItem{{Name: "овсянка", Grams: 80, Kcal: 296}},
	}
	m.SumTotals()
	id, err := s.InsertMeal(ctx, m)
	if err != nil {
		t.Fatalf("InsertMeal: %v", err)
	}
	return id
}

func seedReceipt(t *testing.T, s *Store, ctx context.Context, userID int64, total float64, at time.Time, keys ...string) int64 {
	t.Helper()
	id, dup, err := s.InsertReceipt(ctx, domain.Receipt{
		TGUserID: userID, PurchasedAt: at, Store: "Пятёрочка", Total: total, Source: domain.ReceiptSourcePhoto,
		ImageKeys: keys, Items: []domain.ReceiptItem{{RawName: "ХЛЕБ", Name: "Хлеб", Quantity: 1, Price: total}},
	})
	if err != nil || dup {
		t.Fatalf("InsertReceipt: dup=%v err=%v", dup, err)
	}
	return id
}

func TestCreateAppAccount(t *testing.T) {
	s, ctx := testStore(t)
	acc := appUser(t, s, ctx, domain.AccessPending)
	if acc.UserID >= 0 {
		t.Fatalf("an app-only user must have a negative id, got %d", acc.UserID)
	}
	if acc.Access != domain.AccessPending || acc.Username != "anna" || acc.Email != "anna@example.org" ||
		acc.LastSeenAt.IsZero() || !acc.ConsentAt.IsZero() || acc.Timezone == "" {
		t.Fatalf("account %+v", acc)
	}
	u, err := s.GetUser(ctx, acc.UserID)
	if err != nil || u.FirstName != acc.DisplayName || u.Username != "" {
		t.Fatalf("the users row carries the display name only: %+v %v", u, err)
	}
	if got, err := s.AccountByUserID(ctx, acc.UserID); err != nil || got.Sub != acc.Sub {
		t.Fatalf("AccountByUserID: %+v %v", got, err)
	}
	if _, err := s.AccountBySub(ctx, "nobody"); !errors.Is(err, ErrAccountNotFound) {
		t.Fatalf("unknown sub: %v", err)
	}

	// The app fires several calls at once right after the login: one account, one user.
	sub, name := uniq("sub-race"), uniq("Гонка")
	var wg sync.WaitGroup
	type res struct {
		row     AccountRow
		created bool
		err     error
	}
	out := make(chan res, 8)
	for i := 0; i < 8; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			row, created, err := s.CreateAppAccount(ctx, NewAppAccount{Sub: sub, Issuer: "iss", DisplayName: name, Access: domain.AccessPending})
			out <- res{row, created, err}
		}()
	}
	wg.Wait()
	close(out)
	var created int
	var ids []int64
	for r := range out {
		if r.err != nil {
			t.Fatalf("concurrent create: %v", r.err)
		}
		if r.created {
			created++
		}
		ids = append(ids, r.row.UserID)
	}
	t.Cleanup(func() { cleanupUser(s, ids[0]) })
	if created != 1 {
		t.Fatalf("%d calls claim to have created the account, want 1", created)
	}
	for _, id := range ids {
		if id != ids[0] {
			t.Fatalf("calls saw different users: %v", ids)
		}
	}
	if n := count(t, s, ctx, `SELECT COUNT(*) FROM users WHERE first_name = $1`, name); n != 1 {
		t.Fatalf("the losing calls left %d users rows", n-1)
	}
}

func TestEnsureDevAccount(t *testing.T) {
	s, ctx := testStore(t)
	id := -(time.Now().UnixNano()%1_000_000 + 9_000_000_000)
	t.Cleanup(func() { cleanupUser(s, id) })
	acc, err := s.EnsureDevAccount(ctx, id)
	if err != nil {
		t.Fatal(err)
	}
	if acc.UserID != id || acc.Access != domain.AccessApproved || acc.ConsentAt.IsZero() || acc.Sub != fmt.Sprintf("dev:%d", id) {
		t.Fatalf("dev account %+v", acc)
	}
	// What the developer changes afterwards stays.
	if err := s.SetAccess(ctx, id, domain.AccessPending); err != nil {
		t.Fatal(err)
	}
	if err := s.SetConsent(ctx, id, false, time.Now(), "test-ai"); err != nil {
		t.Fatal(err)
	}
	if acc, err = s.EnsureDevAccount(ctx, id); err != nil || acc.Access != domain.AccessPending || !acc.ConsentAt.IsZero() {
		t.Fatalf("second call: %+v %v", acc, err)
	}
}

func TestMeViewAndSettings(t *testing.T) {
	s, ctx := testStore(t)
	acc := appUser(t, s, ctx, domain.AccessApproved)
	for _, st := range []string{"ready", "needs_answer", "failed", "queued", "confirmed", "rejected", "not_food"} {
		mustExec(t, s, ctx, `INSERT INTO meal_drafts (tg_user_id, origin, status) VALUES ($1, 'text', $2)`, acc.UserID, st)
	}
	me, err := s.MeView(ctx, acc.UserID)
	if err != nil {
		t.Fatal(err)
	}
	if me.OpenDrafts != 3 || me.ProfileSet || me.TargetsSet || me.TelegramUsername != "" || me.AutoConfirmHours != 0 {
		t.Fatalf("me %+v", me)
	}

	if err := s.SetProfile(ctx, acc.UserID, domain.Profile{HeightCM: 180, WeightKG: 80, Age: 35, Gender: "m", Goal: "lose", Activity: 1.4},
		domain.DailyTargets{Kcal: 2088, ProteinG: 144, FatG: 63, CarbsG: 237}); err != nil {
		t.Fatal(err)
	}
	at := time.Now().Add(-time.Hour).Truncate(time.Second)
	if err := s.SetConsent(ctx, acc.UserID, true, at, "test-ai"); err != nil {
		t.Fatal(err)
	}
	if err := s.SetConsent(ctx, acc.UserID, true, time.Now(), "test-ai"); err != nil { // again: the first time stays
		t.Fatal(err)
	}
	if err := s.SetAutoConfirmHours(ctx, acc.UserID, 12); err != nil {
		t.Fatal(err)
	}
	if err := s.SetAccountDisplayName(ctx, acc.UserID, "Аня"); err != nil {
		t.Fatal(err)
	}
	me, err = s.MeView(ctx, acc.UserID)
	if err != nil {
		t.Fatal(err)
	}
	if !me.ProfileSet || !me.TargetsSet || !me.ConsentAt.Equal(at) || me.AutoConfirmHours != 12 || me.DisplayName != "Аня" {
		t.Fatalf("after settings: %+v", me)
	}
	if u, _ := s.GetUser(ctx, acc.UserID); u.FirstName != "Аня" {
		t.Fatalf("an app-only user is renamed in users too: %q", u.FirstName)
	}
	if err := s.SetConsent(ctx, acc.UserID, false, time.Now(), "test-ai"); err != nil {
		t.Fatal(err)
	}
	if me, _ = s.MeView(ctx, acc.UserID); !me.ConsentAt.IsZero() {
		t.Fatal("consent withdrawn but still set")
	}
	if err := s.SetConsent(ctx, 123, true, time.Now(), "test-ai"); !errors.Is(err, ErrUserNotFound) {
		t.Fatalf("consent of nobody: %v", err)
	}

	if ok, err := s.TimezoneKnown(ctx, "Europe/Berlin"); err != nil || !ok {
		t.Fatalf("Europe/Berlin: %v %v", ok, err)
	}
	for _, bad := range []string{"Mars/Olympus_Mons", ""} {
		if ok, err := s.TimezoneKnown(ctx, bad); err != nil || ok {
			t.Fatalf("%q: %v %v", bad, ok, err)
		}
	}
}

func TestLinkCodes(t *testing.T) {
	s, ctx := testStore(t)
	tg := seedUser(t, s, ctx)
	now := time.Now()
	if err := s.InsertLinkCode(ctx, 777, codeHash(uniq("x")), now, now.Add(15*time.Minute), 3); !errors.Is(err, ErrUserNotFound) {
		t.Fatalf("a key of a user nobody knows: %v", err)
	}

	// An old key that ended days ago is cleaned up by the next insert.
	old := codeHash(uniq("old"))
	if err := s.InsertLinkCode(ctx, tg, old, now.Add(-72*time.Hour), now.Add(-71*time.Hour), 3); err != nil {
		t.Fatal(err)
	}
	var hashes [][]byte
	for i := 0; i < 4; i++ {
		h := codeHash(uniq(fmt.Sprintf("k%d", i)))
		hashes = append(hashes, h)
		if err := s.InsertLinkCode(ctx, tg, h, now.Add(time.Duration(i)*time.Second), now.Add(15*time.Minute), 3); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := s.LinkCode(ctx, hashes[0]); !errors.Is(err, ErrLinkCodeUnknown) {
		t.Fatalf("the oldest of four live keys must stop working: %v", err)
	}
	for _, h := range hashes[1:] {
		r, err := s.LinkCode(ctx, h)
		if err != nil || r.TGUserID != tg || !r.UsedAt.IsZero() {
			t.Fatalf("live key: %+v %v", r, err)
		}
	}
	if _, err := s.LinkCode(ctx, old); !errors.Is(err, ErrLinkCodeUnknown) {
		t.Fatalf("a key that ended days ago must be gone: %v", err)
	}

	if err := s.MarkLinkCodeUsed(ctx, hashes[1], "sub-x", now); err != nil {
		t.Fatal(err)
	}
	if r, _ := s.LinkCode(ctx, hashes[1]); r.UsedAt.IsZero() || r.UsedBySub != "sub-x" {
		t.Fatalf("used key: %+v", r)
	}

	sub := uniq("attempts")
	t.Cleanup(func() { _, _ = s.pool.Exec(context.Background(), `DELETE FROM link_attempts WHERE sub = $1`, sub) })
	for i := 0; i < 3; i++ {
		at := now.Add(-time.Duration(i) * 5 * time.Minute)
		if ok, err := s.ReserveLinkAttempt(ctx, sub, at, at.Add(-time.Hour), 5); err != nil || !ok {
			t.Fatalf("reserve %d: %v %v", i, ok, err)
		}
	}
	// Two of the three are within the last 7 minutes: a limit of 2 refuses the next one and records nothing.
	if ok, err := s.ReserveLinkAttempt(ctx, sub, now, now.Add(-7*time.Minute), 2); err != nil || ok {
		t.Fatalf("at the limit: %v %v", ok, err)
	}
	if n := count(t, s, ctx, `SELECT COUNT(*) FROM link_attempts WHERE sub = $1`, sub); n != 3 {
		t.Fatalf("a refused attempt must not be recorded: %d rows", n)
	}
	// A released attempt no longer counts.
	if err := s.ReleaseLinkAttempt(ctx, sub, now); err != nil {
		t.Fatal(err)
	}
	if ok, err := s.ReserveLinkAttempt(ctx, sub, now, now.Add(-7*time.Minute), 2); err != nil || !ok {
		t.Fatalf("after a release: %v %v", ok, err)
	}
	// A day later the old ones are forgotten.
	later := now.Add(25 * time.Hour)
	if ok, err := s.ReserveLinkAttempt(ctx, sub, later, later.Add(-10*time.Minute), 5); err != nil || !ok {
		t.Fatalf("a day later: %v %v", ok, err)
	}
	if n := count(t, s, ctx, `SELECT COUNT(*) FROM link_attempts WHERE sub = $1`, sub); n != 1 {
		t.Fatalf("attempts older than a day must be forgotten, %d left", n)
	}

	// A burst at once: exactly the limit gets through, however the calls interleave.
	burst := uniq("burst")
	t.Cleanup(func() { _, _ = s.pool.Exec(context.Background(), `DELETE FROM link_attempts WHERE sub = $1`, burst) })
	var wg sync.WaitGroup
	var mu sync.Mutex
	granted := 0
	for i := 0; i < 30; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			ok, err := s.ReserveLinkAttempt(ctx, burst, now, now.Add(-10*time.Minute), 5)
			if err != nil {
				t.Error(err)
				return
			}
			if ok {
				mu.Lock()
				granted++
				mu.Unlock()
			}
		}()
	}
	wg.Wait()
	if granted != 5 {
		t.Fatalf("30 attempts at once: %d got through, want 5", granted)
	}
	if n := count(t, s, ctx, `SELECT COUNT(*) FROM link_attempts WHERE sub = $1`, burst); n != 5 {
		t.Fatalf("30 attempts at once: %d recorded, want 5", n)
	}
}

// The merge moves data in every table, by the rules of the ADR, and leaves nothing of the app-only user.
func TestMergeUsers(t *testing.T) {
	s, ctx := testStore(t)
	into := seedUser(t, s, ctx)
	t.Cleanup(func() { cleanupUser(s, into) })
	from := appUser(t, s, ctx, domain.AccessPending)
	f := from.UserID
	now := time.Now()
	t0 := now.Add(-48 * time.Hour)

	// The Telegram user: targets but no profile, a meal, a receipt, Health records the app also has.
	if err := s.SetTargets(ctx, into, domain.DailyTargets{Kcal: 2000, ProteinG: 120, FatG: 60, CarbsG: 230}); err != nil {
		t.Fatal(err)
	}
	seedMeal(t, s, ctx, into, t0)
	intoReceipt := seedReceipt(t, s, ctx, into, 512.40, t0)
	mustExec(t, s, ctx, `INSERT INTO water_entries (tg_user_id, ml, drunk_at, source, external_id) VALUES ($1, 300, $2, 'apple_health', 'w1')`, into, t0)
	mustExec(t, s, ctx, `INSERT INTO activity_entries (tg_user_id, done_at, kind, minutes, kcal, credited_kcal, source, external_id)
		VALUES ($1, $2, 'walk', 30, 90, 0, 'apple_health', 'a1')`, into, t0)
	mustExec(t, s, ctx, `INSERT INTO weight_entries (tg_user_id, measured_at, kg, source, external_id) VALUES ($1, $2, 81.5, 'apple_health', 'x1')`, into, t0)
	mustExec(t, s, ctx, `INSERT INTO uploads (tg_user_id, client_photo_id, sha256, object_key, mime) VALUES ($1, 'p2', 's2', 'meals/1/p2.jpg', 'image/jpeg')`, into)
	mustExec(t, s, ctx, `INSERT INTO meal_drafts (tg_user_id, client_group_id, origin, status) VALUES ($1, 'g2', 'auto', 'ready')`, into)
	day := t0.Format("2006-01-02")
	mustExec(t, s, ctx, `INSERT INTO daily_activity (tg_user_id, day, source, steps, active_kcal, updated_at) VALUES ($1, $2, 'apple_health', 3000, 100, $3)`,
		into, day, now.Add(-24*time.Hour))
	mustExec(t, s, ctx, `INSERT INTO day_adjustments (tg_user_id, day, delta_kcal, reason) VALUES ($1, CURRENT_DATE, -100, 'carry:x')`, into)

	// The app-only user: a full profile, other targets, consent, and data in every table.
	if err := s.SetProfile(ctx, f, domain.Profile{HeightCM: 170, WeightKG: 64, Age: 30, Gender: "f", Goal: "maintain", Activity: 1.55},
		domain.DailyTargets{Kcal: 1900, ProteinG: 115, FatG: 57, CarbsG: 230}); err != nil {
		t.Fatal(err)
	}
	if err := s.SetConsent(ctx, f, true, now, "test-ai"); err != nil {
		t.Fatal(err)
	}
	if err := s.SetAutoConfirmHours(ctx, f, 6); err != nil {
		t.Fatal(err)
	}
	mealA := seedMeal(t, s, ctx, f, t0.Add(time.Hour), "meals/-1/a.jpg")
	seedMeal(t, s, ctx, f, t0.Add(2*time.Hour))
	var seqBefore int64
	if err := s.pool.QueryRow(ctx, `SELECT change_seq FROM meal_entries WHERE id = $1`, mealA).Scan(&seqBefore); err != nil {
		t.Fatal(err)
	}
	if _, err := s.AddWaterAt(ctx, f, 250, t0, 0); err != nil {
		t.Fatal(err)
	}
	if _, err := s.AddWaterAt(ctx, f, 200, t0, mealA); err != nil { // came with the meal
		t.Fatal(err)
	}
	mustExec(t, s, ctx, `INSERT INTO water_entries (tg_user_id, ml, drunk_at, source, external_id) VALUES ($1, 300, $2, 'apple_health', 'w1')`, f, t0)
	mustExec(t, s, ctx, `INSERT INTO activity_entries (tg_user_id, done_at, kind, minutes, kcal, credited_kcal, source, external_id)
		VALUES ($1, $2, 'walk', 30, 90, 90, 'apple_health', 'a1')`, f, t0)
	mustExec(t, s, ctx, `INSERT INTO activity_entries (tg_user_id, done_at, kind, minutes, kcal, credited_kcal) VALUES ($1, $2, 'run', 20, 200, 150)`, f, t0)
	dupReceipt := seedReceipt(t, s, ctx, f, 512.40, t0.Add(time.Minute), "meals/-1/r.jpg") // the same receipt, photographed again
	ownReceipt := seedReceipt(t, s, ctx, f, 99.90, t0)
	mustExec(t, s, ctx, `INSERT INTO uploads (tg_user_id, client_photo_id, sha256, object_key, mime) VALUES ($1, 'p1', 's1', 'meals/-1/a.jpg', 'image/jpeg')`, f)
	mustExec(t, s, ctx, `INSERT INTO uploads (tg_user_id, client_photo_id, sha256, object_key, mime) VALUES ($1, 'p2', 's2', 'meals/-1/p2.jpg', 'image/jpeg')`, f)
	mustExec(t, s, ctx, `INSERT INTO meal_drafts (tg_user_id, client_group_id, origin, status, receipt_id) VALUES ($1, 'g1', 'auto', 'receipt', $2)`, f, dupReceipt)
	mustExec(t, s, ctx, `INSERT INTO meal_drafts (tg_user_id, client_group_id, origin, status) VALUES ($1, 'g2', 'auto', 'ready')`, f)
	mustExec(t, s, ctx, `INSERT INTO weight_entries (tg_user_id, measured_at, kg, source, external_id) VALUES ($1, $2, 81.5, 'apple_health', 'x1')`, f, t0)
	mustExec(t, s, ctx, `INSERT INTO weight_entries (tg_user_id, measured_at, kg) VALUES ($1, $2, 64.0)`, f, now)
	mustExec(t, s, ctx, `INSERT INTO daily_activity (tg_user_id, day, source, steps, active_kcal, updated_at) VALUES ($1, $2, 'apple_health', 5000, 200, $3)`,
		f, day, now)
	mustExec(t, s, ctx, `INSERT INTO daily_activity (tg_user_id, day, source, steps, active_kcal) VALUES ($1, $2::date - 1, 'apple_health', 4000, 150)`, f, day)
	mustExec(t, s, ctx, `INSERT INTO devices (installation_id, tg_user_id, platform) VALUES ($1, $2, 'ios')`, uniq("inst"), f)
	mustExec(t, s, ctx, `INSERT INTO day_adjustments (tg_user_id, day, delta_kcal, reason) VALUES ($1, CURRENT_DATE, -300, 'carry:y')`, f)
	mustExec(t, s, ctx, `INSERT INTO sync_tombstones (kind, entity_id, tg_user_id) VALUES ('meal', 424242, $1)`, f)

	hash := codeHash(uniq("merge"))
	if err := s.InsertLinkCode(ctx, into, hash, now, now.Add(15*time.Minute), 3); err != nil {
		t.Fatal(err)
	}

	// Wrong preconditions are refused under the locks.
	if err := s.MergeUsers(ctx, MergeParams{From: f, Into: into, Sub: "someone-else", CodeHash: hash, Now: now}); !errors.Is(err, ErrAccountNotFound) {
		t.Fatalf("another subject: %v", err)
	}
	if err := s.MergeUsers(ctx, MergeParams{From: f, Into: into, Sub: from.Sub, CodeHash: hash, Now: now.Add(time.Hour)}); !errors.Is(err, ErrLinkCodeExpired) {
		t.Fatalf("expired key: %v", err)
	}
	if err := s.MergeUsers(ctx, MergeParams{From: f, Into: into, Sub: from.Sub, CodeHash: codeHash("nope"), Now: now}); !errors.Is(err, ErrLinkCodeUnknown) {
		t.Fatalf("unknown key: %v", err)
	}
	if err := s.MergeUsers(ctx, MergeParams{From: into, Into: f, Sub: from.Sub, CodeHash: hash, Now: now}); err == nil {
		t.Fatal("the direction is app-only into Telegram, never the other way")
	}

	if err := s.MergeUsers(ctx, MergeParams{From: f, Into: into, Sub: from.Sub, CodeHash: hash, Now: now}); err != nil {
		t.Fatalf("MergeUsers: %v", err)
	}

	// Nothing is left of the app-only user, in any table.
	tables, err := ownerTables(ctx, s.pool)
	if err != nil {
		t.Fatal(err)
	}
	for _, tbl := range tables {
		if n := count(t, s, ctx, `SELECT COUNT(*) FROM `+tbl+` WHERE tg_user_id = $1`, f); n != 0 {
			t.Errorf("%s still has %d rows of the app-only user", tbl, n)
		}
	}
	acc, err := s.AccountBySub(ctx, from.Sub)
	if err != nil || acc.UserID != into {
		t.Fatalf("the account points at the Telegram user: %+v %v", acc, err)
	}
	if r, _ := s.LinkCode(ctx, hash); r.UsedAt.IsZero() || r.UsedBySub != from.Sub {
		t.Fatalf("the key is used: %+v", r)
	}

	check := func(what string, got, want int) {
		t.Helper()
		if got != want {
			t.Errorf("%s: %d, want %d", what, got, want)
		}
	}
	check("meals", count(t, s, ctx, `SELECT COUNT(*) FROM meal_entries WHERE tg_user_id = $1`, into), 3)
	var seqAfter int64
	if err := s.pool.QueryRow(ctx, `SELECT change_seq FROM meal_entries WHERE id = $1`, mealA).Scan(&seqAfter); err != nil || seqAfter <= seqBefore {
		t.Errorf("a moved meal is a change for the Health sync: seq %d → %d (%v)", seqBefore, seqAfter, err)
	}
	check("water (Telegram's w1, the app's glass and the meal's)", count(t, s, ctx, `SELECT COUNT(*) FROM water_entries WHERE tg_user_id = $1`, into), 3)
	check("water w1 once", count(t, s, ctx, `SELECT COUNT(*) FROM water_entries WHERE tg_user_id = $1 AND external_id = 'w1'`, into), 1)
	check("activities", count(t, s, ctx, `SELECT COUNT(*) FROM activity_entries WHERE tg_user_id = $1`, into), 2)
	check("moved workouts are credited anew", count(t, s, ctx, `SELECT COUNT(*) FROM activity_entries WHERE tg_user_id = $1 AND kind = 'run' AND credited_kcal = 0`, into), 1)
	check("receipts", count(t, s, ctx, `SELECT COUNT(*) FROM receipts WHERE tg_user_id = $1`, into), 2)
	check("the duplicate receipt is gone", count(t, s, ctx, `SELECT COUNT(*) FROM receipts WHERE id = $1`, dupReceipt), 0)
	check("receipt items follow (denormalised id)", count(t, s, ctx, `SELECT COUNT(*) FROM receipt_items WHERE receipt_id = $1 AND tg_user_id = $2`, ownReceipt, into), 1)
	check("the receipt draft points at the Telegram copy", count(t, s, ctx, `SELECT COUNT(*) FROM meal_drafts WHERE tg_user_id = $1 AND client_group_id = 'g1' AND receipt_id = $2`, into, intoReceipt), 1)
	check("drafts", count(t, s, ctx, `SELECT COUNT(*) FROM meal_drafts WHERE tg_user_id = $1`, into), 3)
	check("a colliding group id is dropped, the draft kept", count(t, s, ctx, `SELECT COUNT(*) FROM meal_drafts WHERE tg_user_id = $1 AND client_group_id IS NULL`, into), 1)
	check("uploads (p1 moved, the app's p2 lost to Telegram's)", count(t, s, ctx, `SELECT COUNT(*) FROM uploads WHERE tg_user_id = $1`, into), 2)
	check("weights", count(t, s, ctx, `SELECT COUNT(*) FROM weight_entries WHERE tg_user_id = $1`, into), 2)
	check("daily activity", count(t, s, ctx, `SELECT COUNT(*) FROM daily_activity WHERE tg_user_id = $1`, into), 2)
	check("the newer steps report wins", count(t, s, ctx, `SELECT COUNT(*) FROM daily_activity WHERE tg_user_id = $1 AND day = $2 AND steps = 5000`, into, day), 1)
	check("devices", count(t, s, ctx, `SELECT COUNT(*) FROM devices WHERE tg_user_id = $1`, into), 1)
	check("the app's bank is discarded, Telegram's kept", count(t, s, ctx, `SELECT COUNT(*) FROM day_adjustments WHERE tg_user_id = $1`, into), 1)
	check("tombstones follow", count(t, s, ctx, `SELECT COUNT(*) FROM sync_tombstones WHERE tg_user_id = $1 AND entity_id = 424242`, into), 1)
	check("a dropped duplicate is a tombstone for the Health sync", count(t, s, ctx, `SELECT COUNT(*) FROM sync_tombstones WHERE tg_user_id = $1 AND kind = 'water'`, into), 1)

	u, err := s.GetUser(ctx, into)
	if err != nil {
		t.Fatal(err)
	}
	if u.Targets.Kcal != 2000 || u.Profile.HeightCM != 170 || u.Profile.Goal != "maintain" {
		t.Errorf("profile rule: Telegram's targets stay (got %d), the app's profile fills the gap (got %+v)", u.Targets.Kcal, u.Profile)
	}
	me, err := s.MeView(ctx, into)
	if err != nil || me.ConsentAt.IsZero() || me.AutoConfirmHours != 6 {
		t.Errorf("consent and automatic mode come from the app: %+v %v", me, err)
	}
	if _, err := s.GetUser(ctx, f); !errors.Is(err, ErrUserNotFound) {
		t.Errorf("the app-only user is deleted: %v", err)
	}

	// The key is single-use; and a Telegram user with an account cannot take a second one.
	other := appUser(t, s, ctx, domain.AccessPending)
	if err := s.MergeUsers(ctx, MergeParams{From: other.UserID, Into: into, Sub: other.Sub, CodeHash: hash, Now: now}); !errors.Is(err, ErrLinkCodeUsed) {
		t.Fatalf("a used key: %v", err)
	}
	hash2 := codeHash(uniq("merge2"))
	if err := s.InsertLinkCode(ctx, into, hash2, now, now.Add(15*time.Minute), 3); err != nil {
		t.Fatal(err)
	}
	if err := s.MergeUsers(ctx, MergeParams{From: other.UserID, Into: into, Sub: other.Sub, CodeHash: hash2, Now: now}); !errors.Is(err, ErrAccountLinked) {
		t.Fatalf("the Telegram user is linked already: %v", err)
	}
}

func TestMergeRefusesBlockedTelegramUser(t *testing.T) {
	s, ctx := testStore(t)
	into := seedUser(t, s, ctx)
	from := appUser(t, s, ctx, domain.AccessPending)
	now := time.Now()
	hash := codeHash(uniq("blocked"))
	if err := s.InsertLinkCode(ctx, into, hash, now, now.Add(15*time.Minute), 3); err != nil {
		t.Fatal(err)
	}
	if err := s.SetAccess(ctx, into, domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}
	if err := s.MergeUsers(ctx, MergeParams{From: from.UserID, Into: into, Sub: from.Sub, CodeHash: hash, Now: now}); !errors.Is(err, ErrTelegramBlocked) {
		t.Fatalf("blocked Telegram user: %v", err)
	}
	if acc, _ := s.AccountBySub(ctx, from.Sub); acc.UserID != from.UserID {
		t.Fatal("a refused merge must change nothing")
	}
}

// Deleting an account removes the user from every table and hands back the photos nobody else refers to.
func TestDeleteUserData(t *testing.T) {
	s, ctx := testStore(t)
	other := seedUser(t, s, ctx)
	victim := appUser(t, s, ctx, domain.AccessApproved)
	v := victim.UserID
	now := time.Now()

	meal := seedMeal(t, s, ctx, v, now, "meals/v/meal.jpg", "shared/one.jpg")
	if err := s.AppendThreadTurn(ctx, meal, "user", "фото", []string{"meals/v/thread.jpg"}); err != nil {
		t.Fatal(err)
	}
	if _, err := s.AddWaterAt(ctx, v, 250, now, 0); err != nil {
		t.Fatal(err)
	}
	if _, err := s.AddWaterAt(ctx, v, 150, now, meal); err != nil {
		t.Fatal(err)
	}
	seedReceipt(t, s, ctx, v, 42, now, "meals/v/receipt.jpg")
	mustExec(t, s, ctx, `INSERT INTO uploads (tg_user_id, client_photo_id, sha256, object_key, mime) VALUES ($1, 'p1', 's', 'meals/v/upload.jpg', 'image/jpeg')`, v)
	mustExec(t, s, ctx, `INSERT INTO meal_drafts (tg_user_id, origin, status, image_keys) VALUES ($1, 'auto', 'ready', '["meals/v/draft.jpg"]')`, v)
	mustExec(t, s, ctx, `INSERT INTO activity_entries (tg_user_id, kind, minutes, kcal) VALUES ($1, 'walk', 30, 90)`, v)
	mustExec(t, s, ctx, `INSERT INTO day_adjustments (tg_user_id, day, delta_kcal, reason) VALUES ($1, CURRENT_DATE, -100, 'carry:z')`, v)
	mustExec(t, s, ctx, `INSERT INTO weight_entries (tg_user_id, measured_at, kg) VALUES ($1, $2, 70)`, v, now)
	mustExec(t, s, ctx, `INSERT INTO daily_activity (tg_user_id, day, source, steps) VALUES ($1, CURRENT_DATE, 'health_connect', 9000)`, v)
	mustExec(t, s, ctx, `INSERT INTO devices (installation_id, tg_user_id, platform) VALUES ($1, $2, 'android')`, uniq("inst"), v)
	mustExec(t, s, ctx, `INSERT INTO link_codes (code_hash, tg_user_id, expires_at) VALUES ($1, $2, $3)`, codeHash(uniq("v")), v, now.Add(time.Minute))
	mustExec(t, s, ctx, `INSERT INTO link_attempts (sub, at) VALUES ($1, NOW())`, victim.Sub)
	mustExec(t, s, ctx, `INSERT INTO meal_bot_messages (chat_id, bot_message_id, meal_id, tg_user_id) VALUES (1, $1, $2, $3)`, now.UnixNano()%1_000_000_000, meal, v)
	ann, err := s.InsertAnnouncement(ctx, "Привет", v)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _, _ = s.pool.Exec(context.Background(), `DELETE FROM announcements WHERE id = $1`, ann.ID) })
	// Another user's row refers to one of the photos: it must survive the deletion.
	mustExec(t, s, ctx, `INSERT INTO uploads (tg_user_id, client_photo_id, sha256, object_key, mime) VALUES ($1, 'shared', 's', 'shared/one.jpg', 'image/jpeg')`, other)

	keys, err := s.DeleteUserData(ctx, v)
	if err != nil {
		t.Fatalf("DeleteUserData: %v", err)
	}
	want := []string{"meals/v/draft.jpg", "meals/v/meal.jpg", "meals/v/receipt.jpg", "meals/v/thread.jpg", "meals/v/upload.jpg"}
	sort.Strings(keys)
	if !slices.Equal(keys, want) {
		t.Errorf("photo keys %v, want %v (the shared one stays)", keys, want)
	}

	tables, err := ownerTables(ctx, s.pool)
	if err != nil {
		t.Fatal(err)
	}
	for _, tbl := range tables {
		if n := count(t, s, ctx, `SELECT COUNT(*) FROM `+tbl+` WHERE tg_user_id = $1`, v); n != 0 {
			t.Errorf("%s still has %d rows of the deleted user", tbl, n)
		}
	}
	if n := count(t, s, ctx, `SELECT COUNT(*) FROM meal_threads WHERE meal_id = $1`, meal); n != 0 {
		t.Errorf("meal threads left: %d", n)
	}
	if n := count(t, s, ctx, `SELECT COUNT(*) FROM link_attempts WHERE sub = $1`, victim.Sub); n != 0 {
		t.Errorf("link attempts left: %d", n)
	}
	if _, err := s.AccountBySub(ctx, victim.Sub); !errors.Is(err, ErrAccountNotFound) {
		t.Errorf("account left: %v", err)
	}
	if n := count(t, s, ctx, `SELECT COUNT(*) FROM announcements WHERE id = $1 AND created_by IS NULL`, ann.ID); n != 1 {
		t.Error("the announcement stays, without its author")
	}
	if n := count(t, s, ctx, `SELECT COUNT(*) FROM uploads WHERE tg_user_id = $1`, other); n != 1 {
		t.Error("the other user's data was touched")
	}
	if _, err := s.DeleteUserData(ctx, v); !errors.Is(err, ErrUserNotFound) {
		t.Errorf("a second delete: %v", err)
	}
}

// A person's own deletion of a blocked account removes the diary, names and e-mail, but keeps the block:
// the user id and the Keycloak subject stay as a bare blocked record. Any other account goes entirely.
func TestDeleteAccountDataKeepsTheBlock(t *testing.T) {
	s, ctx := testStore(t)
	now := time.Now()

	blocked := appUser(t, s, ctx, domain.AccessBlocked)
	b := blocked.UserID
	seedMeal(t, s, ctx, b, now, "meals/b/meal.jpg")
	mustExec(t, s, ctx, `INSERT INTO devices (installation_id, tg_user_id, platform) VALUES ($1, $2, 'ios')`, uniq("inst"), b)
	mustExec(t, s, ctx, `INSERT INTO link_attempts (sub, at) VALUES ($1, NOW())`, blocked.Sub)
	mustExec(t, s, ctx, `UPDATE users SET username = 'anna_tg', ai_consent_at = NOW(), auto_confirm_hours = 12, height_cm = 170,
		weight_kg = 60, age = 30, gender = 'f', goal = 'maintain', activity = 1.4, daily_kcal = 1900, timezone = 'Europe/Berlin'
		WHERE tg_user_id = $1`, b)

	d, err := s.DeleteAccountData(ctx, b, blocked.Sub)
	if err != nil {
		t.Fatalf("DeleteAccountData: %v", err)
	}
	if !d.KeptBlock || !slices.Equal(d.Keys, []string{"meals/b/meal.jpg"}) {
		t.Fatalf("deletion %+v", d)
	}
	acc, err := s.AccountBySub(ctx, blocked.Sub)
	if err != nil {
		t.Fatalf("the blocked login must stay known: %v", err)
	}
	if acc.UserID != b || acc.Access != domain.AccessBlocked || acc.Issuer != blocked.Issuer ||
		acc.DisplayName != DeletedAccountName || acc.Username != "" || acc.Email != "" || !acc.ConsentAt.IsZero() || !acc.LastSeenAt.IsZero() {
		t.Fatalf("the record of the block: %+v", acc)
	}
	u, err := s.GetUser(ctx, b)
	if err != nil {
		t.Fatal(err)
	}
	if u.Access != domain.AccessBlocked || u.FirstName != DeletedAccountName || u.Username != "" || u.Profile.IsSet() ||
		u.Targets.IsSet() || u.Timezone != "Europe/Moscow" {
		t.Fatalf("every other column of the user is back at its default: %+v", u)
	}
	if n := count(t, s, ctx, `SELECT COUNT(*) FROM users WHERE tg_user_id = $1 AND (ai_consent_at IS NOT NULL OR auto_confirm_hours <> 0)`, b); n != 0 {
		t.Fatal("consent and the automatic mode must go")
	}
	tables, err := ownerTables(ctx, s.pool)
	if err != nil {
		t.Fatal(err)
	}
	for _, tbl := range tables {
		if tbl == "users" || tbl == "accounts" {
			continue
		}
		if n := count(t, s, ctx, `SELECT COUNT(*) FROM `+tbl+` WHERE tg_user_id = $1`, b); n != 0 {
			t.Errorf("%s still has %d rows of the deleted user", tbl, n)
		}
	}
	if n := count(t, s, ctx, `SELECT COUNT(*) FROM link_attempts WHERE sub = $1`, blocked.Sub); n != 0 {
		t.Errorf("link attempts left: %d", n)
	}
	// Deleting it again is harmless: the record stays.
	if d, err := s.DeleteAccountData(ctx, b, blocked.Sub); err != nil || !d.KeptBlock || len(d.Keys) != 0 {
		t.Fatalf("a repeated deletion: %+v %v", d, err)
	}
	if acc, err := s.AccountBySub(ctx, blocked.Sub); err != nil || acc.Access != domain.AccessBlocked {
		t.Fatalf("after the repeat: %+v %v", acc, err)
	}

	// An administrator lifts the block later: the record is an ordinary, empty account again.
	if err := s.SetAccess(ctx, b, domain.AccessApproved); err != nil {
		t.Fatal(err)
	}
	if d, err := s.DeleteAccountData(ctx, b, blocked.Sub); err != nil || d.KeptBlock {
		t.Fatalf("an unblocked account goes entirely: %+v %v", d, err)
	}
	if _, err := s.AccountBySub(ctx, blocked.Sub); !errors.Is(err, ErrAccountNotFound) {
		t.Fatalf("account left: %v", err)
	}

	// A pending account goes entirely too.
	pending := appUser(t, s, ctx, domain.AccessPending)
	if d, err := s.DeleteAccountData(ctx, pending.UserID, pending.Sub); err != nil || d.KeptBlock {
		t.Fatalf("pending: %+v %v", d, err)
	}
	if _, err := s.GetUser(ctx, pending.UserID); !errors.Is(err, ErrUserNotFound) {
		t.Fatalf("pending user left: %v", err)
	}

	// DeleteUserData never keeps anything, a block included.
	gone := appUser(t, s, ctx, domain.AccessBlocked)
	if _, err := s.DeleteUserData(ctx, gone.UserID); err != nil {
		t.Fatal(err)
	}
	if _, err := s.AccountBySub(ctx, gone.Sub); !errors.Is(err, ErrAccountNotFound) {
		t.Fatalf("DeleteUserData left the account: %v", err)
	}
}

// Every table that belongs to a user must be known to the merge and the deletion: a new one fails here
// until it is listed in mergedTables (it is moved and deleted generically meanwhile).
func TestOwnerTablesKnown(t *testing.T) {
	s, ctx := testStore(t)
	tables, err := ownerTables(ctx, s.pool)
	if err != nil {
		t.Fatal(err)
	}
	for _, tbl := range tables {
		if !slices.Contains(mergedTables, tbl) {
			t.Errorf("table %s has a tg_user_id column but MergeUsers/DeleteUserData do not know it", tbl)
		}
	}
	for _, tbl := range mergedTables {
		if !slices.Contains(tables, tbl) {
			t.Errorf("mergedTables lists %s, which has no tg_user_id column", tbl)
		}
	}
}

// Security regression (a DeleteAccount that raced the person's own LinkTelegram answered OK and deleted
// nothing): the deletion was asked for the app-only user, but the login was merged into a Telegram user
// meanwhile. It must say so (ErrAccountMoved) and touch nothing; only a login that is really gone is a
// harmless repeat (ErrUserNotFound).
func TestDeleteAccountDataAfterAMerge(t *testing.T) {
	s, ctx := testStore(t)
	into := seedUser(t, s, ctx)
	t.Cleanup(func() { cleanupUser(s, into) })
	from := appUser(t, s, ctx, domain.AccessPending)
	now := time.Now()
	seedMeal(t, s, ctx, into, now.Add(-time.Hour))
	hash := codeHash(uniq("race"))
	if err := s.InsertLinkCode(ctx, into, hash, now, now.Add(15*time.Minute), 3); err != nil {
		t.Fatal(err)
	}
	if err := s.MergeUsers(ctx, MergeParams{From: from.UserID, Into: into, Sub: from.Sub, CodeHash: hash, Now: now}); err != nil {
		t.Fatal(err)
	}

	// The deletion the gate resolved a moment before the merge committed.
	if _, err := s.DeleteAccountData(ctx, from.UserID, from.Sub); !errors.Is(err, ErrAccountMoved) {
		t.Fatalf("a deletion after the merge: %v, want ErrAccountMoved", err)
	}
	if acc, err := s.AccountBySub(ctx, from.Sub); err != nil || acc.UserID != into {
		t.Fatalf("the login must stay linked: %+v %v", acc, err)
	}
	if c, err := s.UserDataCounts(ctx, into); err != nil || c.Meals != 1 {
		t.Fatalf("the Telegram diary must stay: %+v %v", c, err)
	}

	// Asked again for the user the login belongs to now, the deletion goes through; a repeat after that
	// is the harmless ErrUserNotFound.
	if _, err := s.DeleteAccountData(ctx, into, from.Sub); err != nil {
		t.Fatalf("the deletion asked again: %v", err)
	}
	if _, err := s.DeleteAccountData(ctx, into, from.Sub); !errors.Is(err, ErrUserNotFound) {
		t.Fatalf("a repeat: %v", err)
	}
	if _, err := s.AccountBySub(ctx, from.Sub); !errors.Is(err, ErrAccountNotFound) {
		t.Fatalf("the login must be gone: %v", err)
	}
}
