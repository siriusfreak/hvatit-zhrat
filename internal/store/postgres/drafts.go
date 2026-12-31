package postgres

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"strconv"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// Drafts of the app (table meal_drafts, schema_app.go; the logic is in
// internal/diary). Every change of a draft is published with
// NOTIFY hz_drafts, '<user_id>:<draft_id>' in the same transaction.

// Draft statuses (meal_drafts.status).
const (
	DraftQueued      = "queued"
	DraftProcessing  = "processing"
	DraftReady       = "ready"
	DraftNeedsAnswer = "needs_answer"
	DraftReceipt     = "receipt"
	DraftNotFood     = "not_food"
	DraftFailed      = "failed"
	DraftConfirmed   = "confirmed"
	DraftRejected    = "rejected"
)

// DraftNotifyChannel is the LISTEN/NOTIFY channel of draft changes.
const DraftNotifyChannel = "hz_drafts"

var (
	ErrDraftNotFound = errors.New("draft not found")
	// ErrDraftLimit: the user hit the daily limit of drafts of that origin.
	ErrDraftLimit = errors.New("draft limit reached")
	// ErrDraftDayLimit: the user hit the daily limit of drafts of all origins together.
	ErrDraftDayLimit = errors.New("daily draft limit reached")
	// ErrDraftQueueFull: the user already has that many drafts waiting for the AI or in its hands.
	ErrDraftQueueFull = errors.New("too many drafts in the queue")
	// ErrDraftUnchanged, returned by a DraftMutate callback before it changes
	// anything, ends the transaction without a write, a version bump or a
	// notification; DraftMutate then returns the draft as read and no error.
	ErrDraftUnchanged = errors.New("draft unchanged")
	// ErrMealChanged: DraftTx.UpdateMeal was given the meal's change_seq and
	// the meal has been written since (the bot, another device, the diary
	// screen, another edit draft).
	ErrMealChanged = errors.New("meal changed since the edit was prepared")
)

// DraftInput is one thing the person (or the app) gave the draft.
type DraftInput struct {
	Kind      string    `json:"kind"` // photos | text | edit | amend | answer | refine | reject | patch | detach
	Text      string    `json:"text,omitempty"`
	ImageKeys []string  `json:"image_keys,omitempty"`
	At        time.Time `json:"at"`
	// Done: a successful AI run has taken this input into account.
	Done bool `json:"done,omitempty"`
	// Described: the photos of this input are covered by vision_notes, so
	// re-runs need not send them again.
	Described bool `json:"described,omitempty"`
	// Join is the app's group id of photos taken, picked or shared by hand that joined this draft by time
	// (ADR-0004 §5): the run is told so.
	Join string `json:"join,omitempty"`
}

// DraftQuestion is the AI's question inside a draft.
type DraftQuestion struct {
	Text    string   `json:"text"`
	Options []string `json:"options"`
	// OptionPatches are the corrections the options make (ADR-0004), parallel to Options; empty when the
	// question came without them. The first is the default option's (no ops but a confidence).
	OptionPatches []domain.Patch `json:"option_patches,omitempty"`
}

// DraftJoin is a group of photos the person added by hand that joined the draft (ADR-0004 §5).
type DraftJoin struct {
	ClientGroupID string    `json:"client_group_id"`
	Keys          []string  `json:"keys"`
	Origin        string    `json:"origin"`
	Caption       string    `json:"caption,omitempty"`
	At            time.Time `json:"at"`
}

// DraftUndo is what UndoDraftPatch restores: the draft's state before its last instant edit, valid while
// the draft is still at ToVersion (the version that edit produced).
type DraftUndo struct {
	Entry             *domain.MealEntry `json:"entry,omitempty"`
	Refinements       []string          `json:"refinements,omitempty"`
	RefinementPatches []domain.Patch    `json:"refinement_patches,omitempty"`
	Question          *DraftQuestion    `json:"question,omitempty"`
	Confident         bool              `json:"confident,omitempty"`
	Status            string            `json:"status"`
	Error             string            `json:"error,omitempty"`
	AgentText         string            `json:"agent_text,omitempty"`
	StatusLine        string            `json:"status_line,omitempty"`
	ReadyAt           time.Time         `json:"ready_at,omitzero"`
	ThreadLen         int               `json:"thread_len"`
	InputsLen         int               `json:"inputs_len"`
	ToVersion         int               `json:"to_version"`
}

// DraftTurn is one line of the correction thread the app shows.
type DraftTurn struct {
	Role string    `json:"role"` // user | assistant
	Text string    `json:"text"`
	At   time.Time `json:"at"`
}

// Draft is one row of meal_drafts with its JSON columns decoded.
type Draft struct {
	ID            int64
	UserID        int64
	ClientGroupID string
	Origin        string
	Hint          string
	Status        string
	Version       int
	Inputs        []DraftInput
	ImageKeys     []string
	PhotoTimes    []time.Time // parallel to ImageKeys; zero = unknown
	CapturedFrom  time.Time
	CapturedTo    time.Time
	Timezone      string
	Caption       string
	VisionNotes   string
	Entry         *domain.MealEntry // the proposal, WaterML included
	SplitDays     int
	Refinements   []string
	Question      *DraftQuestion
	Confident     bool
	ReceiptID     int64
	EditMealID    int64
	AgentText     string
	StatusLine    string
	Error         string
	Thread        []DraftTurn
	MealIDs       []int64
	WaterIDs      []int64 // the water entries confirming wrote (ADR-0005)
	Attempts      int
	ClaimedAt     time.Time
	Worker        string
	ReadyAt       time.Time
	CreatedAt     time.Time
	UpdatedAt     time.Time

	// ADR-0004: the corrections of the refinement chips (parallel to Refinements, a chip without one has no
	// ops and no id), the undo snapshot of the last instant edit, the app's id of that edit, the photo
	// groups that joined by hand.
	RefinementPatches []domain.Patch
	Undo              *DraftUndo
	LastOpID          string
	Joins             []DraftJoin
}

// CanUndo reports whether UndoDraftPatch can revert the last instant edit: nothing changed the draft since.
func (d Draft) CanUndo() bool { return d.Undo != nil && d.Undo.ToVersion == d.Version }

