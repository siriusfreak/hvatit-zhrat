package postgres

import (
	"errors"
	"testing"
	"time"
)

var appToday = civil(2026, 12, 26)

func netOn(t *testing.T, s *Store, userID int64, day time.Time) int {
	t.Helper()
	n, err := s.AdjustmentOn(t.Context(), userID, day)
	if err != nil {
		t.Fatal(err)
	}
	return n
}

// A carry-over is written once: the second apply of the same day is refused, whatever the timing.
func TestApplyCarry(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Moscow")
	rows := []DayDelta{{appToday, -334}, {appToday.AddDate(0, 0, 1), -333}, {appToday.AddDate(0, 0, 2), -333}, {appToday.AddDate(0, 0, 3), 0}}
	if err := s.ApplyCarry(ctx, userID, "carry:2026-12-25", rows); err != nil {
		t.Fatal(err)
	}
	if err := s.ApplyCarry(ctx, userID, "carry:2026-12-25", rows); !errors.Is(err, ErrAlreadyCarried) {
		t.Fatalf("second apply: %v", err)
	}
	if ok, _ := s.AdjustmentReasonExists(ctx, userID, "carry:2026-12-25"); !ok {
		t.Error("the bot must see the carry as done too")
	}
	adj, err := s.AdjustmentsFrom(ctx, userID, appToday, 14)
	if err != nil || len(adj) != 3 || adj[0].DeltaKcal != -334 || adj[2].DeltaKcal != -333 {
		t.Fatalf("adjustments %+v %v", adj, err)
	}
	// Explicit today: from tomorrow on, today's row is behind.
	if later, _ := s.AdjustmentsFrom(ctx, userID, appToday.AddDate(0, 0, 1), 14); len(later) != 2 {
		t.Errorf("from tomorrow: %+v", later)
	}
	total, days, furthest, err := s.BankBalance(ctx, userID, appToday)
	if err != nil || total != -1000 || days != 3 || !furthest.Equal(appToday.AddDate(0, 0, 2)) {
		t.Errorf("balance %d over %d days to %v (%v)", total, days, furthest, err)
	}
	if err := s.ApplyCarry(ctx, -999999999, "carry:x", rows); !errors.Is(err, ErrUserNotFound) {
		t.Errorf("unknown user: %v", err)
	}
}

