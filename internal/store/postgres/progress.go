package postgres

import (
	"context"
	"errors"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"
)

// DayTotal is one calendar day of the diary as the progress charts see it.
type DayTotal struct {
	Day     time.Time // the user's calendar date
	Entries int
	Kcal    float64
	// BurnKcal is the activity reported that day (activity_entries), debt
	// or no debt — for the energy balance what matters is that the
	// calories were spent, and when.
	BurnKcal float64
}

// DailyTotals returns the last `days` FINISHED calendar days in the user's
// timezone — today-days through yesterday — oldest first. Today is left out:
// half a day is not a day, and a week is seven of them. Days with nothing
// logged are included: a gap is not a zero, and the charts need to tell the
// two apart.
func (s *Store) DailyTotals(ctx context.Context, tgUserID int64, days int) ([]DayTotal, error) {
	if days <= 0 {
		days = 7
	}
	rows, err := s.pool.Query(ctx, `
		WITH u AS (
			SELECT timezone, (NOW() AT TIME ZONE timezone)::date AS today
			FROM users WHERE tg_user_id = $1
		), d AS (
			SELECT generate_series(u.today - $2::int, u.today - 1, interval '1 day')::date AS day
			FROM u
		), m AS (
			SELECT (m.eaten_at AT TIME ZONE u.timezone)::date AS day,
			       COUNT(*) AS n, SUM(m.total_kcal) AS kcal
			FROM meal_entries m, u
			WHERE m.tg_user_id = $1
			  AND m.eaten_at >= ((u.today - $2::int)::timestamp AT TIME ZONE u.timezone)
			GROUP BY 1
		), b AS (
			SELECT (a.done_at AT TIME ZONE u.timezone)::date AS day,
			       SUM(a.kcal) AS kcal
			FROM activity_entries a, u
			WHERE a.tg_user_id = $1 AND a.`+liveActivity+`
			  AND a.done_at >= ((u.today - $2::int)::timestamp AT TIME ZONE u.timezone)
			GROUP BY 1
		)
		SELECT d.day, COALESCE(m.n, 0)::int, COALESCE(m.kcal, 0)::float8, COALESCE(b.kcal, 0)::float8
		FROM d
		LEFT JOIN m ON m.day = d.day
		LEFT JOIN b ON b.day = d.day
		ORDER BY d.day
	`, tgUserID, days)
	if err != nil {
		return nil, fmt.Errorf("daily totals: %w", err)
	}
	defer rows.Close()
	var out []DayTotal
	for rows.Next() {
		var t DayTotal
		if err := rows.Scan(&t.Day, &t.Entries, &t.Kcal, &t.BurnKcal); err != nil {
			return nil, err
		}
		out = append(out, t)
	}
	return out, rows.Err()
}

// ActivityEntry is one reported workout.
type ActivityEntry struct {
	ID           int64
	DoneAt       time.Time
	Kind, Title  string
	Minutes      int
	Kcal         int // energy above rest, as the burn maths credits it
	CreditedKcal int // the part that went to paying off a debt
	// Source and ExternalID identify a workout imported from a health store (apple_health,
	// health_connect); "manual" and "" for one typed in. Km is the distance when known.
	Source     string
	ExternalID string
	Km         float64
}

// LogActivity records a workout in the journal.
func (s *Store) LogActivity(ctx context.Context, tgUserID int64, e ActivityEntry) error {
	if e.DoneAt.IsZero() {
		e.DoneAt = time.Now()
	}
	_, err := s.pool.Exec(ctx, `
		INSERT INTO activity_entries (tg_user_id, done_at, kind, title, minutes, kcal, credited_kcal)
		VALUES ($1, $2, $3, $4, $5, $6, $7)
	`, tgUserID, e.DoneAt, e.Kind, e.Title, e.Minutes, e.Kcal, e.CreditedKcal)
	if err != nil {
		return fmt.Errorf("log activity: %w", err)
	}
	return nil
}