// DraftRef names a draft and the version it had.
type DraftRef struct {
	ID      int64
	UserID  int64
	Version int
	Status  string
}

// draftCols is the select list scanDraft reads, with an optional alias.
func draftCols(a string) string {
	if a != "" {
		a += "."
	}
	return a + "id, " + a + "tg_user_id, COALESCE(" + a + "client_group_id, ''), " + a + "origin, " + a + "hint, " +
		a + "status, " + a + "version, " + a + "inputs, " + a + "image_keys, " + a + "photo_times, " +
		a + "captured_from, " + a + "captured_to, " + a + "timezone, " + a + "caption, " + a + "vision_notes, " +
		a + "entry, " + a + "split_days, " + a + "refinements, " + a + "question, " + a + "confident, " +
		"COALESCE(" + a + "receipt_id, 0), COALESCE(" + a + "edit_meal_id, 0), " + a + "agent_text, " + a + "status_line, " +
		a + "error, " + a + "thread, " + a + "meal_ids, " + a + "attempts, " + a + "claimed_at, " + a + "worker, " +
		a + "ready_at, " + a + "created_at, " + a + "updated_at, " +
		a + "refinement_patches, " + a + "undo, " + a + "last_op_id, " + a + "joins, " + a + "water_ids"
}

func scanDraft(row pgx.Row) (Draft, error) {
	var d Draft
	var inputs, keys, times, entry, refs, question, thread, mealIDs, patches, undo, joins, waterIDs []byte
	var from, to, claimed, ready *time.Time
	err := row.Scan(&d.ID, &d.UserID, &d.ClientGroupID, &d.Origin, &d.Hint, &d.Status, &d.Version,
		&inputs, &keys, &times, &from, &to, &d.Timezone, &d.Caption, &d.VisionNotes, &entry, &d.SplitDays,
		&refs, &question, &d.Confident, &d.ReceiptID, &d.EditMealID, &d.AgentText, &d.StatusLine, &d.Error,
		&thread, &mealIDs, &d.Attempts, &claimed, &d.Worker, &ready, &d.CreatedAt, &d.UpdatedAt,
		&patches, &undo, &d.LastOpID, &joins, &waterIDs)
	if errors.Is(err, pgx.ErrNoRows) {
		return Draft{}, ErrDraftNotFound
	}
	if err != nil {
		return Draft{}, err
	}
	d.CapturedFrom, d.CapturedTo, d.ClaimedAt, d.ReadyAt = deref(from), deref(to), deref(claimed), deref(ready)
	if err := decodeJSON(inputs, &d.Inputs); err != nil {
		return Draft{}, fmt.Errorf("draft %d inputs: %w", d.ID, err)
	}
	if err := decodeJSON(keys, &d.ImageKeys); err != nil {
		return Draft{}, fmt.Errorf("draft %d image_keys: %w", d.ID, err)
	}
	var rawTimes []string
	if err := decodeJSON(times, &rawTimes); err != nil {
		return Draft{}, fmt.Errorf("draft %d photo_times: %w", d.ID, err)
	}
	d.PhotoTimes = make([]time.Time, len(d.ImageKeys))
	for i := range d.PhotoTimes {
		if i < len(rawTimes) && rawTimes[i] != "" {
			if t, err := time.Parse(time.RFC3339Nano, rawTimes[i]); err == nil {
				d.PhotoTimes[i] = t
			}
		}
	}
	if len(entry) > 0 && string(entry) != "null" {
		var m domain.MealEntry
		if err := json.Unmarshal(entry, &m); err != nil {
			return Draft{}, fmt.Errorf("draft %d entry: %w", d.ID, err)
		}
		d.Entry = &m
	}
	if err := decodeJSON(refs, &d.Refinements); err != nil {
		return Draft{}, fmt.Errorf("draft %d refinements: %w", d.ID, err)
	}
	if len(question) > 0 && string(question) != "null" {
		var q DraftQuestion
		if err := json.Unmarshal(question, &q); err != nil {
			return Draft{}, fmt.Errorf("draft %d question: %w", d.ID, err)
		}
		d.Question = &q
	}
	if err := decodeJSON(thread, &d.Thread); err != nil {
		return Draft{}, fmt.Errorf("draft %d thread: %w", d.ID, err)
	}
	if err := decodeJSON(mealIDs, &d.MealIDs); err != nil {
		return Draft{}, fmt.Errorf("draft %d meal_ids: %w", d.ID, err)
	}
	if err := decodeJSON(patches, &d.RefinementPatches); err != nil {
		return Draft{}, fmt.Errorf("draft %d refinement_patches: %w", d.ID, err)
	}
	if len(undo) > 0 && string(undo) != "null" {
		var u DraftUndo
		if err := json.Unmarshal(undo, &u); err != nil {
			return Draft{}, fmt.Errorf("draft %d undo: %w", d.ID, err)
		}
		d.Undo = &u
	}
	if err := decodeJSON(joins, &d.Joins); err != nil {
		return Draft{}, fmt.Errorf("draft %d joins: %w", d.ID, err)
	}
	if err := decodeJSON(waterIDs, &d.WaterIDs); err != nil {
		return Draft{}, fmt.Errorf("draft %d water_ids: %w", d.ID, err)
	}
	return d, nil
}

func deref(t *time.Time) time.Time {
	if t == nil {
		return time.Time{}
	}
	return *t
}

func timeOrNull(t time.Time) any {
	if t.IsZero() {
		return nil
	}
	return t
}

func decodeJSON(raw []byte, v any) error {
	if len(raw) == 0 || string(raw) == "null" {
		return nil
	}
	return json.Unmarshal(raw, v)
}

// jsonArray marshals a slice, nil as [] (the columns are NOT NULL arrays).
func jsonArray[T any](s []T) ([]byte, error) {
	if s == nil {
		s = []T{}
	}
	return json.Marshal(s)
}

func photoTimesJSON(times []time.Time, n int) ([]byte, error) {
	out := make([]string, n)
	for i := 0; i < n && i < len(times); i++ {
		if !times[i].IsZero() {
			out[i] = times[i].UTC().Format(time.RFC3339Nano)
		}
	}
	return json.Marshal(out)
}

