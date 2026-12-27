package postgres

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// InsertMeal stores one MealEntry and returns the assigned id.
func (s *Store) InsertMeal(ctx context.Context, m domain.MealEntry) (int64, error) {
	itemsJSON, err := json.Marshal(m.Items)
	if err != nil {
		return 0, fmt.Errorf("marshal items: %w", err)
	}
	keysJSON, err := json.Marshal(stringSlice(m.ImageKeys))
	if err != nil {
		return 0, fmt.Errorf("marshal image_keys: %w", err)
	}
	var id int64
	err = s.pool.QueryRow(ctx, `
		INSERT INTO meal_entries
			(tg_user_id, eaten_at, description, total_kcal, total_protein_g, total_fat_g, total_carbs_g,
			 confidence, source, items, image_keys, raw_agent_json, tg_message_id, total_fiber_g)
		VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,NULLIF($13,0),$14)
		RETURNING id
	`,
		m.TGUserID, m.EatenAt, m.Description,
		m.TotalKcal, m.TotalProteinG, m.TotalFatG, m.TotalCarbsG,
		string(m.Confidence), string(m.Source),
		itemsJSON, keysJSON, m.RawAgentJSON, m.TGMessageID,
		m.TotalFiberG,
	).Scan(&id)
	if err != nil {
		return 0, fmt.Errorf("insert meal: %w", err)
	}
	return id, nil
}

// stringSlice forces nil → empty array so JSONB column gets [] not NULL.
func stringSlice(s []string) []string {
	if s == nil {
		return []string{}
	}
	return s
}

// UpdateMeal overwrites mutable fields of an existing meal. Used by the agent
// when the user edits an entry by replying to the bot's confirmation.
func (s *Store) UpdateMeal(ctx context.Context, m domain.MealEntry) error {
	if m.ID == 0 {
		return errors.New("UpdateMeal: ID is zero")
	}
	itemsJSON, err := json.Marshal(m.Items)
	if err != nil {
		return fmt.Errorf("marshal items: %w", err)
	}
	keysJSON, err := json.Marshal(stringSlice(m.ImageKeys))
	if err != nil {
		return fmt.Errorf("marshal image_keys: %w", err)
	}
	tag, err := s.pool.Exec(ctx, `
		UPDATE meal_entries
		SET eaten_at        = $2,
		    description     = $3,
		    total_kcal      = $4,
		    total_protein_g = $5,
		    total_fat_g     = $6,
		    total_carbs_g   = $7,
		    confidence      = $8,
		    source          = $9,
		    items           = $10,
		    image_keys      = $11,
		    total_fiber_g   = $13
		WHERE id = $1 AND tg_user_id = $12
	`,
		m.ID, m.EatenAt, m.Description,
		m.TotalKcal, m.TotalProteinG, m.TotalFatG, m.TotalCarbsG,
		string(m.Confidence), string(m.Source),
		itemsJSON, keysJSON, m.TGUserID, m.TotalFiberG,
	)
	if err != nil {
		return fmt.Errorf("update meal: %w", err)
	}
	if tag.RowsAffected() == 0 {
		return ErrMealNotFound
	}
	return nil
}

