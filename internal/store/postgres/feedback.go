package postgres

import (
	"context"
	"errors"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"
)

// People's reports about the app (table feedback, schema_app.go; docs/app/ADR-0006-feedback-and-tour.md §1).

var (
	// ErrFeedbackNotFound: no report with this id.
	ErrFeedbackNotFound = errors.New("feedback not found")
	// ErrFeedbackLimit: the person sent the most reports a day allows.
	ErrFeedbackLimit = errors.New("feedback limit reached")
)

// Feedback is one report, with its author's names for the administrators.
type Feedback struct {
	ID            int64
	UserID        int64
	ClientID      string
	Kind          string // bug | idea | other
	Source        string // settings | shake | ""
	Text          string
	Diagnostics   []byte // protojson of hzv1.FeedbackDiagnostics; nil = left out
	ScreenshotKey string // uploads.object_key of the author; "" = none
	ScreenshotW   int
	ScreenshotH   int
	Status        string // new | seen | done
	StatusAt      time.Time
	StatusBy      int64
	CreatedAt     time.Time // on the device; zero = not sent
	ReceivedAt    time.Time

	// The author as the administrators see them: the login's display name and username, else Telegram's.
	DisplayName string
	Username    string
}

// NewFeedback is a report to store.
type NewFeedback struct {
	UserID        int64
	ClientID      string
	Kind          string
	Source        string
	Text          string
	Diagnostics   []byte
	ScreenshotKey string
	ScreenshotW   int
	ScreenshotH   int
	CreatedAt     time.Time
}

const feedbackCols = `f.id, f.tg_user_id, f.client_feedback_id, f.kind, f.source, f.text, f.diagnostics,
	COALESCE(f.screenshot_key, ''), f.screenshot_w, f.screenshot_h, f.status, f.status_at, COALESCE(f.status_by, 0),
	f.created_at, f.received_at,
	COALESCE(NULLIF(a.display_name, ''), u.first_name, ''), COALESCE(NULLIF(u.username, ''), a.username, '')`

const feedbackFrom = ` FROM feedback f
	LEFT JOIN users u ON u.tg_user_id = f.tg_user_id
	LEFT JOIN accounts a ON a.tg_user_id = f.tg_user_id`

func scanFeedback(row pgx.Row) (Feedback, error) {
	var f Feedback
	var statusAt, created *time.Time
	err := row.Scan(&f.ID, &f.UserID, &f.ClientID, &f.Kind, &f.Source, &f.Text, &f.Diagnostics,
		&f.ScreenshotKey, &f.ScreenshotW, &f.ScreenshotH, &f.Status, &statusAt, &f.StatusBy,
		&created, &f.ReceivedAt, &f.DisplayName, &f.Username)
	if errors.Is(err, pgx.ErrNoRows) {
		return Feedback{}, ErrFeedbackNotFound
	}
	if err != nil {
		return Feedback{}, err
	}
	if statusAt != nil {
		f.StatusAt = *statusAt
	}
	if created != nil {
		f.CreatedAt = *created
	}
	return f, nil
}

// FeedbackByClientID is the person's report with the app's id, or ErrFeedbackNotFound.
func (s *Store) FeedbackByClientID(ctx context.Context, userID int64, clientID string) (Feedback, error) {
	f, err := scanFeedback(s.pool.QueryRow(ctx, `SELECT `+feedbackCols+feedbackFrom+`
		WHERE f.tg_user_id = $1 AND f.client_feedback_id = $2`, userID, clientID))
	if err != nil && !errors.Is(err, ErrFeedbackNotFound) {
		return Feedback{}, fmt.Errorf("feedback by client id: %w", err)
	}
	return f, err
}

// FeedbackByID is one report, or ErrFeedbackNotFound.
func (s *Store) FeedbackByID(ctx context.Context, id int64) (Feedback, error) {
	f, err := scanFeedback(s.pool.QueryRow(ctx, `SELECT `+feedbackCols+feedbackFrom+` WHERE f.id = $1`, id))
	if err != nil && !errors.Is(err, ErrFeedbackNotFound) {
		return Feedback{}, fmt.Errorf("feedback by id: %w", err)
	}
	return f, err
}

