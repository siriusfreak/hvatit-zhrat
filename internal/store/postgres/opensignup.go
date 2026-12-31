package postgres

import (
	"context"
	"errors"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"
)

// OpenSignup is the open door of a server with HZ_AUTH=oidc (`foodbot open-signup`): while it is open, a new
// account is approved at once instead of waiting for an administrator. It closes by itself when its places are
// taken or its time is over; what it let in stays.
type OpenSignup struct {
	Slots     int // places given out in all
	Used      int // places taken
	OpenedAt  time.Time
	ExpiresAt time.Time
}

// Open says whether the next new account gets in.
func (o OpenSignup) Open(now time.Time) bool { return o.Used < o.Slots && now.Before(o.ExpiresAt) }

// SetOpenSignup opens the door for slots new accounts until expires, counting from zero.
func (s *Store) SetOpenSignup(ctx context.Context, slots int, expires time.Time) (OpenSignup, error) {
	if slots < 1 {
		return OpenSignup{}, fmt.Errorf("open signup: %d places", slots)
	}
	if _, err := s.pool.Exec(ctx, `
		INSERT INTO open_signup (id, slots, used, opened_at, expires_at) VALUES (TRUE, $1, 0, NOW(), $2)
		ON CONFLICT (id) DO UPDATE SET slots = EXCLUDED.slots, used = 0, opened_at = NOW(), expires_at = EXCLUDED.expires_at`,
		slots, expires); err != nil {
		return OpenSignup{}, fmt.Errorf("open signup: %w", err)
	}
	o, _, err := s.OpenSignup(ctx)
	return o, err
}

// CloseOpenSignup closes the door now; the counts stay for the record.
func (s *Store) CloseOpenSignup(ctx context.Context) error {
	if _, err := s.pool.Exec(ctx, `UPDATE open_signup SET expires_at = LEAST(expires_at, NOW())`); err != nil {
		return fmt.Errorf("close open signup: %w", err)
	}
	return nil
}

// OpenSignup reads the door; ok is false when it was never opened.
func (s *Store) OpenSignup(ctx context.Context) (o OpenSignup, ok bool, err error) {
	err = s.pool.QueryRow(ctx, `SELECT slots, used, opened_at, expires_at FROM open_signup`).
		Scan(&o.Slots, &o.Used, &o.OpenedAt, &o.ExpiresAt)
	if errors.Is(err, pgx.ErrNoRows) {
		return OpenSignup{}, false, nil
	}
	if err != nil {
		return OpenSignup{}, false, fmt.Errorf("read open signup: %w", err)
	}
	return o, true, nil
}

// takeOpenSlot takes one place inside the transaction that makes the account: the row lock makes simultaneous
// newcomers queue, so no more than slots get in, and a transaction that fails gives its place back.
func takeOpenSlot(ctx context.Context, tx pgx.Tx) (bool, error) {
	tag, err := tx.Exec(ctx, `UPDATE open_signup SET used = used + 1 WHERE used < slots AND expires_at > clock_timestamp()`)
	if err != nil {
		return false, fmt.Errorf("take an open place: %w", err)
	}
	return tag.RowsAffected() == 1, nil
}