// draftJSON holds the encoded JSON columns of a draft.
type draftJSON struct {
	inputs, keys, times, refs, thread, mealIDs, patches, joins, waterIDs []byte
	entry, question, undo                                                any // nil = SQL NULL
}

func encodeDraft(d *Draft) (draftJSON, error) {
	var j draftJSON
	var err error
	if j.inputs, err = jsonArray(d.Inputs); err != nil {
		return j, err
	}
	if j.keys, err = jsonArray(d.ImageKeys); err != nil {
		return j, err
	}
	if j.times, err = photoTimesJSON(d.PhotoTimes, len(d.ImageKeys)); err != nil {
		return j, err
	}
	if j.refs, err = jsonArray(d.Refinements); err != nil {
		return j, err
	}
	if j.thread, err = jsonArray(d.Thread); err != nil {
		return j, err
	}
	if j.mealIDs, err = jsonArray(d.MealIDs); err != nil {
		return j, err
	}
	if j.waterIDs, err = jsonArray(d.WaterIDs); err != nil {
		return j, err
	}
	if d.Entry != nil {
		e := *d.Entry
		e.RawAgentJSON = nil
		raw, err := json.Marshal(e)
		if err != nil {
			return j, err
		}
		j.entry = raw
	}
	if d.Question != nil {
		raw, err := json.Marshal(d.Question)
		if err != nil {
			return j, err
		}
		j.question = raw
	}
	if j.patches, err = jsonArray(d.RefinementPatches); err != nil {
		return j, err
	}
	if j.joins, err = jsonArray(d.Joins); err != nil {
		return j, err
	}
	if d.Undo != nil {
		u := *d.Undo
		if u.Entry != nil {
			e := *u.Entry
			e.RawAgentJSON = nil
			u.Entry = &e
		}
		raw, err := json.Marshal(u)
		if err != nil {
			return j, err
		}
		j.undo = raw
	}
	return j, nil
}

func draftPayload(userID, draftID int64) string {
	return strconv.FormatInt(userID, 10) + ":" + strconv.FormatInt(draftID, 10)
}

// notifyDraft queues the change notification; it is delivered on commit.
func notifyDraft(ctx context.Context, tx pgx.Tx, userID, draftID int64) error {
	_, err := tx.Exec(ctx, `SELECT pg_notify($1, $2)`, DraftNotifyChannel, draftPayload(userID, draftID))
	return err
}

// DraftNotify publishes a change that did not touch the row itself (a
// receipt of the draft finished its enrichment).
func (s *Store) DraftNotify(ctx context.Context, userID, draftID int64) error {
	if _, err := s.pool.Exec(ctx, `SELECT pg_notify($1, $2)`, DraftNotifyChannel, draftPayload(userID, draftID)); err != nil {
		return fmt.Errorf("notify draft: %w", err)
	}
	return nil
}

// NewDraft is what DraftInsert stores.
type NewDraft struct {
	UserID        int64
	ClientGroupID string // "" = no idempotency key
	Origin        string
	Hint          string
	Inputs        []DraftInput
	ImageKeys     []string
	PhotoTimes    []time.Time
	CapturedFrom  time.Time
	CapturedTo    time.Time
	Timezone      string
	Caption       string
	EditMealID    int64
	Thread        []DraftTurn
	StatusLine    string
	Joins         []DraftJoin
	// DailyLimit > 0 refuses with ErrDraftLimit when the user already has that
	// many drafts of this Origin created in the last 24 hours.
	DailyLimit int
	// AllDailyLimit > 0 refuses with ErrDraftDayLimit when the user already has
	// that many drafts of any origin created in the last 24 hours.
	AllDailyLimit int
	// QueueLimit > 0 refuses with ErrDraftQueueFull when the user already has
	// that many drafts queued or processing.
	QueueLimit int
}

// DraftInsert creates a queued draft. With a client group id that the user
// already used, the existing draft comes back with existing=true and nothing
// is written. The user's row is locked for the duration, so concurrent
// submits of one person count against the limit one at a time.
func (s *Store) DraftInsert(ctx context.Context, nd NewDraft) (d Draft, existing bool, err error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return Draft{}, false, fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after commit

	var one int
	if err := tx.QueryRow(ctx, `SELECT 1 FROM users WHERE tg_user_id = $1 FOR UPDATE`, nd.UserID).Scan(&one); err != nil {
		if errors.Is(err, pgx.ErrNoRows) {
			return Draft{}, false, ErrUserNotFound
		}
		return Draft{}, false, fmt.Errorf("lock user: %w", err)
	}
	if nd.ClientGroupID != "" {
		d, err := draftByGroup(ctx, tx, nd.UserID, nd.ClientGroupID)
		if err == nil {
			return d, true, tx.Commit(ctx)
		}
		if !errors.Is(err, ErrDraftNotFound) {
			return Draft{}, false, fmt.Errorf("draft by group: %w", err)
		}
	}
	if nd.DailyLimit > 0 || nd.AllDailyLimit > 0 || nd.QueueLimit > 0 {
		var sameOrigin, today, waiting int
		if err := tx.QueryRow(ctx, `
			SELECT COUNT(*) FILTER (WHERE origin = $2 AND created_at > NOW() - INTERVAL '24 hours'),
			       COUNT(*) FILTER (WHERE created_at > NOW() - INTERVAL '24 hours'),
			       COUNT(*) FILTER (WHERE status IN ('queued', 'processing'))
			FROM meal_drafts WHERE tg_user_id = $1`, nd.UserID, nd.Origin).Scan(&sameOrigin, &today, &waiting); err != nil {
			return Draft{}, false, fmt.Errorf("count drafts: %w", err)
		}
		switch {
		case nd.QueueLimit > 0 && waiting >= nd.QueueLimit:
			return Draft{}, false, ErrDraftQueueFull
		case nd.DailyLimit > 0 && sameOrigin >= nd.DailyLimit:
			return Draft{}, false, ErrDraftLimit
		case nd.AllDailyLimit > 0 && today >= nd.AllDailyLimit:
			return Draft{}, false, ErrDraftDayLimit
		}
	}

	d, err = insertDraft(ctx, tx, nd)
	if err != nil {
		return Draft{}, false, err
	}
	if err := notifyDraft(ctx, tx, d.UserID, d.ID); err != nil {
		return Draft{}, false, fmt.Errorf("notify: %w", err)
	}
	if err := tx.Commit(ctx); err != nil {
		return Draft{}, false, fmt.Errorf("commit draft: %w", err)
	}
	return d, false, nil
}

