package postgres

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// Queries of the app's diary services (internal/rpc). Unlike the bot's, they never compute "today" in
// SQL: the caller passes explicit instants or calendar days computed in the user's zone, so one clock
// (the API's) decides what today is and day boundaries follow the zone the app shows, DST included.

// ZoneName is the IANA name Postgres needs for AT TIME ZONE; "UTC" for nil or the process-local zone,
// which has no name the database knows.
func ZoneName(loc *time.Location) string {
	if loc == nil || loc == time.Local || loc.String() == "Local" || loc.String() == "" {
		return "UTC"
	}
	return loc.String()
}

// AppUser is a user row with the app's settings.
type AppUser struct {
	domain.User
	WeightFromHealth bool
}

// GetAppUser is GetUser plus the app's settings.
func (s *Store) GetAppUser(ctx context.Context, tgUserID int64) (AppUser, error) {
	var u AppUser
	var access string
	err := s.pool.QueryRow(ctx, `
		SELECT tg_user_id, COALESCE(username,''), COALESCE(first_name,''),
		       timezone, daily_kcal, daily_protein_g, daily_fat_g, daily_carbs_g,
		       COALESCE(height_cm, 0), COALESCE(weight_kg, 0)::float8, COALESCE(age, 0),
		       COALESCE(gender, ''), COALESCE(goal, ''), COALESCE(activity, 0)::float8,
		       COALESCE(access, 'pending'), created_at, weight_from_health
		FROM users WHERE tg_user_id = $1
	`, tgUserID).Scan(
		&u.TGUserID, &u.Username, &u.FirstName,
		&u.Timezone,
		&u.Targets.Kcal, &u.Targets.ProteinG, &u.Targets.FatG, &u.Targets.CarbsG,
		&u.Profile.HeightCM, &u.Profile.WeightKG, &u.Profile.Age,
		&u.Profile.Gender, &u.Profile.Goal, &u.Profile.Activity,
		&access, &u.CreatedAt, &u.WeightFromHealth,
	)
	if errors.Is(err, pgx.ErrNoRows) {
		return AppUser{}, ErrUserNotFound
	}
	if err != nil {
		return AppUser{}, fmt.Errorf("get app user: %w", err)
	}
	u.Access = domain.Access(access)
	return u, nil
}

// profileWeighingMerge is how soon after a weighing typed in a new profile weight corrects it instead of
// adding another one: a slip of the finger fixed a minute later is not a weighing of its own.
const profileWeighingMerge = 10 * time.Minute

// SaveProfile stores the profile, the targets computed from it and the Health-weight setting (the bot's
// SetProfile plus users.weight_from_health). A non-zero weighedAt also records the profile weight as a
// weighing typed in at that instant, so a sample of the health store measured before the edit never
// overrides it (ApplyLatestWeight) and the history shows it — or, when the newest weighing is one
// typed in less than profileWeighingMerge ago, corrects that one. One transaction.
func (s *Store) SaveProfile(ctx context.Context, tgUserID int64, p domain.Profile, t domain.DailyTargets, weightFromHealth bool,
	weighedAt time.Time) error {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return fmt.Errorf("save profile: %w", err)
	}
	defer func() { _ = tx.Rollback(ctx) }()
	tag, err := tx.Exec(ctx, `
		UPDATE users
		SET height_cm = $2, weight_kg = $3, age = $4, gender = $5, goal = $6, activity = $7,
		    daily_kcal = $8, daily_protein_g = $9, daily_fat_g = $10, daily_carbs_g = $11,
		    weight_from_health = $12
		WHERE tg_user_id = $1
	`, tgUserID, p.HeightCM, p.WeightKG, p.Age, p.Gender, p.Goal, p.Activity,
		t.Kcal, t.ProteinG, t.FatG, t.CarbsG, weightFromHealth)
	if err != nil {
		return fmt.Errorf("save profile: %w", err)
	}
	if tag.RowsAffected() == 0 {
		return ErrUserNotFound
	}
	if !weighedAt.IsZero() {
		if err := recordProfileWeighing(ctx, tx, tgUserID, p.WeightKG, weighedAt); err != nil {
			return fmt.Errorf("save profile: %w", err)
		}
	}
	if err := tx.Commit(ctx); err != nil {
		return fmt.Errorf("save profile: %w", err)
	}
	return nil
}

// recordProfileWeighing writes kg as a weighing typed in at `at`, or into the newest weighing when that
// one was typed in less than profileWeighingMerge ago.
func recordProfileWeighing(ctx context.Context, tx pgx.Tx, tgUserID int64, kg float64, at time.Time) error {
	kg = math.Round(kg*10) / 10
	tag, err := tx.Exec(ctx, `
		UPDATE weight_entries w SET kg = $2
		FROM (SELECT id FROM weight_entries WHERE tg_user_id = $1 ORDER BY measured_at DESC, id DESC LIMIT 1) last
		WHERE w.id = last.id AND w.source = 'manual' AND w.external_id IS NULL
		  AND w.created_at > NOW() - $3::interval
	`, tgUserID, kg, profileWeighingMerge)
	if err != nil {
		return fmt.Errorf("correct the last weighing: %w", err)
	}
	if tag.RowsAffected() > 0 {
		return nil
	}
	if _, err := tx.Exec(ctx, `INSERT INTO weight_entries (tg_user_id, measured_at, kg, source) VALUES ($1, $2, $3, 'manual')`,
		tgUserID, at, kg); err != nil {
		return fmt.Errorf("record the weighing: %w", err)
	}
	return nil
}