// A logged workout pays the nearest debt first, never more than a day owes and never into a surplus;
// deleting it gives exactly that back.
func TestRecordActivityRepaysAndDeleteGivesBack(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Moscow")
	other := seedAppUser(t, s, ctx, "Europe/Moscow")
	if err := s.ApplyCarry(ctx, userID, "carry:2026-12-25", []DayDelta{{appToday, -300}, {appToday.AddDate(0, 0, 1), -200}}); err != nil {
		t.Fatal(err)
	}
	repay := &Repay{Today: appToday, Horizon: 14}

	walk, inserted, err := s.RecordActivity(ctx, userID, ActivityEntry{DoneAt: time.Now(), Kind: "walk", Title: "Ходьба (5 км/ч)", Minutes: 60, Kcal: 400, Km: 5}, repay)
	if err != nil || !inserted || walk.CreditedKcal != 400 || walk.Source != "manual" || walk.Km != 5 {
		t.Fatalf("walk %+v %v", walk, err)
	}
	if netOn(t, s, userID, appToday) != 0 || netOn(t, s, userID, appToday.AddDate(0, 0, 1)) != -100 {
		t.Errorf("today repaid in full, tomorrow by 100")
	}
	run, _, err := s.RecordActivity(ctx, userID, ActivityEntry{DoneAt: time.Now(), Kind: "run", Minutes: 30, Kcal: 500}, repay)
	if err != nil || run.CreditedKcal != 100 {
		t.Fatalf("a bigger workout pays the rest and no more: %+v %v", run, err)
	}
	if adj, _ := s.AdjustmentsFrom(ctx, userID, appToday, 14); len(adj) != 0 {
		t.Errorf("no surplus may appear: %+v", adj)
	}

	// Without a debt, or without repay, it is the journal only.
	free, _, err := s.RecordActivity(ctx, userID, ActivityEntry{DoneAt: time.Now(), Kind: "bike", Minutes: 20, Kcal: 150}, repay)
	if err != nil || free.CreditedKcal != 0 {
		t.Errorf("nothing owed: %+v %v", free, err)
	}

	// Deleting the walk gives back its 400: today owes 300 again, tomorrow 200 minus the run's 100.
	if _, _, err := s.DeleteActivity(ctx, other, walk.ID); !errors.Is(err, ErrActivityNotFound) {
		t.Errorf("foreign delete: %v", err)
	}
	gone, given, err := s.DeleteActivity(ctx, userID, walk.ID)
	if err != nil || given != 400 || gone.ID != walk.ID {
		t.Fatalf("delete walk: %+v %d %v", gone, given, err)
	}
	if netOn(t, s, userID, appToday) != -300 || netOn(t, s, userID, appToday.AddDate(0, 0, 1)) != -100 {
		t.Errorf("after the give-back: today %d tomorrow %d", netOn(t, s, userID, appToday), netOn(t, s, userID, appToday.AddDate(0, 0, 1)))
	}
	list, err := s.ActivitiesBetween(ctx, userID, time.Now().Add(-time.Hour), time.Now().Add(time.Hour))
	if err != nil || len(list) != 2 {
		t.Errorf("journal %+v %v", list, err)
	}

	// RepayDebtForActivity on its own: tags the rows, grows credited_kcal.
	applied, err := s.RepayDebtForActivity(ctx, userID, free.ID, 150, appToday, 14, "burn:bike:20")
	if err != nil || applied != 150 {
		t.Fatalf("repay for activity: %d %v", applied, err)
	}
	if _, err := s.RepayDebtForActivity(ctx, other, free.ID, 150, appToday, 14, "burn:bike:20"); !errors.Is(err, ErrActivityNotFound) {
		t.Errorf("foreign activity: %v", err)
	}
	_, given, err = s.DeleteActivity(ctx, userID, free.ID)
	if err != nil || given != 150 || netOn(t, s, userID, appToday) != -300 {
		t.Errorf("give-back of a later repayment: %d %v", given, err)
	}
}

// Imports from a health store are idempotent by (source, external id): the second time nothing is
// recorded and nothing is repaid twice.
func TestRecordActivityIdempotent(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Berlin")
	if err := s.ApplyCarry(ctx, userID, "carry:2026-12-25", []DayDelta{{appToday, -500}}); err != nil {
		t.Fatal(err)
	}
	w := ActivityEntry{DoneAt: time.Now().Add(-time.Hour), Kind: "run", Title: "Бег", Minutes: 30, Kcal: 266,
		Source: "apple_health", ExternalID: "HK-1"}
	first, inserted, err := s.RecordActivity(ctx, userID, w, &Repay{Today: appToday, Horizon: 14})
	if err != nil || !inserted || first.CreditedKcal != 266 {
		t.Fatalf("first import %+v %v", first, err)
	}
	again, inserted, err := s.RecordActivity(ctx, userID, w, &Repay{Today: appToday, Horizon: 14})
	if err != nil || inserted || again.ID != first.ID || again.CreditedKcal != 266 {
		t.Fatalf("second import %+v %v", again, err)
	}
	if n := netOn(t, s, userID, appToday); n != -234 {
		t.Errorf("repaid once: today %d, want −234", n)
	}
	// The same id from another store is another workout.
	w.Source = "health_connect"
	if _, inserted, err := s.RecordActivity(ctx, userID, w, nil); err != nil || !inserted {
		t.Errorf("other source: %v %v", inserted, err)
	}
}

