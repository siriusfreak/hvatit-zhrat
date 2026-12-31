package postgres

import (
	"context"
	"errors"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"
)

// AddWater logs ml of water "now" (manual entry) and returns the new row id.
func (s *Store) AddWater(ctx context.Context, tgUserID int64, ml int) (int64, error) {
	return s.AddWaterAt(ctx, tgUserID, ml, time.Now(), 0)
}

// AddWaterAt logs ml of water at a given instant, optionally linked to the
// meal it came from (mealID > 0; the row is deleted with the meal).
func (s *Store) AddWaterAt(ctx context.Context, tgUserID int64, ml int, at time.Time, mealID int64) (int64, error) {
	var id int64
	err := s.pool.QueryRow(ctx,
		`INSERT INTO water_entries (tg_user_id, ml, drunk_at, meal_id)
		 VALUES ($1, $2, $3, NULLIF($4, 0)) RETURNING id`,
		tgUserID, ml, at, mealID).Scan(&id)
	if err != nil {
		return 0, fmt.Errorf("add water: %w", err)
	}
	return id, nil
}

// WaterForDay returns total ml and number of entries for the user's calendar
// day `daysAgo` days before today in their timezone (0 = today).
func (s *Store) WaterForDay(ctx context.Context, tgUserID int64, daysAgo int) (totalML, n int, err error) {
	err = s.pool.QueryRow(ctx, `
		SELECT COALESCE(SUM(w.ml), 0), COUNT(w.id)
		FROM users u
		LEFT JOIN water_entries w ON w.tg_user_id = u.tg_user_id
		  AND (w.drunk_at AT TIME ZONE u.timezone)::date = ((NOW() AT TIME ZONE u.timezone)::date - $2::int)
		WHERE u.tg_user_id = $1
	`, tgUserID, daysAgo).Scan(&totalML, &n)
	if err != nil {
		return 0, 0, fmt.Errorf("water for day: %w", err)
	}
	return totalML, n, nil
}

// UndoLastWater deletes the most recent water entry logged today (user tz)
// and returns its ml; 0 when there was nothing to undo.
func (s *Store) UndoLastWater(ctx context.Context, tgUserID int64) (int, error) {
	var ml int
	err := s.pool.QueryRow(ctx, `
		DELETE FROM water_entries
		WHERE id = (
			SELECT w.id FROM water_entries w
			JOIN users u ON u.tg_user_id = w.tg_user_id
			WHERE w.tg_user_id = $1
			  AND (w.drunk_at AT TIME ZONE u.timezone)::date = (NOW() AT TIME ZONE u.timezone)::date
			ORDER BY w.drunk_at DESC
			LIMIT 1
		)
		RETURNING ml
	`, tgUserID).Scan(&ml)
	if errors.Is(err, pgx.ErrNoRows) {
		return 0, nil
	}
	if err != nil {
		return 0, fmt.Errorf("undo last water: %w", err)
	}
	return ml, nil
}

// WaterEntry is one water row as the app sees it.
type WaterEntry struct {
	ID         int64
	DrunkAt    time.Time
	ML         int
	MealID     int64  // 0 = logged directly
	Source     string // manual | apple_health | health_connect | telegram
	ExternalID string // "" = none
	ChangeSeq  int64
	// From one of the person's containers (ADR-0005): its id, its current name (deleted ones keep theirs) and
	// the share of it; 0, "", 0 without one.
	ContainerID   int64
	ContainerName string
	Fraction      float64
}

// ErrWaterNotFound is returned for a water id that is not the user's.
var ErrWaterNotFound = errors.New("water entry not found")

// waterCols reads a row of water_entries (also in RETURNING: the container's name is a subquery, not a join).
const waterCols = `id, drunk_at, ml, COALESCE(meal_id, 0), source, COALESCE(external_id, ''), change_seq,
	COALESCE(container_id, 0), COALESCE((SELECT c.name FROM water_containers c WHERE c.id = water_entries.container_id), ''),
	COALESCE(fraction, 0)::float8`

func scanWater(row pgx.Row) (WaterEntry, error) {
	var w WaterEntry
	err := row.Scan(&w.ID, &w.DrunkAt, &w.ML, &w.MealID, &w.Source, &w.ExternalID, &w.ChangeSeq,
		&w.ContainerID, &w.ContainerName, &w.Fraction)
	return w, err
}

// WaterFrom names the container a glass came from (ADR-0005): ContainerID 0 = none. A container that is not
// the person's or is deleted is left out (the water is logged anyway).
type WaterFrom struct {
	ContainerID int64
	Fraction    float64 // 0 = not said
}

// fractionArg is the fraction column's value: NULL when not said.
func fractionArg(f float64) any {
	if f <= 0 {
		return nil
	}
	return f
}

// liveContainerJoin finds the container to link (alias c): the person's live container of that id, else no
// row (c.id NULL, and the fraction is dropped with it). $1 is the person.
const liveContainerJoin = `FROM (SELECT 1) one LEFT JOIN water_containers c
	ON c.id = NULLIF($%d::bigint, 0) AND c.tg_user_id = $1 AND c.deleted_at IS NULL`

// AddWaterEntry logs ml of water drunk at `at`. With an external id the write is idempotent per
// (source, external id): a repeat inserts nothing and returns the row already there, duplicate = true.
func (s *Store) AddWaterEntry(ctx context.Context, tgUserID int64, ml int, at time.Time, source, externalID string) (WaterEntry, bool, error) {
	return s.AddWaterFrom(ctx, tgUserID, ml, at, source, externalID, WaterFrom{})
}