// appMealCols is a meal as the app sees it: every column the API shows, the sync version, and the water
// that came with the meal (water_entries.meal_id).
const appMealCols = `m.id, m.tg_user_id, m.eaten_at, m.description,
	m.total_kcal::float8, m.total_protein_g::float8, m.total_fat_g::float8, m.total_carbs_g::float8, m.total_fiber_g::float8,
	COALESCE(m.confidence, ''), m.source, m.items, m.image_keys,
	COALESCE(m.tg_message_id, 0), COALESCE(m.bot_message_id, 0), m.created_at, m.change_seq, m.updated_at,
	COALESCE((SELECT SUM(w.ml) FROM water_entries w WHERE w.meal_id = m.id), 0)::int`

func scanAppMeal(row pgx.Row) (domain.MealEntry, error) {
	var m domain.MealEntry
	var conf, src string
	var itemsJSON, keysJSON []byte
	if err := row.Scan(&m.ID, &m.TGUserID, &m.EatenAt, &m.Description,
		&m.TotalKcal, &m.TotalProteinG, &m.TotalFatG, &m.TotalCarbsG, &m.TotalFiberG,
		&conf, &src, &itemsJSON, &keysJSON,
		&m.TGMessageID, &m.BotMessageID, &m.CreatedAt, &m.ChangeSeq, &m.UpdatedAt, &m.WaterML); err != nil {
		return domain.MealEntry{}, err
	}
	m.Confidence, m.Source = domain.Confidence(conf), domain.Source(src)
	if len(itemsJSON) > 0 {
		if err := json.Unmarshal(itemsJSON, &m.Items); err != nil {
			return domain.MealEntry{}, fmt.Errorf("decode items of meal %d: %w", m.ID, err)
		}
	}
	if len(keysJSON) > 0 {
		if err := json.Unmarshal(keysJSON, &m.ImageKeys); err != nil {
			return domain.MealEntry{}, fmt.Errorf("decode image_keys of meal %d: %w", m.ID, err)
		}
	}
	return m, nil
}

func collectAppMeals(rows pgx.Rows) ([]domain.MealEntry, error) {
	defer rows.Close()
	var out []domain.MealEntry
	for rows.Next() {
		m, err := scanAppMeal(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, m)
	}
	return out, rows.Err()
}

// GetAppMeal fetches one meal of the user with its water and sync version; ErrMealNotFound for a
// foreign or unknown id.
func (s *Store) GetAppMeal(ctx context.Context, tgUserID, mealID int64) (domain.MealEntry, error) {
	m, err := scanAppMeal(s.pool.QueryRow(ctx, `SELECT `+appMealCols+` FROM meal_entries m
		WHERE m.id = $1 AND m.tg_user_id = $2`, mealID, tgUserID))
	if errors.Is(err, pgx.ErrNoRows) {
		return domain.MealEntry{}, ErrMealNotFound
	}
	if err != nil {
		return domain.MealEntry{}, fmt.Errorf("get meal: %w", err)
	}
	return m, nil
}

// MealsBetween returns the user's meals eaten in [from, to), oldest first.
func (s *Store) MealsBetween(ctx context.Context, tgUserID int64, from, to time.Time) ([]domain.MealEntry, error) {
	rows, err := s.pool.Query(ctx, `SELECT `+appMealCols+` FROM meal_entries m
		WHERE m.tg_user_id = $1 AND m.eaten_at >= $2 AND m.eaten_at < $3
		ORDER BY m.eaten_at, m.id`, tgUserID, from, to)
	if err != nil {
		return nil, fmt.Errorf("meals between: %w", err)
	}
	out, err := collectAppMeals(rows)
	if err != nil {
		return nil, fmt.Errorf("meals between: %w", err)
	}
	return out, nil
}

// mealsByIDs loads the user's meals with these ids (order not kept).
func (s *Store) mealsByIDs(ctx context.Context, tgUserID int64, ids []int64) ([]domain.MealEntry, error) {
	if len(ids) == 0 {
		return nil, nil
	}
	rows, err := s.pool.Query(ctx, `SELECT `+appMealCols+` FROM meal_entries m
		WHERE m.tg_user_id = $1 AND m.id = ANY($2)`, tgUserID, ids)
	if err != nil {
		return nil, fmt.Errorf("meals by ids: %w", err)
	}
	return collectAppMeals(rows)
}

