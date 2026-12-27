package postgres

import "testing"

// The bank view stands entirely on this query: day arithmetic in the USER's
// timezone, only today and forward, and days that net to zero left out.
func TestUpcomingAdjustments(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedUser(t, s, ctx)

	// daysAgo: 0 = today, -1 = tomorrow, 1 = yesterday.
	seed := []struct {
		daysAgo, delta int
		reason         string
	}{
		{1, -500, "carry:past"},  // yesterday — behind us, must not show
		{0, -440, "carry:a"},     // today
		{0, +100, "carry:b"},     // today again: the two sum
		{-1, -440, "carry:a"},    // tomorrow
		{-2, -440, "carry:a"},    // the day after
		{-3, +200, "carry:c"},    // and one more
		{-3, -200, "carry:d"},    // …which cancels out and must be omitted
		{-20, -300, "carry:far"}, // beyond the horizon
	}
	for _, e := range seed {
		if err := s.AddDayAdjustment(ctx, userID, e.daysAgo, e.delta, e.reason); err != nil {
			t.Fatalf("AddDayAdjustment(%+v): %v", e, err)
		}
	}

	got, err := s.UpcomingAdjustments(ctx, userID, 14)
	if err != nil {
		t.Fatalf("UpcomingAdjustments: %v", err)
	}
	if len(got) != 3 {
		t.Fatalf("want today, tomorrow and the day after (the zero-sum day and the far one dropped), got %d: %+v", len(got), got)
	}

	want := []int{-340, -440, -440} // today's −440 and +100 summed
	for i, w := range want {
		if got[i].DeltaKcal != w {
			t.Errorf("day %d: delta = %d, want %d", i, got[i].DeltaKcal, w)
		}
	}
	if got[0].Entries != 2 {
		t.Errorf("today is made of two carryovers, got Entries = %d", got[0].Entries)
	}
	if len(got[0].Reasons) != 2 {
		t.Errorf("both source tags should come back, got %v", got[0].Reasons)
	}
	// Ordered, and starting no earlier than today.
	for i := 1; i < len(got); i++ {
		if !got[i].Day.After(got[i-1].Day) {
			t.Errorf("days are out of order: %v", got)
		}
	}

	// A short horizon must cut the tail off.
	short, err := s.UpcomingAdjustments(ctx, userID, 2)
	if err != nil || len(short) != 2 {
		t.Fatalf("horizon of 2 days: got %d rows, err=%v", len(short), err)
	}

	// And another user sees nothing of this.
	other := seedUser(t, s, ctx)
	if rows, err := s.UpcomingAdjustments(ctx, other, 14); err != nil || len(rows) != 0 {
		t.Fatalf("adjustments leaked across users: %d rows, err=%v", len(rows), err)
	}

	// Sanity: today's row agrees with the single-day lookup used everywhere else.
	adjToday, err := s.KcalAdjustmentForDay(ctx, userID, 0)
	if err != nil || adjToday != -340 {
		t.Fatalf("KcalAdjustmentForDay(today) = %d (err=%v), want -340", adjToday, err)
	}
}
