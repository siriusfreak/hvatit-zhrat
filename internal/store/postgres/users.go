package postgres

import (
	"context"
	"errors"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// UpsertUser creates the user row if missing, otherwise refreshes username +
// first_name (those can change in Telegram). An empty username or first_name
// in the input never overwrites an existing non-empty value, so callers that
// only know the tg_user_id (e.g. ensure-row paths) won't blank out the
// fields a real message previously filled in. Targets and timezone are NOT
// touched on upsert — user owns those via /profile.
func (s *Store) UpsertUser(ctx context.Context, u domain.User) error {
	_, err := s.pool.Exec(ctx, `
		INSERT INTO users (tg_user_id, username, first_name, timezone)
		VALUES ($1, $2, $3, COALESCE(NULLIF($4,''), 'Europe/Moscow'))
		ON CONFLICT (tg_user_id) DO UPDATE
		SET username   = COALESCE(NULLIF(EXCLUDED.username,   ''), users.username),
		    first_name = COALESCE(NULLIF(EXCLUDED.first_name, ''), users.first_name)
	`, u.TGUserID, u.Username, u.FirstName, u.Timezone)
	if err != nil {
		return fmt.Errorf("upsert user: %w", err)
	}
	return nil
}

func (s *Store) GetUser(ctx context.Context, tgUserID int64) (domain.User, error) {
	var u domain.User
	var access string
	err := s.pool.QueryRow(ctx, `
		SELECT tg_user_id, COALESCE(username,''), COALESCE(first_name,''),
		       timezone, daily_kcal, daily_protein_g, daily_fat_g, daily_carbs_g,
		       COALESCE(height_cm, 0), COALESCE(weight_kg, 0), COALESCE(age, 0),
		       COALESCE(gender, ''), COALESCE(goal, ''), COALESCE(activity, 0),
		       COALESCE(access, 'pending'),
		       created_at
		FROM users WHERE tg_user_id = $1
	`, tgUserID).Scan(
		&u.TGUserID, &u.Username, &u.FirstName,
		&u.Timezone,
		&u.Targets.Kcal, &u.Targets.ProteinG, &u.Targets.FatG, &u.Targets.CarbsG,
		&u.Profile.HeightCM, &u.Profile.WeightKG, &u.Profile.Age,
		&u.Profile.Gender, &u.Profile.Goal, &u.Profile.Activity,
		&access,
		&u.CreatedAt,
	)
	if errors.Is(err, pgx.ErrNoRows) {
		return domain.User{}, ErrUserNotFound
	}
	if err != nil {
		return domain.User{}, fmt.Errorf("get user: %w", err)
	}
	u.Access = domain.Access(access)
	return u, nil
}

// EnsureUser upserts the user (refreshing username/first_name) and reports
// whether the row was just created plus its current access state. New rows
// default to 'pending'. The (xmax = 0) trick distinguishes INSERT from the
// ON CONFLICT UPDATE path.
func (s *Store) EnsureUser(ctx context.Context, u domain.User) (isNew bool, access domain.Access, err error) {
	var acc string
	err = s.pool.QueryRow(ctx, `
		INSERT INTO users (tg_user_id, username, first_name)
		VALUES ($1, $2, $3)
		ON CONFLICT (tg_user_id) DO UPDATE
		SET username   = COALESCE(NULLIF(EXCLUDED.username,   ''), users.username),
		    first_name = COALESCE(NULLIF(EXCLUDED.first_name, ''), users.first_name)
		RETURNING (xmax = 0) AS inserted, COALESCE(access, 'pending')
	`, u.TGUserID, u.Username, u.FirstName).Scan(&isNew, &acc)
	if err != nil {
		return false, "", fmt.Errorf("ensure user: %w", err)
	}
	return isNew, domain.Access(acc), nil
}

// EnsureUserApproved upserts the user and forces access='approved'. Used for
// admins (who are always allowed) so their row is consistent.
func (s *Store) EnsureUserApproved(ctx context.Context, u domain.User) error {
	_, err := s.pool.Exec(ctx, `
		INSERT INTO users (tg_user_id, username, first_name, access)
		VALUES ($1, $2, $3, 'approved')
		ON CONFLICT (tg_user_id) DO UPDATE
		SET username   = COALESCE(NULLIF(EXCLUDED.username,   ''), users.username),
		    first_name = COALESCE(NULLIF(EXCLUDED.first_name, ''), users.first_name),
		    access     = 'approved'
	`, u.TGUserID, u.Username, u.FirstName)
	if err != nil {
		return fmt.Errorf("ensure user approved: %w", err)
	}
	return nil
}

// PendingUser is a compact view of a user awaiting approval.
type PendingUser struct {
	TGUserID  int64
	Username  string
	FirstName string
	CreatedAt time.Time
}

// ListUsersByAccess returns users in the given access state, newest first.
func (s *Store) ListUsersByAccess(ctx context.Context, access domain.Access, limit int) ([]PendingUser, error) {
	if limit <= 0 {
		limit = 50
	}
	rows, err := s.pool.Query(ctx, `
		SELECT tg_user_id, COALESCE(username,''), COALESCE(first_name,''), created_at
		FROM users WHERE access = $1
		ORDER BY created_at DESC
		LIMIT $2
	`, string(access), limit)
	if err != nil {
		return nil, fmt.Errorf("list users by access: %w", err)
	}
	defer rows.Close()
	var out []PendingUser
	for rows.Next() {
		var p PendingUser
		if err := rows.Scan(&p.TGUserID, &p.Username, &p.FirstName, &p.CreatedAt); err != nil {
			return nil, err
		}
		out = append(out, p)
	}
	return out, rows.Err()
}

// SetTimezone updates the user's IANA timezone (affects day-boundary math
// for /today, /week and the agent's "now" anchor).
func (s *Store) SetTimezone(ctx context.Context, tgUserID int64, tz string) error {
	tag, err := s.pool.Exec(ctx, `UPDATE users SET timezone = $2 WHERE tg_user_id = $1`, tgUserID, tz)
	if err != nil {
		return fmt.Errorf("set timezone: %w", err)
	}
	if tag.RowsAffected() == 0 {
		return ErrUserNotFound
	}
	return nil
}

// SetAccess flips a user's moderation state (admin approve/reject). A block also ends every device session
// of the person (HZ_AUTH=local) and drops the push registrations of those devices, in the same transaction:
// a lost or stolen phone is cut off by blocking, and unblocking does not bring its session back.
func (s *Store) SetAccess(ctx context.Context, tgUserID int64, access domain.Access) error {
	if access != domain.AccessBlocked {
		tag, err := s.pool.Exec(ctx, `UPDATE users SET access = $2 WHERE tg_user_id = $1`, tgUserID, string(access))
		if err != nil {
			return fmt.Errorf("set access: %w", err)
		}
		if tag.RowsAffected() == 0 {
			return ErrUserNotFound
		}
		return nil
	}
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after a successful commit
	tag, err := tx.Exec(ctx, `UPDATE users SET access = $2 WHERE tg_user_id = $1`, tgUserID, string(access))
	if err != nil {
		return fmt.Errorf("set access: %w", err)
	}
	if tag.RowsAffected() == 0 {
		return ErrUserNotFound
	}
	if _, err := endSessions(ctx, tx, tgUserID, time.Now()); err != nil {
		return fmt.Errorf("set access: %w", err)
	}
	if err := tx.Commit(ctx); err != nil {
		return fmt.Errorf("commit access: %w", err)
	}
	return nil
}

// SetProfile stores the wizard-supplied baseline AND the recomputed
// DailyTargets in one transaction-free UPDATE.
func (s *Store) SetProfile(ctx context.Context, tgUserID int64, p domain.Profile, t domain.DailyTargets) error {
	tag, err := s.pool.Exec(ctx, `
		UPDATE users
		SET height_cm       = $2,
		    weight_kg       = $3,
		    age             = $4,
		    gender          = $5,
		    goal            = $6,
		    activity        = $7,
		    daily_kcal      = $8,
		    daily_protein_g = $9,
		    daily_fat_g     = $10,
		    daily_carbs_g   = $11
		WHERE tg_user_id = $1
	`, tgUserID,
		p.HeightCM, p.WeightKG, p.Age, p.Gender, p.Goal, p.Activity,
		t.Kcal, t.ProteinG, t.FatG, t.CarbsG,
	)
	if err != nil {
		return fmt.Errorf("set profile: %w", err)
	}
	if tag.RowsAffected() == 0 {
		return ErrUserNotFound
	}
	return nil
}

func (s *Store) SetTargets(ctx context.Context, tgUserID int64, t domain.DailyTargets) error {
	tag, err := s.pool.Exec(ctx, `
		UPDATE users
		SET daily_kcal = $2, daily_protein_g = $3, daily_fat_g = $4, daily_carbs_g = $5
		WHERE tg_user_id = $1
	`, tgUserID, t.Kcal, t.ProteinG, t.FatG, t.CarbsG)
	if err != nil {
		return fmt.Errorf("set targets: %w", err)
	}
	if tag.RowsAffected() == 0 {
		return ErrUserNotFound
	}
	return nil
}

// SetConsent records (consent = true) or withdraws the person's consent to send meal photos and texts to
// the AI (users.ai_consent_at), and for which provider it is given (users.ai_consent_provider: the AI
// provider as the consent screen named it). Consenting again for the same provider keeps the time it was
// first given; for another provider it is a new consent. An empty provider is recorded as unknown, which the
// next start takes as its own (ReconcileAIConsent).
func (s *Store) SetConsent(ctx context.Context, tgUserID int64, consent bool, at time.Time, provider string) error {
	q := `UPDATE users SET ai_consent_at = NULL, ai_consent_provider = NULL WHERE tg_user_id = $1`
	args := []any{tgUserID}
	if consent {
		q = `UPDATE users SET
			ai_consent_at = CASE WHEN ai_consent_at IS NULL OR ai_consent_provider IS DISTINCT FROM NULLIF($3, '') THEN $2 ELSE ai_consent_at END,
			ai_consent_provider = NULLIF($3, '')
			WHERE tg_user_id = $1`
		args = append(args, at, provider)
	}
	tag, err := s.pool.Exec(ctx, q, args...)
	if err != nil {
		return fmt.Errorf("set consent: %w", err)
	}
	if tag.RowsAffected() == 0 {
		return ErrUserNotFound
	}
	return nil
}

// ReconcileAIConsent ties the AI consents to the provider this server runs on (`foodbot api` at its start,
// before the draft workers): a consent recorded before providers were (ai_consent_provider NULL) was given on
// a screen that named the provider of that time, taken to be this one; a consent given for another provider
// is withdrawn, so the app asks again and names the new one (ADR-0002 O5: people are told where their photos
// go before they go there). Returns how many consents were attributed and how many withdrawn.
func (s *Store) ReconcileAIConsent(ctx context.Context, provider string) (attributed, withdrawn int64, err error) {
	if provider == "" {
		return 0, 0, errors.New("reconcile consent: no provider")
	}
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return 0, 0, fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after a successful commit
	tag, err := tx.Exec(ctx, `UPDATE users SET ai_consent_provider = $1 WHERE ai_consent_at IS NOT NULL AND ai_consent_provider IS NULL`, provider)
	if err != nil {
		return 0, 0, fmt.Errorf("attribute consents: %w", err)
	}
	attributed = tag.RowsAffected()
	if tag, err = tx.Exec(ctx, `
		UPDATE users SET ai_consent_at = NULL, ai_consent_provider = NULL
		WHERE ai_consent_at IS NOT NULL AND ai_consent_provider IS DISTINCT FROM $1`, provider); err != nil {
		return 0, 0, fmt.Errorf("withdraw consents of another provider: %w", err)
	}
	withdrawn = tag.RowsAffected()
	if err := tx.Commit(ctx); err != nil {
		return 0, 0, fmt.Errorf("commit consents: %w", err)
	}
	return attributed, withdrawn, nil
}

// SetAutoConfirmHours sets after how many hours confident drafts are confirmed by the server (0 = never).
func (s *Store) SetAutoConfirmHours(ctx context.Context, tgUserID int64, hours int) error {
	tag, err := s.pool.Exec(ctx, `UPDATE users SET auto_confirm_hours = $2 WHERE tg_user_id = $1`, tgUserID, hours)
	if err != nil {
		return fmt.Errorf("set auto confirm hours: %w", err)
	}
	if tag.RowsAffected() == 0 {
		return ErrUserNotFound
	}
	return nil
}

var ErrUserNotFound = errors.New("user not found")
