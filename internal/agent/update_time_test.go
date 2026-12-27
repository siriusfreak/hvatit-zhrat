package agent

import (
	"context"
	"os"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// Editing an older meal used to move it to "now" (update_meal_entry rewrote
// eaten_at from buildEntryFromInput, whose default is the current time).
// Runs against a real PostgreSQL when FOODBOT_TEST_DATABASE_URL is set.
func TestUpdateMealKeepsItsTime(t *testing.T) {
	url := os.Getenv("FOODBOT_TEST_DATABASE_URL")
	if url == "" {
		t.Skip("FOODBOT_TEST_DATABASE_URL is not set")
	}
	ctx := context.Background()
	store, err := postgres.NewStore(ctx, url)
	if err != nil {
		t.Fatalf("NewStore: %v", err)
	}
	t.Cleanup(func() { _ = store.Close() })

	userID := 880_000_000 + time.Now().UnixNano()%10_000_000
	if err := store.EnsureUserApproved(ctx, domain.User{TGUserID: userID, FirstName: "agent-test"}); err != nil {
		t.Fatalf("seed user: %v", err)
	}
	t.Cleanup(func() { _ = cleanupMeals(store, userID) })

	eaten := time.Now().AddDate(0, 0, -3).Truncate(time.Second)
	meal := domain.MealEntry{TGUserID: userID, EatenAt: eaten, Description: "Сельдь", Confidence: domain.ConfidenceMedium,
		Source: domain.SourcePhoto, Items: []domain.MealItem{{Name: "Сельдь", Grams: 190, Kcal: 456}}, ImageKeys: []string{"meals/x/a.jpg"}}
	meal.SumTotals()
	id, err := store.InsertMeal(ctx, meal)
	if err != nil {
		t.Fatalf("InsertMeal: %v", err)
	}
	saved, err := store.GetMeal(ctx, id, userID)
	if err != nil {
		t.Fatal(err)
	}
	items := []SaveMealItem{{Name: "Индейка", Grams: 190, Kcal: 200, ProteinG: 40}}

	// Single edit (the bot pre-loads the meal): no eaten_at → the meal stays.
	var ok bool
	var mealID int64
	single := &toolDeps{store: store, userID: userID, allowedMealIDs: []int64{id}, editing: []*domain.MealEntry{&saved},
		imageKeys: saved.ImageKeys, saved: &ok, savedMealID: &mealID}
	if _, err := makeUpdateMealHandler(single)(testToolCtx{ctx: ctx}, UpdateMealInput{Description: "Индейка", Items: items}); err != nil {
		t.Fatalf("update (single): %v", err)
	}
	got, err := store.GetMeal(ctx, id, userID)
	if err != nil {
		t.Fatal(err)
	}
	if got.Description != "Индейка" || !got.EatenAt.Equal(eaten) || !ok || mealID != id {
		t.Fatalf("single edit: %q at %v (want %v), saved=%v id=%d", got.Description, got.EatenAt, eaten, ok, mealID)
	}
	if len(got.ImageKeys) != 1 {
		t.Errorf("photos lost: %v", got.ImageKeys)
	}

	// The bot's edit turn calls «Сейчас» the default for eaten_at; the model
	// copying it back does not move a three-day-old meal to today...
	single.now = time.Now()
	echo := single.now.Truncate(time.Minute).Format(time.RFC3339)
	single.said = "это была индейка, а не сельдь"
	if _, err := makeUpdateMealHandler(single)(testToolCtx{ctx: ctx}, UpdateMealInput{Description: "Индейка", EatenAt: echo, Items: items}); err != nil {
		t.Fatalf("update (echoed now): %v", err)
	}
	if got, _ = store.GetMeal(ctx, id, userID); !got.EatenAt.Equal(eaten) {
		t.Fatalf("an echoed «now» moved the meal to %v (want %v)", got.EatenAt, eaten)
	}
	// ...but the person saying it was just now does.
	single.said = "я это съел только что"
	if _, err := makeUpdateMealHandler(single)(testToolCtx{ctx: ctx}, UpdateMealInput{Description: "Индейка", EatenAt: echo, Items: items}); err != nil {
		t.Fatalf("update (just now): %v", err)
	}
	if got, _ = store.GetMeal(ctx, id, userID); !got.EatenAt.Equal(single.now.Truncate(time.Minute)) {
		t.Fatalf("«только что»: the meal is at %v, want %s", got.EatenAt, echo)
	}
	if err := store.UpdateMeal(ctx, saved); err != nil {
		t.Fatalf("restore the meal: %v", err)
	}

	// NEW-mode edit by id (found through get_recent_meals), with the
	// snapshot's own non-RFC 3339 time echoed back: still stays.
	newMode := &toolDeps{store: store, userID: userID}
	if _, err := makeUpdateMealHandler(newMode)(testToolCtx{ctx: ctx}, UpdateMealInput{MealID: id, Description: "Индейка 2",
		EatenAt: eaten.Format("2006-01-02 15:04 MST"), Items: items}); err != nil {
		t.Fatalf("update (new mode): %v", err)
	}
	got, _ = store.GetMeal(ctx, id, userID)
	if got.Description != "Индейка 2" || !got.EatenAt.Equal(eaten) || len(got.ImageKeys) != 1 {
		t.Fatalf("new-mode edit: %+v", got)
	}

	// An explicit new time on the same day is honoured.
	later := eaten.Add(2 * time.Hour)
	if _, err := makeUpdateMealHandler(newMode)(testToolCtx{ctx: ctx}, UpdateMealInput{MealID: id, Description: "Индейка 3",
		EatenAt: later.Format(time.RFC3339), Items: items}); err != nil {
		t.Fatalf("update (new time): %v", err)
	}
	got, _ = store.GetMeal(ctx, id, userID)
	if !got.EatenAt.Equal(later) {
		t.Fatalf("explicit time: got %v, want %v", got.EatenAt, later)
	}
}

// cleanupMeals removes the test user's meals (the user row stays in the throwaway test database).
func cleanupMeals(store *postgres.Store, userID int64) error {
	_, err := store.UndoLast(context.Background(), userID)
	for err == nil {
		_, err = store.UndoLast(context.Background(), userID)
	}
	return nil
}
