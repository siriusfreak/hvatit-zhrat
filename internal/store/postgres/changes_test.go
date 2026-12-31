package postgres

import (
	"context"
	"fmt"
	"net/url"
	"os"
	"testing"
	"time"
)

// The Health feed: every insert, update and delete of meals and water, in sequence order, a deleted meal
// taking its water with it, pages that add up, and nothing of another user.
func TestListChanges(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Moscow")
	other := seedAppUser(t, s, ctx, "Europe/Moscow")
	at := time.Now().Add(-time.Hour)

	start, err := s.ListChanges(ctx, userID, 0, 100, 0)
	if err != nil || len(start.Meals)+len(start.Water) != 0 || start.HasMore || start.NextSeq != 0 {
		t.Fatalf("a fresh user has no changes: %+v %v", start, err)
	}

	m1 := addMeal(t, s, ctx, userID, at, 300)
	w1, err := s.AddWaterAt(ctx, userID, 150, at, m1) // the tea of breakfast
	if err != nil {
		t.Fatal(err)
	}
	glass, _, err := s.AddWaterEntry(ctx, userID, 250, at, "manual", "")
	if err != nil {
		t.Fatal(err)
	}
	m2 := addMeal(t, s, ctx, userID, at.Add(time.Minute), 500)
	addMeal(t, s, ctx, other, at, 999)

	all, err := s.ListChanges(ctx, userID, 0, 100, 0)
	if err != nil {
		t.Fatal(err)
	}
	if len(all.Meals) != 2 || len(all.Water) != 2 || all.HasMore {
		t.Fatalf("feed %+v", all)
	}
	if all.Meals[0].MealID != m1 || all.Meals[1].MealID != m2 || all.Water[0].WaterID != w1 || all.Water[1].WaterID != glass.ID {
		t.Errorf("order: %+v %+v", all.Meals, all.Water)
	}
	if all.Meals[0].Meal == nil || all.Meals[0].Meal.WaterML != 150 || all.Meals[0].Meal.ChangeSeq != all.Meals[0].Seq ||
		all.Water[0].Entry == nil || all.Water[0].Entry.MealID != m1 {
		t.Errorf("payloads: %+v %+v", all.Meals[0], all.Water[0])
	}
	if all.NextSeq != all.Meals[1].Seq {
		t.Errorf("next seq %d, want the last change %d", all.NextSeq, all.Meals[1].Seq)
	}
	cursor := all.NextSeq

	// Paging: three pages of two, one and one add up to the whole feed.
	var seen []int64
	after := int64(0)
	for page := 0; page < 10; page++ {
		p, err := s.ListChanges(ctx, userID, after, 2, 0)
		if err != nil {
			t.Fatal(err)
		}
		for _, c := range p.Meals {
			seen = append(seen, c.Seq)
		}
		for _, c := range p.Water {
			seen = append(seen, c.Seq)
		}
		after = p.NextSeq
		if !p.HasMore {
			break
		}
	}
	if len(seen) != 4 || after != cursor {
		t.Errorf("paged %v up to %d, want 4 changes up to %d", seen, after, cursor)
	}

	// An update and a delete after the cursor: the edited meal with its new version, and the deleted one
	// as tombstones for it and its water.
	desc := "Обед, поправленный"
	if _, err := s.EditMeal(ctx, userID, m2, MealEdit{Description: &desc}); err != nil {
		t.Fatal(err)
	}
	if _, err := s.DeleteAppMeal(ctx, userID, m1); err != nil {
		t.Fatal(err)
	}
	next, err := s.ListChanges(ctx, userID, cursor, 100, 0)
	if err != nil {
		t.Fatal(err)
	}
	if len(next.Meals) != 2 || next.Meals[0].MealID != m2 || next.Meals[0].Deleted || next.Meals[0].Meal.Description != desc ||
		next.Meals[1].MealID != m1 || !next.Meals[1].Deleted || next.Meals[1].Meal != nil {
		t.Errorf("meal changes %+v", next.Meals)
	}
	if len(next.Water) != 1 || next.Water[0].WaterID != w1 || !next.Water[0].Deleted {
		t.Errorf("the tea goes with the breakfast: %+v", next.Water)
	}
	if next.Meals[0].Seq >= next.Meals[1].Seq || next.NextSeq < next.Meals[1].Seq {
		t.Errorf("sequence: %+v next %d", next.Meals, next.NextSeq)
	}

	// The settle window: young changes are delivered, but the cursor waits for them.
	if _, _, err := s.AddWaterEntry(ctx, userID, 300, time.Now(), "manual", ""); err != nil {
		t.Fatal(err)
	}
	young, err := s.ListChanges(ctx, userID, next.NextSeq, 100, time.Hour)
	if err != nil || len(young.Water) != 1 || young.NextSeq != next.NextSeq {
		t.Errorf("settle: %+v %v", young, err)
	}
	settled, err := s.ListChanges(ctx, userID, next.NextSeq, 100, 0)
	if err != nil || len(settled.Water) != 1 || settled.NextSeq != settled.Water[0].Seq {
		t.Errorf("settled: %+v %v", settled, err)
	}
	// A full page of young changes still moves the cursor, so a client cannot loop on it.
	for i := 0; i < 3; i++ {
		if _, _, err := s.AddWaterEntry(ctx, userID, 100, time.Now(), "manual", ""); err != nil {
			t.Fatal(err)
		}
	}
	stuck, err := s.ListChanges(ctx, userID, next.NextSeq, 2, time.Hour)
	if err != nil || !stuck.HasMore || stuck.NextSeq != stuck.Water[1].Seq {
		t.Errorf("full young page: %+v %v", stuck, err)
	}

	// Nothing of the other user, ever.
	foreign, _ := s.ListChanges(ctx, other, 0, 100, 0)
	if len(foreign.Meals) != 1 || len(foreign.Water) != 0 {
		t.Errorf("other user %+v", foreign)
	}
}

