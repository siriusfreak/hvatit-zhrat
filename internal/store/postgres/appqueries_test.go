package postgres

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// seedAppUser is seedUser in a time zone, cleaning up the rows without a foreign key to users too.
func seedAppUser(t *testing.T, s *Store, ctx context.Context, tz string) int64 {
	t.Helper()
	id := seedUser(t, s, ctx)
	if err := s.SetTimezone(ctx, id, tz); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		bg := context.Background()
		for _, q := range []string{
			`DELETE FROM day_adjustments WHERE tg_user_id = $1`,
			`DELETE FROM water_entries WHERE tg_user_id = $1`,
			`DELETE FROM sync_tombstones WHERE tg_user_id = $1`,
		} {
			_, _ = s.pool.Exec(bg, q, id)
		}
	})
	return id
}

func zone(t *testing.T, name string) *time.Location {
	t.Helper()
	loc, err := time.LoadLocation(name)
	if err != nil {
		t.Fatal(err)
	}
	return loc
}

func civil(y int, m time.Month, d int) time.Time { return time.Date(y, m, d, 0, 0, 0, 0, time.UTC) }

func dayStart(day time.Time, loc *time.Location) time.Time {
	return time.Date(day.Year(), day.Month(), day.Day(), 0, 0, 0, 0, loc)
}

func addMeal(t *testing.T, s *Store, ctx context.Context, userID int64, at time.Time, kcal float64) int64 {
	t.Helper()
	m := domain.MealEntry{TGUserID: userID, EatenAt: at, Description: "тест", Source: domain.SourceText,
		Confidence: domain.ConfidenceMedium, Items: []domain.MealItem{{Name: "тест", Grams: 100, Kcal: kcal, ProteinG: 10, FiberG: 2}}}
	m.SumTotals()
	id, err := s.InsertMeal(ctx, m)
	if err != nil {
		t.Fatal(err)
	}
	return id
}