// insertDraft writes a new queued draft (no checks, no notification).
func insertDraft(ctx context.Context, tx pgx.Tx, nd NewDraft) (Draft, error) {
	row := Draft{Inputs: nd.Inputs, ImageKeys: nd.ImageKeys, PhotoTimes: nd.PhotoTimes, Thread: nd.Thread, Joins: nd.Joins}
	j, err := encodeDraft(&row)
	if err != nil {
		return Draft{}, fmt.Errorf("encode draft: %w", err)
	}
	d, err := scanDraft(tx.QueryRow(ctx, `
		INSERT INTO meal_drafts (tg_user_id, client_group_id, origin, hint, status, inputs, image_keys, photo_times,
			captured_from, captured_to, timezone, caption, edit_meal_id, thread, status_line, joins)
		VALUES ($1, NULLIF($2, ''), $3, $4, 'queued', $5, $6, $7, $8, $9, $10, $11, NULLIF($12, 0), $13, $14, $15)
		RETURNING `+draftCols(""),
		nd.UserID, nd.ClientGroupID, nd.Origin, nd.Hint, j.inputs, j.keys, j.times,
		timeOrNull(nd.CapturedFrom), timeOrNull(nd.CapturedTo), nd.Timezone, nd.Caption, nd.EditMealID, j.thread, nd.StatusLine, j.joins))
	if err != nil {
		return Draft{}, fmt.Errorf("insert draft: %w", err)
	}
	return d, nil
}

// draftByGroup finds the user's draft by the app's group id: the draft it created, else the draft that
// group of photos joined (meal_draft_groups, ADR-0004).
func draftByGroup(ctx context.Context, q interface {
	QueryRow(context.Context, string, ...any) pgx.Row
}, userID int64, cgid string) (Draft, error) {
	// The alias first: it is where the group's photos are now. An EDIT draft a group made by joining a saved
	// meal carries the group's id as its own, and keeps it after DetachDraftPhotos moved the photos (and the
	// alias) into a draft of their own and rejected it.
	d, err := scanDraft(q.QueryRow(ctx, `SELECT `+draftCols("d")+` FROM meal_draft_groups g JOIN meal_drafts d ON d.id = g.draft_id
		WHERE g.tg_user_id = $1 AND g.client_group_id = $2 AND d.tg_user_id = $1`, userID, cgid))
	if !errors.Is(err, ErrDraftNotFound) {
		return d, err
	}
	return scanDraft(q.QueryRow(ctx, `SELECT `+draftCols("")+` FROM meal_drafts WHERE tg_user_id = $1 AND client_group_id = $2`, userID, cgid))
}

// DraftByClientGroup finds the user's draft by the app's group id: the one it created, or the one that
// group joined.
func (s *Store) DraftByClientGroup(ctx context.Context, userID int64, clientGroupID string) (Draft, error) {
	d, err := draftByGroup(ctx, s.pool, userID, clientGroupID)
	if err != nil && !errors.Is(err, ErrDraftNotFound) {
		return Draft{}, fmt.Errorf("draft by group: %w", err)
	}
	return d, err
}

// DraftJoinedGroup reports whether the group id is one that joined another draft (not a draft of its own).
func (s *Store) DraftJoinedGroup(ctx context.Context, userID int64, cgid string) (bool, error) {
	var ok bool
	err := s.pool.QueryRow(ctx, `SELECT EXISTS (SELECT 1 FROM meal_draft_groups WHERE tg_user_id = $1 AND client_group_id = $2)`, userID, cgid).Scan(&ok)
	if err != nil {
		return false, fmt.Errorf("draft group alias: %w", err)
	}
	return ok, nil
}

// DraftGet returns one of the user's drafts.
func (s *Store) DraftGet(ctx context.Context, userID, draftID int64) (Draft, error) {
	d, err := scanDraft(s.pool.QueryRow(ctx, `SELECT `+draftCols("")+` FROM meal_drafts WHERE id = $1 AND tg_user_id = $2`, draftID, userID))
	if err != nil && !errors.Is(err, ErrDraftNotFound) {
		return Draft{}, fmt.Errorf("get draft: %w", err)
	}
	return d, err
}

// openStatuses are the drafts an inbox shows.
var openStatuses = []string{DraftQueued, DraftProcessing, DraftReady, DraftNeedsAnswer, DraftReceipt, DraftNotFood, DraftFailed}

// waitingStatuses are the drafts that wait for the person (open_count).
var waitingStatuses = []string{DraftReady, DraftNeedsAnswer, DraftFailed}

// DraftList returns the user's drafts, newest capture first: open ones only,
// or all of them with includeClosed.
func (s *Store) DraftList(ctx context.Context, userID int64, includeClosed bool, limit int) ([]Draft, error) {
	if limit <= 0 {
		limit = 50
	}
	rows, err := s.pool.Query(ctx, `SELECT `+draftCols("")+` FROM meal_drafts
		WHERE tg_user_id = $1 AND ($2 OR status = ANY($3))
		ORDER BY COALESCE(captured_from, created_at) DESC, id DESC
		LIMIT $4`, userID, includeClosed, openStatuses, limit)
	if err != nil {
		return nil, fmt.Errorf("list drafts: %w", err)
	}
	return scanDrafts(rows)
}

func scanDrafts(rows pgx.Rows) ([]Draft, error) {
	defer rows.Close()
	var out []Draft
	for rows.Next() {
		d, err := scanDraft(rows)
		if err != nil {
			return nil, fmt.Errorf("scan draft: %w", err)
		}
		out = append(out, d)
	}
	return out, rows.Err()
}

