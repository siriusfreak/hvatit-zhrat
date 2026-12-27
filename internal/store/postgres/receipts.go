package postgres

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"sync"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// ErrReceiptNotFound is returned when a receipt id doesn't belong to the user
// (or doesn't exist at all — we never distinguish, on purpose).
var ErrReceiptNotFound = errors.New("receipt not found")

// dedupWindow is how close in time two receipts with the SAME non-zero total
// have to be for the second one to count as a re-send of the first. Receipts
// carry their own timestamp, so a genuine second purchase for the exact same
// amount within two minutes is not a thing that happens.
const dedupWindow = 2 * time.Minute

// InsertReceipt stores a receipt and its lines in one transaction.
//
// Re-sending the same receipt (a second photo of it, or the PDF after the
// photo) is a normal user action, so it is detected and answered with the
// EXISTING id instead of a duplicate: duplicate=true, nothing written.
func (s *Store) InsertReceipt(ctx context.Context, r domain.Receipt) (id int64, duplicate bool, err error) {
	if len(r.Items) == 0 {
		return 0, false, errors.New("InsertReceipt: no items")
	}
	if r.PurchasedAt.IsZero() {
		r.PurchasedAt = time.Now()
	}

	if r.Total > 0 {
		var existing int64
		err := s.pool.QueryRow(ctx, `
			SELECT id FROM receipts
			WHERE tg_user_id = $1
			  AND total = $2
			  AND purchased_at BETWEEN $3::timestamptz - $4::interval AND $3::timestamptz + $4::interval
			ORDER BY created_at DESC
			LIMIT 1
		`, r.TGUserID, r.Total, r.PurchasedAt, dedupWindow).Scan(&existing)
		if err == nil {
			noteReceiptInsert(ctx, existing, true)
			return existing, true, nil
		}
		if !errors.Is(err, pgx.ErrNoRows) {
			return 0, false, fmt.Errorf("dedup receipt: %w", err)
		}
	}

	keysJSON, err := json.Marshal(stringSlice(r.ImageKeys))
	if err != nil {
		return 0, false, fmt.Errorf("marshal image_keys: %w", err)
	}

	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return 0, false, fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after a successful commit

	err = tx.QueryRow(ctx, `
		INSERT INTO receipts (tg_user_id, purchased_at, store, total, currency, source, image_keys, raw_text, tg_message_id)
		VALUES ($1,$2,$3,$4,$5,$6,$7,$8,NULLIF($9,0))
		RETURNING id
	`, r.TGUserID, r.PurchasedAt, r.Store, r.Total, r.Currency, string(r.Source), keysJSON, r.RawText, r.TGMessageID).Scan(&id)
	if err != nil {
		return 0, false, fmt.Errorf("insert receipt: %w", err)
	}

	for i, it := range r.Items {
		_, err = tx.Exec(ctx, `
			INSERT INTO receipt_items
				(receipt_id, tg_user_id, line_no, raw_name, name, brand, category,
				 quantity, unit, pack_g, price, not_food, purchased_at, store)
			VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)
		`, id, r.TGUserID, i+1, it.RawName, it.Name, it.Brand, it.Category,
			it.Quantity, it.Unit, it.PackG, it.Price, it.NotFood, r.PurchasedAt, r.Store)
		if err != nil {
			return 0, false, fmt.Errorf("insert receipt item %d: %w", i+1, err)
		}
	}
	if err := tx.Commit(ctx); err != nil {
		return 0, false, fmt.Errorf("commit receipt: %w", err)
	}
	noteReceiptInsert(ctx, id, false)
	return id, false, nil
}

// PurchaseRow is one receipt line as the agent sees it. The per-100 g
// figures are filled in by enrichment right after the receipt is saved, so
// by the time the user says "кусок хлеба" the numbers are already here and
// no lookup is needed.
type PurchaseRow struct {
	ReceiptID   int64     `json:"receipt_id"`
	PurchasedAt time.Time `json:"purchased_at"`
	Store       string    `json:"store,omitempty"`
	Name        string    `json:"name"`
	RawName     string    `json:"raw_name,omitempty"`
	Brand       string    `json:"brand,omitempty"`
	Category    string    `json:"category,omitempty"`
	Quantity    float64   `json:"quantity,omitempty"`
	Unit        string    `json:"unit,omitempty"`
	PackG       float64   `json:"pack_g,omitempty"`
	Price       float64   `json:"price,omitempty"`
	NotFood     bool      `json:"not_food,omitempty"`

	Kcal100g     float64 `json:"kcal_per_100g,omitempty"`
	Protein100g  float64 `json:"protein_g_per_100g,omitempty"`
	Fat100g      float64 `json:"fat_g_per_100g,omitempty"`
	Carbs100g    float64 `json:"carbs_g_per_100g,omitempty"`
	Fiber100g    float64 `json:"fiber_g_per_100g,omitempty"`
	EnrichSource string  `json:"nutrition_source,omitempty"` // openfoodfacts | model
}

