package postgres

import (
	"context"
	"errors"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"
)

// Device is one installation of the app (AccountService.RegisterDevice). The push token waits for server
// pushes (APNs/FCM, ADR-0001 A15); today it is only stored.
type Device struct {
	InstallationID string
	UserID         int64
	Platform       string // ios | android | desktop
	PushToken      string // "" = no push on this device
	AppVersion     string
	DeviceModel    string
	CreatedAt      time.Time
	LastSeenAt     time.Time
}

// MaxPushTokenLen bounds a stored push token: APNs tokens are 64 hex digits, FCM tokens about 160 characters.
const MaxPushTokenLen = 512

// ErrDeviceTaken: the installation id is registered by another user and the caller could not show that it
// is that phone (see UpsertDevice); nothing was written.
var ErrDeviceTaken = errors.New("the installation belongs to another user")

// UpsertDevice stores one of the user's installations and keeps at most keep of them (the least recently
// seen beyond that are dropped; keep < 1 means 1). It never takes anything from another user on the word of
// the caller alone, since installation ids and push tokens are all a caller has to offer:
//
//   - an installation id another user registered moves to the caller only when the caller presents the
//     same non-empty push token that row holds — the phone itself, where one person signed out and another
//     signed in. Otherwise the row stays its owner's and the answer is ErrDeviceTaken;
//   - a push token another user's installation holds is not taken over: the caller's row is stored
//     without it (until pushes ship and the provider can tell a live token from a dead one);
//   - the caller's own other installations give the token up, so a reinstall cannot leave the old one
//     receiving the person's notifications.
func (s *Store) UpsertDevice(ctx context.Context, d Device, keep int) error {
	if keep < 1 {
		keep = 1
	}
	if len(d.PushToken) > MaxPushTokenLen {
		return fmt.Errorf("upsert device: push token of %d bytes (at most %d)", len(d.PushToken), MaxPushTokenLen)
	}
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after a successful commit

	var owner int64
	var heldToken string
	exists := true
	switch err := tx.QueryRow(ctx, `SELECT tg_user_id, push_token FROM devices WHERE installation_id = $1 FOR UPDATE`,
		d.InstallationID).Scan(&owner, &heldToken); {
	case errors.Is(err, pgx.ErrNoRows):
		exists = false
	case err != nil:
		return fmt.Errorf("lock device: %w", err)
	}
	if exists && owner != d.UserID && (d.PushToken == "" || heldToken != d.PushToken) {
		return ErrDeviceTaken
	}

	token := d.PushToken
	if token != "" {
		var elsewhere bool
		if err := tx.QueryRow(ctx, `SELECT EXISTS (SELECT 1 FROM devices
			WHERE push_token = $1 AND tg_user_id <> $2 AND installation_id <> $3)`, token, d.UserID, d.InstallationID).Scan(&elsewhere); err != nil {
			return fmt.Errorf("check push token: %w", err)
		}
		if elsewhere {
			token = ""
		}
	}

	if exists {
		if _, err := tx.Exec(ctx, `
			UPDATE devices SET tg_user_id = $2, platform = $3, push_token = $4, app_version = $5, device_model = $6,
			    last_seen_at = NOW()
			WHERE installation_id = $1`,
			d.InstallationID, d.UserID, d.Platform, token, d.AppVersion, d.DeviceModel); err != nil {
			return fmt.Errorf("update device: %w", err)
		}
	} else {
		tag, err := tx.Exec(ctx, `
			INSERT INTO devices (installation_id, tg_user_id, platform, push_token, app_version, device_model)
			VALUES ($1, $2, $3, $4, $5, $6)
			ON CONFLICT (installation_id) DO NOTHING`,
			d.InstallationID, d.UserID, d.Platform, token, d.AppVersion, d.DeviceModel)
		if err != nil {
			return fmt.Errorf("insert device: %w", err)
		}
		if tag.RowsAffected() == 0 {
			return ErrDeviceTaken // registered by someone else a moment ago
		}
	}
	if token != "" {
		if _, err := tx.Exec(ctx, `UPDATE devices SET push_token = '' WHERE push_token = $1 AND tg_user_id = $2 AND installation_id <> $3`,
			token, d.UserID, d.InstallationID); err != nil {
			return fmt.Errorf("release push token: %w", err)
		}
	}
	if _, err := tx.Exec(ctx, `
		DELETE FROM devices WHERE tg_user_id = $1 AND installation_id <> $2 AND installation_id IN (
		    SELECT installation_id FROM devices WHERE tg_user_id = $1 AND installation_id <> $2
		    ORDER BY last_seen_at DESC, installation_id DESC OFFSET $3)`,
		d.UserID, d.InstallationID, keep-1); err != nil {
		return fmt.Errorf("trim devices: %w", err)
	}
	if err := tx.Commit(ctx); err != nil {
		return fmt.Errorf("commit device: %w", err)
	}
	return nil
}

// DevicesOf lists the user's installations, most recently seen first.
func (s *Store) DevicesOf(ctx context.Context, userID int64) ([]Device, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT installation_id, tg_user_id, platform, push_token, app_version, device_model, created_at, last_seen_at
		FROM devices WHERE tg_user_id = $1 ORDER BY last_seen_at DESC, installation_id`, userID)
	if err != nil {
		return nil, fmt.Errorf("devices: %w", err)
	}
	defer rows.Close()
	var out []Device
	for rows.Next() {
		var d Device
		if err := rows.Scan(&d.InstallationID, &d.UserID, &d.Platform, &d.PushToken, &d.AppVersion, &d.DeviceModel,
			&d.CreatedAt, &d.LastSeenAt); err != nil {
			return nil, fmt.Errorf("scan device: %w", err)
		}
		out = append(out, d)
	}
	return out, rows.Err()
}