// A deleted import stays deleted: the next sync re-reads the store, and the same record is a duplicate
// that neither comes back nor repays the debt again. A workout typed in leaves nothing behind.
func TestDeletedImportStaysDeleted(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Berlin")
	if err := s.ApplyCarry(ctx, userID, "carry:2026-12-25", []DayDelta{{appToday, -400}}); err != nil {
		t.Fatal(err)
	}
	repay := &Repay{Today: appToday, Horizon: 14}
	doneAt := time.Now().Add(-2 * time.Hour)
	run := ActivityEntry{DoneAt: doneAt, Kind: "run", Title: "Бег", Minutes: 30, Kcal: 255, Source: "apple_health", ExternalID: "HK-RUN-1", Km: 5}
	first, inserted, err := s.RecordActivity(ctx, userID, run, repay)
	if err != nil || !inserted || first.CreditedKcal != 255 || netOn(t, s, userID, appToday) != -145 {
		t.Fatalf("import %+v %v", first, err)
	}
	gone, given, err := s.DeleteActivity(ctx, userID, first.ID)
	if err != nil || given != 255 || gone.ExternalID != "HK-RUN-1" || netOn(t, s, userID, appToday) != -400 {
		t.Fatalf("delete %+v %d %v", gone, given, err)
	}

	again, inserted, err := s.RecordActivity(ctx, userID, run, repay)
	if err != nil || inserted || again.ID != first.ID || !again.Deleted() || again.Kcal != 0 || again.CreditedKcal != 0 {
		t.Fatalf("re-import of a deleted workout %+v %v %v", again, inserted, err)
	}
	if n := netOn(t, s, userID, appToday); n != -400 {
		t.Errorf("the re-import repaid: today %d, want −400", n)
	}
	from, to := doneAt.Add(-time.Hour), doneAt.Add(time.Hour)
	if list, err := s.ActivitiesBetween(ctx, userID, from, to); err != nil || len(list) != 0 {
		t.Errorf("a deleted workout is listed: %+v %v", list, err)
	}
	day := civil(doneAt.Year(), doneAt.Month(), doneAt.Day())
	if totals, err := s.DailyTotalsRange(ctx, userID, "Europe/Berlin", day.AddDate(0, 0, -1), day.AddDate(0, 0, 1)); err != nil ||
		totals[0].BurnKcal+totals[1].BurnKcal+totals[2].BurnKcal != 0 {
		t.Errorf("a deleted workout burns: %+v %v", totals, err)
	}
	if paid, err := s.CreditPendingActivityOn(ctx, userID, appToday, from, 14); err != nil || len(paid) != 0 {
		t.Errorf("a deleted workout is credited: %+v %v", paid, err)
	}
	if _, err := s.RepayDebtForActivity(ctx, userID, first.ID, 100, appToday, 14, "burn:run:30"); !errors.Is(err, ErrActivityNotFound) {
		t.Errorf("repay with a deleted workout: %v", err)
	}
	if _, _, err := s.DeleteActivity(ctx, userID, first.ID); !errors.Is(err, ErrActivityNotFound) {
		t.Errorf("second delete: %v", err)
	}
	if _, _, err := s.RecordActivity(ctx, userID, ActivityEntry{Kind: DeletedActivityKind, Minutes: 1, Kcal: 1}, nil); err == nil {
		t.Error("a workout of the tombstone's kind was recorded")
	}

	// Typed in: deleted outright.
	walk, _, err := s.RecordActivity(ctx, userID, ActivityEntry{DoneAt: doneAt, Kind: "walk", Minutes: 20, Kcal: 80}, repay)
	if err != nil {
		t.Fatal(err)
	}
	if _, _, err := s.DeleteActivity(ctx, userID, walk.ID); err != nil {
		t.Fatal(err)
	}
	var rows int
	if err := s.pool.QueryRow(ctx, `SELECT COUNT(*) FROM activity_entries WHERE id = $1`, walk.ID).Scan(&rows); err != nil || rows != 0 {
		t.Errorf("a typed-in workout left %d rows (%v)", rows, err)
	}
}