const purchaseCols = `receipt_id, purchased_at, COALESCE(store,''), name, raw_name,
	brand, category, quantity, unit, pack_g, price, not_food,
	kcal_100g, protein_100g, fat_100g, carbs_100g, fiber_100g, enrich_source`

// FindPurchases searches the user's receipt lines.
//
// An empty query lists the most recent purchases. A non-empty one is matched
// several ways at once, because the caller is an LLM and we cannot rely on it
// passing a dictionary form: Russian full-text (stemming, so "хлеба" finds
// "ХЛЕБ") when the server has the config, plus a plain substring match.
//
// The CATEGORY is searched too, and that is what makes a foreign receipt
// usable: the user shops at REWE and writes in Russian, so "хлеб" has to
// find a line printed "VOLLKORNTOAST". The model files that line under
// category "хлеб"; the printed name alone would never match.
func (s *Store) FindPurchases(ctx context.Context, tgUserID int64, query string, days, limit int) ([]PurchaseRow, error) {
	if days <= 0 {
		days = 30
	}
	if limit <= 0 || limit > 50 {
		limit = 20
	}
	query = strings.TrimSpace(query)

	sql := `SELECT ` + purchaseCols + `
		FROM receipt_items
		WHERE tg_user_id = $1
		  AND purchased_at >= NOW() - make_interval(days => $2)`
	args := []any{tgUserID, days}
	if query != "" {
		const like = `(name ILIKE '%' || $3 || '%' OR raw_name ILIKE '%' || $3 || '%' OR category ILIKE '%' || $3 || '%')`
		match := like
		if s.ruFTS {
			match = `(to_tsvector('russian', name || ' ' || raw_name || ' ' || brand || ' ' || category) @@ plainto_tsquery('russian', $3)
				OR ` + like + `)`
		}
		sql += "\n AND " + match
		args = append(args, query)
	}
	sql += fmt.Sprintf("\n ORDER BY purchased_at DESC, line_no ASC LIMIT %d", limit)

	rows, err := s.pool.Query(ctx, sql, args...)
	if err != nil {
		return nil, fmt.Errorf("find purchases: %w", err)
	}
	defer rows.Close()
	var out []PurchaseRow
	for rows.Next() {
		var p PurchaseRow
		if err := rows.Scan(&p.ReceiptID, &p.PurchasedAt, &p.Store, &p.Name, &p.RawName,
			&p.Brand, &p.Category, &p.Quantity, &p.Unit, &p.PackG, &p.Price, &p.NotFood,
			&p.Kcal100g, &p.Protein100g, &p.Fat100g, &p.Carbs100g, &p.Fiber100g, &p.EnrichSource); err != nil {
			return nil, err
		}
		out = append(out, p)
	}
	return out, rows.Err()
}