// DraftListClosedSince returns the user's drafts confirmed or rejected at or
// after since, oldest change first (a WatchDrafts stream that may have missed
// notifications re-sends them, so the app drops them from its inbox).
func (s *Store) DraftListClosedSince(ctx context.Context, userID int64, since time.Time, limit int) ([]Draft, error) {
	if limit <= 0 {
		limit = 200
	}
	rows, err := s.pool.Query(ctx, `SELECT `+draftCols("")+` FROM meal_drafts
		WHERE tg_user_id = $1 AND status = ANY($2) AND updated_at >= $3
		ORDER BY updated_at, id
		LIMIT $4`, userID, []string{DraftConfirmed, DraftRejected}, since, limit)
	if err != nil {
		return nil, fmt.Errorf("list closed drafts: %w", err)
	}
	return scanDrafts(rows)
}

// DraftOpenCount counts the drafts that wait for the person: ready,
// needs_answer and failed.
func (s *Store) DraftOpenCount(ctx context.Context, userID int64) (int, error) {
	var n int
	if err := s.pool.QueryRow(ctx, `SELECT COUNT(*) FROM meal_drafts WHERE tg_user_id = $1 AND status = ANY($2)`,
		userID, waitingStatuses).Scan(&n); err != nil {
		return 0, fmt.Errorf("count open drafts: %w", err)
	}
	return n, nil
}

// DraftOwner is what a draft run needs to know about the draft's owner.
type DraftOwner struct {
	Access   domain.Access
	Timezone string
	Consent  bool // users.ai_consent_at is set: their photos and words may go to the AI…
	// …named ConsentProvider (users.ai_consent_provider, "" = not recorded): see ConsentCovers.
	ConsentProvider string
}

// DraftOwnerOf reads the owner of a draft right before a run: the consent and
// the access may have been withdrawn since the draft was queued.
func (s *Store) DraftOwnerOf(ctx context.Context, userID int64) (DraftOwner, error) {
	var o DraftOwner
	var access string
	err := s.pool.QueryRow(ctx, `SELECT COALESCE(access, 'pending'), timezone, ai_consent_at IS NOT NULL, COALESCE(ai_consent_provider, '')
		FROM users WHERE tg_user_id = $1`, userID).Scan(&access, &o.Timezone, &o.Consent, &o.ConsentProvider)
	if errors.Is(err, pgx.ErrNoRows) {
		return DraftOwner{}, ErrUserNotFound
	}
	if err != nil {
		return DraftOwner{}, fmt.Errorf("draft owner: %w", err)
	}
	o.Access = domain.Access(access)
	return o, nil
}

// backgroundDraft is true for drafts nobody is waiting for right now: photos
// the app found by itself. Everything the person did goes first.
func backgroundDraft(a string) string {
	return "(" + a + ".origin = 'auto' AND COALESCE(" + a + ".inputs->-1->>'kind', 'photos') = 'photos')"
}

// draftClaimLockClass is the first key of the per-person advisory lock of DraftClaim (the two-key form has a
// key space of its own, apart from migrate's single 64-bit key; ReserveLinkAttempt uses 74002).
const draftClaimLockClass = 74003

// claimTries bounds how many people DraftClaim passes over (another worker is claiming for them) before it
// says there is nothing to do this time.
const claimTries = 16

// DraftClaim takes the next queued draft for a worker: never a second draft
// of a person who already has one in processing, and per person strictly in
// order (what the person did first, then the app's own finds, then by id).
// The draft becomes processing with a new version, one more attempt and the
// worker's token.
//
// Each person's next draft is found once per call (DISTINCT ON over the
// queue, which per-person limits keep short), not once per queued row. The
// chosen person is then locked for the transaction (an advisory lock), the
// rule checked again under it, and the row locked; a person another worker
// is claiming for is passed over.
func (s *Store) DraftClaim(ctx context.Context, token, statusLine string) (Draft, bool, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return Draft{}, false, fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after commit
	passed := []int64{}
	for range claimTries {
		var id, user int64
		err := tx.QueryRow(ctx, `
			WITH heads AS (
				SELECT DISTINCT ON (q.tg_user_id) q.id, q.tg_user_id, `+backgroundDraft("q")+` AS bg, q.updated_at
				FROM meal_drafts q
				WHERE q.status = 'queued' AND NOT (q.tg_user_id = ANY($1::bigint[]))
				ORDER BY q.tg_user_id, `+backgroundDraft("q")+`, q.id
			)
			SELECT h.id, h.tg_user_id FROM heads h
			WHERE NOT EXISTS (SELECT 1 FROM meal_drafts p WHERE p.tg_user_id = h.tg_user_id AND p.status = 'processing')
			ORDER BY h.bg, h.updated_at, h.id
			LIMIT 1`, passed).Scan(&id, &user)
		if errors.Is(err, pgx.ErrNoRows) {
			return Draft{}, false, nil
		}
		if err != nil {
			return Draft{}, false, fmt.Errorf("claim draft: %w", err)
		}
		var mine, busy bool
		if err := tx.QueryRow(ctx, `SELECT pg_try_advisory_xact_lock($1::int, hashtext($2::bigint::text))`, draftClaimLockClass, user).Scan(&mine); err != nil {
			return Draft{}, false, fmt.Errorf("claim draft: lock person: %w", err)
		}
		if mine {
			// Under the person's lock: a claim another worker committed meanwhile is seen now.
			if err := tx.QueryRow(ctx, `SELECT EXISTS (SELECT 1 FROM meal_drafts WHERE tg_user_id = $1 AND status = 'processing')`,
				user).Scan(&busy); err != nil {
				return Draft{}, false, fmt.Errorf("claim draft: %w", err)
			}
		}
		if !mine || busy {
			passed = append(passed, user)
			continue
		}
		d, err := scanDraft(tx.QueryRow(ctx, `
			WITH cand AS (SELECT id FROM meal_drafts WHERE id = $3 AND status = 'queued' FOR UPDATE SKIP LOCKED)
			UPDATE meal_drafts d
			SET status = 'processing', version = d.version + 1, attempts = d.attempts + 1, claimed_at = NOW(),
			    worker = $1, status_line = $2, error = '', updated_at = NOW()
			FROM cand WHERE d.id = cand.id
			RETURNING `+draftCols("d"), token, statusLine, id))
		if errors.Is(err, ErrDraftNotFound) {
			passed = append(passed, user) // changed or held a moment ago (a correction): next time
			continue
		}
		if err != nil {
			return Draft{}, false, fmt.Errorf("claim draft: %w", err)
		}
		if err := notifyDraft(ctx, tx, d.UserID, d.ID); err != nil {
			return Draft{}, false, fmt.Errorf("notify: %w", err)
		}
		if err := tx.Commit(ctx); err != nil {
			return Draft{}, false, fmt.Errorf("commit claim: %w", err)
		}
		return d, true, nil
	}
	return Draft{}, false, nil
}