// GetMeal fetches a single meal by id, scoped to user (so the model can't
// "edit" someone else's entry even if it were given a mismatched id).
// COALESCE wraps nullable columns so a row created before bot_message_id /
// tg_message_id were tracked doesn't fail the scan.
func (s *Store) GetMeal(ctx context.Context, mealID, tgUserID int64) (domain.MealEntry, error) {
	var m domain.MealEntry
	var itemsJSON, keysJSON []byte
	err := s.pool.QueryRow(ctx, `
		SELECT id, tg_user_id, eaten_at, description,
		       total_kcal, total_protein_g, total_fat_g, total_carbs_g, total_fiber_g,
		       COALESCE(confidence, ''),
		       source, items, image_keys,
		       COALESCE(tg_message_id, 0),
		       COALESCE(bot_message_id, 0),
		       created_at, change_seq, updated_at
		FROM meal_entries
		WHERE id = $1 AND tg_user_id = $2
	`, mealID, tgUserID).Scan(
		&m.ID, &m.TGUserID, &m.EatenAt, &m.Description,
		&m.TotalKcal, &m.TotalProteinG, &m.TotalFatG, &m.TotalCarbsG, &m.TotalFiberG,
		&m.Confidence, &m.Source, &itemsJSON, &keysJSON,
		&m.TGMessageID, &m.BotMessageID, &m.CreatedAt, &m.ChangeSeq, &m.UpdatedAt,
	)
	if errors.Is(err, pgx.ErrNoRows) {
		return domain.MealEntry{}, ErrMealNotFound
	}
	if err != nil {
		return domain.MealEntry{}, fmt.Errorf("get meal: %w", err)
	}
	if err := json.Unmarshal(itemsJSON, &m.Items); err != nil {
		return domain.MealEntry{}, fmt.Errorf("decode items: %w", err)
	}
	if len(keysJSON) > 0 {
		if err := json.Unmarshal(keysJSON, &m.ImageKeys); err != nil {
			return domain.MealEntry{}, fmt.Errorf("decode image_keys: %w", err)
		}
	}
	return m, nil
}

// RegisterBotMessage records that bot_message_id (in chat_id) is part of the
// thread for meal_id. The next time the user replies to that bot message, we
// can route the reply back to the right meal.
func (s *Store) RegisterBotMessage(ctx context.Context, chatID, botMessageID, mealID, tgUserID int64) error {
	_, err := s.pool.Exec(ctx, `
		INSERT INTO meal_bot_messages (chat_id, bot_message_id, meal_id, tg_user_id)
		VALUES ($1, $2, $3, $4)
		ON CONFLICT (chat_id, bot_message_id) DO NOTHING
	`, chatID, botMessageID, mealID, tgUserID)
	if err != nil {
		return fmt.Errorf("register bot message: %w", err)
	}
	// Also bump the meal's "latest bot message" pointer so /undo / inspection
	// know where the most recent reply went.
	_, err = s.pool.Exec(ctx, `UPDATE meal_entries SET bot_message_id = $1 WHERE id = $2`, botMessageID, mealID)
	return err
}

// LookupMealByBotMessage finds the meal_id linked to the given bot message,
// or ErrMealNotFound if none.
func (s *Store) LookupMealByBotMessage(ctx context.Context, chatID, botMessageID int64) (int64, int64, error) {
	var mealID, tgUserID int64
	err := s.pool.QueryRow(ctx, `
		SELECT meal_id, tg_user_id FROM meal_bot_messages
		WHERE chat_id = $1 AND bot_message_id = $2
	`, chatID, botMessageID).Scan(&mealID, &tgUserID)
	if errors.Is(err, pgx.ErrNoRows) {
		return 0, 0, ErrMealNotFound
	}
	if err != nil {
		return 0, 0, fmt.Errorf("lookup meal by bot msg: %w", err)
	}
	return mealID, tgUserID, nil
}

// AppendThreadTurn writes one turn of the meal's conversation log. Used as
// audit / future "show me how this entry was built" feature — NOT replayed
// into the agent (the agent gets a fresh snapshot of the meal each turn).
func (s *Store) AppendThreadTurn(ctx context.Context, mealID int64, role, text string, imageKeys []string) error {
	keysJSON, err := json.Marshal(stringSlice(imageKeys))
	if err != nil {
		return err
	}
	_, err = s.pool.Exec(ctx, `
		INSERT INTO meal_threads (meal_id, seq, role, text, image_keys)
		SELECT $1, COALESCE(MAX(seq), 0) + 1, $2, $3, $4
		FROM meal_threads WHERE meal_id = $1
	`, mealID, role, text, keysJSON)
	if err != nil {
		return fmt.Errorf("append thread turn: %w", err)
	}
	return nil
}

var ErrMealNotFound = errors.New("meal not found")

// --- summary bot messages (multi-meal edit anchor) ---