// feedStore is a store on a database of its own, created for the test: the feed holds its cursor while
// a transaction of its database is in flight, and the other tests write to the shared one all the time.
func feedStore(t *testing.T) (*Store, *Store, context.Context) {
	t.Helper()
	shared, ctx := testStore(t)
	name := fmt.Sprintf("hz_feed_%d", time.Now().UnixNano())
	if _, err := shared.pool.Exec(ctx, "CREATE DATABASE "+name); err != nil {
		t.Skipf("no database of its own for the feed test: %v", err)
	}
	t.Cleanup(func() { _, _ = shared.pool.Exec(context.Background(), "DROP DATABASE IF EXISTS "+name+" WITH (FORCE)") })
	u, err := url.Parse(os.Getenv("FOODBOT_TEST_DATABASE_URL"))
	if err != nil {
		t.Fatal(err)
	}
	u.Path = "/" + name
	own, err := NewStore(ctx, u.String())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = own.Close() })
	return own, shared, ctx
}

// eventually retries cond for a while: the cursor waits for transactions in flight, which end.
func eventually(cond func() bool) bool {
	for i := 0; i < 50; i++ {
		if cond() {
			return true
		}
		time.Sleep(100 * time.Millisecond)
	}
	return false
}

// An update of an old glass commits above a meal written in a transaction still in flight: the cursor
// must not pass the meal's lower number, which turns up only when its transaction commits. A
// transaction of another database holds nothing back.
func TestListChangesHoldsForWritersInFlight(t *testing.T) {
	s, shared, ctx := feedStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Berlin")
	glass, _, err := s.AddWaterEntry(ctx, userID, 250, time.Now().Add(-2*time.Hour), "manual", "")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := s.pool.Exec(ctx, `UPDATE water_entries SET created_at = NOW() - interval '1 hour' WHERE id = $1`, glass.ID); err != nil {
		t.Fatal(err)
	}
	const settle = 10 * time.Second
	var cursor int64
	if !eventually(func() bool {
		c, err := s.ListChanges(ctx, userID, 0, 100, settle)
		cursor = c.NextSeq
		return err == nil && len(c.Water) == 1 && c.NextSeq == c.Water[0].Seq
	}) {
		t.Fatalf("a settled change never moved the cursor (stuck at %d)", cursor)
	}

	// A writer of another database in flight holds nothing back.
	other, err := shared.pool.Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = other.Rollback(ctx) }()
	if _, err := other.Exec(ctx, `SELECT pg_current_xact_id()`); err != nil {
		t.Fatal(err)
	}
	if _, err := s.pool.Exec(ctx, `UPDATE water_entries SET ml = 260 WHERE id = $1`, glass.ID); err != nil {
		t.Fatal(err)
	}
	if !eventually(func() bool {
		c, err := s.ListChanges(ctx, userID, cursor, 100, settle)
		if err != nil || len(c.Water) != 1 || c.NextSeq != c.Water[0].Seq {
			return false
		}
		cursor = c.NextSeq
		return true
	}) {
		t.Fatalf("a transaction of another database held the cursor at %d", cursor)
	}

	// A meal is written in a transaction still open; the glass is updated (an account merge moves it)
	// and commits above it.
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = tx.Rollback(ctx) }()
	var mealID int64
	if err := tx.QueryRow(ctx, `INSERT INTO meal_entries (tg_user_id, eaten_at, description, total_kcal, total_protein_g,
		total_fat_g, total_carbs_g, source, items) VALUES ($1, NOW(), 'Обед', 500, 30, 20, 50, 'text', '[]') RETURNING id`,
		userID).Scan(&mealID); err != nil {
		t.Fatal(err)
	}
	if _, err := s.pool.Exec(ctx, `UPDATE water_entries SET ml = 300 WHERE id = $1`, glass.ID); err != nil {
		t.Fatal(err)
	}
	mid, err := s.ListChanges(ctx, userID, cursor, 100, settle)
	if err != nil || len(mid.Water) != 1 || mid.Water[0].Entry.ML != 300 || len(mid.Meals) != 0 {
		t.Fatalf("mid %+v %v", mid, err)
	}
	if mid.NextSeq != cursor {
		t.Fatalf("the cursor passed a change in flight: %d → %d", cursor, mid.NextSeq)
	}
	if err := tx.Commit(ctx); err != nil {
		t.Fatal(err)
	}
	after, err := s.ListChanges(ctx, userID, mid.NextSeq, 100, settle)
	if err != nil || len(after.Meals) != 1 || after.Meals[0].MealID != mealID || len(after.Water) != 1 ||
		after.Meals[0].Seq >= after.Water[0].Seq {
		t.Fatalf("after the commit %+v %v", after, err)
	}
	// The meal is young: delivered, and the cursor waits for it; settled, it moves past both.
	if after.NextSeq != cursor {
		t.Errorf("young change: cursor %d → %d", cursor, after.NextSeq)
	}
	if settled, err := s.ListChanges(ctx, userID, cursor, 100, 0); err != nil || settled.NextSeq != after.Water[0].Seq {
		t.Errorf("settled %+v %v", settled, err)
	}
}