// DraftSetStatusLine updates what a processing draft shows ("Смотрю фото 2
// из 3…") without a version bump; only the worker holding the claim can.
func (s *Store) DraftSetStatusLine(ctx context.Context, userID, draftID int64, token, line string) error {
	_, err := s.pool.Exec(ctx, `
		WITH u AS (
			UPDATE meal_drafts SET status_line = $4, updated_at = NOW()
			WHERE id = $1 AND tg_user_id = $2 AND status = 'processing' AND worker = $3
			RETURNING tg_user_id, id)
		SELECT pg_notify($5, u.tg_user_id::text || ':' || u.id::text) FROM u`,
		draftID, userID, token, line, DraftNotifyChannel)
	if err != nil {
		return fmt.Errorf("set status line: %w", err)
	}
	return nil
}

// DraftRequeueStale returns drafts stuck in processing for longer than
// olderThan (their worker died) to the queue, or fails them once they have
// had maxAttempts runs.
func (s *Store) DraftRequeueStale(ctx context.Context, olderThan time.Duration, maxAttempts int, failMsg, queuedLine string) ([]DraftRef, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return nil, fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after commit
	rows, err := tx.Query(ctx, `
		UPDATE meal_drafts SET
			status = CASE WHEN attempts >= $2 THEN 'failed' ELSE 'queued' END,
			error = CASE WHEN attempts >= $2 THEN $3 ELSE error END,
			status_line = CASE WHEN attempts >= $2 THEN '' ELSE $4 END,
			worker = '', claimed_at = NULL, version = version + 1, updated_at = NOW()
		WHERE status = 'processing' AND claimed_at < NOW() - make_interval(secs => $1)
		RETURNING id, tg_user_id, version, status`, olderThan.Seconds(), maxAttempts, failMsg, queuedLine)
	if err != nil {
		return nil, fmt.Errorf("requeue stale: %w", err)
	}
	var out []DraftRef
	for rows.Next() {
		var r DraftRef
		if err := rows.Scan(&r.ID, &r.UserID, &r.Version, &r.Status); err != nil {
			rows.Close()
			return nil, err
		}
		out = append(out, r)
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return nil, err
	}
	for _, r := range out {
		if err := notifyDraft(ctx, tx, r.UserID, r.ID); err != nil {
			return nil, fmt.Errorf("notify: %w", err)
		}
	}
	return out, tx.Commit(ctx)
}

// DraftAutoConfirmCandidates lists ready drafts that their owners asked the
// server to confirm by itself: confident, without a question, not an edit of
// a saved meal, ready for longer than users.auto_confirm_hours. An edit is
// recognised by its origin: edit_meal_id turns NULL when the meal is deleted.
// Only owners who still have access and still consent count: a block (or a
// withdrawn consent) stops the server's own work on the account, as it stops
// the workers.
func (s *Store) DraftAutoConfirmCandidates(ctx context.Context, limit int) ([]DraftRef, error) {
	if limit <= 0 {
		limit = 100
	}
	rows, err := s.pool.Query(ctx, `
		SELECT d.id, d.tg_user_id, d.version, d.status
		FROM meal_drafts d JOIN users u ON u.tg_user_id = d.tg_user_id
		WHERE d.status = 'ready' AND d.confident AND d.question IS NULL AND d.entry IS NOT NULL
		  AND d.origin <> 'edit' AND d.edit_meal_id IS NULL AND u.auto_confirm_hours > 0
		  AND COALESCE(u.access, 'pending') = 'approved' AND u.ai_consent_at IS NOT NULL
		  AND d.ready_at IS NOT NULL AND d.ready_at < NOW() - make_interval(hours => u.auto_confirm_hours)
		ORDER BY d.ready_at
		LIMIT $1`, limit)
	if err != nil {
		return nil, fmt.Errorf("auto-confirm candidates: %w", err)
	}
	defer rows.Close()
	var out []DraftRef
	for rows.Next() {
		var r DraftRef
		if err := rows.Scan(&r.ID, &r.UserID, &r.Version, &r.Status); err != nil {
			return nil, err
		}
		out = append(out, r)
	}
	return out, rows.Err()
}

