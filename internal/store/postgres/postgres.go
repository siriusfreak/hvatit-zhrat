// Package postgres is the only persistence backend. Schema is created on
// startup via inline DDL (CREATE TABLE IF NOT EXISTS) — same approach as
// hackernews-summarizator. We swap to versioned migrations when we need them.
package postgres

import (
	"context"
	"fmt"
	"log/slog"

	"github.com/jackc/pgx/v5/pgxpool"
)

type Store struct {
	pool *pgxpool.Pool
	// ruFTS is true when this server has the built-in "russian" text-search
	// configuration. Purchase search uses it for stemming ("хлеба" → "хлеб")
	// and falls back to ILIKE when it is missing.
	ruFTS bool
}

func NewStore(ctx context.Context, databaseURL string) (*Store, error) {
	pool, err := pgxpool.New(ctx, databaseURL)
	if err != nil {
		return nil, fmt.Errorf("connect to postgres: %w", err)
	}
	if err := pool.Ping(ctx); err != nil {
		pool.Close()
		return nil, fmt.Errorf("ping postgres: %w", err)
	}
	if err := migrate(ctx, pool); err != nil {
		pool.Close()
		return nil, fmt.Errorf("migrate: %w", err)
	}
	s := &Store{pool: pool}
	// Probe once: plainto_tsquery('russian', …) errors out when the config is
	// absent, and we would rather degrade to ILIKE than fail every search.
	var ok bool
	if err := pool.QueryRow(ctx, `SELECT EXISTS (SELECT 1 FROM pg_ts_config WHERE cfgname = 'russian')`).Scan(&ok); err == nil {
		s.ruFTS = ok
	}
	return s, nil
}

func (s *Store) Close() error {
	s.pool.Close()
	return nil
}