// Workouts credited later by CreditPendingActivity carry their id now, and the bot's own workouts
// (RepayDebt, then LogActivity) are given back by their reason and moment.
func TestDeleteActivityGivesBackBotCredits(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Moscow")

	// The morning workout, then the carry that creates a debt, then the bank reads it.
	early, _, err := s.RecordActivity(ctx, userID, ActivityEntry{DoneAt: time.Now().Add(-time.Hour), Kind: "strength", Minutes: 46, Kcal: 249}, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := s.ApplyCarry(ctx, userID, "carry:2026-12-25", []DayDelta{{appToday, -140}, {appToday.AddDate(0, 0, 1), -139}}); err != nil {
		t.Fatal(err)
	}
	paid, err := s.CreditPendingActivityOn(ctx, userID, appToday, time.Now().Add(-30*time.Hour), 14)
	if err != nil || len(paid) != 1 || paid[0].CreditedKcal != 249 || paid[0].ID != early.ID {
		t.Fatalf("pending credit %+v %v", paid, err)
	}
	_, given, err := s.DeleteActivity(ctx, userID, early.ID)
	if err != nil || given != 249 || netOn(t, s, userID, appToday) != -140 || netOn(t, s, userID, appToday.AddDate(0, 0, 1)) != -139 {
		t.Errorf("give-back of a pending credit: %d %v", given, err)
	}

	// The bot's order: RepayDebt rows first, the journal entry a moment later, nothing linking them.
	botToday := time.Now().In(zone(t, "Europe/Moscow"))
	if err := s.AddDayAdjustment(ctx, userID, 0, -300, "carry:bot"); err != nil {
		t.Fatal(err)
	}
	applied, err := s.RepayDebt(ctx, userID, 200, 14, "burn:walk:60")
	if err != nil || applied != 200 {
		t.Fatal(err)
	}
	if err := s.LogActivity(ctx, userID, ActivityEntry{Kind: "walk", Title: "Ходьба", Minutes: 60, Kcal: 200, CreditedKcal: 200}); err != nil {
		t.Fatal(err)
	}
	list, _ := s.ActivitiesBetween(ctx, userID, time.Now().Add(-time.Minute), time.Now().Add(time.Minute))
	if len(list) != 1 {
		t.Fatalf("journal %+v", list)
	}
	botDay := civil(botToday.Year(), botToday.Month(), botToday.Day())
	before := netOn(t, s, userID, botDay)
	_, given, err = s.DeleteActivity(ctx, userID, list[0].ID)
	if err != nil || given != 200 || netOn(t, s, userID, botDay) != before-200 {
		t.Errorf("legacy give-back: %d %v (net %d → %d)", given, err, before, netOn(t, s, userID, botDay))
	}
}

// SpreadBankFrom is SpreadBank with the caller's today.
func TestSpreadBankFrom(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Moscow")
	if err := s.ApplyCarry(ctx, userID, "carry:a", []DayDelta{{appToday, -300}, {appToday.AddDate(0, 0, 1), -300}, {appToday.AddDate(0, 0, 2), 250}}); err != nil {
		t.Fatal(err)
	}
	if err := s.AddDayAdjustmentOn(ctx, userID, appToday.AddDate(0, 0, -1), -500, "carry:past"); err != nil {
		t.Fatal(err)
	}
	total, err := s.SpreadBankFrom(ctx, userID, appToday, 5, "spread:test")
	if err != nil || total != -350 {
		t.Fatalf("spread %d %v", total, err)
	}
	adj, _ := s.AdjustmentsFrom(ctx, userID, appToday, 30)
	if len(adj) != 5 {
		t.Fatalf("want five days of −70: %+v", adj)
	}
	for _, a := range adj {
		if a.DeltaKcal != -70 {
			t.Errorf("%v: %d", a.Day, a.DeltaKcal)
		}
	}
	if netOn(t, s, userID, appToday.AddDate(0, 0, -1)) != -500 {
		t.Error("the past is not touched")
	}
}
