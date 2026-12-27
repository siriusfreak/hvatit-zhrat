package postgres

import (
	"context"
	"errors"
	"fmt"
	"math"
	"slices"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// Body weight history: weighings typed in the app and samples read from Apple Health / Health Connect.
// The profile keeps one weight (users.weight_kg) that feeds the targets, the water goal and the burn
// maths; SetProfileWeight moves it.

// WeightEntry is one weighing.
type WeightEntry struct {
	ID         int64
	MeasuredAt time.Time
	Kg         float64
	Source     string // manual | apple_health | health_connect
	ExternalID string // "" = none
}

const weightCols = `id, measured_at, kg::float8, source, COALESCE(external_id, '')`

func scanWeight(row pgx.Row) (WeightEntry, error) {
	var w WeightEntry
	err := row.Scan(&w.ID, &w.MeasuredAt, &w.Kg, &w.Source, &w.ExternalID)
	return w, err
}

// AddWeight records a weighing (kg rounded to 0.1 as stored). With an external id it is recorded once
// per (source, external id): a repeat inserts nothing and returns the stored row, inserted = false.
func (s *Store) AddWeight(ctx context.Context, tgUserID int64, w WeightEntry) (WeightEntry, bool, error) {
	if w.Source == "" {
		w.Source = "manual"
	}
	saved, err := scanWeight(s.pool.QueryRow(ctx, `
		INSERT INTO weight_entries (tg_user_id, measured_at, kg, source, external_id)
		VALUES ($1, $2, $3, $4, NULLIF($5, ''))
		ON CONFLICT (tg_user_id, source, external_id) WHERE external_id IS NOT NULL DO NOTHING
		RETURNING `+weightCols, tgUserID, w.MeasuredAt, math.Round(w.Kg*10)/10, w.Source, w.ExternalID))
	if err == nil {
		return saved, true, nil
	}
	if !errors.Is(err, pgx.ErrNoRows) || w.ExternalID == "" {
		return WeightEntry{}, false, fmt.Errorf("add weight: %w", err)
	}
	saved, err = scanWeight(s.pool.QueryRow(ctx, `SELECT `+weightCols+` FROM weight_entries
		WHERE tg_user_id = $1 AND source = $2 AND external_id = $3`, tgUserID, w.Source, w.ExternalID))
	if err != nil {
		return WeightEntry{}, false, fmt.Errorf("add weight: read the stored one: %w", err)
	}
	return saved, false, nil
}

// WeightsBetween returns the user's weighings measured in [from, to), oldest first.
func (s *Store) WeightsBetween(ctx context.Context, tgUserID int64, from, to time.Time) ([]WeightEntry, error) {
	rows, err := s.pool.Query(ctx, `SELECT `+weightCols+` FROM weight_entries
		WHERE tg_user_id = $1 AND measured_at >= $2 AND measured_at < $3
		ORDER BY measured_at, id`, tgUserID, from, to)
	if err != nil {
		return nil, fmt.Errorf("weights between: %w", err)
	}
	defer rows.Close()
	var out []WeightEntry
	for rows.Next() {
		w, err := scanWeight(rows)
		if err != nil {
			return nil, fmt.Errorf("weights between: %w", err)
		}
		out = append(out, w)
	}
	return out, rows.Err()
}

// LatestWeight is the user's most recent weighing; found is false when there is none.
func (s *Store) LatestWeight(ctx context.Context, tgUserID int64) (WeightEntry, bool, error) {
	w, err := scanWeight(s.pool.QueryRow(ctx, `SELECT `+weightCols+` FROM weight_entries
		WHERE tg_user_id = $1 ORDER BY measured_at DESC, id DESC LIMIT 1`, tgUserID))
	if errors.Is(err, pgx.ErrNoRows) {
		return WeightEntry{}, false, nil
	}
	if err != nil {
		return WeightEntry{}, false, fmt.Errorf("latest weight: %w", err)
	}
	return w, true, nil
}

// ProfileWeight is the profile after SetProfileWeight.
type ProfileWeight struct {
	WeightKG       float64
	Targets        domain.DailyTargets
	TargetsChanged bool
}

// SetProfileWeight makes kg (rounded to 0.1) the profile weight and, when the profile is complete,
// replaces the targets with what recompute gives for it — the bot's wizard after a weight edit —
// in one transaction under the user's row lock.
func (s *Store) SetProfileWeight(ctx context.Context, tgUserID int64, kg float64,
	recompute func(domain.Profile) domain.DailyTargets) (ProfileWeight, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return ProfileWeight{}, fmt.Errorf("set profile weight: %w", err)
	}
	defer func() { _ = tx.Rollback(ctx) }()
	p, t, err := lockProfile(ctx, tx, tgUserID)
	if err != nil {
		return ProfileWeight{}, fmt.Errorf("set profile weight: %w", err)
	}
	out, err := writeProfileWeight(ctx, tx, tgUserID, p, t, kg, recompute)
	if err != nil {
		return ProfileWeight{}, fmt.Errorf("set profile weight: %w", err)
	}
	if err := tx.Commit(ctx); err != nil {
		return ProfileWeight{}, fmt.Errorf("set profile weight: %w", err)
	}
	return out, nil
}