func migrate(ctx context.Context, pool *pgxpool.Pool) error {
	stmts := []string{
		`CREATE TABLE IF NOT EXISTS users (
			tg_user_id       BIGINT PRIMARY KEY,
			username         TEXT,
			first_name       TEXT,
			timezone         TEXT NOT NULL DEFAULT 'Europe/Moscow',
			daily_kcal       INT NOT NULL DEFAULT 0,
			daily_protein_g  INT NOT NULL DEFAULT 0,
			daily_fat_g      INT NOT NULL DEFAULT 0,
			daily_carbs_g    INT NOT NULL DEFAULT 0,
			created_at       TIMESTAMPTZ NOT NULL DEFAULT NOW()
		)`,
		`CREATE TABLE IF NOT EXISTS meal_entries (
			id              BIGSERIAL PRIMARY KEY,
			tg_user_id      BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
			eaten_at        TIMESTAMPTZ NOT NULL,
			description     TEXT NOT NULL,
			total_kcal      NUMERIC(8,1) NOT NULL,
			total_protein_g NUMERIC(7,1) NOT NULL,
			total_fat_g     NUMERIC(7,1) NOT NULL,
			total_carbs_g   NUMERIC(7,1) NOT NULL,
			confidence      TEXT,
			source          TEXT NOT NULL,
			items           JSONB NOT NULL,
			image_keys      JSONB NOT NULL DEFAULT '[]'::jsonb,
			raw_agent_json  JSONB,
			tg_message_id   BIGINT,
			bot_message_id  BIGINT,
			created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW()
		)`,
		`CREATE INDEX IF NOT EXISTS idx_meal_user_eaten ON meal_entries (tg_user_id, eaten_at DESC)`,
		// Idempotent column adds for already-existing tables (pre-edit-mode schema).
		`ALTER TABLE meal_entries ADD COLUMN IF NOT EXISTS image_keys JSONB NOT NULL DEFAULT '[]'::jsonb`,
		`ALTER TABLE meal_entries ADD COLUMN IF NOT EXISTS bot_message_id BIGINT`,
		// Dietary fibre total (items JSON carries per-item fiber_g).
		`ALTER TABLE meal_entries ADD COLUMN IF NOT EXISTS total_fiber_g NUMERIC(7,1) NOT NULL DEFAULT 0`,
		// Profile-wizard fields. Optional — daily_* targets still work without
		// these (the manual /profile <kcal protein fat carbs> path).
		`ALTER TABLE users ADD COLUMN IF NOT EXISTS height_cm INT`,
		`ALTER TABLE users ADD COLUMN IF NOT EXISTS weight_kg NUMERIC(5,1)`,
		`ALTER TABLE users ADD COLUMN IF NOT EXISTS age INT`,
		`ALTER TABLE users ADD COLUMN IF NOT EXISTS gender TEXT`,                            // 'm' / 'f'
		`ALTER TABLE users ADD COLUMN IF NOT EXISTS goal TEXT`,                              // 'lose_mild' / 'lose' / 'lose_hard' / 'maintain' / 'gain'
		`ALTER TABLE users ADD COLUMN IF NOT EXISTS activity NUMERIC(4,3)`,                  // PAL multiplier, e.g. 1.4
		`ALTER TABLE users ADD COLUMN IF NOT EXISTS access TEXT NOT NULL DEFAULT 'pending'`, // 'pending' / 'approved' / 'blocked'
		// Per-day kcal target adjustments — used by the "carry over yesterday's
		// surplus onto the next days" feature. delta_kcal is negative to lower a
		// day's effective target. reason "carry:<sourceISO>" tags a redistribution
		// so we don't apply the same source day twice.
		`CREATE TABLE IF NOT EXISTS day_adjustments (
			id          BIGSERIAL PRIMARY KEY,
			tg_user_id  BIGINT NOT NULL,
			day         DATE NOT NULL,
			delta_kcal  INT NOT NULL,
			reason      TEXT,
			created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
		)`,
		`CREATE INDEX IF NOT EXISTS idx_day_adj_user_day ON day_adjustments (tg_user_id, day)`,
		// Water intake log — one row per glass/bottle, in millilitres.
		`CREATE TABLE IF NOT EXISTS water_entries (
			id          BIGSERIAL PRIMARY KEY,
			tg_user_id  BIGINT NOT NULL,
			drunk_at    TIMESTAMPTZ NOT NULL DEFAULT NOW(),
			ml          INT NOT NULL,
			created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
		)`,
		`CREATE INDEX IF NOT EXISTS idx_water_user_day ON water_entries (tg_user_id, drunk_at DESC)`,
		// Water auto-logged from a meal (coffee, tea, soup…) points at that meal
		// and disappears with it.
		`ALTER TABLE water_entries ADD COLUMN IF NOT EXISTS meal_id BIGINT REFERENCES meal_entries(id) ON DELETE CASCADE`,
		// Maps every bot reply to the meal it concerns, so user-replies to ANY
		// bot message in the meal's thread can be routed back to that meal.
		`CREATE TABLE IF NOT EXISTS meal_bot_messages (
			chat_id        BIGINT NOT NULL,
			bot_message_id BIGINT NOT NULL,
			meal_id        BIGINT NOT NULL REFERENCES meal_entries(id) ON DELETE CASCADE,
			tg_user_id     BIGINT NOT NULL,
			created_at     TIMESTAMPTZ NOT NULL DEFAULT NOW(),
			PRIMARY KEY (chat_id, bot_message_id)
		)`,
		`CREATE INDEX IF NOT EXISTS idx_mbm_meal ON meal_bot_messages (meal_id)`,
		// Conversation log per meal. Pure audit — we replay state into the
		// agent via a snapshot of the meal itself, not by replaying turns.
		`CREATE TABLE IF NOT EXISTS meal_threads (
			id          BIGSERIAL PRIMARY KEY,
			meal_id     BIGINT NOT NULL REFERENCES meal_entries(id) ON DELETE CASCADE,
			seq         INT NOT NULL,
			role        TEXT NOT NULL,
			text        TEXT NOT NULL,
			image_keys  JSONB NOT NULL DEFAULT '[]'::jsonb,
			created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
			UNIQUE (meal_id, seq)
		)`,
		// Store receipts. A PURCHASE log, deliberately separate from the
		// calorie diary: nothing here is "eaten", it is evidence about WHICH
		// product the user means when they later write "два кусочка хлеба".
		`CREATE TABLE IF NOT EXISTS receipts (
			id            BIGSERIAL PRIMARY KEY,
			tg_user_id    BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
			purchased_at  TIMESTAMPTZ NOT NULL,
			store         TEXT NOT NULL DEFAULT '',
			total         NUMERIC(10,2) NOT NULL DEFAULT 0,
			currency      TEXT NOT NULL DEFAULT '',
			source        TEXT NOT NULL,
			image_keys    JSONB NOT NULL DEFAULT '[]'::jsonb,
			raw_text      TEXT NOT NULL DEFAULT '',
			tg_message_id BIGINT,
			created_at    TIMESTAMPTZ NOT NULL DEFAULT NOW()
		)`,
		`CREATE INDEX IF NOT EXISTS idx_receipts_user_at ON receipts (tg_user_id, purchased_at DESC)`,
		// One row per receipt line. raw_name is kept exactly as printed —
		// that is what search matches against; tg_user_id and purchased_at
		// are denormalised so the lookup never joins.
		`CREATE TABLE IF NOT EXISTS receipt_items (
			id           BIGSERIAL PRIMARY KEY,
			receipt_id   BIGINT NOT NULL REFERENCES receipts(id) ON DELETE CASCADE,
			tg_user_id   BIGINT NOT NULL,
			line_no      INT NOT NULL,
			raw_name     TEXT NOT NULL,
			name         TEXT NOT NULL,
			brand        TEXT NOT NULL DEFAULT '',
			category     TEXT NOT NULL DEFAULT '',
			quantity     NUMERIC(10,3) NOT NULL DEFAULT 0,
			unit         TEXT NOT NULL DEFAULT '',
			pack_g       NUMERIC(10,1) NOT NULL DEFAULT 0,
			price        NUMERIC(10,2) NOT NULL DEFAULT 0,
			not_food     BOOLEAN NOT NULL DEFAULT FALSE,
			purchased_at TIMESTAMPTZ NOT NULL,
			store        TEXT NOT NULL DEFAULT '',
			created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW()
		)`,
		// Nutrition attached to a purchase right after the receipt lands, so
		// "два кусочка хлеба" needs no lookup later.
		`ALTER TABLE receipt_items ADD COLUMN IF NOT EXISTS kcal_100g     NUMERIC(7,1) NOT NULL DEFAULT 0`,
		`ALTER TABLE receipt_items ADD COLUMN IF NOT EXISTS protein_100g  NUMERIC(6,1) NOT NULL DEFAULT 0`,
		`ALTER TABLE receipt_items ADD COLUMN IF NOT EXISTS fat_100g      NUMERIC(6,1) NOT NULL DEFAULT 0`,
		`ALTER TABLE receipt_items ADD COLUMN IF NOT EXISTS carbs_100g    NUMERIC(6,1) NOT NULL DEFAULT 0`,
		`ALTER TABLE receipt_items ADD COLUMN IF NOT EXISTS fiber_100g    NUMERIC(6,1) NOT NULL DEFAULT 0`,
		`ALTER TABLE receipt_items ADD COLUMN IF NOT EXISTS off_code      TEXT NOT NULL DEFAULT ''`,
		`ALTER TABLE receipt_items ADD COLUMN IF NOT EXISTS enrich_source TEXT NOT NULL DEFAULT ''`,
		`ALTER TABLE receipt_items ADD COLUMN IF NOT EXISTS enriched_at   TIMESTAMPTZ`,
		`ALTER TABLE receipt_items ADD COLUMN IF NOT EXISTS source_url    TEXT NOT NULL DEFAULT ''`,
		`CREATE INDEX IF NOT EXISTS idx_receipt_items_user_at ON receipt_items (tg_user_id, purchased_at DESC)`,
		`CREATE INDEX IF NOT EXISTS idx_receipt_items_receipt ON receipt_items (receipt_id)`,
		// Activity the user reported, debt or no debt. The bank only credits
		// what cancels a debt; this is the full record, and the progress
		// charts count it in the energy balance.
		`CREATE TABLE IF NOT EXISTS activity_entries (
			id            BIGSERIAL PRIMARY KEY,
			tg_user_id    BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
			done_at       TIMESTAMPTZ NOT NULL DEFAULT NOW(),
			kind          TEXT NOT NULL,
			title         TEXT NOT NULL DEFAULT '',
			minutes       INT NOT NULL,
			kcal          INT NOT NULL,
			credited_kcal INT NOT NULL DEFAULT 0,
			created_at    TIMESTAMPTZ NOT NULL DEFAULT NOW()
		)`,
		`CREATE INDEX IF NOT EXISTS idx_activity_user_at ON activity_entries (tg_user_id, done_at)`,
		// Before the journal existed, the only trace of activity was its bank
		// credit ("burn:<kind>:<minutes>" rows, one per credited day). Carry
		// those over once — while the journal is still empty — one entry per
		// workout, so the charts keep the walks already logged.
		`INSERT INTO activity_entries (tg_user_id, done_at, kind, minutes, kcal, credited_kcal)
		 SELECT a.tg_user_id, MIN(a.created_at), split_part(a.reason, ':', 2),
		        COALESCE(NULLIF(split_part(a.reason, ':', 3), '')::int, 0), SUM(a.delta_kcal), SUM(a.delta_kcal)
		 FROM day_adjustments a
		 JOIN users u ON u.tg_user_id = a.tg_user_id
		 WHERE a.reason ~ '^burn:[a-z_]+:[0-9]+$' AND a.delta_kcal > 0
		   AND NOT EXISTS (SELECT 1 FROM activity_entries)
		 GROUP BY a.tg_user_id, a.reason, date_trunc('minute', a.created_at)`,
		// Bot messages about receipts (a card, the КБЖУ summary, the /receipts
		// list, answers to corrections): a reply to one of them is a correction
		// of those receipts. One message may be about several (the list).
		`CREATE TABLE IF NOT EXISTS receipt_messages (
			chat_id        BIGINT NOT NULL,
			bot_message_id BIGINT NOT NULL,
			receipt_id     BIGINT NOT NULL REFERENCES receipts(id) ON DELETE CASCADE,
			tg_user_id     BIGINT NOT NULL,
			created_at     TIMESTAMPTZ NOT NULL DEFAULT NOW(),
			PRIMARY KEY (chat_id, bot_message_id, receipt_id)
		)`,
		// The first version allowed one receipt per message; carry its rows over.
		`DO $$ BEGIN
			IF to_regclass('receipt_bot_messages') IS NOT NULL THEN
				INSERT INTO receipt_messages (chat_id, bot_message_id, receipt_id, tg_user_id, created_at)
				SELECT chat_id, bot_message_id, receipt_id, tg_user_id, created_at FROM receipt_bot_messages
				ON CONFLICT DO NOTHING;
				DROP TABLE receipt_bot_messages;
			END IF;
		END $$`,
		// Maps a /today (or similar) summary message to the set of meals it
		// listed. When a user replies to such a message we can hand the
		// agent the full set and let it pick which entry to edit.
		`CREATE TABLE IF NOT EXISTS summary_bot_messages (
			chat_id         BIGINT NOT NULL,
			bot_message_id  BIGINT NOT NULL,
			tg_user_id      BIGINT NOT NULL,
			meal_ids        JSONB NOT NULL,
			kind            TEXT NOT NULL,
			created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
			PRIMARY KEY (chat_id, bot_message_id)
		)`,
	}
	stmts = append(stmts, appSchema...)
	// The bot and `foodbot api` start at the same time and both migrate: one at a time, on one
	// connection (an advisory lock belongs to its session).
	conn, err := pool.Acquire(ctx)
	if err != nil {
		return fmt.Errorf("acquire: %w", err)
	}
	defer conn.Release()
	if _, err := conn.Exec(ctx, `SELECT pg_advisory_lock(7400210001)`); err != nil {
		return fmt.Errorf("advisory lock: %w", err)
	}
	defer conn.Exec(context.WithoutCancel(ctx), `SELECT pg_advisory_unlock(7400210001)`) //nolint:errcheck
	for _, q := range stmts {
		if _, err := conn.Exec(ctx, q); err != nil {
			return fmt.Errorf("exec ddl: %w\nstmt: %s", err, q)
		}
	}
	for _, table := range []string{"meal_entries", "water_entries"} {
		if err := numberUnsynced(ctx, conn, table); err != nil {
			return err
		}
	}
	return nil
}

