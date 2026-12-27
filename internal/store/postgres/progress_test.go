package postgres

import (
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// The charts stand on this query: exactly the finished days (today is not
// one), every one of them present — a gap is a zero row, not a missing one —
// meals bucketed by the USER's calendar day, and activity filed under the
// day it was logged, not the future day whose target it raised.
func TestDailyTotals(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedUser(t, s, ctx)
	if err := s.SetTimezone(ctx, userID, "Asia/Tokyo"); err != nil {
		t.Fatal(err)
	}
	loc, err := time.LoadLocation("Asia/Tokyo")
	if err != nil {
		t.Fatal(err)
	}
	now := time.Now().In(loc)
	today := time.Date(now.Year(), now.Month(), now.Day(), 0, 0, 0, 0, loc)

	meal := func(at time.Time, kcal float64) {
		t.Helper()
		if _, err := s.InsertMeal(ctx, domain.MealEntry{TGUserID: userID, EatenAt: at,
			Description: "test", TotalKcal: kcal, Source: domain.SourceText}); err != nil {
			t.Fatal(err)
		}
	}
	burn := func(at time.Time, kcal int) {
		t.Helper()
		if err := s.LogActivity(ctx, userID, ActivityEntry{DoneAt: at, Kind: "walk", Minutes: 60, Kcal: kcal}); err != nil {
			t.Fatal(err)
		}
	}
	twoAgo, yesterday := today.AddDate(0, 0, -2), today.AddDate(0, 0, -1)
	meal(twoAgo.Add(8*time.Hour), 800) // 08:00 Tokyo is still the day before in UTC
	meal(twoAgo.Add(21*time.Hour), 400)
	meal(yesterday.Add(13*time.Hour), 1900)
	meal(today.Add(time.Hour), 300)     // today: not a finished day
	meal(today.AddDate(0, 0, -10), 999) // outside the window
	burn(yesterday.Add(18*time.Hour), 250)
	burn(today.Add(2*time.Hour), 400) // today again
	// A bank credit is not the activity record: only the journal counts,
	// so this credit logged yesterday must not add to yesterday's 250.
	if _, err := s.pool.Exec(ctx, `INSERT INTO day_adjustments (tg_user_id, day, delta_kcal, reason, created_at)
		VALUES ($1, $2::date, 500, 'burn:walk:90', $3)`, userID, today, yesterday.Add(10*time.Hour)); err != nil {
		t.Fatal(err)
	}

	got, err := s.DailyTotals(ctx, userID, 7)
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 7 {
		t.Fatalf("want 7 days, got %d", len(got))
	}
	day := func(t time.Time) string { return t.Format("2006-01-02") }
	for i, d := range got {
		if want := day(today.AddDate(0, 0, i-7)); day(d.Day) != want {
			t.Errorf("row %d is %s, want %s (the week ends yesterday)", i, day(d.Day), want)
		}
	}
	if d := got[5]; d.Entries != 2 || d.Kcal != 1200 {
		t.Errorf("two days ago: %+v, want both meals (1200 kcal)", d)
	}
	if d := got[6]; d.Entries != 1 || d.Kcal != 1900 || d.BurnKcal != 250 {
		t.Errorf("yesterday: %+v, want 1900 kcal and the 250 kcal walk", d)
	}
	for i := 0; i < 5; i++ {
		if got[i].Entries != 0 || got[i].Kcal != 0 || got[i].BurnKcal != 0 {
			t.Errorf("row %d should be empty: %+v", i, got[i])
		}
	}
}

// Activity logged before the journal existed survives only as bank credits;
// the migration turns them into one entry per workout, once.
func TestActivityBackfill(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedUser(t, s, ctx)
	at := time.Now().Add(-26 * time.Hour).Truncate(time.Minute).Add(10 * time.Second)
	for _, r := range []struct {
		delta  int
		reason string
		at     time.Time
	}{
		{220, "burn:walk:84", at},                          // one workout credited
		{30, "burn:walk:84", at.Add(5 * time.Millisecond)}, // across two days
		{-90, "carry:2026-10-01", at},                      // not activity
	} {
		if _, err := s.pool.Exec(ctx, `INSERT INTO day_adjustments (tg_user_id, day, delta_kcal, reason, created_at)
			VALUES ($1, CURRENT_DATE, $2, $3, $4)`, userID, r.delta, r.reason, r.at); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := s.pool.Exec(ctx, `DELETE FROM activity_entries`); err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 2; i++ { // a second start must not duplicate
		if err := migrate(ctx, s.pool); err != nil {
			t.Fatal(err)
		}
	}
	var n, kcal, minutes int
	var kind string
	if err := s.pool.QueryRow(ctx, `SELECT COUNT(*), MAX(kcal), MAX(minutes), MAX(kind) FROM activity_entries WHERE tg_user_id = $1`,
		userID).Scan(&n, &kcal, &minutes, &kind); err != nil {
		t.Fatal(err)
	}
	if n != 1 || kcal != 250 || minutes != 84 || kind != "walk" {
		t.Errorf("backfill: %d entries, kcal %d, minutes %d, kind %q; want 1 walk of 84 min, 250 kcal", n, kcal, minutes, kind)
	}
}
