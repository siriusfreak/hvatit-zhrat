package postgres

import (
	"context"
	"fmt"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// The Health sync feed: meals and water share one sequence (hz_sync_seq), bumped by triggers on every
// insert and update, and deletes leave tombstones with a number from the same sequence
// (schema_app.go). The app mirrors the feed into Apple Health / Health Connect, with change_seq as the
// record version, so delivering a change twice is harmless and missing one is not.

// MealChange is a meal written or deleted after the cursor.
type MealChange struct {
	Seq     int64
	MealID  int64
	Deleted bool
	Meal    *domain.MealEntry // nil when deleted
}

// WaterChange is a water row written or deleted after the cursor.
type WaterChange struct {
	Seq     int64
	WaterID int64
	Deleted bool
	Entry   *WaterEntry // nil when deleted
}

// Changes is one page of the feed.
type Changes struct {
	Meals   []MealChange
	Water   []WaterChange
	NextSeq int64 // the cursor for the next call
	HasMore bool  // more changes after this page
}

// ListChanges returns the user's meal and water changes with a sequence number above afterSeq, oldest
// first, at most limit of them, merged from both tables and the tombstones.
//
// A sequence number is taken when a row is written but becomes visible only when its transaction
// commits, so a change can turn up below one already delivered. The cursor therefore holds back:
//   - it does not move at all while a transaction that may write this database was in flight when the
//     page was read: that transaction may hold a number below the page's;
//   - it stops before changes younger than settle, which covers the instant between a writer taking its
//     number and getting a transaction id. The age is a meal's updated_at and a tombstone's deleted_at;
//     a glass of water has only its created_at, which an update does not move, so an updated glass
//     relies on the first rule.
//
// Held-back changes are delivered all the same, and again by the next call together with anything
// that committed late beneath them. A page that would not move the cursor at all while more is waiting
// moves it anyway, so a client never loops on one page. settle <= 0 turns holding back off.
func (s *Store) ListChanges(ctx context.Context, tgUserID int64, afterSeq int64, limit int, settle time.Duration) (Changes, error) {
	if limit <= 0 {
		limit = 200
	}
	// One statement, so the transactions in flight (pg_current_snapshot) are those of the snapshot the
	// page is read with. One of another database cannot write here; one gone by the time
	// pg_stat_activity is read, or not shown there, may have been ours and counts.
	rows, err := s.pool.Query(ctx, `
		SELECT c.seq, c.kind, c.id, c.deleted, c.recent, f.busy FROM (
			SELECT m.change_seq AS seq, 'meal' AS kind, m.id, FALSE AS deleted,
			       m.updated_at > clock_timestamp() - $4::interval AS recent
			FROM meal_entries m WHERE m.tg_user_id = $1 AND m.change_seq > $2
			UNION ALL
			SELECT w.change_seq, 'water', w.id, FALSE, w.created_at > clock_timestamp() - $4::interval
			FROM water_entries w WHERE w.tg_user_id = $1 AND w.change_seq > $2
			UNION ALL
			SELECT t.seq, t.kind, t.entity_id, TRUE, t.deleted_at > clock_timestamp() - $4::interval
			FROM sync_tombstones t WHERE t.tg_user_id = $1 AND t.seq > $2
		) c, (
			SELECT $5::bool AND EXISTS (
				SELECT 1 FROM pg_snapshot_xip(pg_current_snapshot()) AS x(xid)
				WHERE NOT EXISTS (
					SELECT 1 FROM pg_stat_activity a
					WHERE a.backend_xid::text::bigint = x.xid::text::bigint % 4294967296
					  AND a.datname IS DISTINCT FROM current_database()
				)
			) AS busy
		) f
		ORDER BY c.seq
		LIMIT $3
	`, tgUserID, afterSeq, limit+1, settle, settle > 0)
	if err != nil {
		return Changes{}, fmt.Errorf("list changes: %w", err)
	}
	type item struct {
		seq     int64
		kind    string
		id      int64
		deleted bool
		recent  bool
	}
	var items []item
	busy := false
	for rows.Next() {
		var it item
		if err := rows.Scan(&it.seq, &it.kind, &it.id, &it.deleted, &it.recent, &busy); err != nil {
			rows.Close()
			return Changes{}, fmt.Errorf("list changes: %w", err)
		}
		items = append(items, it)
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return Changes{}, fmt.Errorf("list changes: %w", err)
	}

	out := Changes{NextSeq: afterSeq}
	if len(items) > limit {
		out.HasMore = true
		items = items[:limit]
	}
	for _, it := range items {
		if busy || it.recent {
			break
		}
		out.NextSeq = it.seq
	}
	if out.HasMore && out.NextSeq == afterSeq && len(items) > 0 {
		out.NextSeq = items[len(items)-1].seq
	}

	var mealIDs, waterIDs []int64
	for _, it := range items {
		if it.deleted {
			continue
		}
		if it.kind == "meal" {
			mealIDs = append(mealIDs, it.id)
		} else {
			waterIDs = append(waterIDs, it.id)
		}
	}
	meals, err := s.mealsByIDs(ctx, tgUserID, mealIDs)
	if err != nil {
		return Changes{}, fmt.Errorf("list changes: %w", err)
	}
	mealByID := make(map[int64]*domain.MealEntry, len(meals))
	for i := range meals {
		mealByID[meals[i].ID] = &meals[i]
	}
	water, err := s.waterByIDs(ctx, tgUserID, waterIDs)
	if err != nil {
		return Changes{}, fmt.Errorf("list changes: %w", err)
	}
	waterByID := make(map[int64]*WaterEntry, len(water))
	for i := range water {
		waterByID[water[i].ID] = &water[i]
	}

	for _, it := range items {
		switch {
		case it.kind == "meal" && it.deleted:
			out.Meals = append(out.Meals, MealChange{Seq: it.seq, MealID: it.id, Deleted: true})
		case it.kind == "meal":
			// Deleted since the feed was read: its tombstone comes with a later number.
			if m := mealByID[it.id]; m != nil {
				out.Meals = append(out.Meals, MealChange{Seq: it.seq, MealID: it.id, Meal: m})
			}
		case it.kind == "water" && it.deleted:
			out.Water = append(out.Water, WaterChange{Seq: it.seq, WaterID: it.id, Deleted: true})
		case it.kind == "water":
			if w := waterByID[it.id]; w != nil {
				out.Water = append(out.Water, WaterChange{Seq: it.seq, WaterID: it.id, Entry: w})
			}
		}
	}
	return out, nil
}