// DailyTotalsRange is DailyTotals for an explicit span: every calendar day in [from, to] (civil dates,
// inclusive) in zone, oldest first, days without entries included, activity by the day it was done.
func (s *Store) DailyTotalsRange(ctx context.Context, tgUserID int64, zone string, from, to time.Time) ([]DayTotal, error) {
	rows, err := s.pool.Query(ctx, `
		WITH d AS (
			SELECT generate_series($3::date::timestamp, $4::date::timestamp, interval '1 day')::date AS day
		), b AS (
			SELECT ($3::date::timestamp AT TIME ZONE $2) AS lo, (($4::date + 1)::timestamp AT TIME ZONE $2) AS hi
		), m AS (
			SELECT (m.eaten_at AT TIME ZONE $2)::date AS day, COUNT(*) AS n, SUM(m.total_kcal) AS kcal
			FROM meal_entries m, b
			WHERE m.tg_user_id = $1 AND m.eaten_at >= b.lo AND m.eaten_at < b.hi
			GROUP BY 1
		), a AS (
			SELECT (a.done_at AT TIME ZONE $2)::date AS day, SUM(a.kcal) AS kcal
			FROM activity_entries a, b
			WHERE a.tg_user_id = $1 AND a.done_at >= b.lo AND a.done_at < b.hi AND a.`+liveActivity+`
			GROUP BY 1
		)
		SELECT d.day, COALESCE(m.n, 0)::int, COALESCE(m.kcal, 0)::float8, COALESCE(a.kcal, 0)::float8
		FROM d
		LEFT JOIN m ON m.day = d.day
		LEFT JOIN a ON a.day = d.day
		ORDER BY d.day
	`, tgUserID, zone, from, to)
	if err != nil {
		return nil, fmt.Errorf("daily totals range: %w", err)
	}
	defer rows.Close()
	var out []DayTotal
	for rows.Next() {
		var t DayTotal
		if err := rows.Scan(&t.Day, &t.Entries, &t.Kcal, &t.BurnKcal); err != nil {
			return nil, fmt.Errorf("daily totals range: %w", err)
		}
		out = append(out, t)
	}
	return out, rows.Err()
}

// ErrActivityNotFound is returned for a workout id that is not the user's.
var ErrActivityNotFound = errors.New("activity not found")

// DeletedActivityKind marks the tombstone of a deleted workout that was imported from a health store.
// The row keeps its (source, external_id), so the next sync, which re-reads the last days of the
// store, does not bring the workout back and repay the debt with it again; everything else is zeroed
// (kcal, credited_kcal, minutes, km, title), and no list, total or credit ever counts it.
const DeletedActivityKind = "deleted"

// liveActivity is the condition of every workout that is not such a tombstone.
const liveActivity = `kind <> '` + DeletedActivityKind + `'`

// Deleted reports whether e is the tombstone of a deleted imported workout.
func (e ActivityEntry) Deleted() bool { return e.Kind == DeletedActivityKind }

const activityCols = `id, done_at, kind, title, minutes, kcal, credited_kcal, source, COALESCE(external_id, ''), km::float8`

func scanActivity(row pgx.Row) (ActivityEntry, error) {
	var e ActivityEntry
	err := row.Scan(&e.ID, &e.DoneAt, &e.Kind, &e.Title, &e.Minutes, &e.Kcal, &e.CreditedKcal, &e.Source, &e.ExternalID, &e.Km)
	return e, err
}

// ActivitiesBetween returns the user's workouts done in [from, to), newest first.
func (s *Store) ActivitiesBetween(ctx context.Context, tgUserID int64, from, to time.Time) ([]ActivityEntry, error) {
	rows, err := s.pool.Query(ctx, `SELECT `+activityCols+` FROM activity_entries
		WHERE tg_user_id = $1 AND done_at >= $2 AND done_at < $3 AND `+liveActivity+`
		ORDER BY done_at DESC, id DESC`, tgUserID, from, to)
	if err != nil {
		return nil, fmt.Errorf("activities between: %w", err)
	}
	defer rows.Close()
	var out []ActivityEntry
	for rows.Next() {
		e, err := scanActivity(rows)
		if err != nil {
			return nil, fmt.Errorf("activities between: %w", err)
		}
		out = append(out, e)
	}
	return out, rows.Err()
}