// FeedbackSentSince counts the person's reports received in the last window (the daily limit; checked again by
// InsertFeedback, this one only spares storing a screenshot that would be refused).
func (s *Store) FeedbackSentSince(ctx context.Context, userID int64, window time.Duration) (int, error) {
	var n int
	if err := s.pool.QueryRow(ctx, `SELECT COUNT(*) FROM feedback WHERE tg_user_id = $1 AND received_at > NOW() - $2::interval`,
		userID, window).Scan(&n); err != nil {
		return 0, fmt.Errorf("feedback count: %w", err)
	}
	return n, nil
}

// InsertFeedback stores a report. A report with the same client id is answered as it is (duplicate = true, the
// limit not spent); more than perDay reports of the person in the last window is ErrFeedbackLimit; a user who is
// gone (deleted or merged in between) is ErrUserNotFound. The person's users row is locked meanwhile, so two
// reports at once count each other and an account deletion waits.
func (s *Store) InsertFeedback(ctx context.Context, nf NewFeedback, perDay int, window time.Duration) (Feedback, bool, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return Feedback{}, false, fmt.Errorf("begin: %w", err)
	}
	defer func() { _ = tx.Rollback(ctx) }()
	var one int
	if err := tx.QueryRow(ctx, `SELECT 1 FROM users WHERE tg_user_id = $1 FOR NO KEY UPDATE`, nf.UserID).Scan(&one); err != nil {
		if errors.Is(err, pgx.ErrNoRows) {
			return Feedback{}, false, ErrUserNotFound
		}
		return Feedback{}, false, fmt.Errorf("lock user: %w", err)
	}
	var existing int64
	switch err := tx.QueryRow(ctx, `SELECT id FROM feedback WHERE tg_user_id = $1 AND client_feedback_id = $2`,
		nf.UserID, nf.ClientID).Scan(&existing); {
	case err == nil:
		f, err := scanFeedback(tx.QueryRow(ctx, `SELECT `+feedbackCols+feedbackFrom+` WHERE f.id = $1`, existing))
		if err != nil {
			return Feedback{}, false, fmt.Errorf("read stored feedback: %w", err)
		}
		return f, true, tx.Commit(ctx)
	case !errors.Is(err, pgx.ErrNoRows):
		return Feedback{}, false, fmt.Errorf("find feedback: %w", err)
	}
	if perDay > 0 {
		var n int
		if err := tx.QueryRow(ctx, `SELECT COUNT(*) FROM feedback WHERE tg_user_id = $1 AND received_at > NOW() - $2::interval`,
			nf.UserID, window).Scan(&n); err != nil {
			return Feedback{}, false, fmt.Errorf("feedback count: %w", err)
		}
		if n >= perDay {
			return Feedback{}, false, ErrFeedbackLimit
		}
	}
	var created *time.Time
	if !nf.CreatedAt.IsZero() {
		created = &nf.CreatedAt
	}
	var key *string
	if nf.ScreenshotKey != "" {
		key = &nf.ScreenshotKey
	}
	var id int64
	if err := tx.QueryRow(ctx, `
		INSERT INTO feedback (tg_user_id, client_feedback_id, kind, source, text, diagnostics, screenshot_key,
		                      screenshot_w, screenshot_h, created_at)
		VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING id`,
		nf.UserID, nf.ClientID, nf.Kind, nf.Source, nf.Text, jsonOrNil(nf.Diagnostics), key,
		nf.ScreenshotW, nf.ScreenshotH, created).Scan(&id); err != nil {
		return Feedback{}, false, fmt.Errorf("insert feedback: %w", err)
	}
	f, err := scanFeedback(tx.QueryRow(ctx, `SELECT `+feedbackCols+feedbackFrom+` WHERE f.id = $1`, id))
	if err != nil {
		return Feedback{}, false, fmt.Errorf("read new feedback: %w", err)
	}
	if err := tx.Commit(ctx); err != nil {
		return Feedback{}, false, fmt.Errorf("commit feedback: %w", err)
	}
	return f, false, nil
}