// syncNumberBatch is how many rows one statement of numberUnsynced touches (a variable for the tests).
var syncNumberBatch = 1000

// numberUnsynced gives every row of table without a sequence number (change_seq 0: from before the Health feed,
// or written with its trigger off) one, oldest id first, so the app's change feed carries the whole diary. The
// trigger hz_bump_seq assigns it on the UPDATE (the explicit nextval keeps the loop finite should the trigger ever be
// off). Each batch is its own short transaction, so a large table never
// holds its locks for long; a second start finds nothing (the partial index answers that without a scan).
func numberUnsynced(ctx context.Context, conn *pgxpool.Conn, table string) error {
	q := fmt.Sprintf(`UPDATE %[1]s SET change_seq = nextval('hz_sync_seq') WHERE change_seq = 0 AND id IN (
		SELECT id FROM %[1]s WHERE change_seq = 0 ORDER BY id LIMIT $1)`, table)
	total := int64(0)
	for {
		tag, err := conn.Exec(ctx, q, syncNumberBatch)
		if err != nil {
			return fmt.Errorf("sync numbers of %s: %w", table, err)
		}
		n := tag.RowsAffected()
		total += n
		if n == 0 {
			break
		}
	}
	if total > 0 {
		slog.Info("store: sync numbers given to rows from before the Health feed", "table", table, "rows", total)
	}
	return nil
}
