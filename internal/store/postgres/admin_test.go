package postgres

import (
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// The admin overview is one query with several joins; the counters have to
// be per user and the recency ordering has to hold.
func TestUsersWithUsage(t *testing.T) {
	s, ctx := testStore(t)
	active := seedUser(t, s, ctx)
	idle := seedUser(t, s, ctx)

	meal := func(userID int64, daysAgo int) {
		t.Helper()
		m := domain.MealEntry{
			TGUserID:    userID,
			EatenAt:     time.Now().Add(-time.Duration(daysAgo) * 24 * time.Hour),
			Description: "тест", Source: domain.SourceText, Confidence: domain.ConfidenceMedium,
			Items: []domain.MealItem{{Name: "тест", Grams: 100, Kcal: 100}},
		}
		m.SumTotals()
		if _, err := s.InsertMeal(ctx, m); err != nil {
			t.Fatalf("seed meal: %v", err)
		}
	}
	meal(active, 0)
	meal(active, 1)
	meal(active, 1) // same day twice — one distinct day
	meal(active, 30)
	meal(idle, 20)

	if _, _, err := s.InsertReceipt(ctx, domain.Receipt{
		TGUserID: active, PurchasedAt: time.Now(), Store: "Тест", Total: 10, Source: domain.ReceiptSourceText,
		Items: []domain.ReceiptItem{{RawName: "ХЛЕБ", Name: "Хлеб"}},
	}); err != nil {
		t.Fatalf("seed receipt: %v", err)
	}
	if _, err := s.AddWater(ctx, active, 250); err != nil {
		t.Fatalf("seed water: %v", err)
	}

	rows, err := s.UsersWithUsage(ctx, 500)
	if err != nil {
		t.Fatalf("UsersWithUsage: %v", err)
	}
	byID := make(map[int64]UserUsageRow, len(rows))
	order := make([]int64, 0, len(rows))
	for _, r := range rows {
		byID[r.TGUserID] = r
		order = append(order, r.TGUserID)
	}

	a, ok := byID[active]
	if !ok {
		t.Fatalf("the active user is missing from the overview")
	}
	if a.Meals != 4 || a.MealsWeek != 3 {
		t.Errorf("active: meals=%d week=%d, want 4 and 3 (the 30-day-old one is outside the week)", a.Meals, a.MealsWeek)
	}
	if a.Days != 3 {
		t.Errorf("active: distinct days = %d, want 3 (two entries fall on the same day)", a.Days)
	}
	if a.Receipts != 1 || a.Waters != 1 {
		t.Errorf("active: receipts=%d waters=%d, want 1 and 1", a.Receipts, a.Waters)
	}
	if a.LastMeal == nil || time.Since(*a.LastMeal) > 25*time.Hour {
		t.Errorf("active: last meal = %v, want today", a.LastMeal)
	}

	i := byID[idle]
	if i.Meals != 1 || i.MealsWeek != 0 {
		t.Errorf("idle: meals=%d week=%d, want 1 and 0 — counters leaked between users", i.Meals, i.MealsWeek)
	}
	if i.Receipts != 0 || i.Waters != 0 {
		t.Errorf("idle: receipts=%d waters=%d, want zeroes", i.Receipts, i.Waters)
	}

	// Most recently active first.
	posActive, posIdle := -1, -1
	for pos, id := range order {
		switch id {
		case active:
			posActive = pos
		case idle:
			posIdle = pos
		}
	}
	if posActive > posIdle {
		t.Errorf("ordering: the active user (%d) should come before the idle one (%d)", posActive, posIdle)
	}

	// A brand-new user with no activity still shows up, with empty counters.
	fresh := seedUser(t, s, ctx)
	rows, err = s.UsersWithUsage(ctx, 500)
	if err != nil {
		t.Fatalf("UsersWithUsage: %v", err)
	}
	found := false
	for _, r := range rows {
		if r.TGUserID != fresh {
			continue
		}
		found = true
		if r.Meals != 0 || r.LastMeal != nil || r.TargetsSet {
			t.Errorf("fresh user should be empty: %+v", r)
		}
	}
	if !found {
		t.Error("a user who never logged anything must still be listed")
	}
}

// App accounts are in the overview too: negative ids, marked as app accounts, with their open drafts.
func TestUsersWithUsageAppAccounts(t *testing.T) {
	s, ctx := testStore(t)
	app := appUser(t, s, ctx, domain.AccessPending)
	queued0, processing0, err := s.DraftQueue(ctx)
	if err != nil {
		t.Fatal(err)
	}
	for _, st := range []string{"ready", "needs_answer", "failed", "queued", "queued", "processing", "confirmed"} {
		if _, err := s.pool.Exec(ctx, `INSERT INTO meal_drafts (tg_user_id, origin, status) VALUES ($1, 'auto', $2)`, app.UserID, st); err != nil {
			t.Fatal(err)
		}
	}
	tg := seedUser(t, s, ctx)

	rows, err := s.UsersWithUsage(ctx, 500)
	if err != nil {
		t.Fatal(err)
	}
	byID := map[int64]UserUsageRow{}
	for _, r := range rows {
		byID[r.TGUserID] = r
	}
	a, ok := byID[app.UserID]
	if !ok {
		t.Fatal("the app account is missing from the overview")
	}
	if !a.AppAccount || a.AccountUsername != "anna" || a.AccountName != app.DisplayName || a.OpenDrafts != 3 || a.Access != "pending" {
		t.Errorf("app account row %+v", a)
	}
	if r := byID[tg]; r.AppAccount || r.OpenDrafts != 0 {
		t.Errorf("a Telegram-only user: %+v", r)
	}

	one, err := s.UserUsage(ctx, app.UserID)
	if err != nil || one.TGUserID != app.UserID || one.OpenDrafts != 3 || !one.AppAccount {
		t.Fatalf("UserUsage: %+v %v", one, err)
	}
	if _, err := s.UserUsage(ctx, 1); err != ErrUserNotFound {
		t.Fatalf("UserUsage of nobody: %v", err)
	}

	queued, processing, err := s.DraftQueue(ctx)
	if err != nil || queued-queued0 != 2 || processing-processing0 != 1 {
		t.Fatalf("draft queue %d/%d (before %d/%d): %v", queued, processing, queued0, processing0, err)
	}
}