// Rows from before the Health feed (change_seq 0: written with the trigger off, as the bot did before it existed)
// get a sequence number at the next start, in batches, oldest id first, so the app's feed carries the whole diary,
// months back. A second start changes nothing.
func TestMigrateNumbersRowsFromBeforeTheFeed(t *testing.T) {
	s, _, ctx := feedStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Moscow")
	mustExec(t, s, ctx, `ALTER TABLE meal_entries DISABLE TRIGGER hz_meal_seq`)
	mustExec(t, s, ctx, `ALTER TABLE water_entries DISABLE TRIGGER hz_water_seq`)
	var old []int64
	for i := 0; i < 7; i++ {
		old = append(old, addMeal(t, s, ctx, userID, time.Now().AddDate(0, -8+i, 0), 300))
	}
	mustExec(t, s, ctx, `INSERT INTO water_entries (tg_user_id, ml, drunk_at) VALUES ($1, 250, $2)`, userID, time.Now().AddDate(0, -6, 0))
	mustExec(t, s, ctx, `ALTER TABLE meal_entries ENABLE TRIGGER hz_meal_seq`)
	mustExec(t, s, ctx, `ALTER TABLE water_entries ENABLE TRIGGER hz_water_seq`)
	if n := count(t, s, ctx, `SELECT count(*) FROM meal_entries WHERE tg_user_id = $1 AND change_seq = 0`, userID); n != 7 {
		t.Fatalf("%d meals without a number before the start, want 7", n)
	}
	before, err := s.ListChanges(ctx, userID, 0, 100, 0)
	if err != nil || len(before.Meals) != 0 {
		t.Fatalf("rows without a number are not in the feed yet: %+v %v", before, err)
	}

	batch := syncNumberBatch
	syncNumberBatch = 3
	t.Cleanup(func() { syncNumberBatch = batch })
	if err := migrate(ctx, s.pool); err != nil {
		t.Fatal(err)
	}
	if n := count(t, s, ctx, `SELECT count(*) FROM meal_entries WHERE change_seq = 0`) +
		count(t, s, ctx, `SELECT count(*) FROM water_entries WHERE change_seq = 0`); n != 0 {
		t.Fatalf("%d rows still without a number", n)
	}
	feed, err := s.ListChanges(ctx, userID, 0, 100, 0)
	if err != nil {
		t.Fatal(err)
	}
	if len(feed.Meals) != 7 || len(feed.Water) != 1 {
		t.Fatalf("feed %d meals %d water, want 7 and 1", len(feed.Meals), len(feed.Water))
	}
	for i, c := range feed.Meals {
		if c.MealID != old[i] || c.Meal == nil || c.Meal.ChangeSeq != c.Seq {
			t.Errorf("meal %d: %+v, want id %d in id order", i, c, old[i])
		}
	}
	seqs := map[int64]bool{}
	for _, c := range feed.Meals {
		seqs[c.Seq] = true
	}
	if len(seqs) != 7 {
		t.Errorf("sequence numbers are not distinct: %v", seqs)
	}

	// Idempotent: the next start gives nothing a new number.
	if err := migrate(ctx, s.pool); err != nil {
		t.Fatal(err)
	}
	again, err := s.ListChanges(ctx, userID, feed.NextSeq, 100, 0)
	if err != nil || len(again.Meals)+len(again.Water) != 0 {
		t.Errorf("a second start renumbered: %+v %v", again, err)
	}
}
