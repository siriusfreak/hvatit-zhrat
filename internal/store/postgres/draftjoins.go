package postgres

import (
	"context"
	"errors"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"
)

// Photos taken, picked or shared by hand that join the draft of the same meal (docs/app/ADR-0004 §5).

// DraftJoinCandidates are the user's drafts created since `since` that photos of the same meal may join:
// open (queued, processing, ready, needs_answer, failed), not a receipt or scale photo.
func (s *Store) DraftJoinCandidates(ctx context.Context, userID int64, since time.Time) ([]Draft, error) {
	rows, err := s.pool.Query(ctx, `SELECT `+draftCols("")+` FROM meal_drafts
		WHERE tg_user_id = $1 AND status = ANY($2) AND hint NOT IN ('receipt', 'scale') AND created_at >= $3
		ORDER BY id`, userID, []string{DraftQueued, DraftProcessing, DraftReady, DraftNeedsAnswer, DraftFailed}, since)
	if err != nil {
		return nil, fmt.Errorf("join candidates: %w", err)
	}
	return scanDrafts(rows)
}

// NearMeal is a saved meal close in time to photos added by hand.
type NearMeal struct {
	ID      int64
	EatenAt time.Time
}

// MealsNear are the user's saved meals eaten within [from, to], closest to the middle first.
func (s *Store) MealsNear(ctx context.Context, userID int64, from, to time.Time) ([]NearMeal, error) {
	mid := from.Add(to.Sub(from) / 2)
	rows, err := s.pool.Query(ctx, `SELECT id, eaten_at FROM meal_entries
		WHERE tg_user_id = $1 AND eaten_at BETWEEN $2 AND $3
		ORDER BY ABS(EXTRACT(EPOCH FROM eaten_at - $4::timestamptz)), id DESC
		LIMIT 10`, userID, from, to, mid)
	if err != nil {
		return nil, fmt.Errorf("meals near: %w", err)
	}
	return pgx.CollectRows(rows, func(r pgx.CollectableRow) (NearMeal, error) {
		var m NearMeal
		err := r.Scan(&m.ID, &m.EatenAt)
		return m, err
	})
}

// InsertDraft creates a queued draft inside the transaction (DetachDraftPhotos: no daily limits, the photos
// were already counted). A client group id the user already used returns that draft, existing = true.
func (t *DraftTx) InsertDraft(nd NewDraft) (Draft, bool, error) {
	if nd.ClientGroupID != "" {
		d, err := scanDraft(t.tx.QueryRow(t.ctx, `SELECT `+draftCols("")+` FROM meal_drafts WHERE tg_user_id = $1 AND client_group_id = $2`,
			nd.UserID, nd.ClientGroupID))
		if err == nil {
			return d, true, nil
		}
		if !errors.Is(err, ErrDraftNotFound) {
			return Draft{}, false, fmt.Errorf("draft by group: %w", err)
		}
	}
	d, err := insertDraft(t.ctx, t.tx, nd)
	if err != nil {
		return Draft{}, false, err
	}
	if err := notifyDraft(t.ctx, t.tx, d.UserID, d.ID); err != nil {
		return Draft{}, false, fmt.Errorf("notify: %w", err)
	}
	return d, false, nil
}

// SetGroupAlias records (or moves) the draft a group of photos joined.
func (t *DraftTx) SetGroupAlias(userID int64, cgid string, draftID int64) error {
	if cgid == "" {
		return nil
	}
	_, err := t.tx.Exec(t.ctx, `INSERT INTO meal_draft_groups (tg_user_id, client_group_id, draft_id) VALUES ($1, $2, $3)
		ON CONFLICT (tg_user_id, client_group_id) DO UPDATE SET draft_id = EXCLUDED.draft_id, joined_at = NOW()`, userID, cgid, draftID)
	if err != nil {
		return fmt.Errorf("draft group alias: %w", err)
	}
	return nil
}

// DraftAliasOf reports whether a group id names a draft the user's photos joined, and which.
func (t *DraftTx) DraftAliasOf(userID int64, cgid string) (int64, bool, error) {
	var id int64
	err := t.tx.QueryRow(t.ctx, `SELECT draft_id FROM meal_draft_groups WHERE tg_user_id = $1 AND client_group_id = $2`, userID, cgid).Scan(&id)
	if errors.Is(err, pgx.ErrNoRows) {
		return 0, false, nil
	}
	if err != nil {
		return 0, false, fmt.Errorf("draft group alias: %w", err)
	}
	return id, true, nil
}

// SettleReceiptDraft makes a draft just inserted by InsertDraft a finished RECEIPT draft of a receipt that
// is already saved (photos of a receipt that had joined a meal's draft, split off after the run that read
// them): nothing is queued for the AI.
func (t *DraftTx) SettleReceiptDraft(userID, draftID, receiptID int64, agentText string) (Draft, error) {
	d, err := scanDraft(t.tx.QueryRow(t.ctx, `UPDATE meal_drafts SET status = $3, receipt_id = $4, agent_text = $5,
			status_line = '', version = version + 1, updated_at = NOW()
		WHERE id = $1 AND tg_user_id = $2
		RETURNING `+draftCols(""), draftID, userID, DraftReceipt, receiptID, agentText))
	if err != nil {
		return Draft{}, fmt.Errorf("settle receipt draft: %w", err)
	}
	if err := notifyDraft(t.ctx, t.tx, d.UserID, d.ID); err != nil {
		return Draft{}, fmt.Errorf("notify: %w", err)
	}
	return d, nil
}