// RegisterSummaryMessage records that bot_message_id (in chat_id) is a
// "summary" listing the given meal IDs. Subsequent user replies to that
// message can be routed back to the agent in multi-edit mode with this
// list as the allowed set.
func (s *Store) RegisterSummaryMessage(ctx context.Context, chatID, botMessageID, tgUserID int64, mealIDs []int64, kind string) error {
	if len(mealIDs) == 0 {
		return nil
	}
	idsJSON, err := json.Marshal(mealIDs)
	if err != nil {
		return err
	}
	_, err = s.pool.Exec(ctx, `
		INSERT INTO summary_bot_messages (chat_id, bot_message_id, tg_user_id, meal_ids, kind)
		VALUES ($1,$2,$3,$4,$5)
		ON CONFLICT (chat_id, bot_message_id) DO NOTHING
	`, chatID, botMessageID, tgUserID, idsJSON, kind)
	if err != nil {
		return fmt.Errorf("register summary message: %w", err)
	}
	return nil
}

// LookupSummaryByBotMessage returns the list of meal_ids the bot listed in
// that message, or ErrMealNotFound if it isn't a known summary.
func (s *Store) LookupSummaryByBotMessage(ctx context.Context, chatID, botMessageID int64) ([]int64, int64, error) {
	var raw []byte
	var tgUserID int64
	err := s.pool.QueryRow(ctx, `
		SELECT meal_ids, tg_user_id FROM summary_bot_messages
		WHERE chat_id = $1 AND bot_message_id = $2
	`, chatID, botMessageID).Scan(&raw, &tgUserID)
	if errors.Is(err, pgx.ErrNoRows) {
		return nil, 0, ErrMealNotFound
	}
	if err != nil {
		return nil, 0, fmt.Errorf("lookup summary: %w", err)
	}
	var ids []int64
	if err := json.Unmarshal(raw, &ids); err != nil {
		return nil, 0, fmt.Errorf("decode meal_ids: %w", err)
	}
	return ids, tgUserID, nil
}

// TodaySummary returns the aggregate for the user's local "today".
// We compute the day boundary in Postgres using the user's stored timezone.
func (s *Store) TodaySummary(ctx context.Context, tgUserID int64) (domain.DaySummary, error) {
	return s.dailySummary(ctx, tgUserID, 0)
}

// DaySummary returns the aggregate for "today - daysAgo" in the user's timezone.
func (s *Store) DaySummary(ctx context.Context, tgUserID int64, daysAgo int) (domain.DaySummary, error) {
	return s.dailySummary(ctx, tgUserID, daysAgo)
}

func (s *Store) dailySummary(ctx context.Context, tgUserID int64, daysAgo int) (domain.DaySummary, error) {
	var sum domain.DaySummary
	err := s.pool.QueryRow(ctx, `
		SELECT
			((NOW() AT TIME ZONE u.timezone)::date - $2::int) AS day,
			COUNT(m.id) AS n,
			COALESCE(SUM(m.total_kcal),      0) AS k,
			COALESCE(SUM(m.total_protein_g), 0) AS p,
			COALESCE(SUM(m.total_fat_g),     0) AS f,
			COALESCE(SUM(m.total_carbs_g),   0) AS c,
			COALESCE(SUM(m.total_fiber_g),   0) AS fi
		FROM users u
		LEFT JOIN meal_entries m
		       ON m.tg_user_id = u.tg_user_id
		      AND (m.eaten_at AT TIME ZONE u.timezone)::date
		          = ((NOW() AT TIME ZONE u.timezone)::date - $2::int)
		WHERE u.tg_user_id = $1
		GROUP BY u.timezone
	`, tgUserID, daysAgo).Scan(&sum.Day, &sum.Entries, &sum.TotalKcal, &sum.TotalProteinG, &sum.TotalFatG, &sum.TotalCarbsG, &sum.TotalFiberG)
	if errors.Is(err, pgx.ErrNoRows) {
		// User exists but no rows joined → return zero summary anchored on today
		sum.Day = time.Now().UTC().AddDate(0, 0, -daysAgo)
		return sum, nil
	}
	if err != nil {
		return domain.DaySummary{}, fmt.Errorf("today summary: %w", err)
	}
	return sum, nil
}