// jsonOrNil passes JSON bytes to a JSONB column as text (NULL when empty).
func jsonOrNil(b []byte) any {
	if len(b) == 0 {
		return nil
	}
	return string(b)
}

// ListFeedback is a page of reports, newest first: those with one of the statuses (all when empty), with an id
// below beforeID (0 = from the newest), at most limit.
func (s *Store) ListFeedback(ctx context.Context, statuses []string, limit int, beforeID int64) ([]Feedback, error) {
	if limit <= 0 {
		limit = 50
	}
	rows, err := s.pool.Query(ctx, `SELECT `+feedbackCols+feedbackFrom+`
		WHERE (COALESCE(cardinality($1::text[]), 0) = 0 OR f.status = ANY($1::text[]))
		  AND ($2::bigint <= 0 OR f.id < $2)
		ORDER BY f.id DESC LIMIT $3`, statuses, beforeID, limit)
	if err != nil {
		return nil, fmt.Errorf("list feedback: %w", err)
	}
	defer rows.Close()
	var out []Feedback
	for rows.Next() {
		f, err := scanFeedback(rows)
		if err != nil {
			return nil, fmt.Errorf("scan feedback: %w", err)
		}
		out = append(out, f)
	}
	return out, rows.Err()
}

// FeedbackNewCount counts the reports nobody looked at yet (the badge of the administrators' row).
func (s *Store) FeedbackNewCount(ctx context.Context) (int, error) {
	var n int
	if err := s.pool.QueryRow(ctx, `SELECT COUNT(*) FROM feedback WHERE status = 'new'`).Scan(&n); err != nil {
		return 0, fmt.Errorf("feedback new count: %w", err)
	}
	return n, nil
}

// SetFeedbackStatus moves a report to status (new | seen | done) on behalf of the administrator by. The same
// status again changes nothing (the first administrator who saw it stays); back to new forgets who and when.
// ErrFeedbackNotFound for an unknown id.
func (s *Store) SetFeedbackStatus(ctx context.Context, id int64, status string, by int64) (Feedback, error) {
	tag, err := s.pool.Exec(ctx, `
		UPDATE feedback SET
			status_at = CASE WHEN $2 = 'new' THEN NULL WHEN status = $2 THEN status_at ELSE NOW() END,
			status_by = CASE WHEN $2 = 'new' THEN NULL WHEN status = $2 THEN status_by ELSE $3 END,
			status = $2
		WHERE id = $1`, id, status, by)
	if err != nil {
		return Feedback{}, fmt.Errorf("set feedback status: %w", err)
	}
	if tag.RowsAffected() == 0 {
		return Feedback{}, ErrFeedbackNotFound
	}
	return s.FeedbackByID(ctx, id)
}

// FeedbackScreenshot is the screenshot of a removed report: its author and the uploads key.
type FeedbackScreenshot struct {
	UserID int64
	Key    string
}

// PurgeFeedback removes the reports in DONE received before the cutoff and returns their screenshots, for
// ReleaseUpload and the storage.
func (s *Store) PurgeFeedback(ctx context.Context, before time.Time) (int, []FeedbackScreenshot, error) {
	rows, err := s.pool.Query(ctx, `DELETE FROM feedback WHERE status = 'done' AND received_at < $1
		RETURNING tg_user_id, COALESCE(screenshot_key, '')`, before)
	if err != nil {
		return 0, nil, fmt.Errorf("purge feedback: %w", err)
	}
	defer rows.Close()
	n := 0
	var shots []FeedbackScreenshot
	for rows.Next() {
		var sh FeedbackScreenshot
		if err := rows.Scan(&sh.UserID, &sh.Key); err != nil {
			return 0, nil, fmt.Errorf("scan purged feedback: %w", err)
		}
		n++
		if sh.Key != "" {
			shots = append(shots, sh)
		}
	}
	if err := rows.Err(); err != nil {
		return 0, nil, fmt.Errorf("purge feedback: %w", err)
	}
	return n, shots, nil
}
