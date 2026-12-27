package postgres

import (
	"testing"
	"time"
)

// Repayment is the one place where exercise touches the diary's targets, so
// the invariants matter: nearest day first, never more than a day owes, and
// never a surplus beyond the debt.
func TestRepayDebt(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedUser(t, s, ctx)

	// A surplus spread over three days: today, tomorrow, the day after.
	for k := 0; k < 3; k++ {
		if err := s.AddDayAdjustment(ctx, userID, -k, -440, "carry:x"); err != nil {
			t.Fatalf("seed day %d: %v", k, err)
		}
	}

	// Less than one day's debt: only today is touched.
	applied, err := s.RepayDebt(ctx, userID, 200, 14, "burn:walk:40")
	if err != nil || applied != 200 {
		t.Fatalf("partial repayment: applied=%d err=%v", applied, err)
	}
	adj, err := s.UpcomingAdjustments(ctx, userID, 14)
	if err != nil {
		t.Fatalf("UpcomingAdjustments: %v", err)
	}
	if len(adj) != 3 || adj[0].DeltaKcal != -240 || adj[1].DeltaKcal != -440 {
		t.Fatalf("want today at -240 and tomorrow untouched, got %+v", adj)
	}

	// More than the nearest day owes: it spills onto the next one, capped.
	applied, err = s.RepayDebt(ctx, userID, 500, 14, "burn:bike:60")
	if err != nil || applied != 500 {
		t.Fatalf("spill-over repayment: applied=%d err=%v", applied, err)
	}
	adj, _ = s.UpcomingAdjustments(ctx, userID, 14)
	if len(adj) != 2 {
		t.Fatalf("today should be fully repaid and gone from the list, got %+v", adj)
	}
	if adj[0].DeltaKcal != -180 { // 440 − (500 − 240)
		t.Errorf("tomorrow should be at -180, got %d", adj[0].DeltaKcal)
	}

	// A workout bigger than the whole debt pays the debt and no more.
	debtLeft := 180 + 440
	applied, err = s.RepayDebt(ctx, userID, 5000, 14, "burn:run:120")
	if err != nil || applied != debtLeft {
		t.Fatalf("over-payment: applied=%d, want %d (err=%v)", applied, debtLeft, err)
	}
	adj, _ = s.UpcomingAdjustments(ctx, userID, 14)
	if len(adj) != 0 {
		t.Fatalf("debt should be gone with no surplus left behind, got %+v", adj)
	}
	total, err := s.KcalAdjustmentForDay(ctx, userID, 0)
	if err != nil || total != 0 {
		t.Fatalf("today's net should be exactly zero, got %d (err=%v)", total, err)
	}

	// Nothing owed: repayment is a no-op rather than free calories.
	applied, err = s.RepayDebt(ctx, userID, 800, 14, "burn:run:90")
	if err != nil || applied != 0 {
		t.Fatalf("repaying with no debt: applied=%d err=%v", applied, err)
	}
	if adj, _ := s.UpcomingAdjustments(ctx, userID, 14); len(adj) != 0 {
		t.Fatalf("a workout without debt must not raise any target, got %+v", adj)
	}
}

