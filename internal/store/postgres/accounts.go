package postgres

import (
	"context"
	"errors"
	"fmt"
	"slices"
	"strings"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// App accounts (docs/app/ADR-0001-app.md, A6–A8): a Keycloak subject maps to exactly one diary user
// (users.tg_user_id); a user made in the app without Telegram has a negative id. Also here: the Telegram
// import keys, the merge of an app-only user into the Telegram user who handed out a key, and the deletion
// of a user with everything they own.

var (
	ErrAccountNotFound = errors.New("account not found")
	ErrLinkCodeUnknown = errors.New("link code unknown")
	ErrLinkCodeUsed    = errors.New("link code already used")
	ErrLinkCodeExpired = errors.New("link code expired")
	// ErrAccountLinked: the account is already linked to a Telegram user, or that Telegram user to another account.
	ErrAccountLinked = errors.New("already linked")
	// ErrTelegramBlocked: the administrator closed the access of the Telegram user behind the key.
	ErrTelegramBlocked = errors.New("the telegram user is blocked")
	// ErrLinkCodeTaken: a new key collided with a stored one (40 random bits: draw another).
	ErrLinkCodeTaken = errors.New("link code already exists")
	// ErrAccountMoved: the login a deletion was asked for now belongs to another diary user (a Telegram link
	// committed in between): nothing was deleted, the person has to ask again knowing what goes.
	ErrAccountMoved = errors.New("the account now belongs to another user")
)

// AccountRow is an account with the parts of its user that every API call needs.
type AccountRow struct {
	Sub         string
	Issuer      string
	UserID      int64
	Username    string // Keycloak preferred_username
	DisplayName string
	Email       string
	CreatedAt   time.Time
	LastSeenAt  time.Time // zero = never
	Access      domain.Access
	Timezone    string
	ConsentAt   time.Time // users.ai_consent_at; zero = no consent
	// ConsentProvider is who the consent was given for (users.ai_consent_provider; "" = not recorded): a
	// consent covers only that AI provider (ConsentCovers).
	ConsentProvider string
	// Admin: an administrator by invite (HZ_AUTH=local); the other administrators come from the roles of a
	// token or TELEGRAM_ADMIN_USERS.
	Admin bool
	// Locale is users.locale: the app's language of the person ("ru" | "en"; "" = never set, Russian).
	Locale string
}

// ConsentCovers reports whether an AI consent recorded for provider covers the provider the server runs on
// (current, GetServerInfo.ai_provider, as the consent screen named it): the same one, or either unknown — a
// consent from before providers were recorded (ReconcileAIConsent attributes those at the start), or a caller
// that does not say which provider it runs on.
func ConsentCovers(provider, current string) bool {
	return provider == "" || current == "" || provider == current
}

// accountColumns are the columns scanAccount reads, over accounts a JOIN users u.
const accountColumns = `a.sub, a.issuer, a.tg_user_id, a.username, a.display_name, a.email, a.created_at, a.last_seen_at,
	       COALESCE(u.access, 'pending'), u.timezone, u.ai_consent_at, COALESCE(u.ai_consent_provider, ''), a.admin,
	       u.locale`

const accountSelect = `
	SELECT ` + accountColumns + `
	FROM accounts a JOIN users u ON u.tg_user_id = a.tg_user_id`

func scanAccount(row pgx.Row, extra ...any) (AccountRow, error) {
	var a AccountRow
	var access string
	var lastSeen, consent *time.Time
	dest := append([]any{&a.Sub, &a.Issuer, &a.UserID, &a.Username, &a.DisplayName, &a.Email, &a.CreatedAt, &lastSeen,
		&access, &a.Timezone, &consent, &a.ConsentProvider, &a.Admin, &a.Locale}, extra...)
	err := row.Scan(dest...)
	if errors.Is(err, pgx.ErrNoRows) {
		return AccountRow{}, ErrAccountNotFound
	}
	if err != nil {
		return AccountRow{}, fmt.Errorf("scan account: %w", err)
	}
	a.Access = domain.Access(access)
	if lastSeen != nil {
		a.LastSeenAt = *lastSeen
	}
	if consent != nil {
		a.ConsentAt = *consent
	}
	return a, nil
}

// AccountBySub returns the account of a Keycloak subject, or ErrAccountNotFound.
func (s *Store) AccountBySub(ctx context.Context, sub string) (AccountRow, error) {
	return scanAccount(s.pool.QueryRow(ctx, accountSelect+` WHERE a.sub = $1`, sub))
}

// AccountByUserID returns the account of a diary user, or ErrAccountNotFound.
func (s *Store) AccountByUserID(ctx context.Context, userID int64) (AccountRow, error) {
	return scanAccount(s.pool.QueryRow(ctx, accountSelect+` WHERE a.tg_user_id = $1`, userID))
}

// NewAppAccount is the person on their first call after a Keycloak login.
type NewAppAccount struct {
	Sub         string
	Issuer      string
	Username    string
	DisplayName string
	Email       string
	Access      domain.Access
}

// CreateAppAccount makes an app-only user (tg_user_id = -nextval('app_user_seq')) and its account in one
// transaction. When the subject got an account meanwhile (two first calls at once), that one is returned
// and created is false. An account that would wait (Access pending) takes a place of the open door when there is
// one (OpenSignup) and is approved.
func (s *Store) CreateAppAccount(ctx context.Context, a NewAppAccount) (row AccountRow, created bool, err error) {
	if a.Sub == "" {
		return AccountRow{}, false, errors.New("create account: empty subject")
	}
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return AccountRow{}, false, fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after a successful commit

	var id int64
	if err := tx.QueryRow(ctx, `SELECT -nextval('app_user_seq')`).Scan(&id); err != nil {
		return AccountRow{}, false, fmt.Errorf("next app user id: %w", err)
	}
	if _, err := tx.Exec(ctx, `INSERT INTO users (tg_user_id, first_name, access) VALUES ($1, NULLIF($2, ''), $3)`,
		id, a.DisplayName, string(a.Access)); err != nil {
		return AccountRow{}, false, fmt.Errorf("insert app user: %w", err)
	}
	tag, err := tx.Exec(ctx, `
		INSERT INTO accounts (sub, issuer, tg_user_id, username, display_name, email, last_seen_at)
		VALUES ($1, $2, $3, $4, $5, $6, NOW())
		ON CONFLICT (sub) DO NOTHING`,
		a.Sub, a.Issuer, id, a.Username, a.DisplayName, a.Email)
	if err != nil {
		return AccountRow{}, false, fmt.Errorf("insert account: %w", err)
	}
	if tag.RowsAffected() == 0 {
		_ = tx.Rollback(ctx) // the users row goes with it; the sequence keeps its gap
		row, err := s.AccountBySub(ctx, a.Sub)
		return row, false, err
	}
	// After the account's own insert: a second first call of the same subject never takes a place.
	if a.Access == domain.AccessPending {
		open, err := takeOpenSlot(ctx, tx)
		if err != nil {
			return AccountRow{}, false, err
		}
		if open {
			if _, err := tx.Exec(ctx, `UPDATE users SET access = $2 WHERE tg_user_id = $1`, id, string(domain.AccessApproved)); err != nil {
				return AccountRow{}, false, fmt.Errorf("approve an open place: %w", err)
			}
		}
	}
	if err := tx.Commit(ctx); err != nil {
		return AccountRow{}, false, fmt.Errorf("commit account: %w", err)
	}
	row, err = s.AccountBySub(ctx, a.Sub)
	return row, err == nil, err
}

// EnsureDevAccount is the user of a server without login (HZ_AUTH=off): created approved and with the AI
// consent on first use, left as it is afterwards. An id that already has an account keeps it.
func (s *Store) EnsureDevAccount(ctx context.Context, userID int64) (AccountRow, error) {
	if userID == 0 {
		return AccountRow{}, errors.New("dev account: zero user id")
	}
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return AccountRow{}, fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after a successful commit
	if _, err := tx.Exec(ctx, `
		INSERT INTO users (tg_user_id, first_name, access, ai_consent_at) VALUES ($1, 'Разработчик', 'approved', NOW())
		ON CONFLICT (tg_user_id) DO NOTHING`, userID); err != nil {
		return AccountRow{}, fmt.Errorf("dev user: %w", err)
	}
	if _, err := tx.Exec(ctx, `
		INSERT INTO accounts (sub, issuer, tg_user_id, username, display_name, last_seen_at)
		VALUES ($2, 'dev', $1, 'dev', 'Разработчик', NOW())
		ON CONFLICT DO NOTHING`, userID, fmt.Sprintf("dev:%d", userID)); err != nil {
		return AccountRow{}, fmt.Errorf("dev account: %w", err)
	}
	if err := tx.Commit(ctx); err != nil {
		return AccountRow{}, fmt.Errorf("commit dev account: %w", err)
	}
	return s.AccountByUserID(ctx, userID)
}

// TouchAccount records that the account was seen now and refreshes what Keycloak owns (username, e-mail).
func (s *Store) TouchAccount(ctx context.Context, sub, username, email string) error {
	if _, err := s.pool.Exec(ctx, `UPDATE accounts SET last_seen_at = NOW(), username = $2, email = $3 WHERE sub = $1`,
		sub, username, email); err != nil {
		return fmt.Errorf("touch account: %w", err)
	}
	return nil
}

// SetAccountDisplayName renames the account. An app-only user is also renamed in users (what the
// administrator sees in /users); a Telegram user's own name stays Telegram's.
func (s *Store) SetAccountDisplayName(ctx context.Context, userID int64, name string) error {
	tag, err := s.pool.Exec(ctx, `UPDATE accounts SET display_name = $2 WHERE tg_user_id = $1`, userID, name)
	if err != nil {
		return fmt.Errorf("set display name: %w", err)
	}
	if tag.RowsAffected() == 0 {
		return ErrAccountNotFound
	}
	if userID < 0 {
		if _, err := s.pool.Exec(ctx, `UPDATE users SET first_name = $2 WHERE tg_user_id = $1`, userID, name); err != nil {
			return fmt.Errorf("set app user name: %w", err)
		}
	}
	return nil
}

// MeRow is everything AccountService shows about the signed-in person.
type MeRow struct {
	AccountRow
	TelegramUsername string    // users.username of a Telegram user ("" for app-only users)
	UserCreatedAt    time.Time // when the diary started (the Telegram user's first contact, or the account)
	ProfileSet       bool
	TargetsSet       bool
	OpenDrafts       int // drafts that wait for the person: ready, needs_answer, failed
	AutoConfirmHours int
}

// MeView reads the account of a diary user with its profile flags and the open drafts.
func (s *Store) MeView(ctx context.Context, userID int64) (MeRow, error) {
	var m MeRow
	var access string
	var lastSeen, consent *time.Time
	err := s.pool.QueryRow(ctx, `
		SELECT a.sub, a.issuer, a.tg_user_id, a.username, a.display_name, a.email, a.created_at, a.last_seen_at,
		       COALESCE(u.access, 'pending'), u.timezone, u.ai_consent_at, COALESCE(u.ai_consent_provider, ''), a.admin,
		       CASE WHEN u.tg_user_id > 0 THEN COALESCE(u.username, '') ELSE '' END,
		       u.created_at,
		       `+profileSetSQL("u")+`,
		       u.daily_kcal > 0,
		       (SELECT COUNT(*) FROM meal_drafts d
		        WHERE d.tg_user_id = u.tg_user_id AND d.status IN ('ready', 'needs_answer', 'failed')),
		       u.auto_confirm_hours, u.locale
		FROM accounts a JOIN users u ON u.tg_user_id = a.tg_user_id
		WHERE a.tg_user_id = $1`, userID).Scan(
		&m.Sub, &m.Issuer, &m.UserID, &m.Username, &m.DisplayName, &m.Email, &m.CreatedAt, &lastSeen,
		&access, &m.Timezone, &consent, &m.ConsentProvider, &m.Admin, &m.TelegramUsername, &m.UserCreatedAt, &m.ProfileSet, &m.TargetsSet,
		&m.OpenDrafts, &m.AutoConfirmHours, &m.Locale)
	if errors.Is(err, pgx.ErrNoRows) {
		return MeRow{}, ErrAccountNotFound
	}
	if err != nil {
		return MeRow{}, fmt.Errorf("me view: %w", err)
	}
	m.Access = domain.Access(access)
	if lastSeen != nil {
		m.LastSeenAt = *lastSeen
	}
	if consent != nil {
		m.ConsentAt = *consent
	}
	return m, nil
}

// profileSetSQL is domain.Profile.IsSet as SQL over the users row alias.
func profileSetSQL(alias string) string {
	return fmt.Sprintf(`(COALESCE(%[1]s.height_cm, 0) > 0 AND COALESCE(%[1]s.weight_kg, 0) > 0 AND COALESCE(%[1]s.age, 0) > 0
		AND COALESCE(%[1]s.gender, '') <> '' AND COALESCE(%[1]s.goal, '') <> '')`, alias)
}

// mergeProfileSQL settles the merged user's profile and targets: the Telegram user's when set, else the
// app's; consent and the automatic mode come from the app, where they are given. $1 = from, $2 = into.
var mergeProfileSQL = func() string {
	takeProfile := fmt.Sprintf("NOT %s AND %s", profileSetSQL("i"), profileSetSQL("f"))
	takeTargets := "i.daily_kcal = 0 AND f.daily_kcal > 0"
	var set []string
	for _, c := range []string{"height_cm", "weight_kg", "age", "gender", "goal", "activity"} {
		set = append(set, fmt.Sprintf("%[1]s = CASE WHEN %[2]s THEN f.%[1]s ELSE i.%[1]s END", c, takeProfile))
	}
	for _, c := range []string{"daily_kcal", "daily_protein_g", "daily_fat_g", "daily_carbs_g"} {
		set = append(set, fmt.Sprintf("%[1]s = CASE WHEN %[2]s THEN f.%[1]s ELSE i.%[1]s END", c, takeTargets))
	}
	set = append(set,
		"ai_consent_at = COALESCE(i.ai_consent_at, f.ai_consent_at)",
		"ai_consent_provider = CASE WHEN i.ai_consent_at IS NOT NULL THEN i.ai_consent_provider ELSE f.ai_consent_provider END",
		"auto_confirm_hours = CASE WHEN i.auto_confirm_hours = 0 THEN f.auto_confirm_hours ELSE i.auto_confirm_hours END",
		"weight_from_health = i.weight_from_health OR f.weight_from_health",
	)
	return "UPDATE users i SET " + strings.Join(set, ",\n    ") +
		"\nFROM users f WHERE i.tg_user_id = $2 AND f.tg_user_id = $1"
}()

// --- Telegram import keys ---

// LinkCodeRow is one stored import key (only its hash is known).
type LinkCodeRow struct {
	TGUserID  int64
	ExpiresAt time.Time
	UsedAt    time.Time // zero = unused
	UsedBySub string
}

// InsertLinkCode stores a new import key of a Telegram user and keeps at most keepLive keys of that user
// alive (unused and unexpired): the oldest stop working. Keys that ended a day ago are cleaned up.
func (s *Store) InsertLinkCode(ctx context.Context, tgUserID int64, hash []byte, now, expiresAt time.Time, keepLive int) error {
	if keepLive < 1 {
		keepLive = 1
	}
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after a successful commit

	// One user's keys are made one at a time: the row lock makes the "at most keepLive" count exact.
	var one int
	if err := tx.QueryRow(ctx, `SELECT 1 FROM users WHERE tg_user_id = $1 FOR UPDATE`, tgUserID).Scan(&one); err != nil {
		if errors.Is(err, pgx.ErrNoRows) {
			return ErrUserNotFound
		}
		return fmt.Errorf("lock user: %w", err)
	}
	if _, err := tx.Exec(ctx, `INSERT INTO link_codes (code_hash, tg_user_id, expires_at, created_at) VALUES ($1, $2, $3, $4)`,
		hash, tgUserID, expiresAt, now); err != nil {
		var pgErr *pgconn.PgError
		if errors.As(err, &pgErr) && pgErr.Code == "23505" { // unique_violation
			return ErrLinkCodeTaken
		}
		return fmt.Errorf("insert link code: %w", err)
	}
	if _, err := tx.Exec(ctx, `
		DELETE FROM link_codes
		WHERE tg_user_id = $1 AND used_at IS NULL AND expires_at > $2
		  AND code_hash NOT IN (
		      SELECT code_hash FROM link_codes
		      WHERE tg_user_id = $1 AND used_at IS NULL AND expires_at > $2
		      ORDER BY created_at DESC, code_hash
		      LIMIT $3)`, tgUserID, now, keepLive); err != nil {
		return fmt.Errorf("trim link codes: %w", err)
	}
	if _, err := tx.Exec(ctx, `DELETE FROM link_codes WHERE tg_user_id = $1 AND expires_at < $2::timestamptz - INTERVAL '1 day'`,
		tgUserID, now); err != nil {
		return fmt.Errorf("prune link codes: %w", err)
	}
	if err := tx.Commit(ctx); err != nil {
		return fmt.Errorf("commit link code: %w", err)
	}
	return nil
}

// LinkCode looks a key up by its hash, or ErrLinkCodeUnknown.
func (s *Store) LinkCode(ctx context.Context, hash []byte) (LinkCodeRow, error) {
	var r LinkCodeRow
	var usedAt *time.Time
	var usedBy *string
	err := s.pool.QueryRow(ctx, `SELECT tg_user_id, expires_at, used_at, used_by_sub FROM link_codes WHERE code_hash = $1`, hash).
		Scan(&r.TGUserID, &r.ExpiresAt, &usedAt, &usedBy)
	if errors.Is(err, pgx.ErrNoRows) {
		return LinkCodeRow{}, ErrLinkCodeUnknown
	}
	if err != nil {
		return LinkCodeRow{}, fmt.Errorf("link code: %w", err)
	}
	if usedAt != nil {
		r.UsedAt = *usedAt
	}
	if usedBy != nil {
		r.UsedBySub = *usedBy
	}
	return r, nil
}

// MarkLinkCodeUsed closes a key that was presented by the account it already belongs to.
func (s *Store) MarkLinkCodeUsed(ctx context.Context, hash []byte, sub string, at time.Time) error {
	if _, err := s.pool.Exec(ctx, `UPDATE link_codes SET used_at = $3, used_by_sub = $2 WHERE code_hash = $1 AND used_at IS NULL`,
		hash, sub, at); err != nil {
		return fmt.Errorf("mark link code used: %w", err)
	}
	return nil
}

// linkAttemptLockClass is the first key of the per-subject advisory lock of ReserveLinkAttempt. The two-key
// form has a key space of its own, apart from migrate's single 64-bit key.
const linkAttemptLockClass = 74002

// ReserveLinkAttempt counts an import-key attempt of the subject BEFORE the key is judged, so the limit also
// holds for calls that arrive at the same time: under a per-subject lock it counts the attempts after since
// and, while there are fewer than limit, records this one at `at` (ok = true). At the limit nothing is
// recorded and ok is false. Only wrong keys are meant to count: the caller gives the attempt back with
// ReleaseLinkAttempt when the key was right. Attempts older than a day are forgotten.
func (s *Store) ReserveLinkAttempt(ctx context.Context, sub string, at, since time.Time, limit int) (bool, error) {
	if sub == "" {
		return false, errors.New("reserve link attempt: empty subject")
	}
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return false, fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after a successful commit

	if _, err := tx.Exec(ctx, `SELECT pg_advisory_xact_lock($1::int, hashtext($2::text))`, linkAttemptLockClass, sub); err != nil {
		return false, fmt.Errorf("lock link attempts: %w", err)
	}
	if _, err := tx.Exec(ctx, `DELETE FROM link_attempts WHERE sub = $1 AND at < $2::timestamptz - INTERVAL '1 day'`, sub, at); err != nil {
		return false, fmt.Errorf("prune link attempts: %w", err)
	}
	var n int
	if err := tx.QueryRow(ctx, `SELECT COUNT(*) FROM link_attempts WHERE sub = $1 AND at > $2`, sub, since).Scan(&n); err != nil {
		return false, fmt.Errorf("count link attempts: %w", err)
	}
	ok := n < limit
	if ok {
		if _, err := tx.Exec(ctx, `INSERT INTO link_attempts (sub, at) VALUES ($1, $2)`, sub, at); err != nil {
			return false, fmt.Errorf("record link attempt: %w", err)
		}
	}
	if err := tx.Commit(ctx); err != nil {
		return false, fmt.Errorf("commit link attempt: %w", err)
	}
	return ok, nil
}

// ReleaseLinkAttempt takes back one attempt that ReserveLinkAttempt recorded for the subject at `at`.
func (s *Store) ReleaseLinkAttempt(ctx context.Context, sub string, at time.Time) error {
	if _, err := s.pool.Exec(ctx, `
		DELETE FROM link_attempts
		WHERE ctid = (SELECT ctid FROM link_attempts WHERE sub = $1 AND at = $2 LIMIT 1)`, sub, at); err != nil {
		return fmt.Errorf("release link attempt: %w", err)
	}
	return nil
}

// DataCounts is what a user has in the diary, for the preview of a merge: every kind of row MergeUsers
// moves that a person would recognise as theirs.
type DataCounts struct {
	Meals       int
	Water       int // logged on its own (water that came with a meal belongs to the meal)
	Activities  int
	Receipts    int
	Weights     int       // weighings (by hand or from Apple Health / Health Connect)
	Photos      int       // photos uploaded by the app
	Drafts      int       // drafts not confirmed or rejected yet
	StepDays    int       // days of steps and active energy from a health store
	FirstMealAt time.Time // zero = no meals
}

// Empty reports whether there is nothing a person would miss.
func (c DataCounts) Empty() bool {
	return c.Meals == 0 && c.Water == 0 && c.Activities == 0 && c.Receipts == 0 &&
		c.Weights == 0 && c.Photos == 0 && c.Drafts == 0 && c.StepDays == 0
}

func (s *Store) UserDataCounts(ctx context.Context, userID int64) (DataCounts, error) {
	var c DataCounts
	var first *time.Time
	err := s.pool.QueryRow(ctx, `
		SELECT (SELECT COUNT(*) FROM meal_entries WHERE tg_user_id = $1),
		       (SELECT COUNT(*) FROM water_entries WHERE tg_user_id = $1 AND meal_id IS NULL),
		       (SELECT COUNT(*) FROM activity_entries WHERE tg_user_id = $1),
		       (SELECT COUNT(*) FROM receipts WHERE tg_user_id = $1),
		       (SELECT COUNT(*) FROM weight_entries WHERE tg_user_id = $1),
		       (SELECT COUNT(*) FROM uploads WHERE tg_user_id = $1 AND hint <> 'feedback'),
		       (SELECT COUNT(*) FROM meal_drafts WHERE tg_user_id = $1 AND status NOT IN ('confirmed', 'rejected')),
		       (SELECT COUNT(*) FROM daily_activity WHERE tg_user_id = $1),
		       (SELECT MIN(eaten_at) FROM meal_entries WHERE tg_user_id = $1)`, userID).
		Scan(&c.Meals, &c.Water, &c.Activities, &c.Receipts, &c.Weights, &c.Photos, &c.Drafts, &c.StepDays, &first)
	if err != nil {
		return DataCounts{}, fmt.Errorf("user data counts: %w", err)
	}
	if first != nil {
		c.FirstMealAt = *first
	}
	return c, nil
}

// --- merge (ADR-0001, «Слияние») ---

// MergeParams: the app-only user From (< 0) goes into the Telegram user Into (> 0), whose import key
// CodeHash the account Sub presented at Now.
type MergeParams struct {
	From, Into int64
	Sub        string
	CodeHash   []byte
	Now        time.Time
}

// mergedTables are the tables with a tg_user_id column that MergeUsers and DeleteUserData handle by name.
// A table added to the schema later is still moved (merge) and deleted (deletion) by a generic statement;
// TestOwnerTablesKnown fails until it is listed here and its special cases are thought through.
var mergedTables = []string{
	"users", "accounts", "link_codes", "uploads", "meal_drafts", "meal_entries", "water_entries",
	"activity_entries", "receipts", "receipt_items", "receipt_messages", "meal_bot_messages",
	"summary_bot_messages", "day_adjustments", "weight_entries", "daily_activity", "devices", "sync_tombstones",
	"sessions", "meal_draft_groups", "water_containers", "feedback",
}

// ownerTables lists every table of the current schema with a tg_user_id column.
func ownerTables(ctx context.Context, q interface {
	Query(context.Context, string, ...any) (pgx.Rows, error)
}) ([]string, error) {
	rows, err := q.Query(ctx, `
		SELECT c.table_name FROM information_schema.columns c
		JOIN information_schema.tables t ON t.table_schema = c.table_schema AND t.table_name = c.table_name
		WHERE c.table_schema = current_schema() AND c.column_name = 'tg_user_id' AND t.table_type = 'BASE TABLE'
		ORDER BY c.table_name`)
	if err != nil {
		return nil, fmt.Errorf("owner tables: %w", err)
	}
	return pgx.CollectRows(rows, pgx.RowTo[string])
}

// MergeUsers moves everything of the app-only user into the Telegram user in one transaction, exactly as the
// ADR says: every table follows (also those without a foreign key), receipts that duplicate one of the
// Telegram user's (same non-zero total within two minutes) and collisions of (source, external_id) are
// dropped on the app side, the app side's day adjustments are discarded, moved workouts are credited anew
// (credited_kcal = 0), the Telegram user's profile and targets win when set, the account points at the
// Telegram user, the app-only user is deleted and the key is marked used. Photos are not moved: keys are
// opaque, and the moved uploads rows keep the photos readable.
//
// Every precondition is checked again under row locks: ErrLinkCodeUnknown, ErrLinkCodeUsed,
// ErrLinkCodeExpired, ErrAccountNotFound, ErrAccountLinked, ErrTelegramBlocked or ErrUserNotFound when the
// state changed since the caller looked.
func (s *Store) MergeUsers(ctx context.Context, p MergeParams) error {
	if p.From >= 0 || p.Into <= 0 {
		return fmt.Errorf("merge: from must be an app-only user (< 0) and into a Telegram user (> 0), got %d → %d", p.From, p.Into)
	}
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after a successful commit

	if err := lockMerge(ctx, tx, p); err != nil {
		return err
	}
	from, into := p.From, p.Into
	exec := func(what, sql string, args ...any) error {
		if _, err := tx.Exec(ctx, sql, args...); err != nil {
			return fmt.Errorf("merge %s: %w", what, err)
		}
		return nil
	}

	// Receipts: the app's copy of a receipt the Telegram user already has goes; drafts that pointed at it
	// point at the Telegram user's copy.
	rows, err := tx.Query(ctx, `
		SELECT DISTINCT ON (f.id) f.id, i.id
		FROM receipts f
		JOIN receipts i ON i.tg_user_id = $2 AND i.total = f.total
		 AND i.purchased_at BETWEEN f.purchased_at - $3::interval AND f.purchased_at + $3::interval
		WHERE f.tg_user_id = $1 AND f.total > 0
		ORDER BY f.id, abs(extract(epoch FROM i.purchased_at - f.purchased_at)), i.id`, from, into, dedupWindow)
	if err != nil {
		return fmt.Errorf("merge find duplicate receipts: %w", err)
	}
	var dupFrom, dupInto []int64
	for rows.Next() {
		var f, i int64
		if err := rows.Scan(&f, &i); err != nil {
			rows.Close()
			return fmt.Errorf("merge scan duplicate receipt: %w", err)
		}
		dupFrom, dupInto = append(dupFrom, f), append(dupInto, i)
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return fmt.Errorf("merge duplicate receipts: %w", err)
	}
	steps := []struct {
		what string
		sql  string
		args []any
	}{
		{"repoint drafts of duplicate receipts", `
			UPDATE meal_drafts d SET receipt_id = p.into_id
			FROM unnest($1::bigint[], $2::bigint[]) AS p(from_id, into_id) WHERE d.receipt_id = p.from_id`,
			[]any{dupFrom, dupInto}},
		{"drop duplicate receipts", `DELETE FROM receipts WHERE id = ANY($1::bigint[])`, []any{dupFrom}},
		{"receipts", `UPDATE receipts SET tg_user_id = $2 WHERE tg_user_id = $1`, []any{from, into}},
		{"receipt items", `UPDATE receipt_items SET tg_user_id = $2 WHERE tg_user_id = $1`, []any{from, into}},
		{"receipt messages", `UPDATE receipt_messages SET tg_user_id = $2 WHERE tg_user_id = $1`, []any{from, into}},

		// Records synced from a health store: the Telegram user's copy wins a (source, external_id) collision.
		{"water collisions", `
			DELETE FROM water_entries f USING water_entries i
			WHERE f.tg_user_id = $1 AND i.tg_user_id = $2 AND f.external_id IS NOT NULL
			  AND i.source = f.source AND i.external_id = f.external_id`, []any{from, into}},
		{"activity collisions", `
			DELETE FROM activity_entries f USING activity_entries i
			WHERE f.tg_user_id = $1 AND i.tg_user_id = $2 AND f.external_id IS NOT NULL
			  AND i.source = f.source AND i.external_id = f.external_id`, []any{from, into}},
		{"weight collisions", `
			DELETE FROM weight_entries f USING weight_entries i
			WHERE f.tg_user_id = $1 AND i.tg_user_id = $2 AND f.external_id IS NOT NULL
			  AND i.source = f.source AND i.external_id = f.external_id`, []any{from, into}},
		{"meals", `UPDATE meal_entries SET tg_user_id = $2 WHERE tg_user_id = $1`, []any{from, into}},
		{"water", `UPDATE water_entries SET tg_user_id = $2 WHERE tg_user_id = $1`, []any{from, into}},
		// The app side's bank goes (two forward schedules do not merge), so its workouts paid nothing yet:
		// CreditPendingActivity credits the recent ones against the Telegram user's debt.
		{"activities", `UPDATE activity_entries SET tg_user_id = $2, credited_kcal = 0 WHERE tg_user_id = $1`, []any{from, into}},
		{"weights", `UPDATE weight_entries SET tg_user_id = $2 WHERE tg_user_id = $1`, []any{from, into}},
		{"day adjustments", `DELETE FROM day_adjustments WHERE tg_user_id = $1`, []any{from}},
		{"meal messages", `UPDATE meal_bot_messages SET tg_user_id = $2 WHERE tg_user_id = $1`, []any{from, into}},
		{"summary messages", `UPDATE summary_bot_messages SET tg_user_id = $2 WHERE tg_user_id = $1`, []any{from, into}},

		// App-side rows with their own idempotency keys.
		{"upload collisions", `
			DELETE FROM uploads f USING uploads i
			WHERE f.tg_user_id = $1 AND i.tg_user_id = $2 AND i.client_photo_id = f.client_photo_id`, []any{from, into}},
		{"uploads", `UPDATE uploads SET tg_user_id = $2 WHERE tg_user_id = $1`, []any{from, into}},
		// Water containers (ADR-0005): one default per person (the Telegram side's wins when both have one), and
		// the app's ids are UUIDs, a collision only by accident: the moved one is renamed. They go after the
		// Telegram side's in the order.
		{"container default collisions", `
			UPDATE water_containers SET is_default = FALSE
			WHERE tg_user_id = $1 AND is_default AND EXISTS (
				SELECT 1 FROM water_containers i WHERE i.tg_user_id = $2 AND i.is_default AND i.deleted_at IS NULL)`, []any{from, into}},
		{"container id collisions", `
			UPDATE water_containers f SET client_container_id = f.client_container_id || '-moved' FROM water_containers i
			WHERE f.tg_user_id = $1 AND i.tg_user_id = $2 AND i.client_container_id = f.client_container_id`, []any{from, into}},
		{"containers", `
			UPDATE water_containers SET tg_user_id = $2,
				sort = sort + COALESCE((SELECT MAX(sort) + 1 FROM water_containers WHERE tg_user_id = $2), 0)
			WHERE tg_user_id = $1`, []any{from, into}},
		// Reports (ADR-0006): the app's ids are UUIDs, a collision only by accident: the moved one is renamed. An
		// administrator's own merged account keeps the reports they marked.
		{"feedback id collisions", `
			UPDATE feedback f SET client_feedback_id = f.client_feedback_id || '-moved' FROM feedback i
			WHERE f.tg_user_id = $1 AND i.tg_user_id = $2 AND i.client_feedback_id = f.client_feedback_id`, []any{from, into}},
		{"feedback", `UPDATE feedback SET tg_user_id = $2 WHERE tg_user_id = $1`, []any{from, into}},
		{"feedback statuses", `UPDATE feedback SET status_by = $2 WHERE status_by = $1`, []any{from, into}},
		{"draft group collisions", `
			UPDATE meal_drafts f SET client_group_id = NULL FROM meal_drafts i
			WHERE f.tg_user_id = $1 AND i.tg_user_id = $2 AND i.client_group_id = f.client_group_id`, []any{from, into}},
		{"drafts", `UPDATE meal_drafts SET tg_user_id = $2, updated_at = NOW() WHERE tg_user_id = $1`, []any{from, into}},
		// Groups of photos that joined another draft (ADR-0004): an id both sides used stays the Telegram side's.
		{"draft alias collisions", `
			DELETE FROM meal_draft_groups f USING meal_draft_groups i
			WHERE f.tg_user_id = $1 AND i.tg_user_id = $2 AND i.client_group_id = f.client_group_id`, []any{from, into}},
		{"draft aliases", `UPDATE meal_draft_groups SET tg_user_id = $2 WHERE tg_user_id = $1`, []any{from, into}},
		// Steps and active energy of a day: the newer report wins.
		{"daily activity (older on the telegram side)", `
			DELETE FROM daily_activity i USING daily_activity f
			WHERE i.tg_user_id = $2 AND f.tg_user_id = $1 AND i.day = f.day AND i.source = f.source
			  AND f.updated_at > i.updated_at`, []any{from, into}},
		{"daily activity (older on the app side)", `
			DELETE FROM daily_activity f USING daily_activity i
			WHERE f.tg_user_id = $1 AND i.tg_user_id = $2 AND i.day = f.day AND i.source = f.source`, []any{from, into}},
		{"daily activity", `UPDATE daily_activity SET tg_user_id = $2 WHERE tg_user_id = $1`, []any{from, into}},
		{"devices", `UPDATE devices SET tg_user_id = $2 WHERE tg_user_id = $1`, []any{from, into}},
		{"link codes", `DELETE FROM link_codes WHERE tg_user_id = $1`, []any{from}},
		// The login's device sessions (HZ_AUTH=local) and invites follow the login.
		{"sessions", `UPDATE sessions SET tg_user_id = $2 WHERE tg_user_id = $1`, []any{from, into}},
		{"invites for the user", `UPDATE invites SET for_user_id = $2 WHERE for_user_id = $1`, []any{from, into}},
		{"invites used by the user", `UPDATE invites SET used_by_user_id = $2 WHERE used_by_user_id = $1`, []any{from, into}},
		{"invites made by the user", `UPDATE invites SET created_by = $2 WHERE created_by = $1`, []any{from, into}},

		// Profile and targets: the Telegram user's when set, else the app's; consent and the automatic
		// mode come from the app, where they are given.
		{"profile", mergeProfileSQL, []any{from, into}},
		{"account", `UPDATE accounts SET tg_user_id = $2 WHERE sub = $3 AND tg_user_id = $1`, []any{from, into, p.Sub}},
	}
	for _, st := range steps {
		if err := exec(st.what, st.sql, st.args...); err != nil {
			return err
		}
	}

	// A table the schema gained after this code was written: its rows follow the user too.
	tables, err := ownerTables(ctx, tx)
	if err != nil {
		return err
	}
	for _, t := range tables {
		if slices.Contains(mergedTables, t) {
			continue
		}
		if err := exec("table "+t, `UPDATE `+pgx.Identifier{t}.Sanitize()+` SET tg_user_id = $2 WHERE tg_user_id = $1`, from, into); err != nil {
			return err
		}
	}

	// Tombstones last: the deletes above wrote some for the app-only user.
	if err := exec("tombstones", `UPDATE sync_tombstones SET tg_user_id = $2 WHERE tg_user_id = $1`, from, into); err != nil {
		return err
	}
	if err := exec("app user", `DELETE FROM users WHERE tg_user_id = $1`, from); err != nil {
		return err
	}
	if err := exec("key", `UPDATE link_codes SET used_at = $2, used_by_sub = $3 WHERE code_hash = $1`, p.CodeHash, p.Now, p.Sub); err != nil {
		return err
	}
	if err := tx.Commit(ctx); err != nil {
		return fmt.Errorf("commit merge: %w", err)
	}
	return nil
}

// lockMerge takes the locks of a merge and checks its preconditions under them. Users rows first, like
// InsertLinkCode, so the two never wait for each other in opposite order.
func lockMerge(ctx context.Context, tx pgx.Tx, p MergeParams) error {
	rows, err := tx.Query(ctx, `SELECT tg_user_id, COALESCE(access, 'pending') FROM users WHERE tg_user_id = ANY($1::bigint[])
		ORDER BY tg_user_id FOR UPDATE`, []int64{p.From, p.Into})
	if err != nil {
		return fmt.Errorf("lock users: %w", err)
	}
	access := map[int64]string{}
	for rows.Next() {
		var id int64
		var a string
		if err := rows.Scan(&id, &a); err != nil {
			rows.Close()
			return fmt.Errorf("scan user: %w", err)
		}
		access[id] = a
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return fmt.Errorf("lock users: %w", err)
	}

	var codeUser int64
	var usedAt *time.Time
	var expiresAt time.Time
	err = tx.QueryRow(ctx, `SELECT tg_user_id, used_at, expires_at FROM link_codes WHERE code_hash = $1 FOR UPDATE`, p.CodeHash).
		Scan(&codeUser, &usedAt, &expiresAt)
	switch {
	case errors.Is(err, pgx.ErrNoRows):
		return ErrLinkCodeUnknown
	case err != nil:
		return fmt.Errorf("lock link code: %w", err)
	case codeUser != p.Into:
		return ErrLinkCodeUnknown
	case usedAt != nil:
		return ErrLinkCodeUsed
	case !expiresAt.After(p.Now):
		return ErrLinkCodeExpired
	}

	var accountUser int64
	err = tx.QueryRow(ctx, `SELECT tg_user_id FROM accounts WHERE sub = $1 FOR UPDATE`, p.Sub).Scan(&accountUser)
	switch {
	case errors.Is(err, pgx.ErrNoRows):
		return ErrAccountNotFound
	case err != nil:
		return fmt.Errorf("lock account: %w", err)
	case accountUser != p.From:
		return ErrAccountLinked
	}

	if _, ok := access[p.From]; !ok {
		return ErrUserNotFound
	}
	a, ok := access[p.Into]
	if !ok {
		return ErrUserNotFound
	}
	if domain.Access(a) == domain.AccessBlocked {
		return ErrTelegramBlocked
	}
	var linked bool
	if err := tx.QueryRow(ctx, `SELECT EXISTS (SELECT 1 FROM accounts WHERE tg_user_id = $1)`, p.Into).Scan(&linked); err != nil {
		return fmt.Errorf("check telegram account: %w", err)
	}
	if linked {
		return ErrAccountLinked
	}
	return nil
}

// --- deletion ---

// DeletedAccountName is what the bare record of a deleted blocked account is called (DeleteAccountData):
// the administrator sees it so in /users and in the app's list, the person on the app's blocked screen.
const DeletedAccountName = "Удалённый аккаунт"

// AccountDeletion is what DeleteAccountData did.
type AccountDeletion struct {
	// Keys are the photo keys no remaining row refers to: remove them from storage.
	Keys []string
	// KeptBlock: the user was blocked, so a bare record of the block stays (see DeleteAccountData).
	KeptBlock bool
}

// DeleteUserData deletes the user and everything they own in one transaction — every table, also those
// without a foreign key (day_adjustments, water_entries, receipt_items, …) — and returns the photo keys of
// their uploads, meals, receipts and drafts that no remaining row refers to, to be removed from storage
// once the transaction is committed. A linked Telegram user's diary goes with the account. Nothing of the
// user remains, a block included: what a person's own deletion runs is DeleteAccountData.
func (s *Store) DeleteUserData(ctx context.Context, userID int64) ([]string, error) {
	d, err := s.deleteUser(ctx, userID, false, "")
	return d.Keys, err
}

// DeleteAccountData is the deletion a person asks for (AccountService.DeleteAccount): DeleteUserData, except
// that a blocked user keeps a bare record of the block — the user id with access 'blocked' and every other
// column at its default, and the account's Keycloak subject and issuer, named DeletedAccountName, without
// username or e-mail. Otherwise deleting the account and signing in again would lift the administrator's
// block. The diary, photos, names and e-mail go as for everyone.
//
// sub is the login that asked: the deletion goes ahead only while the login still belongs to userID. When a
// Telegram link moved it to another user in between (the merge holds the user's row while the deletion
// waits for it), nothing is deleted and the answer is ErrAccountMoved; ErrUserNotFound means the user and
// the login are both gone already (a repeat after a lost answer).
func (s *Store) DeleteAccountData(ctx context.Context, userID int64, sub string) (AccountDeletion, error) {
	return s.deleteUser(ctx, userID, true, sub)
}

func (s *Store) deleteUser(ctx context.Context, userID int64, keepBlock bool, sub string) (AccountDeletion, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return AccountDeletion{}, fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after a successful commit

	// The users row first, as MergeUsers locks it, then the login: the two never wait for each other in
	// opposite order.
	var access string
	if err := tx.QueryRow(ctx, `SELECT COALESCE(access, 'pending') FROM users WHERE tg_user_id = $1 FOR UPDATE`, userID).Scan(&access); err != nil {
		if errors.Is(err, pgx.ErrNoRows) {
			if sub != "" {
				var now int64
				switch err := tx.QueryRow(ctx, `SELECT tg_user_id FROM accounts WHERE sub = $1`, sub).Scan(&now); {
				case err == nil && now != userID:
					return AccountDeletion{}, ErrAccountMoved
				case err != nil && !errors.Is(err, pgx.ErrNoRows):
					return AccountDeletion{}, fmt.Errorf("read account: %w", err)
				}
			}
			return AccountDeletion{}, ErrUserNotFound
		}
		return AccountDeletion{}, fmt.Errorf("lock user: %w", err)
	}
	if sub != "" {
		var owner int64
		switch err := tx.QueryRow(ctx, `SELECT tg_user_id FROM accounts WHERE sub = $1 FOR UPDATE`, sub).Scan(&owner); {
		case err == nil && owner != userID:
			return AccountDeletion{}, ErrAccountMoved
		case err != nil && !errors.Is(err, pgx.ErrNoRows):
			return AccountDeletion{}, fmt.Errorf("lock account: %w", err)
		}
	}
	keep := keepBlock && domain.Access(access) == domain.AccessBlocked
	type login struct{ sub, issuer string }
	var logins []login
	if keep {
		rows, err := tx.Query(ctx, `SELECT sub, issuer FROM accounts WHERE tg_user_id = $1`, userID)
		if err != nil {
			return AccountDeletion{}, fmt.Errorf("read account: %w", err)
		}
		for rows.Next() {
			var l login
			if err := rows.Scan(&l.sub, &l.issuer); err != nil {
				rows.Close()
				return AccountDeletion{}, fmt.Errorf("scan account: %w", err)
			}
			logins = append(logins, l)
		}
		rows.Close()
		if err := rows.Err(); err != nil {
			return AccountDeletion{}, fmt.Errorf("read account: %w", err)
		}
	}

	rows, err := tx.Query(ctx, `
		SELECT DISTINCT k FROM (
		    SELECT object_key AS k FROM uploads WHERE tg_user_id = $1
		    UNION ALL SELECT jsonb_array_elements_text(image_keys) FROM meal_entries
		        WHERE tg_user_id = $1 AND jsonb_typeof(image_keys) = 'array'
		    UNION ALL SELECT jsonb_array_elements_text(image_keys) FROM receipts
		        WHERE tg_user_id = $1 AND jsonb_typeof(image_keys) = 'array'
		    UNION ALL SELECT jsonb_array_elements_text(image_keys) FROM meal_drafts
		        WHERE tg_user_id = $1 AND jsonb_typeof(image_keys) = 'array'
		    UNION ALL SELECT jsonb_array_elements_text(t.image_keys) FROM meal_threads t
		        JOIN meal_entries m ON m.id = t.meal_id
		        WHERE m.tg_user_id = $1 AND jsonb_typeof(t.image_keys) = 'array'
		) x WHERE k <> ''`, userID)
	if err != nil {
		return AccountDeletion{}, fmt.Errorf("collect photo keys: %w", err)
	}
	keys, err := pgx.CollectRows(rows, pgx.RowTo[string])
	if err != nil {
		return AccountDeletion{}, fmt.Errorf("collect photo keys: %w", err)
	}

	steps := []struct{ what, sql string }{
		{"draft aliases", `DELETE FROM meal_draft_groups WHERE tg_user_id = $1`},
		{"drafts", `DELETE FROM meal_drafts WHERE tg_user_id = $1`},
		{"feedback", `DELETE FROM feedback WHERE tg_user_id = $1`},
		{"uploads", `DELETE FROM uploads WHERE tg_user_id = $1`},
		{"meal messages", `DELETE FROM meal_bot_messages WHERE tg_user_id = $1`},
		{"summary messages", `DELETE FROM summary_bot_messages WHERE tg_user_id = $1`},
		{"receipt messages", `DELETE FROM receipt_messages WHERE tg_user_id = $1`},
		{"water", `DELETE FROM water_entries WHERE tg_user_id = $1`},
		{"water containers", `DELETE FROM water_containers WHERE tg_user_id = $1`},
		{"meals", `DELETE FROM meal_entries WHERE tg_user_id = $1`},
		{"receipt items", `DELETE FROM receipt_items WHERE tg_user_id = $1`},
		{"receipts", `DELETE FROM receipts WHERE tg_user_id = $1`},
		{"activities", `DELETE FROM activity_entries WHERE tg_user_id = $1`},
		{"day adjustments", `DELETE FROM day_adjustments WHERE tg_user_id = $1`},
		{"weights", `DELETE FROM weight_entries WHERE tg_user_id = $1`},
		{"daily activity", `DELETE FROM daily_activity WHERE tg_user_id = $1`},
		{"devices", `DELETE FROM devices WHERE tg_user_id = $1`},
		{"link codes", `DELETE FROM link_codes WHERE tg_user_id = $1`},
		{"link attempts", `DELETE FROM link_attempts WHERE sub IN (SELECT sub FROM accounts WHERE tg_user_id = $1)`},
		// HZ_AUTH=local: every device session ends, and the invites that are the person's go — those for
		// them, the one they joined with (it holds their name) and those they made that nobody used yet.
		// Invites they made that others joined with stay, without their author.
		{"sessions", `DELETE FROM sessions WHERE tg_user_id = $1`},
		{"invites", `DELETE FROM invites WHERE for_user_id = $1 OR used_by_user_id = $1 OR (created_by = $1 AND used_at IS NULL)`},
		{"invite authorship", `UPDATE invites SET created_by = NULL WHERE created_by = $1`},
		{"account", `DELETE FROM accounts WHERE tg_user_id = $1`},
		{"announcement authorship", `UPDATE announcements SET created_by = NULL WHERE created_by = $1`},
	}
	for _, st := range steps {
		if _, err := tx.Exec(ctx, st.sql, userID); err != nil {
			return AccountDeletion{}, fmt.Errorf("delete %s: %w", st.what, err)
		}
	}
	tables, err := ownerTables(ctx, tx)
	if err != nil {
		return AccountDeletion{}, err
	}
	for _, t := range tables {
		if slices.Contains(mergedTables, t) {
			continue
		}
		if _, err := tx.Exec(ctx, `DELETE FROM `+pgx.Identifier{t}.Sanitize()+` WHERE tg_user_id = $1`, userID); err != nil {
			return AccountDeletion{}, fmt.Errorf("delete table %s: %w", t, err)
		}
	}
	// Tombstones last: deleting the meals and water just wrote some.
	if _, err := tx.Exec(ctx, `DELETE FROM sync_tombstones WHERE tg_user_id = $1`, userID); err != nil {
		return AccountDeletion{}, fmt.Errorf("delete tombstones: %w", err)
	}
	if _, err := tx.Exec(ctx, `DELETE FROM users WHERE tg_user_id = $1`, userID); err != nil {
		return AccountDeletion{}, fmt.Errorf("delete user: %w", err)
	}
	if keep {
		// The record of the block, made afresh so that no column of the old row survives.
		if _, err := tx.Exec(ctx, `INSERT INTO users (tg_user_id, first_name, access) VALUES ($1, $2, $3)`,
			userID, DeletedAccountName, string(domain.AccessBlocked)); err != nil {
			return AccountDeletion{}, fmt.Errorf("keep the block: %w", err)
		}
		for _, l := range logins {
			if _, err := tx.Exec(ctx, `INSERT INTO accounts (sub, issuer, tg_user_id, display_name) VALUES ($1, $2, $3, $4)`,
				l.sub, l.issuer, userID, DeletedAccountName); err != nil {
				return AccountDeletion{}, fmt.Errorf("keep the blocked login: %w", err)
			}
		}
	}

	// A photo another row still refers to stays in storage (keys are opaque to this code: never assume
	// they are per-user).
	free := keys
	if len(keys) > 0 {
		rows, err := tx.Query(ctx, `
			WITH cand AS (SELECT DISTINCT unnest($1::text[]) AS k),
			used AS (
			    SELECT u.object_key AS k FROM uploads u JOIN cand ON cand.k = u.object_key
			    UNION SELECT f.screenshot_key FROM feedback f JOIN cand ON cand.k = f.screenshot_key
			    UNION SELECT e.k FROM meal_entries m
			        CROSS JOIN LATERAL jsonb_array_elements_text(CASE WHEN jsonb_typeof(m.image_keys) = 'array' THEN m.image_keys ELSE '[]'::jsonb END) AS e(k)
			        JOIN cand ON cand.k = e.k
			    UNION SELECT e.k FROM receipts r
			        CROSS JOIN LATERAL jsonb_array_elements_text(CASE WHEN jsonb_typeof(r.image_keys) = 'array' THEN r.image_keys ELSE '[]'::jsonb END) AS e(k)
			        JOIN cand ON cand.k = e.k
			    UNION SELECT e.k FROM meal_drafts d
			        CROSS JOIN LATERAL jsonb_array_elements_text(CASE WHEN jsonb_typeof(d.image_keys) = 'array' THEN d.image_keys ELSE '[]'::jsonb END) AS e(k)
			        JOIN cand ON cand.k = e.k
			    UNION SELECT e.k FROM meal_threads t
			        CROSS JOIN LATERAL jsonb_array_elements_text(CASE WHEN jsonb_typeof(t.image_keys) = 'array' THEN t.image_keys ELSE '[]'::jsonb END) AS e(k)
			        JOIN cand ON cand.k = e.k
			)
			SELECT k FROM cand WHERE k NOT IN (SELECT k FROM used) ORDER BY k`, keys)
		if err != nil {
			return AccountDeletion{}, fmt.Errorf("unreferenced photo keys: %w", err)
		}
		if free, err = pgx.CollectRows(rows, pgx.RowTo[string]); err != nil {
			return AccountDeletion{}, fmt.Errorf("unreferenced photo keys: %w", err)
		}
	}
	if err := tx.Commit(ctx); err != nil {
		return AccountDeletion{}, fmt.Errorf("commit delete: %w", err)
	}
	return AccountDeletion{Keys: free, KeptBlock: keep}, nil
}

// TimezoneKnown reports whether Postgres knows the zone: every day boundary of the diary is computed in SQL
// with AT TIME ZONE users.timezone, so a name only Go knows would break the user's whole diary.
func (s *Store) TimezoneKnown(ctx context.Context, tz string) (bool, error) {
	if strings.TrimSpace(tz) == "" {
		return false, nil
	}
	var t time.Time
	err := s.pool.QueryRow(ctx, `SELECT NOW() AT TIME ZONE $1`, tz).Scan(&t)
	if err == nil {
		return true, nil
	}
	var pgErr *pgconn.PgError
	if errors.As(err, &pgErr) && pgErr.Code == "22023" { // invalid_parameter_value: time zone not recognized
		return false, nil
	}
	return false, fmt.Errorf("check timezone: %w", err)
}

// SetLocale stores the app's language of a person ("ru" | "en"; AccountService.UpdateMe).
func (s *Store) SetLocale(ctx context.Context, userID int64, locale string) error {
	if _, err := s.pool.Exec(ctx, `UPDATE users SET locale = $2 WHERE tg_user_id = $1`, userID, locale); err != nil {
		return fmt.Errorf("set locale: %w", err)
	}
	return nil
}

// UserLocale is the app's language of a person as stored (users.locale; "" when never set or unknown).
func (s *Store) UserLocale(ctx context.Context, userID int64) (string, error) {
	var l string
	err := s.pool.QueryRow(ctx, `SELECT locale FROM users WHERE tg_user_id = $1`, userID).Scan(&l)
	if errors.Is(err, pgx.ErrNoRows) {
		return "", nil
	}
	if err != nil {
		return "", fmt.Errorf("user locale: %w", err)
	}
	return l, nil
}
