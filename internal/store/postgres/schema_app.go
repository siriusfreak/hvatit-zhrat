package postgres

// appSchema is the DDL of the app backend (docs/app/ADR-0001-app.md, "Схема"). It runs after the bot's
// statements in migrate, under the same advisory lock; every statement is idempotent.
var appSchema = []string{
	`ALTER TABLE users ADD COLUMN IF NOT EXISTS ai_consent_at TIMESTAMPTZ`,
	// Who the consent was given for: the AI provider as the consent screen named it (GetServerInfo.ai_provider,
	// ADR-0002 O5). A consent of another provider is withdrawn when the server starts with a new one
	// (ReconcileAIConsent); NULL = given before this was recorded.
	`ALTER TABLE users ADD COLUMN IF NOT EXISTS ai_consent_provider TEXT`,
	`ALTER TABLE users ADD COLUMN IF NOT EXISTS auto_confirm_hours INT NOT NULL DEFAULT 0`,
	`ALTER TABLE users ADD COLUMN IF NOT EXISTS weight_from_health BOOLEAN NOT NULL DEFAULT FALSE`,
	// The app's language of the person, for what the server writes outside a call (draft status lines, the
	// worker's errors): 'ru' | 'en' (AccountService.UpdateMe, ADR-0003); '' = never set, Russian.
	`ALTER TABLE users ADD COLUMN IF NOT EXISTS locale TEXT NOT NULL DEFAULT ''`,
	// App-only users (no Telegram): tg_user_id = -nextval('app_user_seq'). Telegram ids are positive.
	`CREATE SEQUENCE IF NOT EXISTS app_user_seq`,

	`CREATE TABLE IF NOT EXISTS accounts (
		sub          TEXT PRIMARY KEY,
		issuer       TEXT NOT NULL,
		tg_user_id   BIGINT NOT NULL UNIQUE REFERENCES users(tg_user_id) ON DELETE CASCADE,
		username     TEXT NOT NULL DEFAULT '',
		display_name TEXT NOT NULL DEFAULT '',
		email        TEXT NOT NULL DEFAULT '',
		created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW(),
		last_seen_at TIMESTAMPTZ
	)`,

	// Telegram import keys (/app in the bot). Only the sha256 of the normalised code is stored.
	`CREATE TABLE IF NOT EXISTS link_codes (
		code_hash   BYTEA PRIMARY KEY,
		tg_user_id  BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
		expires_at  TIMESTAMPTZ NOT NULL,
		used_at     TIMESTAMPTZ,
		used_by_sub TEXT,
		created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
	)`,
	`CREATE TABLE IF NOT EXISTS link_attempts (
		sub TEXT NOT NULL,
		at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
	)`,
	`CREATE INDEX IF NOT EXISTS idx_link_attempts ON link_attempts (sub, at)`,

	// One row per photo the app uploaded (idempotency, ownership for GetPhoto after a merge).
	`CREATE TABLE IF NOT EXISTS uploads (
		id              BIGSERIAL PRIMARY KEY,
		tg_user_id      BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
		client_photo_id TEXT NOT NULL,
		sha256          TEXT NOT NULL,
		object_key      TEXT NOT NULL,
		mime            TEXT NOT NULL,
		width           INT NOT NULL DEFAULT 0,
		height          INT NOT NULL DEFAULT 0,
		taken_at        TIMESTAMPTZ,
		origin          TEXT NOT NULL DEFAULT '',
		hint            TEXT NOT NULL DEFAULT '',
		labels          TEXT NOT NULL DEFAULT '',
		created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
		UNIQUE (tg_user_id, client_photo_id)
	)`,
	`CREATE INDEX IF NOT EXISTS idx_uploads_user_sha ON uploads (tg_user_id, sha256)`,
	`CREATE INDEX IF NOT EXISTS idx_uploads_key ON uploads (object_key)`,

	// Drafts of the app (internal/diary): persisted, many per person, re-run statelessly.
	`CREATE TABLE IF NOT EXISTS meal_drafts (
		id              BIGSERIAL PRIMARY KEY,
		tg_user_id      BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
		client_group_id TEXT,
		origin          TEXT NOT NULL,
		hint            TEXT NOT NULL DEFAULT '',
		status          TEXT NOT NULL,
		version         INT NOT NULL DEFAULT 1,
		inputs          JSONB NOT NULL DEFAULT '[]'::jsonb,
		image_keys      JSONB NOT NULL DEFAULT '[]'::jsonb,
		photo_times     JSONB NOT NULL DEFAULT '[]'::jsonb,
		captured_from   TIMESTAMPTZ,
		captured_to     TIMESTAMPTZ,
		timezone        TEXT NOT NULL DEFAULT '',
		caption         TEXT NOT NULL DEFAULT '',
		vision_notes    TEXT NOT NULL DEFAULT '',
		entry           JSONB,
		split_days      INT NOT NULL DEFAULT 0,
		refinements     JSONB NOT NULL DEFAULT '[]'::jsonb,
		question        JSONB,
		confident       BOOLEAN NOT NULL DEFAULT FALSE,
		receipt_id      BIGINT REFERENCES receipts(id) ON DELETE SET NULL,
		edit_meal_id    BIGINT REFERENCES meal_entries(id) ON DELETE SET NULL,
		agent_text      TEXT NOT NULL DEFAULT '',
		status_line     TEXT NOT NULL DEFAULT '',
		error           TEXT NOT NULL DEFAULT '',
		thread          JSONB NOT NULL DEFAULT '[]'::jsonb,
		meal_ids        JSONB NOT NULL DEFAULT '[]'::jsonb,
		attempts        INT NOT NULL DEFAULT 0,
		claimed_at      TIMESTAMPTZ,
		worker          TEXT NOT NULL DEFAULT '',
		ready_at        TIMESTAMPTZ,
		created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
		updated_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
		UNIQUE (tg_user_id, client_group_id)
	)`,
	`CREATE INDEX IF NOT EXISTS idx_drafts_user_status ON meal_drafts (tg_user_id, status, created_at DESC)`,
	`CREATE INDEX IF NOT EXISTS idx_drafts_queue ON meal_drafts (status, created_at) WHERE status IN ('queued', 'processing')`,
	// Instant edits and photos joined by hand (docs/app/ADR-0004-instant-edits.md): the corrections of the
	// refinement chips (parallel to refinements; the answer options' are inside question), the snapshot one
	// UndoDraftPatch restores, the app's id of the last instant edit (a repeat returns the same result), the
	// groups of photos that joined the draft.
	`ALTER TABLE meal_drafts ADD COLUMN IF NOT EXISTS refinement_patches JSONB NOT NULL DEFAULT '[]'::jsonb`,
	`ALTER TABLE meal_drafts ADD COLUMN IF NOT EXISTS undo JSONB`,
	`ALTER TABLE meal_drafts ADD COLUMN IF NOT EXISTS last_op_id TEXT NOT NULL DEFAULT ''`,
	`ALTER TABLE meal_drafts ADD COLUMN IF NOT EXISTS joins JSONB NOT NULL DEFAULT '[]'::jsonb`,
	// A group of photos that joined another draft: a repeat of its SubmitPhotoGroup finds that draft.
	`CREATE TABLE IF NOT EXISTS meal_draft_groups (
		tg_user_id      BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
		client_group_id TEXT NOT NULL,
		draft_id        BIGINT NOT NULL REFERENCES meal_drafts(id) ON DELETE CASCADE,
		joined_at       TIMESTAMPTZ NOT NULL DEFAULT NOW(),
		PRIMARY KEY (tg_user_id, client_group_id)
	)`,
	`CREATE INDEX IF NOT EXISTS idx_draft_groups_draft ON meal_draft_groups (draft_id)`,

	// Health sync feed: one sequence for meals and water, bumped by triggers on every write (bot and app
	// alike), tombstones for deletes. The app mirrors changes into Apple Health / Health Connect with
	// change_seq as the record version.
	`CREATE SEQUENCE IF NOT EXISTS hz_sync_seq`,
	`ALTER TABLE meal_entries ADD COLUMN IF NOT EXISTS change_seq BIGINT NOT NULL DEFAULT 0`,
	`ALTER TABLE meal_entries ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()`,
	`ALTER TABLE water_entries ADD COLUMN IF NOT EXISTS change_seq BIGINT NOT NULL DEFAULT 0`,
	`ALTER TABLE water_entries ADD COLUMN IF NOT EXISTS source TEXT NOT NULL DEFAULT 'manual'`,
	`ALTER TABLE water_entries ADD COLUMN IF NOT EXISTS external_id TEXT`,
	`CREATE UNIQUE INDEX IF NOT EXISTS ux_water_ext ON water_entries (tg_user_id, source, external_id) WHERE external_id IS NOT NULL`,
	`CREATE TABLE IF NOT EXISTS sync_tombstones (
		seq        BIGINT PRIMARY KEY DEFAULT nextval('hz_sync_seq'),
		kind       TEXT NOT NULL,
		entity_id  BIGINT NOT NULL,
		tg_user_id BIGINT NOT NULL,
		deleted_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
	)`,
	`CREATE INDEX IF NOT EXISTS idx_tomb_user_seq ON sync_tombstones (tg_user_id, seq)`,
	`CREATE INDEX IF NOT EXISTS idx_meal_user_seq ON meal_entries (tg_user_id, change_seq)`,
	`CREATE INDEX IF NOT EXISTS idx_water_user_seq ON water_entries (tg_user_id, change_seq)`,
	`CREATE OR REPLACE FUNCTION hz_bump_seq() RETURNS trigger LANGUAGE plpgsql AS $$
	BEGIN
		NEW.change_seq := nextval('hz_sync_seq');
		IF TG_TABLE_NAME = 'meal_entries' THEN
			NEW.updated_at := NOW();
		END IF;
		RETURN NEW;
	END $$`,
	`CREATE OR REPLACE FUNCTION hz_tombstone() RETURNS trigger LANGUAGE plpgsql AS $$
	BEGIN
		INSERT INTO sync_tombstones (kind, entity_id, tg_user_id) VALUES (TG_ARGV[0], OLD.id, OLD.tg_user_id);
		RETURN OLD;
	END $$`,
	`DROP TRIGGER IF EXISTS hz_meal_seq ON meal_entries`,
	`CREATE TRIGGER hz_meal_seq BEFORE INSERT OR UPDATE ON meal_entries FOR EACH ROW EXECUTE FUNCTION hz_bump_seq()`,
	`DROP TRIGGER IF EXISTS hz_meal_tomb ON meal_entries`,
	`CREATE TRIGGER hz_meal_tomb AFTER DELETE ON meal_entries FOR EACH ROW EXECUTE FUNCTION hz_tombstone('meal')`,
	`DROP TRIGGER IF EXISTS hz_water_seq ON water_entries`,
	`CREATE TRIGGER hz_water_seq BEFORE INSERT OR UPDATE ON water_entries FOR EACH ROW EXECUTE FUNCTION hz_bump_seq()`,
	`DROP TRIGGER IF EXISTS hz_water_tomb ON water_entries`,
	`CREATE TRIGGER hz_water_tomb AFTER DELETE ON water_entries FOR EACH ROW EXECUTE FUNCTION hz_tombstone('water')`,
	// Rows from before the feed existed (change_seq 0) get a sequence number in batches after these statements
	// (numberUnsynced); these indexes find them without reading the tables, and stay empty.
	`CREATE INDEX IF NOT EXISTS idx_meal_seq_unset ON meal_entries (id) WHERE change_seq = 0`,
	`CREATE INDEX IF NOT EXISTS idx_water_seq_unset ON water_entries (id) WHERE change_seq = 0`,

	`ALTER TABLE activity_entries ADD COLUMN IF NOT EXISTS source TEXT NOT NULL DEFAULT 'manual'`,
	`ALTER TABLE activity_entries ADD COLUMN IF NOT EXISTS external_id TEXT`,
	`ALTER TABLE activity_entries ADD COLUMN IF NOT EXISTS km NUMERIC(7,2) NOT NULL DEFAULT 0`,
	`CREATE UNIQUE INDEX IF NOT EXISTS ux_activity_ext ON activity_entries (tg_user_id, source, external_id) WHERE external_id IS NOT NULL`,
	// Repayment rows of a workout, so DeleteActivity can give the debt back.
	`ALTER TABLE day_adjustments ADD COLUMN IF NOT EXISTS activity_id BIGINT`,

	`CREATE TABLE IF NOT EXISTS weight_entries (
		id          BIGSERIAL PRIMARY KEY,
		tg_user_id  BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
		measured_at TIMESTAMPTZ NOT NULL,
		kg          NUMERIC(5,1) NOT NULL,
		source      TEXT NOT NULL DEFAULT 'manual',
		external_id TEXT,
		created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
	)`,
	`CREATE UNIQUE INDEX IF NOT EXISTS ux_weight_ext ON weight_entries (tg_user_id, source, external_id) WHERE external_id IS NOT NULL`,
	`CREATE INDEX IF NOT EXISTS idx_weight_user_at ON weight_entries (tg_user_id, measured_at)`,

	`CREATE TABLE IF NOT EXISTS daily_activity (
		tg_user_id  BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
		day         DATE NOT NULL,
		source      TEXT NOT NULL,
		steps       INT NOT NULL DEFAULT 0,
		active_kcal INT NOT NULL DEFAULT 0,
		updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
		PRIMARY KEY (tg_user_id, day, source)
	)`,

	`CREATE TABLE IF NOT EXISTS devices (
		installation_id TEXT PRIMARY KEY,
		tg_user_id      BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
		platform        TEXT NOT NULL,
		push_token      TEXT NOT NULL DEFAULT '',
		app_version     TEXT NOT NULL DEFAULT '',
		device_model    TEXT NOT NULL DEFAULT '',
		created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
		last_seen_at    TIMESTAMPTZ NOT NULL DEFAULT NOW()
	)`,
	// RegisterDevice once took any length and any number of installations (from accounts nobody approved):
	// what is above today's bounds goes (MaxPushTokenLen; the newest ten installations of a user stay), so
	// the token index below fits a btree entry.
	`UPDATE devices SET push_token = '' WHERE length(push_token) > 512`,
	`DELETE FROM devices WHERE installation_id IN (
		SELECT installation_id FROM (
			SELECT installation_id, row_number() OVER (PARTITION BY tg_user_id ORDER BY last_seen_at DESC, installation_id DESC) AS n
			FROM devices) x
		WHERE n > 10)`,
	`CREATE INDEX IF NOT EXISTS idx_devices_push_token ON devices (push_token) WHERE push_token <> ''`,
	`CREATE INDEX IF NOT EXISTS idx_devices_user_seen ON devices (tg_user_id, last_seen_at DESC)`,

	`CREATE TABLE IF NOT EXISTS announcements (
		id         BIGSERIAL PRIMARY KEY,
		text       TEXT NOT NULL,
		created_by BIGINT,
		created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
	)`,

	// The server's own login (HZ_AUTH=local, docs/app/ADR-0002-selfhost-opensource.md, O3): one-time invites
	// and the device sessions they open. Only the sha256 of an invite code or a session token is stored. An
	// administrator by invite is marked on the login (accounts.admin), which a Telegram link carries along.
	`ALTER TABLE accounts ADD COLUMN IF NOT EXISTS admin BOOLEAN NOT NULL DEFAULT FALSE`,
	`CREATE TABLE IF NOT EXISTS invites (
		id              BIGSERIAL PRIMARY KEY,
		code_hash       BYTEA NOT NULL UNIQUE,
		display_name    TEXT NOT NULL DEFAULT '',
		admin           BOOLEAN NOT NULL DEFAULT FALSE,
		for_user_id     BIGINT REFERENCES users(tg_user_id) ON DELETE CASCADE,
		created_by      BIGINT REFERENCES users(tg_user_id) ON DELETE SET NULL,
		created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
		expires_at      TIMESTAMPTZ NOT NULL,
		used_at         TIMESTAMPTZ,
		used_by_user_id BIGINT REFERENCES users(tg_user_id) ON DELETE SET NULL,
		revoked_at      TIMESTAMPTZ
	)`,
	`CREATE INDEX IF NOT EXISTS idx_invites_created ON invites (created_at DESC, id DESC)`,
	`CREATE TABLE IF NOT EXISTS sessions (
		token_hash      BYTEA PRIMARY KEY,
		tg_user_id      BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
		installation_id TEXT NOT NULL DEFAULT '',
		device_name     TEXT NOT NULL DEFAULT '',
		platform        TEXT NOT NULL DEFAULT '',
		created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
		last_seen_at    TIMESTAMPTZ NOT NULL DEFAULT NOW(),
		revoked_at      TIMESTAMPTZ
	)`,
	`CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions (tg_user_id, created_at DESC)`,

	// The open door of HZ_AUTH=oidc (`foodbot open-signup`): one row at most.
	`CREATE TABLE IF NOT EXISTS open_signup (
		id         BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (id),
		slots      INT NOT NULL CHECK (slots > 0),
		used       INT NOT NULL DEFAULT 0 CHECK (used BETWEEN 0 AND slots),
		opened_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
		expires_at TIMESTAMPTZ NOT NULL
	)`,

	// The person's own water containers (docs/app/ADR-0005-water-containers.md): «Зелёная бутылка, 750 мл» with a
	// reference photo (an uploads key) and the features the AI recognises it by. Soft delete: water already logged
	// keeps the name. change_seq comes from a sequence of its own (the Health feed's hz_sync_seq never sees it).
	`CREATE SEQUENCE IF NOT EXISTS hz_container_seq`,
	`CREATE TABLE IF NOT EXISTS water_containers (
		id                  BIGSERIAL PRIMARY KEY,
		tg_user_id          BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
		client_container_id TEXT NOT NULL,
		name                TEXT NOT NULL,
		volume_ml           INT NOT NULL CHECK (volume_ml BETWEEN 30 AND 5000),
		kind                TEXT NOT NULL DEFAULT 'other',
		photo_key           TEXT,
		crop                JSONB,
		features            TEXT NOT NULL DEFAULT '',
		sort                INT NOT NULL DEFAULT 0,
		is_default          BOOLEAN NOT NULL DEFAULT FALSE,
		change_seq          BIGINT NOT NULL DEFAULT 0,
		created_at          TIMESTAMPTZ NOT NULL DEFAULT NOW(),
		updated_at          TIMESTAMPTZ NOT NULL DEFAULT NOW(),
		deleted_at          TIMESTAMPTZ,
		UNIQUE (tg_user_id, client_container_id)
	)`,
	`CREATE INDEX IF NOT EXISTS idx_containers_user ON water_containers (tg_user_id, sort, id) WHERE deleted_at IS NULL`,
	`CREATE UNIQUE INDEX IF NOT EXISTS ux_container_default ON water_containers (tg_user_id) WHERE is_default AND deleted_at IS NULL`,
	`CREATE OR REPLACE FUNCTION hz_container_bump() RETURNS trigger LANGUAGE plpgsql AS $$
	BEGIN
		NEW.change_seq := nextval('hz_container_seq');
		NEW.updated_at := NOW();
		RETURN NEW;
	END $$`,
	`DROP TRIGGER IF EXISTS hz_container_seq ON water_containers`,
	`CREATE TRIGGER hz_container_seq BEFORE INSERT OR UPDATE ON water_containers FOR EACH ROW EXECUTE FUNCTION hz_container_bump()`,
	// Water drunk from a container: the link (the entry shows the container's current name) and the share of it.
	`ALTER TABLE water_entries ADD COLUMN IF NOT EXISTS container_id BIGINT REFERENCES water_containers(id) ON DELETE SET NULL`,
	`ALTER TABLE water_entries ADD COLUMN IF NOT EXISTS fraction NUMERIC(5,3)`,
	// The water entries a confirmed draft wrote (a water-only draft, or a meal's water from a container). The
	// proposal's water itself is inside entry (domain.MealEntry.Water), so instant edits and their undo carry it.
	`ALTER TABLE meal_drafts ADD COLUMN IF NOT EXISTS water_ids JSONB NOT NULL DEFAULT '[]'::jsonb`,

	// People's reports about the app (docs/app/ADR-0006-feedback-and-tour.md §1): «Сообщить о проблеме» and
	// shake-to-report. The screenshot is an uploads row of the author (hint 'feedback'), so it goes with the
	// account like every photo. status_by has no foreign key: an administrator may delete their own account.
	`CREATE TABLE IF NOT EXISTS feedback (
		id                 BIGSERIAL PRIMARY KEY,
		tg_user_id         BIGINT NOT NULL REFERENCES users(tg_user_id) ON DELETE CASCADE,
		client_feedback_id TEXT NOT NULL,
		kind               TEXT NOT NULL DEFAULT 'other',
		source             TEXT NOT NULL DEFAULT '',
		text               TEXT NOT NULL,
		diagnostics        JSONB,
		screenshot_key     TEXT,
		screenshot_w       INT NOT NULL DEFAULT 0,
		screenshot_h       INT NOT NULL DEFAULT 0,
		status             TEXT NOT NULL DEFAULT 'new',
		status_at          TIMESTAMPTZ,
		status_by          BIGINT,
		created_at         TIMESTAMPTZ,
		received_at        TIMESTAMPTZ NOT NULL DEFAULT NOW(),
		UNIQUE (tg_user_id, client_feedback_id)
	)`,
	`CREATE INDEX IF NOT EXISTS idx_feedback_list ON feedback (id DESC)`,
	`CREATE INDEX IF NOT EXISTS idx_feedback_new ON feedback (id) WHERE status = 'new'`,
	`CREATE INDEX IF NOT EXISTS idx_feedback_user_day ON feedback (tg_user_id, received_at)`,
	`CREATE INDEX IF NOT EXISTS idx_feedback_screenshot ON feedback (screenshot_key) WHERE screenshot_key IS NOT NULL`,
}