// RecentReceipts returns the user's receipts (newest first) with their lines
// filled in — what /receipts prints.
func (s *Store) RecentReceipts(ctx context.Context, tgUserID int64, days, limit int) ([]domain.Receipt, error) {
	if days <= 0 {
		days = 30
	}
	if limit <= 0 || limit > 20 {
		limit = 5
	}
	rows, err := s.pool.Query(ctx, `
		SELECT id, purchased_at, COALESCE(store,''), total, COALESCE(currency,''), source
		FROM receipts
		WHERE tg_user_id = $1 AND purchased_at >= NOW() - make_interval(days => $2)
		ORDER BY purchased_at DESC
		LIMIT $3
	`, tgUserID, days, limit)
	if err != nil {
		return nil, fmt.Errorf("recent receipts: %w", err)
	}
	defer rows.Close()

	var out []domain.Receipt
	byID := make(map[int64]int)
	var ids []int64
	for rows.Next() {
		var r domain.Receipt
		var src string
		if err := rows.Scan(&r.ID, &r.PurchasedAt, &r.Store, &r.Total, &r.Currency, &src); err != nil {
			return nil, err
		}
		r.TGUserID = tgUserID
		r.Source = domain.ReceiptSource(src)
		byID[r.ID] = len(out)
		ids = append(ids, r.ID)
		out = append(out, r)
	}
	if err := rows.Err(); err != nil {
		return nil, err
	}
	if len(ids) == 0 {
		return nil, nil
	}

	itemRows, err := s.pool.Query(ctx, `
		SELECT receipt_id, line_no, raw_name, name, brand, category,
		       quantity, unit, pack_g, price, not_food,
		       kcal_100g, protein_100g, fat_100g, carbs_100g, fiber_100g, enrich_source
		FROM receipt_items
		WHERE receipt_id = ANY($1)
		ORDER BY receipt_id, line_no
	`, ids)
	if err != nil {
		return nil, fmt.Errorf("recent receipt items: %w", err)
	}
	defer itemRows.Close()
	for itemRows.Next() {
		var it domain.ReceiptItem
		if err := itemRows.Scan(&it.ReceiptID, &it.LineNo, &it.RawName, &it.Name, &it.Brand,
			&it.Category, &it.Quantity, &it.Unit, &it.PackG, &it.Price, &it.NotFood,
			&it.Kcal100g, &it.Protein100g, &it.Fat100g, &it.Carbs100g, &it.Fiber100g, &it.EnrichSource); err != nil {
			return nil, err
		}
		if idx, ok := byID[it.ReceiptID]; ok {
			out[idx].Items = append(out[idx].Items, it)
		}
	}
	return out, itemRows.Err()
}

// ReceiptStoreName is the shop a receipt came from — context for decoding
// its abbreviations ("K." means K-Classic only at Kaufland).
func (s *Store) ReceiptStoreName(ctx context.Context, receiptID, tgUserID int64) (string, error) {
	var name string
	err := s.pool.QueryRow(ctx, `SELECT COALESCE(store,'') FROM receipts WHERE id = $1 AND tg_user_id = $2`,
		receiptID, tgUserID).Scan(&name)
	if errors.Is(err, pgx.ErrNoRows) {
		return "", ErrReceiptNotFound
	}
	return name, err
}