// DayRow is one calendar day of a ListDays range.
type DayRow struct {
	Day                                  time.Time // civil date
	Entries                              int
	Kcal, ProteinG, FatG, CarbsG, FiberG float64
	WaterML                              int
	DeltaKcal                            int // Σ day_adjustments of the day
}

// DayRows summarises every calendar day in [from, to] (civil dates, inclusive) in zone, oldest first,
// days without entries included — in one query.
func (s *Store) DayRows(ctx context.Context, tgUserID int64, zone string, from, to time.Time) ([]DayRow, error) {
	rows, err := s.pool.Query(ctx, `
		WITH d AS (
			SELECT generate_series($3::date::timestamp, $4::date::timestamp, interval '1 day')::date AS day
		), b AS (
			SELECT ($3::date::timestamp AT TIME ZONE $2) AS lo, (($4::date + 1)::timestamp AT TIME ZONE $2) AS hi
		), m AS (
			SELECT (m.eaten_at AT TIME ZONE $2)::date AS day, COUNT(*) AS n,
			       SUM(m.total_kcal) AS k, SUM(m.total_protein_g) AS p, SUM(m.total_fat_g) AS f,
			       SUM(m.total_carbs_g) AS c, SUM(m.total_fiber_g) AS fi
			FROM meal_entries m, b
			WHERE m.tg_user_id = $1 AND m.eaten_at >= b.lo AND m.eaten_at < b.hi
			GROUP BY 1
		), w AS (
			SELECT (w.drunk_at AT TIME ZONE $2)::date AS day, SUM(w.ml) AS ml
			FROM water_entries w, b
			WHERE w.tg_user_id = $1 AND w.drunk_at >= b.lo AND w.drunk_at < b.hi
			GROUP BY 1
		), a AS (
			SELECT day, SUM(delta_kcal) AS delta
			FROM day_adjustments
			WHERE tg_user_id = $1 AND day >= $3::date AND day <= $4::date
			GROUP BY day
		)
		SELECT d.day, COALESCE(m.n, 0)::int,
		       COALESCE(m.k, 0)::float8, COALESCE(m.p, 0)::float8, COALESCE(m.f, 0)::float8,
		       COALESCE(m.c, 0)::float8, COALESCE(m.fi, 0)::float8,
		       COALESCE(w.ml, 0)::int, COALESCE(a.delta, 0)::int
		FROM d
		LEFT JOIN m ON m.day = d.day
		LEFT JOIN w ON w.day = d.day
		LEFT JOIN a ON a.day = d.day
		ORDER BY d.day
	`, tgUserID, zone, from, to)
	if err != nil {
		return nil, fmt.Errorf("day rows: %w", err)
	}
	defer rows.Close()
	var out []DayRow
	for rows.Next() {
		var r DayRow
		if err := rows.Scan(&r.Day, &r.Entries, &r.Kcal, &r.ProteinG, &r.FatG, &r.CarbsG, &r.FiberG, &r.WaterML, &r.DeltaKcal); err != nil {
			return nil, fmt.Errorf("day rows: %w", err)
		}
		out = append(out, r)
	}
	return out, rows.Err()
}

// OpenDraftCount is how many of the user's drafts wait for them: ready, with a question, or failed.
func (s *Store) OpenDraftCount(ctx context.Context, tgUserID int64) (int, error) {
	var n int
	if err := s.pool.QueryRow(ctx, `SELECT COUNT(*) FROM meal_drafts
		WHERE tg_user_id = $1 AND status IN ('ready', 'needs_answer', 'failed')`, tgUserID).Scan(&n); err != nil {
		return 0, fmt.Errorf("open drafts: %w", err)
	}
	return n, nil
}

// PhotoInfo is what the app's uploads know about a stored photo.
type PhotoInfo struct {
	Width, Height int
	TakenAt       time.Time // zero = unknown
}

// PhotoInfos looks the user's uploads up by object key; keys without an upload (Telegram photos) are
// simply absent from the map.
func (s *Store) PhotoInfos(ctx context.Context, tgUserID int64, keys []string) (map[string]PhotoInfo, error) {
	out := map[string]PhotoInfo{}
	if len(keys) == 0 {
		return out, nil
	}
	rows, err := s.pool.Query(ctx, `SELECT DISTINCT ON (object_key) object_key, width, height, taken_at
		FROM uploads WHERE tg_user_id = $1 AND object_key = ANY($2)
		ORDER BY object_key, created_at`, tgUserID, keys)
	if err != nil {
		return nil, fmt.Errorf("photo infos: %w", err)
	}
	defer rows.Close()
	for rows.Next() {
		var key string
		var p PhotoInfo
		var taken *time.Time
		if err := rows.Scan(&key, &p.Width, &p.Height, &taken); err != nil {
			return nil, fmt.Errorf("photo infos: %w", err)
		}
		if taken != nil {
			p.TakenAt = *taken
		}
		out[key] = p
	}
	return out, rows.Err()
}