// DraftMutate changes one of the user's drafts under a row lock: fn gets the
// current row and a transaction for side effects (meals, water, receipts),
// edits the draft in place, and DraftMutate writes it back with version + 1
// and a notification, all in one transaction (written = true). fn returning
// ErrDraftUnchanged (before it touches d) leaves everything as it was and
// returns the draft as read; any other error aborts.
func (s *Store) DraftMutate(ctx context.Context, userID, draftID int64, fn func(tx *DraftTx, d *Draft) error) (d Draft, written bool, err error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return Draft{}, false, fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after commit

	d, err = scanDraft(tx.QueryRow(ctx, `SELECT `+draftCols("")+` FROM meal_drafts WHERE id = $1 AND tg_user_id = $2 FOR UPDATE`,
		draftID, userID))
	if err != nil {
		if errors.Is(err, ErrDraftNotFound) {
			return Draft{}, false, err
		}
		return Draft{}, false, fmt.Errorf("lock draft: %w", err)
	}
	orig := d
	if err := fn(&DraftTx{ctx: ctx, tx: tx}, &d); err != nil {
		if errors.Is(err, ErrDraftUnchanged) {
			return orig, false, nil
		}
		return Draft{}, false, err
	}
	j, err := encodeDraft(&d)
	if err != nil {
		return Draft{}, false, fmt.Errorf("encode draft: %w", err)
	}
	out, err := scanDraft(tx.QueryRow(ctx, `
		UPDATE meal_drafts SET
			status = $3, version = version + 1, inputs = $4, image_keys = $5, photo_times = $6,
			captured_from = $7, captured_to = $8, timezone = $9, caption = $10, vision_notes = $11,
			entry = $12, split_days = $13, refinements = $14, question = $15, confident = $16,
			receipt_id = NULLIF($17, 0), agent_text = $18, status_line = $19, error = $20, thread = $21,
			meal_ids = $22, attempts = $23, claimed_at = $24, worker = $25, ready_at = $26,
			refinement_patches = $27, undo = $28, last_op_id = $29, joins = $30, water_ids = $31, updated_at = NOW()
		WHERE id = $1 AND tg_user_id = $2
		RETURNING `+draftCols(""),
		d.ID, d.UserID, d.Status, j.inputs, j.keys, j.times,
		timeOrNull(d.CapturedFrom), timeOrNull(d.CapturedTo), d.Timezone, d.Caption, d.VisionNotes,
		j.entry, d.SplitDays, j.refs, j.question, d.Confident,
		d.ReceiptID, d.AgentText, d.StatusLine, d.Error, j.thread,
		j.mealIDs, d.Attempts, timeOrNull(d.ClaimedAt), d.Worker, timeOrNull(d.ReadyAt),
		j.patches, j.undo, d.LastOpID, j.joins, j.waterIDs))
	if err != nil {
		return Draft{}, false, fmt.Errorf("update draft: %w", err)
	}
	if err := notifyDraft(ctx, tx, out.UserID, out.ID); err != nil {
		return Draft{}, false, fmt.Errorf("notify: %w", err)
	}
	if err := tx.Commit(ctx); err != nil {
		return Draft{}, false, fmt.Errorf("commit draft: %w", err)
	}
	return out, true, nil
}

// DraftTx is the transaction of a DraftMutate: the diary writes done on the
// way (InsertMeal, AddWaterAt, AppendThreadTurn, UpdateMeal, DeleteReceipt),
// committed together with the draft or not at all.
type DraftTx struct {
	ctx context.Context
	tx  pgx.Tx
}

