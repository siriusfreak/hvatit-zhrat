package postgres

import (
	"context"
	"errors"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
)

// Photos uploaded by the app (table uploads, schema_app.go). One row per
// client_photo_id; the object itself is content-addressed in MinIO, so two
// rows may share an object_key (the same bytes sent under two ids).

// ErrUploadNotFound: no such upload for this user.
var ErrUploadNotFound = errors.New("upload not found")

// Upload is one row of uploads.
type Upload struct {
	ID            int64
	UserID        int64
	ClientPhotoID string
	SHA256        string // of the bytes as received (dedupe of re-sends)
	ObjectKey     string
	Mime          string // of the stored object
	Width, Height int    // of the stored object
	TakenAt       time.Time
	Origin        string
	Hint          string
	Labels        string
	CreatedAt     time.Time
}

const uploadCols = `id, tg_user_id, client_photo_id, sha256, object_key, mime, width, height, taken_at, origin, hint, labels, created_at`

func scanUpload(row pgx.Row) (Upload, error) {
	var u Upload
	var taken *time.Time
	err := row.Scan(&u.ID, &u.UserID, &u.ClientPhotoID, &u.SHA256, &u.ObjectKey, &u.Mime, &u.Width, &u.Height,
		&taken, &u.Origin, &u.Hint, &u.Labels, &u.CreatedAt)
	if errors.Is(err, pgx.ErrNoRows) {
		return Upload{}, ErrUploadNotFound
	}
	if err != nil {
		return Upload{}, err
	}
	if taken != nil {
		u.TakenAt = *taken
	}
	return u, nil
}

// UploadByClientID finds the user's upload by the app's photo id.
func (s *Store) UploadByClientID(ctx context.Context, userID int64, clientPhotoID string) (Upload, error) {
	u, err := scanUpload(s.pool.QueryRow(ctx, `SELECT `+uploadCols+` FROM uploads WHERE tg_user_id = $1 AND client_photo_id = $2`,
		userID, clientPhotoID))
	if err != nil && !errors.Is(err, ErrUploadNotFound) {
		return Upload{}, fmt.Errorf("upload by client id: %w", err)
	}
	return u, err
}

// UploadBySHA finds the user's earliest upload of the same bytes.
func (s *Store) UploadBySHA(ctx context.Context, userID int64, sha string) (Upload, error) {
	u, err := scanUpload(s.pool.QueryRow(ctx, `SELECT `+uploadCols+` FROM uploads WHERE tg_user_id = $1 AND sha256 = $2
		ORDER BY id LIMIT 1`, userID, sha))
	if err != nil && !errors.Is(err, ErrUploadNotFound) {
		return Upload{}, fmt.Errorf("upload by sha: %w", err)
	}
	return u, err
}

// UploadInsert stores a new upload row. When the client id is already taken
// (a concurrent retry won the race) the existing row comes back with
// inserted=false: the operation is idempotent by (user, client_photo_id).
// ErrUserNotFound: the user is gone (deleted, or merged into a Telegram user
// while the photo was on its way).
func (s *Store) UploadInsert(ctx context.Context, u Upload) (Upload, bool, error) {
	var taken *time.Time
	if !u.TakenAt.IsZero() {
		t := u.TakenAt
		taken = &t
	}
	row, err := scanUpload(s.pool.QueryRow(ctx, `
		INSERT INTO uploads (tg_user_id, client_photo_id, sha256, object_key, mime, width, height, taken_at, origin, hint, labels)
		VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
		ON CONFLICT (tg_user_id, client_photo_id) DO NOTHING
		RETURNING `+uploadCols,
		u.UserID, u.ClientPhotoID, u.SHA256, u.ObjectKey, u.Mime, u.Width, u.Height, taken, u.Origin, u.Hint, u.Labels))
	if err == nil {
		return row, true, nil
	}
	if !errors.Is(err, ErrUploadNotFound) {
		var pgErr *pgconn.PgError
		if errors.As(err, &pgErr) && pgErr.Code == "23503" { // foreign_key_violation: no such user
			return Upload{}, false, ErrUserNotFound
		}
		return Upload{}, false, fmt.Errorf("insert upload: %w", err)
	}
	existing, err := s.UploadByClientID(ctx, u.UserID, u.ClientPhotoID)
	if err != nil {
		return Upload{}, false, err
	}
	return existing, false, nil
}