// RangeSummary returns daily summaries for the last `days` calendar days
// (in the user's tz), most-recent first.
func (s *Store) RangeSummary(ctx context.Context, tgUserID int64, days int) ([]domain.DaySummary, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT
			(m.eaten_at AT TIME ZONE u.timezone)::date AS day,
			COUNT(*) AS n,
			COALESCE(SUM(m.total_kcal),      0) AS k,
			COALESCE(SUM(m.total_protein_g), 0) AS p,
			COALESCE(SUM(m.total_fat_g),     0) AS f,
			COALESCE(SUM(m.total_carbs_g),   0) AS c,
			COALESCE(SUM(m.total_fiber_g),   0) AS fi
		FROM meal_entries m
		JOIN users u ON u.tg_user_id = m.tg_user_id
		WHERE m.tg_user_id = $1
		  AND (m.eaten_at AT TIME ZONE u.timezone)::date
		      > ((NOW() AT TIME ZONE u.timezone)::date - $2::int)
		  AND (m.eaten_at AT TIME ZONE u.timezone)::date
		      <= (NOW() AT TIME ZONE u.timezone)::date
		GROUP BY day
		ORDER BY day DESC
	`, tgUserID, days)
	if err != nil {
		return nil, fmt.Errorf("range summary: %w", err)
	}
	defer rows.Close()
	var out []domain.DaySummary
	for rows.Next() {
		var d domain.DaySummary
		if err := rows.Scan(&d.Day, &d.Entries, &d.TotalKcal, &d.TotalProteinG, &d.TotalFatG, &d.TotalCarbsG, &d.TotalFiberG); err != nil {
			return nil, err
		}
		out = append(out, d)
	}
	return out, rows.Err()
}

// MealsInRange returns all meal rows from the last `days` calendar days in
// the user's timezone, newest first. Used by /week to enumerate every
// entry (not just per-day totals) so the user can reply to the summary
// and reference any meal by #ID.
func (s *Store) MealsInRange(ctx context.Context, tgUserID int64, days int) ([]RecentMealRow, error) {
	if days <= 0 {
		days = 7
	}
	rows, err := s.pool.Query(ctx, `
		SELECT m.id, m.eaten_at, m.description, m.total_kcal, m.total_protein_g, m.total_fat_g, m.total_carbs_g, m.total_fiber_g, COALESCE(m.confidence,'')
		FROM meal_entries m
		JOIN users u ON u.tg_user_id = m.tg_user_id
		WHERE m.tg_user_id = $1
		  AND (m.eaten_at AT TIME ZONE u.timezone)::date
		      > ((NOW() AT TIME ZONE u.timezone)::date - $2::int)
		  AND (m.eaten_at AT TIME ZONE u.timezone)::date
		      <= (NOW() AT TIME ZONE u.timezone)::date
		ORDER BY m.eaten_at DESC
	`, tgUserID, days)
	if err != nil {
		return nil, fmt.Errorf("meals in range: %w", err)
	}
	defer rows.Close()
	var out []RecentMealRow
	for rows.Next() {
		var r RecentMealRow
		if err := rows.Scan(&r.ID, &r.EatenAt, &r.Description, &r.TotalKcal, &r.TotalProteinG, &r.TotalFatG, &r.TotalCarbsG, &r.TotalFiberG, &r.Confidence); err != nil {
			return nil, err
		}
		out = append(out, r)
	}
	return out, rows.Err()
}

// MealsForDay returns all meal rows for "today - daysAgo" in the user's
// timezone, ordered by time within the day (oldest first → matches reading
// order in /today). Used by command renderer to enumerate the day's meals.
func (s *Store) MealsForDay(ctx context.Context, tgUserID int64, daysAgo int) ([]RecentMealRow, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT m.id, m.eaten_at, m.description, m.total_kcal, m.total_protein_g, m.total_fat_g, m.total_carbs_g, m.total_fiber_g, COALESCE(m.confidence,'')
		FROM meal_entries m
		JOIN users u ON u.tg_user_id = m.tg_user_id
		WHERE m.tg_user_id = $1
		  AND (m.eaten_at AT TIME ZONE u.timezone)::date
		      = ((NOW() AT TIME ZONE u.timezone)::date - $2::int)
		ORDER BY m.eaten_at ASC
	`, tgUserID, daysAgo)
	if err != nil {
		return nil, fmt.Errorf("meals for day: %w", err)
	}
	defer rows.Close()
	var out []RecentMealRow
	for rows.Next() {
		var r RecentMealRow
		if err := rows.Scan(&r.ID, &r.EatenAt, &r.Description, &r.TotalKcal, &r.TotalProteinG, &r.TotalFatG, &r.TotalCarbsG, &r.TotalFiberG, &r.Confidence); err != nil {
			return nil, err
		}
		out = append(out, r)
	}
	return out, rows.Err()
}