// AddWaterFrom is AddWaterEntry from one of the person's containers (from.ContainerID 0 = none).
func (s *Store) AddWaterFrom(ctx context.Context, tgUserID int64, ml int, at time.Time, source, externalID string, from WaterFrom) (WaterEntry, bool, error) {
	if source == "" {
		source = "manual"
	}
	frac := from.Fraction
	if from.ContainerID == 0 {
		frac = 0
	}
	w, err := scanWater(s.pool.QueryRow(ctx, `
		INSERT INTO water_entries (tg_user_id, ml, drunk_at, source, external_id, container_id, fraction)
		SELECT $1, $2, $3, $4, NULLIF($5, ''), c.id, CASE WHEN c.id IS NULL THEN NULL ELSE $7::numeric END
		`+fmt.Sprintf(liveContainerJoin, 6)+`
		ON CONFLICT (tg_user_id, source, external_id) WHERE external_id IS NOT NULL DO NOTHING
		RETURNING `+waterCols, tgUserID, ml, at, source, externalID, from.ContainerID, fractionArg(frac)))
	if err == nil {
		return w, false, nil
	}
	if !errors.Is(err, pgx.ErrNoRows) || externalID == "" {
		return WaterEntry{}, false, fmt.Errorf("add water: %w", err)
	}
	// The conflict: the row is there (committed by now, or the insert would have waited for it).
	w, err = scanWater(s.pool.QueryRow(ctx, `SELECT `+waterCols+` FROM water_entries
		WHERE tg_user_id = $1 AND source = $2 AND external_id = $3`, tgUserID, source, externalID))
	if err != nil {
		return WaterEntry{}, false, fmt.Errorf("add water: read the existing entry: %w", err)
	}
	return w, true, nil
}

// WaterBetween returns the user's water drunk in [from, to), oldest first, meals' water included.
func (s *Store) WaterBetween(ctx context.Context, tgUserID int64, from, to time.Time) ([]WaterEntry, error) {
	rows, err := s.pool.Query(ctx, `SELECT `+waterCols+` FROM water_entries
		WHERE tg_user_id = $1 AND drunk_at >= $2 AND drunk_at < $3
		ORDER BY drunk_at, id`, tgUserID, from, to)
	if err != nil {
		return nil, fmt.Errorf("water between: %w", err)
	}
	defer rows.Close()
	var out []WaterEntry
	for rows.Next() {
		w, err := scanWater(rows)
		if err != nil {
			return nil, fmt.Errorf("water between: %w", err)
		}
		out = append(out, w)
	}
	return out, rows.Err()
}

// DeleteWaterEntry removes one water row of the user and returns it; ErrWaterNotFound otherwise.
func (s *Store) DeleteWaterEntry(ctx context.Context, tgUserID, waterID int64) (WaterEntry, error) {
	w, err := scanWater(s.pool.QueryRow(ctx, `DELETE FROM water_entries WHERE id = $1 AND tg_user_id = $2
		RETURNING `+waterCols, waterID, tgUserID))
	if errors.Is(err, pgx.ErrNoRows) {
		return WaterEntry{}, ErrWaterNotFound
	}
	if err != nil {
		return WaterEntry{}, fmt.Errorf("delete water: %w", err)
	}
	return w, nil
}

// UndoLastGlass removes the newest glass typed in by hand in [from, to) — never water that came with
// a meal (that goes with the meal) nor one imported from a health store — and returns it; found is
// false when there was none. The bot's UndoLastWater takes any row of today.
func (s *Store) UndoLastGlass(ctx context.Context, tgUserID int64, from, to time.Time) (WaterEntry, bool, error) {
	w, err := scanWater(s.pool.QueryRow(ctx, `
		DELETE FROM water_entries
		WHERE id = (
			SELECT id FROM water_entries
			WHERE tg_user_id = $1 AND meal_id IS NULL AND source = 'manual'
			  AND drunk_at >= $2 AND drunk_at < $3
			ORDER BY drunk_at DESC, id DESC
			LIMIT 1
		)
		RETURNING `+waterCols, tgUserID, from, to))
	if errors.Is(err, pgx.ErrNoRows) {
		return WaterEntry{}, false, nil
	}
	if err != nil {
		return WaterEntry{}, false, fmt.Errorf("undo last glass: %w", err)
	}
	return w, true, nil
}

// WaterByIDs loads the user's water rows with these ids, in the order of ids (missing ones left out).
func (s *Store) WaterByIDs(ctx context.Context, tgUserID int64, ids []int64) ([]WaterEntry, error) {
	list, err := s.waterByIDs(ctx, tgUserID, ids)
	if err != nil {
		return nil, err
	}
	byID := make(map[int64]WaterEntry, len(list))
	for _, w := range list {
		byID[w.ID] = w
	}
	out := make([]WaterEntry, 0, len(ids))
	for _, id := range ids {
		if w, ok := byID[id]; ok {
			out = append(out, w)
		}
	}
	return out, nil
}

// waterByIDs loads the user's water rows with these ids (order not kept).
func (s *Store) waterByIDs(ctx context.Context, tgUserID int64, ids []int64) ([]WaterEntry, error) {
	if len(ids) == 0 {
		return nil, nil
	}
	rows, err := s.pool.Query(ctx, `SELECT `+waterCols+` FROM water_entries
		WHERE tg_user_id = $1 AND id = ANY($2)`, tgUserID, ids)
	if err != nil {
		return nil, fmt.Errorf("water by ids: %w", err)
	}
	defer rows.Close()
	var out []WaterEntry
	for rows.Next() {
		w, err := scanWater(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, w)
	}
	return out, rows.Err()
}