// profileWeightStep is the smallest change of the profile weight worth writing (it is kept to 0.1 kg).
const profileWeightStep = 0.05

// ApplyLatestWeight makes the user's newest weighing the profile weight and recomputes the targets as
// SetProfileWeight does — but only when that weighing is one of ids, the ones the caller has just
// recorded. So a call that recorded nothing new, or only samples older than a weighing on record (a
// scale that synced late), never overrides a weight set since. With onlyIfChanged a weight within
// 0.05 kg of the profile's is left alone, and so are the targets (manual ones included). Returns the
// profile after the call and whether it was written; one transaction under the user's row lock.
func (s *Store) ApplyLatestWeight(ctx context.Context, tgUserID int64, ids []int64, onlyIfChanged bool,
	recompute func(domain.Profile) domain.DailyTargets) (ProfileWeight, bool, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return ProfileWeight{}, false, fmt.Errorf("apply latest weight: %w", err)
	}
	defer func() { _ = tx.Rollback(ctx) }()
	p, t, err := lockProfile(ctx, tx, tgUserID)
	if err != nil {
		return ProfileWeight{}, false, fmt.Errorf("apply latest weight: %w", err)
	}
	current := ProfileWeight{WeightKG: p.WeightKG, Targets: t}
	var latestID int64
	var kg float64
	err = tx.QueryRow(ctx, `SELECT id, kg::float8 FROM weight_entries WHERE tg_user_id = $1
		ORDER BY measured_at DESC, id DESC LIMIT 1`, tgUserID).Scan(&latestID, &kg)
	if errors.Is(err, pgx.ErrNoRows) {
		return current, false, nil
	}
	if err != nil {
		return ProfileWeight{}, false, fmt.Errorf("apply latest weight: %w", err)
	}
	if !slices.Contains(ids, latestID) || (onlyIfChanged && math.Abs(kg-p.WeightKG) < profileWeightStep) {
		return current, false, nil
	}
	out, err := writeProfileWeight(ctx, tx, tgUserID, p, t, kg, recompute)
	if err != nil {
		return ProfileWeight{}, false, fmt.Errorf("apply latest weight: %w", err)
	}
	if err := tx.Commit(ctx); err != nil {
		return ProfileWeight{}, false, fmt.Errorf("apply latest weight: %w", err)
	}
	return out, true, nil
}

// lockProfile reads the user's profile and targets and locks the row for the rest of tx.
func lockProfile(ctx context.Context, tx pgx.Tx, tgUserID int64) (domain.Profile, domain.DailyTargets, error) {
	var p domain.Profile
	var t domain.DailyTargets
	err := tx.QueryRow(ctx, `
		SELECT COALESCE(height_cm, 0), COALESCE(weight_kg, 0)::float8, COALESCE(age, 0),
		       COALESCE(gender, ''), COALESCE(goal, ''), COALESCE(activity, 0)::float8,
		       daily_kcal, daily_protein_g, daily_fat_g, daily_carbs_g
		FROM users WHERE tg_user_id = $1 FOR UPDATE
	`, tgUserID).Scan(&p.HeightCM, &p.WeightKG, &p.Age, &p.Gender, &p.Goal, &p.Activity,
		&t.Kcal, &t.ProteinG, &t.FatG, &t.CarbsG)
	if errors.Is(err, pgx.ErrNoRows) {
		return domain.Profile{}, domain.DailyTargets{}, ErrUserNotFound
	}
	return p, t, err
}

// writeProfileWeight stores kg (rounded to 0.1) as the weight of profile p and, when p is complete, the
// targets recompute gives for it in place of t.
func writeProfileWeight(ctx context.Context, tx pgx.Tx, tgUserID int64, p domain.Profile, t domain.DailyTargets, kg float64,
	recompute func(domain.Profile) domain.DailyTargets) (ProfileWeight, error) {
	p.WeightKG = math.Round(kg*10) / 10
	out := ProfileWeight{WeightKG: p.WeightKG, Targets: t}
	if p.IsSet() && recompute != nil {
		out.Targets = recompute(p)
		out.TargetsChanged = out.Targets != t
	}
	if _, err := tx.Exec(ctx, `
		UPDATE users SET weight_kg = $2, daily_kcal = $3, daily_protein_g = $4, daily_fat_g = $5, daily_carbs_g = $6
		WHERE tg_user_id = $1
	`, tgUserID, p.WeightKG, out.Targets.Kcal, out.Targets.ProteinG, out.Targets.FatG, out.Targets.CarbsG); err != nil {
		return ProfileWeight{}, err
	}
	return out, nil
}