// RecentMealRow is what the agent sees through the get_recent_meals tool.
// Items are not included — keep the payload small.
type RecentMealRow struct {
	ID            int64     `json:"id"`
	EatenAt       time.Time `json:"eaten_at"`
	Description   string    `json:"description"`
	TotalKcal     float64   `json:"total_kcal"`
	TotalProteinG float64   `json:"total_protein_g"`
	TotalFatG     float64   `json:"total_fat_g"`
	TotalCarbsG   float64   `json:"total_carbs_g"`
	TotalFiberG   float64   `json:"total_fiber_g"`
	Confidence    string    `json:"confidence"`
}

// RecentMeals returns up to `limit` last meals of the user, newest first,
// scoped to the last `days` calendar days.
func (s *Store) RecentMeals(ctx context.Context, tgUserID int64, days, limit int) ([]RecentMealRow, error) {
	if limit <= 0 {
		limit = 20
	}
	if days <= 0 {
		days = 7
	}
	rows, err := s.pool.Query(ctx, `
		SELECT id, eaten_at, description, total_kcal, total_protein_g, total_fat_g, total_carbs_g, total_fiber_g, COALESCE(confidence,'')
		FROM meal_entries
		WHERE tg_user_id = $1
		  AND eaten_at > NOW() - ($2::int * INTERVAL '1 day')
		  AND eaten_at <= NOW() + INTERVAL '1 hour'
		ORDER BY eaten_at DESC
		LIMIT $3
	`, tgUserID, days, limit)
	if err != nil {
		return nil, fmt.Errorf("recent meals: %w", err)
	}
	defer rows.Close()
	var out []RecentMealRow
	for rows.Next() {
		var r RecentMealRow
		if err := rows.Scan(&r.ID, &r.EatenAt, &r.Description, &r.TotalKcal, &r.TotalProteinG, &r.TotalFatG, &r.TotalCarbsG, &r.TotalFiberG, &r.Confidence); err != nil {
			return nil, err
		}
		out = append(out, r)
	}
	return out, rows.Err()
}

// FindSimilarMeals does a substring match on description. Cheap and good enough
// for MVP — swap for pg_trgm when results get noisy.
func (s *Store) FindSimilarMeals(ctx context.Context, tgUserID int64, query string, limit int) ([]RecentMealRow, error) {
	if limit <= 0 {
		limit = 3
	}
	rows, err := s.pool.Query(ctx, `
		SELECT id, eaten_at, description, total_kcal, total_protein_g, total_fat_g, total_carbs_g, total_fiber_g, COALESCE(confidence,'')
		FROM meal_entries
		WHERE tg_user_id = $1
		  AND description ILIKE '%' || $2 || '%'
		ORDER BY eaten_at DESC
		LIMIT $3
	`, tgUserID, query, limit)
	if err != nil {
		return nil, fmt.Errorf("find similar: %w", err)
	}
	defer rows.Close()
	var out []RecentMealRow
	for rows.Next() {
		var r RecentMealRow
		if err := rows.Scan(&r.ID, &r.EatenAt, &r.Description, &r.TotalKcal, &r.TotalProteinG, &r.TotalFatG, &r.TotalCarbsG, &r.TotalFiberG, &r.Confidence); err != nil {
			return nil, err
		}
		out = append(out, r)
	}
	return out, rows.Err()
}

