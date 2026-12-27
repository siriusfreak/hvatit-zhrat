package postgres

import (
	"context"
	"fmt"
	"time"
)

// Daily steps and active energy read from a health store — shown next to the day, never credited to
// the bank (the activity multiplier of the norm already contains everyday movement).

// DailyActivity is one day of one source.
type DailyActivity struct {
	Day        time.Time // civil date in the user's zone
	Source     string    // apple_health | health_connect | manual
	Steps      int
	ActiveKcal int
}

// UpsertDailyActivity overwrites the given days per (day, source) in one statement; a day repeated in
// the batch keeps its last value.
func (s *Store) UpsertDailyActivity(ctx context.Context, tgUserID int64, days []DailyActivity) error {
	type key struct {
		day    string
		source string
	}
	last := map[key]int{}
	for i, d := range days {
		last[key{d.Day.Format("2006-01-02"), d.Source}] = i
	}
	var (
		dates   []time.Time
		sources []string
		steps   []int32
		kcal    []int32
	)
	for i, d := range days {
		if last[key{d.Day.Format("2006-01-02"), d.Source}] != i {
			continue
		}
		dates = append(dates, d.Day)
		sources = append(sources, d.Source)
		steps = append(steps, int32(d.Steps))
		kcal = append(kcal, int32(d.ActiveKcal))
	}
	if len(dates) == 0 {
		return nil
	}
	_, err := s.pool.Exec(ctx, `
		INSERT INTO daily_activity (tg_user_id, day, source, steps, active_kcal, updated_at)
		SELECT $1, t.day, t.source, t.steps, t.kcal, NOW()
		FROM unnest($2::date[], $3::text[], $4::int[], $5::int[]) AS t(day, source, steps, kcal)
		ON CONFLICT (tg_user_id, day, source) DO UPDATE
		SET steps = EXCLUDED.steps, active_kcal = EXCLUDED.active_kcal, updated_at = NOW()
	`, tgUserID, dates, sources, steps, kcal)
	if err != nil {
		return fmt.Errorf("upsert daily activity: %w", err)
	}
	return nil
}

// DailyActivityOn is the day's steps and active energy. Each source reports the whole day, so two
// sources (a phone moved from iOS to Android) are not added up: the larger figure is taken.
func (s *Store) DailyActivityOn(ctx context.Context, tgUserID int64, day time.Time) (steps, activeKcal int, err error) {
	err = s.pool.QueryRow(ctx, `SELECT COALESCE(MAX(steps), 0)::int, COALESCE(MAX(active_kcal), 0)::int
		FROM daily_activity WHERE tg_user_id = $1 AND day = $2::date`, tgUserID, day).Scan(&steps, &activeKcal)
	if err != nil {
		return 0, 0, fmt.Errorf("daily activity: %w", err)
	}
	return steps, activeKcal, nil
}