// Re-spreading lays the whole bank out evenly from today, leaves the past
// alone, deletes nothing (the burn row stays for the charts), and a second
// identical spread changes nothing.
func TestSpreadBank(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedUser(t, s, ctx)
	for _, e := range []struct {
		daysAgo, delta int
		reason         string
	}{
		{1, -500, "carry:past"},
		{0, -300, "carry:a"},
		{-1, -300, "carry:a"},
		{-2, 250, "burn:walk:60"},
	} {
		if err := s.AddDayAdjustment(ctx, userID, e.daysAgo, e.delta, e.reason); err != nil {
			t.Fatal(err)
		}
	}
	rowCount := func() int {
		var n int
		if err := s.pool.QueryRow(ctx, `SELECT COUNT(*) FROM day_adjustments WHERE tg_user_id = $1`, userID).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}

	total, err := s.SpreadBank(ctx, userID, 5, "spread:test")
	if err != nil || total != -350 {
		t.Fatalf("SpreadBank = %d, %v; want -350", total, err)
	}
	got, err := s.UpcomingAdjustments(ctx, userID, 30)
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 5 {
		t.Fatalf("want 5 days of −70, got %+v", got)
	}
	for _, a := range got {
		if a.DeltaKcal != -70 {
			t.Errorf("%s: %d, want −70", a.Day.Format("2006-01-02"), a.DeltaKcal)
		}
	}
	if past, _ := s.KcalAdjustmentForDay(ctx, userID, 1); past != -500 {
		t.Errorf("yesterday touched: %d", past)
	}
	if ok, _ := s.AdjustmentReasonExists(ctx, userID, "burn:walk:60"); !ok {
		t.Error("the burn row is gone — the charts lose that activity")
	}

	before := rowCount()
	if _, err := s.SpreadBank(ctx, userID, 5, "spread:again"); err != nil {
		t.Fatal(err)
	}
	if after := rowCount(); after != before {
		t.Errorf("a repeated spread wrote %d rows", after-before)
	}

	// And it can be laid out again, shorter.
	if _, err := s.SpreadBank(ctx, userID, 3, "spread:short"); err != nil {
		t.Fatal(err)
	}
	got, _ = s.UpcomingAdjustments(ctx, userID, 30)
	want := []int{-117, -117, -116}
	if len(got) != 3 {
		t.Fatalf("want 3 days, got %+v", got)
	}
	for i, a := range got {
		if a.DeltaKcal != want[i] {
			t.Errorf("day %d: %d, want %d", i, a.DeltaKcal, want[i])
		}
	}
}

func TestEvenShares(t *testing.T) {
	for _, c := range []struct {
		total, n int
		want     []int
	}{
		{-350, 3, []int{-117, -117, -116}},
		{5, 3, []int{2, 2, 1}},
		{-6, 3, []int{-2, -2, -2}},
		{0, 2, []int{0, 0}},
		{2, 4, []int{1, 1, 0, 0}},
	} {
		got := evenShares(c.total, c.n)
		sum := 0
		for i, v := range got {
			sum += v
			if v != c.want[i] {
				t.Errorf("evenShares(%d,%d) = %v, want %v", c.total, c.n, got, c.want)
				break
			}
		}
		if sum != c.total {
			t.Errorf("evenShares(%d,%d) sums to %d", c.total, c.n, sum)
		}
	}
}

// The morning of 2026-10-15: a 249-kcal workout logged first, yesterday's
// surplus carried 20 seconds later as −140 today and −139 tomorrow. The
// workout has to pay into the debt that appeared after it — once.
func TestCreditPendingActivity(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedUser(t, s, ctx)
	now := time.Now()
	if err := s.LogActivity(ctx, userID, ActivityEntry{DoneAt: now.Add(-time.Minute), Kind: "strength", Title: "Силовая", Minutes: 46, Kcal: 249}); err != nil {
		t.Fatal(err)
	}
	// Too old to count against today's debt.
	if err := s.LogActivity(ctx, userID, ActivityEntry{DoneAt: now.Add(-72 * time.Hour), Kind: "walk", Minutes: 60, Kcal: 200}); err != nil {
		t.Fatal(err)
	}
	if paid, err := s.CreditPendingActivity(ctx, userID, now.Add(-30*time.Hour), 14); err != nil || len(paid) != 0 {
		t.Fatalf("no debt yet, nothing to pay: %+v %v", paid, err)
	}
	for _, a := range []struct{ daysAgo, delta int }{{0, -140}, {-1, -139}} {
		if err := s.AddDayAdjustment(ctx, userID, a.daysAgo, a.delta, "carry:yesterday"); err != nil {
			t.Fatal(err)
		}
	}

	paid, err := s.CreditPendingActivity(ctx, userID, now.Add(-30*time.Hour), 14)
	if err != nil || len(paid) != 1 || paid[0].CreditedKcal != 249 || paid[0].Minutes != 46 {
		t.Fatalf("paid = %+v, %v; want the 46-min workout crediting 249", paid, err)
	}
	got, _ := s.UpcomingAdjustments(ctx, userID, 14)
	if len(got) != 1 || got[0].DeltaKcal != -30 {
		t.Errorf("today cleared and tomorrow down to −30, got %+v", got)
	}

	if again, err := s.CreditPendingActivity(ctx, userID, now.Add(-30*time.Hour), 14); err != nil || len(again) != 0 {
		t.Errorf("the workout was credited twice: %+v %v", again, err)
	}
}