// UndoLast deletes the user's most recent meal entry and returns its description
// + totals for the ack message. Returns ErrNoMealsToUndo if there is nothing.
func (s *Store) UndoLast(ctx context.Context, tgUserID int64) (RecentMealRow, error) {
	var r RecentMealRow
	err := s.pool.QueryRow(ctx, `
		WITH last AS (
			SELECT id FROM meal_entries
			WHERE tg_user_id = $1
			ORDER BY eaten_at DESC
			LIMIT 1
		)
		DELETE FROM meal_entries m
		USING last
		WHERE m.id = last.id
		RETURNING m.id, m.eaten_at, m.description, m.total_kcal, m.total_protein_g, m.total_fat_g, m.total_carbs_g, m.total_fiber_g, COALESCE(m.confidence,'')
	`, tgUserID).Scan(&r.ID, &r.EatenAt, &r.Description, &r.TotalKcal, &r.TotalProteinG, &r.TotalFatG, &r.TotalCarbsG, &r.TotalFiberG, &r.Confidence)
	if errors.Is(err, pgx.ErrNoRows) {
		return RecentMealRow{}, ErrNoMealsToUndo
	}
	if err != nil {
		return RecentMealRow{}, fmt.Errorf("undo last: %w", err)
	}
	return r, nil
}

var ErrNoMealsToUndo = errors.New("no meals to undo")

// MoveMeal shifts the eaten_at of a meal by daysBack calendar days (positive
// = earlier, negative = later). Preserves the time-of-day inside the row,
// so "today 09:00" with daysBack=1 becomes "yesterday 09:00".
func (s *Store) MoveMeal(ctx context.Context, mealID, tgUserID int64, daysBack int) (time.Time, error) {
	var newAt time.Time
	err := s.pool.QueryRow(ctx, `
		UPDATE meal_entries
		SET eaten_at = eaten_at - ($3::int * INTERVAL '1 day')
		WHERE id = $1 AND tg_user_id = $2
		RETURNING eaten_at
	`, mealID, tgUserID, daysBack).Scan(&newAt)
	if errors.Is(err, pgx.ErrNoRows) {
		return time.Time{}, ErrMealNotFound
	}
	if err != nil {
		return time.Time{}, fmt.Errorf("move meal: %w", err)
	}
	return newAt, nil
}

// DeleteMeal removes a meal by id (scoped to user). Returns the description
// and totals of the deleted row so the bot can produce a meaningful ack.
func (s *Store) DeleteMeal(ctx context.Context, mealID, tgUserID int64) (RecentMealRow, error) {
	var r RecentMealRow
	err := s.pool.QueryRow(ctx, `
		DELETE FROM meal_entries
		WHERE id = $1 AND tg_user_id = $2
		RETURNING id, eaten_at, description, total_kcal, total_protein_g, total_fat_g, total_carbs_g, total_fiber_g, COALESCE(confidence,'')
	`, mealID, tgUserID).Scan(&r.ID, &r.EatenAt, &r.Description, &r.TotalKcal, &r.TotalProteinG, &r.TotalFatG, &r.TotalCarbsG, &r.TotalFiberG, &r.Confidence)
	if errors.Is(err, pgx.ErrNoRows) {
		return RecentMealRow{}, ErrMealNotFound
	}
	if err != nil {
		return RecentMealRow{}, fmt.Errorf("delete meal: %w", err)
	}
	return r, nil
}

// MealEdit is a structured edit of a saved meal from the app; nil fields stay as they are.
type MealEdit struct {
	Description *string
	EatenAt     *time.Time
	Items       []domain.MealItem // nil = unchanged; otherwise replaces all items, totals are recomputed
}