// UploadsByKeys returns the user's uploads of the given object keys, one per
// key. When the same bytes were sent under several ids, a row that knows the
// capture time wins over one that does not (a photo first sent without its
// time, then again with it), then the latest: a group is submitted right after
// its own uploads, so the newest row is the photo it means (the same bytes sent
// again for another capture would otherwise date the new group by the old one).
// Keys without an upload row are absent from the map.
func (s *Store) UploadsByKeys(ctx context.Context, userID int64, keys []string) (map[string]Upload, error) {
	out := make(map[string]Upload, len(keys))
	if len(keys) == 0 {
		return out, nil
	}
	rows, err := s.pool.Query(ctx, `
		SELECT DISTINCT ON (object_key) `+uploadCols+`
		FROM uploads WHERE tg_user_id = $1 AND object_key = ANY($2)
		ORDER BY object_key, (taken_at IS NULL), id DESC`, userID, keys)
	if err != nil {
		return nil, fmt.Errorf("uploads by keys: %w", err)
	}
	defer rows.Close()
	for rows.Next() {
		u, err := scanUpload(rows)
		if err != nil {
			return nil, fmt.Errorf("scan upload: %w", err)
		}
		out[u.ObjectKey] = u
	}
	return out, rows.Err()
}

// PhotoKeyReferenced reports whether any row of anybody still names the object key: an upload, a report's
// screenshot, a meal, a receipt, a draft or a meal's correction thread. Keys are opaque here (a merged account's rows keep the
// old prefix), so nothing is assumed from the key itself.
func (s *Store) PhotoKeyReferenced(ctx context.Context, key string) (bool, error) {
	var used bool
	err := s.pool.QueryRow(ctx, `
		SELECT EXISTS (SELECT 1 FROM uploads WHERE object_key = $1)
		    OR EXISTS (SELECT 1 FROM feedback WHERE screenshot_key = $1)
		    OR EXISTS (SELECT 1 FROM meal_entries WHERE jsonb_typeof(image_keys) = 'array' AND image_keys @> jsonb_build_array($1::text))
		    OR EXISTS (SELECT 1 FROM receipts WHERE jsonb_typeof(image_keys) = 'array' AND image_keys @> jsonb_build_array($1::text))
		    OR EXISTS (SELECT 1 FROM meal_drafts WHERE jsonb_typeof(image_keys) = 'array' AND image_keys @> jsonb_build_array($1::text))
		    OR EXISTS (SELECT 1 FROM meal_threads WHERE jsonb_typeof(image_keys) = 'array' AND image_keys @> jsonb_build_array($1::text))`,
		key).Scan(&used)
	if err != nil {
		return false, fmt.Errorf("photo key referenced: %w", err)
	}
	return used, nil
}

// PhotoKeyOwned reports whether the object key is one of the user's photos:
// an app upload, or a photo of one of their meals or receipts (Telegram
// photos have no upload row; after an account merge the prefix of a key
// names the old id, so the prefix alone is not enough).
func (s *Store) PhotoKeyOwned(ctx context.Context, userID int64, key string) (bool, error) {
	var ok bool
	err := s.pool.QueryRow(ctx, `
		SELECT EXISTS (SELECT 1 FROM uploads WHERE tg_user_id = $1 AND object_key = $2)
		    OR EXISTS (SELECT 1 FROM meal_entries WHERE tg_user_id = $1 AND image_keys @> jsonb_build_array($2::text))
		    OR EXISTS (SELECT 1 FROM receipts WHERE tg_user_id = $1 AND image_keys @> jsonb_build_array($2::text))`,
		userID, key).Scan(&ok)
	if err != nil {
		return false, fmt.Errorf("photo key owned: %w", err)
	}
	return ok, nil
}