// Calendar days are the user's, and a DST change makes one 23 or 25 hours long: a meal at 00:30 on the
// day of the change belongs to it, and so does one at 23:30.
func TestDayRowsAcrossDST(t *testing.T) {
	s, ctx := testStore(t)
	berlin := zone(t, "Europe/Berlin")
	userID := seedAppUser(t, s, ctx, "Europe/Berlin")

	local := func(m time.Month, d, hh, mm int) time.Time { return time.Date(2026, m, d, hh, mm, 0, 0, berlin) }
	addMeal(t, s, ctx, userID, local(3, 27, 23, 59), 999) // before the range
	addMeal(t, s, ctx, userID, local(3, 28, 23, 30), 100) // CET
	addMeal(t, s, ctx, userID, local(3, 29, 0, 30), 200)  // still CET, 23:30Z on the 28th
	addMeal(t, s, ctx, userID, local(3, 29, 23, 30), 300) // CEST
	addMeal(t, s, ctx, userID, local(3, 30, 0, 15), 400)  // 22:15Z on the 29th
	addMeal(t, s, ctx, userID, local(3, 31, 0, 0), 999)   // after the range
	if _, _, err := s.AddWaterEntry(ctx, userID, 250, local(3, 29, 0, 10), "manual", ""); err != nil {
		t.Fatal(err)
	}
	if err := s.AddDayAdjustmentOn(ctx, userID, civil(2026, 3, 29), -150, "carry:2026-03-28"); err != nil {
		t.Fatal(err)
	}

	rows, err := s.DayRows(ctx, userID, "Europe/Berlin", civil(2026, 3, 28), civil(2026, 3, 30))
	if err != nil {
		t.Fatal(err)
	}
	if len(rows) != 3 {
		t.Fatalf("want 3 days, got %+v", rows)
	}
	want := []struct {
		day     time.Time
		entries int
		kcal    float64
		water   int
		delta   int
	}{
		{civil(2026, 3, 28), 1, 100, 0, 0},
		{civil(2026, 3, 29), 2, 500, 250, -150},
		{civil(2026, 3, 30), 1, 400, 0, 0},
	}
	for i, w := range want {
		r := rows[i]
		if !r.Day.Equal(w.day) || r.Entries != w.entries || r.Kcal != w.kcal || r.WaterML != w.water || r.DeltaKcal != w.delta {
			t.Errorf("day %d: %+v, want %+v", i, r, w)
		}
	}
	if rows[1].ProteinG != 20 || rows[1].FiberG != 4 {
		t.Errorf("macros summed per day: %+v", rows[1])
	}

	// The same days through instants computed in Go: the two ways agree, also on the short day.
	for _, d := range []time.Time{civil(2026, 3, 28), civil(2026, 3, 29), civil(2026, 3, 30)} {
		meals, err := s.MealsBetween(ctx, userID, dayStart(d, berlin), dayStart(d.AddDate(0, 0, 1), berlin))
		if err != nil {
			t.Fatal(err)
		}
		var kcal float64
		for _, m := range meals {
			kcal += m.TotalKcal
		}
		for _, r := range rows {
			if r.Day.Equal(d) && (len(meals) != r.Entries || kcal != r.Kcal) {
				t.Errorf("%s: MealsBetween %d meals %.0f kcal, DayRows %+v", d.Format("2006-01-02"), len(meals), kcal, r)
			}
		}
	}

	// The long day in October: 25 hours, both 02:30s on it.
	addMeal(t, s, ctx, userID, time.Date(2026, 10, 25, 0, 30, 0, 0, time.UTC), 10) // 02:30 CEST
	addMeal(t, s, ctx, userID, time.Date(2026, 10, 25, 1, 30, 0, 0, time.UTC), 20) // 02:30 CET
	addMeal(t, s, ctx, userID, local(10, 25, 23, 45), 30)
	oct, err := s.DayRows(ctx, userID, "Europe/Berlin", civil(2026, 10, 25), civil(2026, 10, 25))
	if err != nil || len(oct) != 1 || oct[0].Entries != 3 || oct[0].Kcal != 60 {
		t.Fatalf("the 25-hour day: %+v %v", oct, err)
	}
	if n := dayStart(civil(2026, 10, 26), berlin).Sub(dayStart(civil(2026, 10, 25), berlin)); n != 25*time.Hour {
		t.Errorf("the October day is %v long", n)
	}
}

// Moscow has no DST but a midnight like any other: 23:59 and 00:01 are two days.
func TestDayRowsMoscowMidnight(t *testing.T) {
	s, ctx := testStore(t)
	moscow := zone(t, "Europe/Moscow")
	userID := seedAppUser(t, s, ctx, "Europe/Moscow")
	addMeal(t, s, ctx, userID, time.Date(2026, 12, 24, 23, 59, 0, 0, moscow), 500)
	addMeal(t, s, ctx, userID, time.Date(2026, 12, 25, 0, 1, 0, 0, moscow), 700)

	rows, err := s.DayRows(ctx, userID, "Europe/Moscow", civil(2026, 12, 20), civil(2026, 12, 26))
	if err != nil {
		t.Fatal(err)
	}
	if len(rows) != 7 {
		t.Fatalf("days without entries are included: %d rows", len(rows))
	}
	if rows[4].Kcal != 500 || rows[5].Kcal != 700 || rows[0].Entries != 0 || rows[6].Entries != 0 {
		t.Errorf("rows %+v", rows)
	}
	// In UTC both meals fall on the 24th: the zone decides.
	utc, _ := s.DayRows(ctx, userID, "UTC", civil(2026, 12, 24), civil(2026, 12, 24))
	if len(utc) != 1 || utc[0].Entries != 2 {
		t.Errorf("UTC rows %+v", utc)
	}
}

