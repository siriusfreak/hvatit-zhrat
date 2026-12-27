package postgres

import (
	"errors"
	"testing"
	"time"
)

func TestAppWater(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Moscow")
	other := seedAppUser(t, s, ctx, "Europe/Moscow")
	moscow := zone(t, "Europe/Moscow")
	day := civil(2026, 12, 26)
	from, to := dayStart(day, moscow), dayStart(day.AddDate(0, 0, 1), moscow)
	at := func(hh int) time.Time { return from.Add(time.Duration(hh) * time.Hour) }

	glass, dup, err := s.AddWaterEntry(ctx, userID, 250, at(9), "", "")
	if err != nil || dup || glass.Source != "manual" || glass.ExternalID != "" || glass.ChangeSeq == 0 {
		t.Fatalf("glass %+v %v %v", glass, dup, err)
	}
	// A health import is idempotent by (source, external id).
	hk, dup, err := s.AddWaterEntry(ctx, userID, 330, at(11), "apple_health", "HK-W-1")
	if err != nil || dup {
		t.Fatalf("import %+v %v", hk, err)
	}
	again, dup, err := s.AddWaterEntry(ctx, userID, 999, at(12), "apple_health", "HK-W-1")
	if err != nil || !dup || again.ID != hk.ID || again.ML != 330 {
		t.Fatalf("repeat import %+v %v %v", again, dup, err)
	}
	// Two glasses without an external id are two glasses.
	if second, dup, err := s.AddWaterEntry(ctx, userID, 250, at(9), "manual", ""); err != nil || dup || second.ID == glass.ID {
		t.Fatalf("second glass %+v %v %v", second, dup, err)
	} else if _, err := s.DeleteWaterEntry(ctx, userID, second.ID); err != nil {
		t.Fatal(err)
	}
	mealID := addMeal(t, s, ctx, userID, at(13), 400)
	if _, err := s.AddWaterAt(ctx, userID, 200, at(13), mealID); err != nil {
		t.Fatal(err)
	}
	if _, _, err := s.AddWaterEntry(ctx, userID, 500, from.Add(-time.Minute), "manual", ""); err != nil { // yesterday
		t.Fatal(err)
	}

	list, err := s.WaterBetween(ctx, userID, from, to)
	if err != nil || len(list) != 3 || list[0].ID != glass.ID || list[2].MealID != mealID {
		t.Fatalf("water of the day %+v %v", list, err)
	}

	// Undo takes the newest glass typed in: neither the soup's water nor the import.
	undone, found, err := s.UndoLastGlass(ctx, userID, from, to)
	if err != nil || !found || undone.ID != glass.ID {
		t.Fatalf("undo %+v %v %v", undone, found, err)
	}
	if _, found, err := s.UndoLastGlass(ctx, userID, from, to); err != nil || found {
		t.Errorf("nothing typed in is left: %v %v", found, err)
	}

	if _, err := s.DeleteWaterEntry(ctx, other, hk.ID); !errors.Is(err, ErrWaterNotFound) {
		t.Errorf("foreign delete: %v", err)
	}
	if gone, err := s.DeleteWaterEntry(ctx, userID, hk.ID); err != nil || gone.ML != 330 {
		t.Errorf("delete %+v %v", gone, err)
	}
}

func TestDailyActivity(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Moscow")
	day := civil(2026, 12, 26)
	if err := s.UpsertDailyActivity(ctx, userID, []DailyActivity{
		{Day: day, Source: "apple_health", Steps: 5000, ActiveKcal: 200},
		{Day: day, Source: "apple_health", Steps: 8123, ActiveKcal: 410}, // the later value of the batch wins
		{Day: day.AddDate(0, 0, -1), Source: "apple_health", Steps: 12000, ActiveKcal: 600},
	}); err != nil {
		t.Fatal(err)
	}
	if steps, kcal, err := s.DailyActivityOn(ctx, userID, day); err != nil || steps != 8123 || kcal != 410 {
		t.Errorf("today %d %d %v", steps, kcal, err)
	}
	// Overwrite per (day, source), and the larger of two sources is shown.
	if err := s.UpsertDailyActivity(ctx, userID, []DailyActivity{
		{Day: day, Source: "apple_health", Steps: 9000, ActiveKcal: 450},
		{Day: day, Source: "health_connect", Steps: 7000, ActiveKcal: 500},
	}); err != nil {
		t.Fatal(err)
	}
	if steps, kcal, err := s.DailyActivityOn(ctx, userID, day); err != nil || steps != 9000 || kcal != 500 {
		t.Errorf("merged %d %d %v", steps, kcal, err)
	}
	if steps, kcal, err := s.DailyActivityOn(ctx, userID, day.AddDate(0, 0, 1)); err != nil || steps != 0 || kcal != 0 {
		t.Errorf("unknown day %d %d %v", steps, kcal, err)
	}
	if err := s.UpsertDailyActivity(ctx, userID, nil); err != nil {
		t.Errorf("empty batch: %v", err)
	}
}
