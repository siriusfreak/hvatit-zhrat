package postgres

import (
	"context"
	"fmt"
	"time"
)

// Announcement is a message of the administrator to everyone (AdminService.PublishAnnouncement); the app
// shows them in its news (AccountService.ListAnnouncements).
type Announcement struct {
	ID        int64
	Text      string // plain text, may contain line breaks
	CreatedBy int64  // the administrator's user id; 0 once that account is deleted
	CreatedAt time.Time
}

// InsertAnnouncement stores an announcement and returns it with its id and time.
func (s *Store) InsertAnnouncement(ctx context.Context, text string, createdBy int64) (Announcement, error) {
	a := Announcement{Text: text, CreatedBy: createdBy}
	err := s.pool.QueryRow(ctx, `
		INSERT INTO announcements (text, created_by) VALUES ($1, NULLIF($2::bigint, 0)) RETURNING id, created_at`,
		text, createdBy).Scan(&a.ID, &a.CreatedAt)
	if err != nil {
		return Announcement{}, fmt.Errorf("insert announcement: %w", err)
	}
	return a, nil
}

// ListAnnouncements returns announcements newer than afterID (0 = all), newest first, at most limit.
func (s *Store) ListAnnouncements(ctx context.Context, afterID int64, limit int) ([]Announcement, error) {
	if limit <= 0 || limit > 200 {
		limit = 50
	}
	rows, err := s.pool.Query(ctx, `
		SELECT id, text, COALESCE(created_by, 0), created_at FROM announcements
		WHERE id > $1 ORDER BY id DESC LIMIT $2`, afterID, limit)
	if err != nil {
		return nil, fmt.Errorf("list announcements: %w", err)
	}
	defer rows.Close()
	var out []Announcement
	for rows.Next() {
		var a Announcement
		if err := rows.Scan(&a.ID, &a.Text, &a.CreatedBy, &a.CreatedAt); err != nil {
			return nil, fmt.Errorf("scan announcement: %w", err)
		}
		out = append(out, a)
	}
	return out, rows.Err()
}