func TestAppMeals(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Moscow")
	other := seedAppUser(t, s, ctx, "Europe/Moscow")
	at := time.Now().Add(-2 * time.Hour).Truncate(time.Second)
	mealID := addMeal(t, s, ctx, userID, at, 300)
	if _, err := s.AddWaterAt(ctx, userID, 200, at, mealID); err != nil {
		t.Fatal(err)
	}

	m, err := s.GetAppMeal(ctx, userID, mealID)
	if err != nil {
		t.Fatal(err)
	}
	if m.WaterML != 200 || m.ChangeSeq == 0 || m.UpdatedAt.IsZero() || m.TotalKcal != 300 || len(m.Items) != 1 {
		t.Errorf("meal %+v", m)
	}
	if bot, err := s.GetMeal(ctx, mealID, userID); err != nil || bot.ChangeSeq != m.ChangeSeq || bot.WaterML != 0 {
		t.Errorf("the bot's GetMeal: %+v %v", bot, err)
	}
	if _, err := s.GetAppMeal(ctx, other, mealID); !errors.Is(err, ErrMealNotFound) {
		t.Errorf("foreign meal: %v", err)
	}

	// A structured edit: new items recompute the totals, a new time moves the meal's water with it.
	desc := "Овсянка с ягодами"
	later := at.Add(26 * time.Hour)
	edited, err := s.EditMeal(ctx, userID, mealID, MealEdit{
		Description: &desc, EatenAt: &later,
		Items: []domain.MealItem{{Name: "овсянка", Grams: 80, Kcal: 296, ProteinG: 10, FatG: 5, CarbsG: 50, FiberG: 8}, {Name: "ягоды", Grams: 100, Kcal: 40, FiberG: 3}},
	})
	if err != nil {
		t.Fatal(err)
	}
	if edited.Description != desc || !edited.EatenAt.Equal(later) || edited.TotalKcal != 336 || edited.TotalFiberG != 11 ||
		edited.ChangeSeq <= m.ChangeSeq || edited.WaterML != 200 {
		t.Errorf("edited %+v", edited)
	}
	water, err := s.WaterBetween(ctx, userID, later.Add(-time.Minute), later.Add(time.Minute))
	if err != nil || len(water) != 1 || !water[0].DrunkAt.Equal(later) {
		t.Errorf("the meal's water did not move with it: %+v %v", water, err)
	}
	// Only the description: items and time stay.
	desc2 := "Овсянка"
	again, err := s.EditMeal(ctx, userID, mealID, MealEdit{Description: &desc2})
	if err != nil || again.TotalKcal != 336 || !again.EatenAt.Equal(later) || len(again.Items) != 2 {
		t.Errorf("description only: %+v %v", again, err)
	}
	if _, err := s.EditMeal(ctx, other, mealID, MealEdit{Description: &desc2}); !errors.Is(err, ErrMealNotFound) {
		t.Errorf("foreign edit: %v", err)
	}

	// Undo takes the latest eaten_at, not the latest created.
	early := addMeal(t, s, ctx, userID, at.Add(-48*time.Hour), 100)
	undone, err := s.UndoLastAppMeal(ctx, userID)
	if err != nil || undone.ID != mealID || undone.WaterML != 200 {
		t.Fatalf("undo: %+v %v", undone, err)
	}
	if left, _ := s.WaterBetween(ctx, userID, later.Add(-time.Minute), later.Add(time.Minute)); len(left) != 0 {
		t.Error("the meal's water must go with it")
	}
	if _, err := s.DeleteAppMeal(ctx, other, early); !errors.Is(err, ErrMealNotFound) {
		t.Errorf("foreign delete: %v", err)
	}
	gone, err := s.DeleteAppMeal(ctx, userID, early)
	if err != nil || gone.ID != early {
		t.Fatalf("delete: %+v %v", gone, err)
	}
	if _, err := s.UndoLastAppMeal(ctx, userID); !errors.Is(err, ErrNoMealsToUndo) {
		t.Errorf("empty diary: %v", err)
	}
}

