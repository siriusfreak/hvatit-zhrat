package postgres

import (
	"context"
	"errors"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"
)

// UserUsageRow is one line of the admin's overview: who the person is and
// how much they actually use the bot or the app.
type UserUsageRow struct {
	TGUserID   int64 // negative for an account made in the app without Telegram
	Username   string
	FirstName  string
	Access     string
	CreatedAt  time.Time
	TargetsSet bool

	Meals     int        // entries ever
	MealsWeek int        // entries in the last 7 days
	LastMeal  *time.Time // nil when they never logged anything
	Receipts  int
	Waters    int
	Days      int // distinct days with at least one entry

	AppAccount      bool   // signed in to the app (has a Keycloak account)
	AccountName     string // display name of the app account
	AccountUsername string // Keycloak username of the app account
	OpenDrafts      int    // drafts that wait for the person: ready, needs_answer, failed
}

// usersWithUsageSQL computes the counters per user in subqueries joined once, so the cost does not grow
// with the number of users on the admin's screen.
const usersWithUsageSQL = `
	SELECT u.tg_user_id,
	       COALESCE(u.username, ''),
	       COALESCE(u.first_name, ''),
	       COALESCE(u.access, 'pending'),
	       u.created_at,
	       (u.daily_kcal > 0) AS targets_set,
	       COALESCE(m.total, 0),
	       COALESCE(m.week, 0),
	       m.last_at,
	       COALESCE(r.cnt, 0),
	       COALESCE(w.cnt, 0),
	       COALESCE(m.days, 0),
	       (a.sub IS NOT NULL),
	       COALESCE(a.display_name, ''),
	       COALESCE(a.username, ''),
	       COALESCE(d.open, 0)
	FROM users u
	LEFT JOIN accounts a ON a.tg_user_id = u.tg_user_id
	LEFT JOIN (
		SELECT tg_user_id,
		       COUNT(*) AS total,
		       COUNT(*) FILTER (WHERE eaten_at >= NOW() - INTERVAL '7 days') AS week,
		       COUNT(DISTINCT eaten_at::date) AS days,
		       MAX(eaten_at) AS last_at
		FROM meal_entries GROUP BY tg_user_id
	) m ON m.tg_user_id = u.tg_user_id
	LEFT JOIN (
		SELECT tg_user_id, COUNT(*) AS cnt FROM receipts GROUP BY tg_user_id
	) r ON r.tg_user_id = u.tg_user_id
	LEFT JOIN (
		SELECT tg_user_id, COUNT(*) AS cnt FROM water_entries GROUP BY tg_user_id
	) w ON w.tg_user_id = u.tg_user_id
	LEFT JOIN (
		SELECT tg_user_id, COUNT(*) AS open FROM meal_drafts
		WHERE status IN ('ready', 'needs_answer', 'failed') GROUP BY tg_user_id
	) d ON d.tg_user_id = u.tg_user_id`

func scanUsage(rows pgx.Rows) (UserUsageRow, error) {
	var u UserUsageRow
	err := rows.Scan(&u.TGUserID, &u.Username, &u.FirstName, &u.Access, &u.CreatedAt,
		&u.TargetsSet, &u.Meals, &u.MealsWeek, &u.LastMeal, &u.Receipts, &u.Waters, &u.Days,
		&u.AppAccount, &u.AccountName, &u.AccountUsername, &u.OpenDrafts)
	return u, err
}

// UsersWithUsage returns every known user — Telegram users and accounts made in the app (negative ids) —
// with their counters, the most recently active first.
func (s *Store) UsersWithUsage(ctx context.Context, limit int) ([]UserUsageRow, error) {
	if limit <= 0 || limit > 500 {
		limit = 100
	}
	rows, err := s.pool.Query(ctx, usersWithUsageSQL+`
		ORDER BY m.last_at DESC NULLS LAST, u.created_at DESC
		LIMIT $1`, limit)
	if err != nil {
		return nil, fmt.Errorf("users with usage: %w", err)
	}
	defer rows.Close()

	var out []UserUsageRow
	for rows.Next() {
		u, err := scanUsage(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, u)
	}
	return out, rows.Err()
}

// UserUsage is the overview line of one user, or ErrUserNotFound.
func (s *Store) UserUsage(ctx context.Context, userID int64) (UserUsageRow, error) {
	rows, err := s.pool.Query(ctx, usersWithUsageSQL+` WHERE u.tg_user_id = $1`, userID)
	if err != nil {
		return UserUsageRow{}, fmt.Errorf("user usage: %w", err)
	}
	defer rows.Close()
	if !rows.Next() {
		if err := rows.Err(); err != nil {
			return UserUsageRow{}, fmt.Errorf("user usage: %w", err)
		}
		return UserUsageRow{}, ErrUserNotFound
	}
	u, err := scanUsage(rows)
	if err != nil {
		return UserUsageRow{}, fmt.Errorf("scan user usage: %w", err)
	}
	return u, nil
}

// DraftQueue is how many drafts wait for a worker and how many are being worked on, across all users.
func (s *Store) DraftQueue(ctx context.Context) (queued, processing int, err error) {
	err = s.pool.QueryRow(ctx, `
		SELECT COUNT(*) FILTER (WHERE status = 'queued'), COUNT(*) FILTER (WHERE status = 'processing')
		FROM meal_drafts WHERE status IN ('queued', 'processing')`).Scan(&queued, &processing)
	if err != nil && !errors.Is(err, pgx.ErrNoRows) {
		return 0, 0, fmt.Errorf("draft queue: %w", err)
	}
	return queued, processing, nil
}