// ReceiptItemsFor returns a receipt's lines in order — what enrichment works
// through after the receipt is saved.
func (s *Store) ReceiptItemsFor(ctx context.Context, receiptID, tgUserID int64) ([]domain.ReceiptItem, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT line_no, raw_name, name, brand, category, quantity, unit, pack_g, price, not_food,
		       kcal_100g, protein_100g, fat_100g, carbs_100g, fiber_100g, enrich_source, source_url,
		       purchased_at, store
		FROM receipt_items
		WHERE receipt_id = $1 AND tg_user_id = $2
		ORDER BY line_no
	`, receiptID, tgUserID)
	if err != nil {
		return nil, fmt.Errorf("receipt items: %w", err)
	}
	defer rows.Close()
	var out []domain.ReceiptItem
	for rows.Next() {
		var it domain.ReceiptItem
		if err := rows.Scan(&it.LineNo, &it.RawName, &it.Name, &it.Brand, &it.Category,
			&it.Quantity, &it.Unit, &it.PackG, &it.Price, &it.NotFood,
			&it.Kcal100g, &it.Protein100g, &it.Fat100g, &it.Carbs100g, &it.Fiber100g, &it.EnrichSource,
			&it.SourceURL, &it.PurchasedAt, &it.Store); err != nil {
			return nil, err
		}
		it.ReceiptID = receiptID
		out = append(out, it)
	}
	return out, rows.Err()
}

// KnownNutrition finds nutrition this user already has for the same product,
// matched on the name AS PRINTED. People buy the same bread every week, and
// Open Food Facts allows only a handful of searches per minute — so the
// cheapest correct lookup is the one we did last time.
func (s *Store) KnownNutrition(ctx context.Context, tgUserID int64, rawName string) (domain.ReceiptItem, bool, error) {
	rawName = strings.TrimSpace(rawName)
	if rawName == "" {
		return domain.ReceiptItem{}, false, nil
	}
	var it domain.ReceiptItem
	err := s.pool.QueryRow(ctx, `
		SELECT kcal_100g, protein_100g, fat_100g, carbs_100g, fiber_100g, off_code, enrich_source, source_url,
		       name, brand, category
		FROM receipt_items
		WHERE tg_user_id = $1 AND lower(raw_name) = lower($2)
		  AND enrich_source IN ('user', 'openfoodfacts', 'similar', 'web') AND kcal_100g > 0
		ORDER BY (enrich_source = 'user') DESC, enriched_at DESC NULLS LAST
		LIMIT 1
	`, tgUserID, rawName).Scan(&it.Kcal100g, &it.Protein100g, &it.Fat100g, &it.Carbs100g,
		&it.Fiber100g, &it.OFFCode, &it.EnrichSource, &it.SourceURL, &it.Name, &it.Brand, &it.Category)
	if errors.Is(err, pgx.ErrNoRows) {
		return domain.ReceiptItem{}, false, nil
	}
	if err != nil {
		return domain.ReceiptItem{}, false, fmt.Errorf("known nutrition: %w", err)
	}
	return it, true, nil
}

// SaveItemNutrition writes enrichment results back onto one receipt line:
// the figures, where they came from, and the decoded identity — a readable
// name, brand and category in place of the till's abbreviation. Empty
// identity fields leave the stored ones alone.
func (s *Store) SaveItemNutrition(ctx context.Context, receiptID int64, lineNo int, it domain.ReceiptItem) error {
	_, err := s.pool.Exec(ctx, `
		UPDATE receipt_items
		SET kcal_100g = $3, protein_100g = $4, fat_100g = $5, carbs_100g = $6, fiber_100g = $7,
		    off_code = $8, enrich_source = $9, source_url = $10, enriched_at = NOW(),
		    name     = COALESCE(NULLIF($11, ''), name),
		    brand    = COALESCE(NULLIF($12, ''), brand),
		    category = COALESCE(NULLIF($13, ''), category)
		WHERE receipt_id = $1 AND line_no = $2
	`, receiptID, lineNo, it.Kcal100g, it.Protein100g, it.Fat100g, it.Carbs100g, it.Fiber100g,
		it.OFFCode, it.EnrichSource, it.SourceURL, it.Name, it.Brand, it.Category)
	if err != nil {
		return fmt.Errorf("save item nutrition: %w", err)
	}
	return nil
}

// DeleteReceipt removes a receipt (its lines cascade) and reports what went,
// so the confirmation can name it. Scoped by user id — a foreign receipt id
// is ErrReceiptNotFound, never a deletion.
func (s *Store) DeleteReceipt(ctx context.Context, receiptID, tgUserID int64) (store string, items int, err error) {
	err = s.pool.QueryRow(ctx, `
		WITH victim AS (
			SELECT id, COALESCE(store,'') AS store FROM receipts
			WHERE id = $1 AND tg_user_id = $2
		), n AS (
			SELECT COUNT(*) AS c FROM receipt_items WHERE receipt_id = (SELECT id FROM victim)
		), gone AS (
			DELETE FROM receipts WHERE id = (SELECT id FROM victim) RETURNING id
		)
		SELECT victim.store, n.c FROM victim, n, gone
	`, receiptID, tgUserID).Scan(&store, &items)
	if errors.Is(err, pgx.ErrNoRows) {
		return "", 0, ErrReceiptNotFound
	}
	if err != nil {
		return "", 0, fmt.Errorf("delete receipt: %w", err)
	}
	return store, items, nil
}

// RegisterReceiptMessage remembers that a bot message is about a receipt, so
// a reply to it can be read as a correction of that receipt.
func (s *Store) RegisterReceiptMessage(ctx context.Context, chatID, botMessageID, receiptID, tgUserID int64) error {
	_, err := s.pool.Exec(ctx, `
		INSERT INTO receipt_messages (chat_id, bot_message_id, receipt_id, tg_user_id)
		VALUES ($1, $2, $3, $4)
		ON CONFLICT DO NOTHING
	`, chatID, botMessageID, receiptID, tgUserID)
	if err != nil {
		return fmt.Errorf("register receipt message: %w", err)
	}
	return nil
}

// LookupReceiptsByBotMessage resolves a replied-to bot message to the
// receipts it was about (several for the /receipts list), newest first.
// ErrReceiptNotFound when the message is not about receipts.
func (s *Store) LookupReceiptsByBotMessage(ctx context.Context, chatID, botMessageID int64) (receiptIDs []int64, tgUserID int64, err error) {
	rows, err := s.pool.Query(ctx, `
		SELECT m.receipt_id, m.tg_user_id FROM receipt_messages m
		JOIN receipts r ON r.id = m.receipt_id
		WHERE m.chat_id = $1 AND m.bot_message_id = $2
		ORDER BY r.purchased_at DESC
	`, chatID, botMessageID)
	if err != nil {
		return nil, 0, fmt.Errorf("lookup receipt message: %w", err)
	}
	defer rows.Close()
	for rows.Next() {
		var id int64
		if err := rows.Scan(&id, &tgUserID); err != nil {
			return nil, 0, err
		}
		receiptIDs = append(receiptIDs, id)
	}
	if err := rows.Err(); err != nil {
		return nil, 0, err
	}
	if len(receiptIDs) == 0 {
		return nil, 0, ErrReceiptNotFound
	}
	return receiptIDs, tgUserID, nil
}

// FixReceiptItem writes the user's correction onto one line: a new name
// (empty keeps the old one), the figures per 100 g, or "not food". The
// source becomes SourceUser, which every later lookup defers to. Scoped by
// user id — someone else's line is ErrReceiptNotFound.
func (s *Store) FixReceiptItem(ctx context.Context, receiptID, tgUserID int64, lineNo int, it domain.ReceiptItem) error {
	tag, err := s.pool.Exec(ctx, `
		UPDATE receipt_items
		SET name = COALESCE(NULLIF($4, ''), name),
		    not_food = $5,
		    kcal_100g = $6, protein_100g = $7, fat_100g = $8, carbs_100g = $9, fiber_100g = $10,
		    enrich_source = $11, off_code = '', source_url = '', enriched_at = NOW()
		WHERE receipt_id = $1 AND tg_user_id = $2 AND line_no = $3
	`, receiptID, tgUserID, lineNo, it.Name, it.NotFood,
		it.Kcal100g, it.Protein100g, it.Fat100g, it.Carbs100g, it.Fiber100g, domain.SourceUser)
	if err != nil {
		return fmt.Errorf("fix receipt item: %w", err)
	}
	if tag.RowsAffected() == 0 {
		return ErrReceiptNotFound
	}
	return nil
}

// --- the app's receipt queries ---

// GetReceipt fetches one receipt of the user with all its lines (source URLs included);
// ErrReceiptNotFound for a foreign or unknown id.
func (s *Store) GetReceipt(ctx context.Context, receiptID, tgUserID int64) (domain.Receipt, error) {
	list, err := s.receipts(ctx, `id = $2`, tgUserID, receiptID)
	if err != nil {
		return domain.Receipt{}, err
	}
	if len(list) == 0 {
		return domain.Receipt{}, ErrReceiptNotFound
	}
	return list[0], nil
}

// ReceiptsSince returns the user's receipts purchased at or after since, newest first, at most limit,
// with their lines.
func (s *Store) ReceiptsSince(ctx context.Context, tgUserID int64, since time.Time, limit int) ([]domain.Receipt, error) {
	if limit <= 0 {
		limit = 20
	}
	return s.receipts(ctx, `purchased_at >= $2 ORDER BY purchased_at DESC, id DESC LIMIT $3`, tgUserID, since, limit)
}

func (s *Store) receipts(ctx context.Context, where string, tgUserID int64, args ...any) ([]domain.Receipt, error) {
	rows, err := s.pool.Query(ctx, `
		SELECT id, purchased_at, COALESCE(store, ''), total::float8, COALESCE(currency, ''), source, image_keys, created_at
		FROM receipts WHERE tg_user_id = $1 AND `+where, append([]any{tgUserID}, args...)...)
	if err != nil {
		return nil, fmt.Errorf("receipts: %w", err)
	}
	var out []domain.Receipt
	var ids []int64
	for rows.Next() {
		var r domain.Receipt
		var src string
		var keys []byte
		if err := rows.Scan(&r.ID, &r.PurchasedAt, &r.Store, &r.Total, &r.Currency, &src, &keys, &r.CreatedAt); err != nil {
			rows.Close()
			return nil, fmt.Errorf("receipts: %w", err)
		}
		r.TGUserID, r.Source = tgUserID, domain.ReceiptSource(src)
		if len(keys) > 0 {
			if err := json.Unmarshal(keys, &r.ImageKeys); err != nil {
				rows.Close()
				return nil, fmt.Errorf("receipts: decode image_keys of %d: %w", r.ID, err)
			}
		}
		out = append(out, r)
		ids = append(ids, r.ID)
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("receipts: %w", err)
	}
	if len(ids) == 0 {
		return nil, nil
	}
	itemRows, err := s.pool.Query(ctx, `
		SELECT receipt_id, line_no, raw_name, name, brand, category, quantity::float8, unit, pack_g::float8, price::float8,
		       not_food, kcal_100g::float8, protein_100g::float8, fat_100g::float8, carbs_100g::float8, fiber_100g::float8,
		       enrich_source, source_url, off_code, purchased_at, store
		FROM receipt_items WHERE receipt_id = ANY($1) AND tg_user_id = $2
		ORDER BY receipt_id, line_no`, ids, tgUserID)
	if err != nil {
		return nil, fmt.Errorf("receipt items: %w", err)
	}
	defer itemRows.Close()
	byID := make(map[int64]int, len(out))
	for i, r := range out {
		byID[r.ID] = i
	}
	for itemRows.Next() {
		var it domain.ReceiptItem
		if err := itemRows.Scan(&it.ReceiptID, &it.LineNo, &it.RawName, &it.Name, &it.Brand, &it.Category,
			&it.Quantity, &it.Unit, &it.PackG, &it.Price, &it.NotFood,
			&it.Kcal100g, &it.Protein100g, &it.Fat100g, &it.Carbs100g, &it.Fiber100g,
			&it.EnrichSource, &it.SourceURL, &it.OFFCode, &it.PurchasedAt, &it.Store); err != nil {
			return nil, fmt.Errorf("receipt items: %w", err)
		}
		if i, ok := byID[it.ReceiptID]; ok {
			out[i].Items = append(out[i].Items, it)
		}
	}
	return out, itemRows.Err()
}

// ReceiptsOwned reports whether every id is a receipt of the user.
func (s *Store) ReceiptsOwned(ctx context.Context, tgUserID int64, ids []int64) (bool, error) {
	if len(ids) == 0 {
		return true, nil
	}
	var n int
	if err := s.pool.QueryRow(ctx, `SELECT COUNT(DISTINCT id) FROM receipts WHERE tg_user_id = $1 AND id = ANY($2)`,
		tgUserID, ids).Scan(&n); err != nil {
		return false, fmt.Errorf("receipts owned: %w", err)
	}
	distinct := map[int64]struct{}{}
	for _, id := range ids {
		distinct[id] = struct{}{}
	}
	return n == len(distinct), nil
}

// SetReceiptSource corrects how a receipt reached us (the agent marks every text it reads as a PDF).
func (s *Store) SetReceiptSource(ctx context.Context, receiptID, tgUserID int64, source domain.ReceiptSource) error {
	tag, err := s.pool.Exec(ctx, `UPDATE receipts SET source = $3 WHERE id = $1 AND tg_user_id = $2`,
		receiptID, tgUserID, string(source))
	if err != nil {
		return fmt.Errorf("set receipt source: %w", err)
	}
	if tag.RowsAffected() == 0 {
		return ErrReceiptNotFound
	}
	return nil
}

// ReceiptInsert is the outcome of one InsertReceipt call.
type ReceiptInsert struct {
	ID        int64
	Duplicate bool // the receipt was there already: nothing written
}

type receiptWatchKey struct{}

type receiptWatch struct {
	mu   sync.Mutex
	list []ReceiptInsert
}

// WatchReceiptInserts returns a context under which every successful InsertReceipt is recorded, and a
// function that reads the records. It is for callers that reach InsertReceipt indirectly — through the
// agent's save_receipt tool — and need the id and the duplicate flag the tool does not hand back.
func WatchReceiptInserts(ctx context.Context) (context.Context, func() []ReceiptInsert) {
	w := &receiptWatch{}
	return context.WithValue(ctx, receiptWatchKey{}, w), func() []ReceiptInsert {
		w.mu.Lock()
		defer w.mu.Unlock()
		return append([]ReceiptInsert(nil), w.list...)
	}
}

func noteReceiptInsert(ctx context.Context, id int64, duplicate bool) {
	if w, ok := ctx.Value(receiptWatchKey{}).(*receiptWatch); ok {
		w.mu.Lock()
		w.list = append(w.list, ReceiptInsert{ID: id, Duplicate: duplicate})
		w.mu.Unlock()
	}
}