func TestAppUserAndProfile(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Berlin")
	p := domain.Profile{HeightCM: 180, WeightKG: 80, Age: 35, Gender: "m", Goal: "lose", Activity: 1.4}
	tg := domain.DailyTargets{Kcal: 2088, ProteinG: 144, FatG: 63, CarbsG: 237}
	if err := s.SaveProfile(ctx, userID, p, tg, true, time.Time{}); err != nil {
		t.Fatal(err)
	}
	u, err := s.GetAppUser(ctx, userID)
	if err != nil {
		t.Fatal(err)
	}
	if u.Profile != p || u.Targets != tg || !u.WeightFromHealth || u.Timezone != "Europe/Berlin" {
		t.Errorf("user %+v", u)
	}
	if _, ok, _ := s.LatestWeight(ctx, userID); ok {
		t.Error("no weighing without weighedAt")
	}

	// A new weight is a weighing; corrected minutes later, it is the same weighing.
	now := time.Now().Truncate(time.Second)
	p.WeightKG = 97
	if err := s.SaveProfile(ctx, userID, p, tg, true, now); err != nil {
		t.Fatal(err)
	}
	p.WeightKG = 79.04
	if err := s.SaveProfile(ctx, userID, p, tg, true, now.Add(time.Minute)); err != nil {
		t.Fatal(err)
	}
	list, err := s.WeightsBetween(ctx, userID, now.Add(-time.Hour), now.Add(time.Hour))
	if err != nil || len(list) != 1 || list[0].Kg != 79 || list[0].Source != "manual" || !list[0].MeasuredAt.Equal(now) {
		t.Fatalf("weighings %+v %v", list, err)
	}
	// After a sample of the health store, the next edit is a weighing of its own.
	if _, _, err := s.AddWeight(ctx, userID, WeightEntry{MeasuredAt: now.Add(2 * time.Minute), Kg: 78.5, Source: "apple_health", ExternalID: "HK-P"}); err != nil {
		t.Fatal(err)
	}
	p.WeightKG = 78
	if err := s.SaveProfile(ctx, userID, p, tg, true, now.Add(3*time.Minute)); err != nil {
		t.Fatal(err)
	}
	if last, ok, err := s.LatestWeight(ctx, userID); err != nil || !ok || last.Kg != 78 || last.Source != "manual" {
		t.Errorf("latest %+v %v", last, err)
	}
	if list, _ := s.WeightsBetween(ctx, userID, now.Add(-time.Hour), now.Add(time.Hour)); len(list) != 3 {
		t.Errorf("three weighings: %+v", list)
	}

	if err := s.SaveProfile(ctx, -999999999, p, tg, false, now); !errors.Is(err, ErrUserNotFound) {
		t.Errorf("unknown user: %v", err)
	}
	if _, err := s.GetAppUser(ctx, -999999999); !errors.Is(err, ErrUserNotFound) {
		t.Errorf("unknown user: %v", err)
	}
}

func TestOpenDraftsAndPhotoInfos(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Moscow")
	for _, st := range []string{"ready", "needs_answer", "failed", "queued", "confirmed", "rejected"} {
		if _, err := s.pool.Exec(ctx, `INSERT INTO meal_drafts (tg_user_id, origin, status) VALUES ($1, 'text', $2)`, userID, st); err != nil {
			t.Fatal(err)
		}
	}
	if n, err := s.OpenDraftCount(ctx, userID); err != nil || n != 3 {
		t.Errorf("open drafts %d %v, want 3", n, err)
	}
	taken := time.Date(2026, 12, 25, 12, 0, 0, 0, time.UTC)
	if _, err := s.pool.Exec(ctx, `INSERT INTO uploads (tg_user_id, client_photo_id, sha256, object_key, mime, width, height, taken_at)
		VALUES ($1, 'c1', 'abc', 'meals/x/abc.jpg', 'image/jpeg', 2048, 1536, $2)`, userID, taken); err != nil {
		t.Fatal(err)
	}
	infos, err := s.PhotoInfos(ctx, userID, []string{"meals/x/abc.jpg", "meals/x/telegram.jpg"})
	if err != nil || len(infos) != 1 || infos["meals/x/abc.jpg"].Width != 2048 || !infos["meals/x/abc.jpg"].TakenAt.Equal(taken) {
		t.Errorf("infos %+v %v", infos, err)
	}
}