// InsertMeal is Store.InsertMeal inside the transaction.
func (t *DraftTx) InsertMeal(m domain.MealEntry) (int64, error) {
	itemsJSON, err := json.Marshal(m.Items)
	if err != nil {
		return 0, fmt.Errorf("marshal items: %w", err)
	}
	keysJSON, err := json.Marshal(stringSlice(m.ImageKeys))
	if err != nil {
		return 0, fmt.Errorf("marshal image_keys: %w", err)
	}
	var id int64
	err = t.tx.QueryRow(t.ctx, `
		INSERT INTO meal_entries
			(tg_user_id, eaten_at, description, total_kcal, total_protein_g, total_fat_g, total_carbs_g,
			 confidence, source, items, image_keys, raw_agent_json, tg_message_id, total_fiber_g)
		VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,NULLIF($13,0),$14)
		RETURNING id`,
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

// UpdateMeal is Store.UpdateMeal inside the transaction (ErrMealNotFound
// when the meal is gone or not the user's). A non-zero m.ChangeSeq is the
// version of the meal the change was prepared from: the update happens only
// if the meal is still at it, ErrMealChanged otherwise, so confirming an edit
// never undoes what was written to the meal in between.
func (t *DraftTx) UpdateMeal(m domain.MealEntry) error {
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
	tag, err := t.tx.Exec(t.ctx, `
		UPDATE meal_entries
		SET eaten_at = $2, description = $3, total_kcal = $4, total_protein_g = $5, total_fat_g = $6,
		    total_carbs_g = $7, confidence = $8, source = $9, items = $10, image_keys = $11, total_fiber_g = $13
		WHERE id = $1 AND tg_user_id = $12 AND ($14::BIGINT = 0 OR change_seq = $14::BIGINT)`,
		m.ID, m.EatenAt, m.Description,
		m.TotalKcal, m.TotalProteinG, m.TotalFatG, m.TotalCarbsG,
		string(m.Confidence), string(m.Source),
		itemsJSON, keysJSON, m.TGUserID, m.TotalFiberG, m.ChangeSeq)
	if err != nil {
		return fmt.Errorf("update meal: %w", err)
	}
	if tag.RowsAffected() > 0 {
		return nil
	}
	if m.ChangeSeq == 0 {
		return ErrMealNotFound
	}
	// Nothing updated: gone, or written since the change was prepared.
	var seq int64
	err = t.tx.QueryRow(t.ctx, `SELECT change_seq FROM meal_entries WHERE id = $1 AND tg_user_id = $2`, m.ID, m.TGUserID).Scan(&seq)
	switch {
	case errors.Is(err, pgx.ErrNoRows):
		return ErrMealNotFound
	case err != nil:
		return fmt.Errorf("check meal version: %w", err)
	}
	return ErrMealChanged
}

// AddWaterAt is Store.AddWaterAt inside the transaction.
func (t *DraftTx) AddWaterAt(userID int64, ml int, at time.Time, mealID int64) (int64, error) {
	return t.AddWaterFrom(userID, ml, at, mealID, WaterFrom{})
}

// AddWaterFrom is AddWaterAt from one of the person's containers (ADR-0005; mealID 0 = water on its own, as a
// glass typed in: source manual). A container that is not the person's live one is left out.
func (t *DraftTx) AddWaterFrom(userID int64, ml int, at time.Time, mealID int64, from WaterFrom) (int64, error) {
	frac := from.Fraction
	if from.ContainerID == 0 {
		frac = 0
	}
	var id int64
	err := t.tx.QueryRow(t.ctx, `INSERT INTO water_entries (tg_user_id, ml, drunk_at, meal_id, container_id, fraction)
		SELECT $1, $2, $3, NULLIF($4::bigint, 0), c.id, CASE WHEN c.id IS NULL THEN NULL ELSE $6::numeric END
		`+fmt.Sprintf(liveContainerJoin, 5)+` RETURNING id`,
		userID, ml, at, mealID, from.ContainerID, fractionArg(frac)).Scan(&id)
	if err != nil {
		return 0, fmt.Errorf("add water: %w", err)
	}
	return id, nil
}

// AppendThreadTurn is Store.AppendThreadTurn inside the transaction.
func (t *DraftTx) AppendThreadTurn(mealID int64, role, text string, imageKeys []string) error {
	keysJSON, err := json.Marshal(stringSlice(imageKeys))
	if err != nil {
		return err
	}
	_, err = t.tx.Exec(t.ctx, `
		INSERT INTO meal_threads (meal_id, seq, role, text, image_keys)
		SELECT $1, COALESCE(MAX(seq), 0) + 1, $2, $3, $4
		FROM meal_threads WHERE meal_id = $1`, mealID, role, text, keysJSON)
	if err != nil {
		return fmt.Errorf("append thread turn: %w", err)
	}
	return nil
}

// DeleteReceipt removes the user's receipt (its lines cascade); false when it
// was already gone.
func (t *DraftTx) DeleteReceipt(receiptID, userID int64) (bool, error) {
	tag, err := t.tx.Exec(t.ctx, `DELETE FROM receipts WHERE id = $1 AND tg_user_id = $2`, receiptID, userID)
	if err != nil {
		return false, fmt.Errorf("delete receipt: %w", err)
	}
	return tag.RowsAffected() > 0, nil
}

// DraftMeals loads the user's meals by id, with their sync version and the
// water they brought (for the API's view of confirmed and edited drafts).
func (s *Store) DraftMeals(ctx context.Context, userID int64, ids []int64) (map[int64]domain.MealEntry, error) {
	out := make(map[int64]domain.MealEntry, len(ids))
	if len(ids) == 0 {
		return out, nil
	}
	rows, err := s.pool.Query(ctx, `
		SELECT m.id, m.tg_user_id, m.eaten_at, m.description,
		       m.total_kcal, m.total_protein_g, m.total_fat_g, m.total_carbs_g, m.total_fiber_g,
		       COALESCE(m.confidence, ''), m.source, m.items, m.image_keys, m.created_at, m.change_seq, m.updated_at,
		       COALESCE((SELECT SUM(w.ml) FROM water_entries w WHERE w.meal_id = m.id), 0)
		FROM meal_entries m
		WHERE m.tg_user_id = $1 AND m.id = ANY($2)`, userID, ids)
	if err != nil {
		return nil, fmt.Errorf("draft meals: %w", err)
	}
	defer rows.Close()
	for rows.Next() {
		var m domain.MealEntry
		var items, keys []byte
		if err := rows.Scan(&m.ID, &m.TGUserID, &m.EatenAt, &m.Description,
			&m.TotalKcal, &m.TotalProteinG, &m.TotalFatG, &m.TotalCarbsG, &m.TotalFiberG,
			&m.Confidence, &m.Source, &items, &keys, &m.CreatedAt, &m.ChangeSeq, &m.UpdatedAt, &m.WaterML); err != nil {
			return nil, err
		}
		if err := decodeJSON(items, &m.Items); err != nil {
			return nil, fmt.Errorf("meal %d items: %w", m.ID, err)
		}
		if err := decodeJSON(keys, &m.ImageKeys); err != nil {
			return nil, fmt.Errorf("meal %d image_keys: %w", m.ID, err)
		}
		out[m.ID] = m
	}
	return out, rows.Err()
}

// DraftReceipts loads the user's receipts by id with their lines.
func (s *Store) DraftReceipts(ctx context.Context, userID int64, ids []int64) (map[int64]domain.Receipt, error) {
	out := make(map[int64]domain.Receipt, len(ids))
	if len(ids) == 0 {
		return out, nil
	}
	rows, err := s.pool.Query(ctx, `
		SELECT id, purchased_at, COALESCE(store, ''), total, COALESCE(currency, ''), source, image_keys, created_at
		FROM receipts WHERE tg_user_id = $1 AND id = ANY($2)`, userID, ids)
	if err != nil {
		return nil, fmt.Errorf("draft receipts: %w", err)
	}
	for rows.Next() {
		var r domain.Receipt
		var src string
		var keys []byte
		if err := rows.Scan(&r.ID, &r.PurchasedAt, &r.Store, &r.Total, &r.Currency, &src, &keys, &r.CreatedAt); err != nil {
			rows.Close()
			return nil, err
		}
		r.TGUserID = userID
		r.Source = domain.ReceiptSource(src)
		if err := decodeJSON(keys, &r.ImageKeys); err != nil {
			rows.Close()
			return nil, fmt.Errorf("receipt %d image_keys: %w", r.ID, err)
		}
		out[r.ID] = r
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return nil, err
	}
	if len(out) == 0 {
		return out, nil
	}
	itemRows, err := s.pool.Query(ctx, `
		SELECT receipt_id, line_no, raw_name, name, brand, category, quantity, unit, pack_g, price, not_food,
		       kcal_100g, protein_100g, fat_100g, carbs_100g, fiber_100g, enrich_source, source_url, purchased_at, store
		FROM receipt_items WHERE tg_user_id = $1 AND receipt_id = ANY($2)
		ORDER BY receipt_id, line_no`, userID, ids)
	if err != nil {
		return nil, fmt.Errorf("draft receipt items: %w", err)
	}
	defer itemRows.Close()
	for itemRows.Next() {
		var it domain.ReceiptItem
		if err := itemRows.Scan(&it.ReceiptID, &it.LineNo, &it.RawName, &it.Name, &it.Brand, &it.Category,
			&it.Quantity, &it.Unit, &it.PackG, &it.Price, &it.NotFood,
			&it.Kcal100g, &it.Protein100g, &it.Fat100g, &it.Carbs100g, &it.Fiber100g, &it.EnrichSource,
			&it.SourceURL, &it.PurchasedAt, &it.Store); err != nil {
			return nil, err
		}
		if r, ok := out[it.ReceiptID]; ok {
			r.Items = append(r.Items, it)
			out[it.ReceiptID] = r
		}
	}
	return out, itemRows.Err()
}