// EditMeal applies a structured edit in one transaction and returns the meal as saved (new sync
// version included). Moving the meal in time moves the water that came with it too, so the tea stays
// on the same day as the breakfast. ErrMealNotFound for a foreign or unknown id.
func (s *Store) EditMeal(ctx context.Context, tgUserID, mealID int64, e MealEdit) (domain.MealEntry, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return domain.MealEntry{}, fmt.Errorf("edit meal: %w", err)
	}
	defer func() { _ = tx.Rollback(ctx) }()

	m, err := scanAppMeal(tx.QueryRow(ctx, `SELECT `+appMealCols+` FROM meal_entries m
		WHERE m.id = $1 AND m.tg_user_id = $2 FOR UPDATE OF m`, mealID, tgUserID))
	if errors.Is(err, pgx.ErrNoRows) {
		return domain.MealEntry{}, ErrMealNotFound
	}
	if err != nil {
		return domain.MealEntry{}, fmt.Errorf("edit meal: %w", err)
	}
	oldAt := m.EatenAt
	if e.Description != nil {
		m.Description = *e.Description
	}
	if e.EatenAt != nil {
		m.EatenAt = *e.EatenAt
	}
	if e.Items != nil {
		m.Items = e.Items
		m.SumTotals()
	}
	itemsJSON, err := json.Marshal(m.Items)
	if err != nil {
		return domain.MealEntry{}, fmt.Errorf("marshal items: %w", err)
	}
	if _, err := tx.Exec(ctx, `
		UPDATE meal_entries
		SET eaten_at = $3, description = $4, items = $5,
		    total_kcal = $6, total_protein_g = $7, total_fat_g = $8, total_carbs_g = $9, total_fiber_g = $10
		WHERE id = $1 AND tg_user_id = $2
	`, mealID, tgUserID, m.EatenAt, m.Description, itemsJSON,
		m.TotalKcal, m.TotalProteinG, m.TotalFatG, m.TotalCarbsG, m.TotalFiberG); err != nil {
		return domain.MealEntry{}, fmt.Errorf("edit meal: %w", err)
	}
	if !m.EatenAt.Equal(oldAt) {
		if _, err := tx.Exec(ctx, `UPDATE water_entries SET drunk_at = drunk_at + ($2::timestamptz - $3::timestamptz)
			WHERE meal_id = $1`, mealID, m.EatenAt, oldAt); err != nil {
			return domain.MealEntry{}, fmt.Errorf("edit meal: move its water: %w", err)
		}
	}
	saved, err := scanAppMeal(tx.QueryRow(ctx, `SELECT `+appMealCols+` FROM meal_entries m WHERE m.id = $1`, mealID))
	if err != nil {
		return domain.MealEntry{}, fmt.Errorf("edit meal: reload: %w", err)
	}
	if err := tx.Commit(ctx); err != nil {
		return domain.MealEntry{}, fmt.Errorf("edit meal: %w", err)
	}
	return saved, nil
}

// DeleteAppMeal removes a meal (its water cascades) and returns it as it was. ErrMealNotFound for a
// foreign or unknown id.
func (s *Store) DeleteAppMeal(ctx context.Context, tgUserID, mealID int64) (domain.MealEntry, error) {
	return s.deleteAppMeal(ctx, tgUserID, `m.id = $2`, mealID)
}

// UndoLastAppMeal removes the meal with the latest eaten_at (the bot's /undo) and returns it;
// ErrNoMealsToUndo when the diary is empty.
func (s *Store) UndoLastAppMeal(ctx context.Context, tgUserID int64) (domain.MealEntry, error) {
	m, err := s.deleteAppMeal(ctx, tgUserID, `TRUE ORDER BY m.eaten_at DESC, m.id DESC LIMIT 1`)
	if errors.Is(err, ErrMealNotFound) {
		return domain.MealEntry{}, ErrNoMealsToUndo
	}
	return m, err
}

func (s *Store) deleteAppMeal(ctx context.Context, tgUserID int64, where string, args ...any) (domain.MealEntry, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return domain.MealEntry{}, fmt.Errorf("delete meal: %w", err)
	}
	defer func() { _ = tx.Rollback(ctx) }()
	m, err := scanAppMeal(tx.QueryRow(ctx, `SELECT `+appMealCols+` FROM meal_entries m
		WHERE m.tg_user_id = $1 AND `+where+` FOR UPDATE OF m`, append([]any{tgUserID}, args...)...))
	if errors.Is(err, pgx.ErrNoRows) {
		return domain.MealEntry{}, ErrMealNotFound
	}
	if err != nil {
		return domain.MealEntry{}, fmt.Errorf("delete meal: %w", err)
	}
	if _, err := tx.Exec(ctx, `DELETE FROM meal_entries WHERE id = $1`, m.ID); err != nil {
		return domain.MealEntry{}, fmt.Errorf("delete meal: %w", err)
	}
	if err := tx.Commit(ctx); err != nil {
		return domain.MealEntry{}, fmt.Errorf("delete meal: %w", err)
	}
	return m, nil
}
