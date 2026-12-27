package postgres

import (
	"context"
	"errors"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// The server's own login (HZ_AUTH=local, docs/app/ADR-0002-selfhost-opensource.md, O3): an administrator
// (or `foodbot invite`) makes a one-time invite; redeeming it makes an approved account, or a new device of an
// existing person, and opens a device session whose token is the Bearer of the app's calls. Only hashes of
// the invite codes and the session tokens are stored. Logins made here have the issuer LocalIssuer.

// LocalIssuer is accounts.issuer of the logins of HZ_AUTH=local.
const LocalIssuer = "local"

var (
	// ErrInviteNotFound: no invite has this code (or this id).
	ErrInviteNotFound = errors.New("invite not found")
	// ErrInviteSpent: the invite was used, revoked or has expired.
	ErrInviteSpent = errors.New("invite used, revoked or expired")
	// ErrInviteUsed: a used invite cannot be revoked.
	ErrInviteUsed = errors.New("invite already used")
	// ErrInviteTaken: a new code collided with a stored one (60 random bits: draw another).
	ErrInviteTaken = errors.New("invite code already exists")
	// ErrUserBlocked: the person an invite is for is blocked by an administrator.
	ErrUserBlocked = errors.New("the user is blocked")
	// ErrSessionNotFound: no session has this token.
	ErrSessionNotFound = errors.New("session not found")
)

// Invite is one stored invite (its code is known only by its hash).
type Invite struct {
	ID           int64
	CodeHash     []byte
	DisplayName  string
	Admin        bool
	ForUserID    int64 // 0 = a new person
	CreatedBy    int64 // 0 = `foodbot invite`, or an author who deleted their account
	CreatedAt    time.Time
	ExpiresAt    time.Time
	UsedAt       time.Time // zero = unused
	UsedByUserID int64
	RevokedAt    time.Time // zero = not revoked
}

const inviteColumns = `id, code_hash, display_name, admin, COALESCE(for_user_id, 0), COALESCE(created_by, 0), created_at,
	expires_at, used_at, COALESCE(used_by_user_id, 0), revoked_at`

func scanInvite(row pgx.Row) (Invite, error) {
	var inv Invite
	var used, revoked *time.Time
	err := row.Scan(&inv.ID, &inv.CodeHash, &inv.DisplayName, &inv.Admin, &inv.ForUserID, &inv.CreatedBy, &inv.CreatedAt,
		&inv.ExpiresAt, &used, &inv.UsedByUserID, &revoked)
	if errors.Is(err, pgx.ErrNoRows) {
		return Invite{}, ErrInviteNotFound
	}
	if err != nil {
		return Invite{}, fmt.Errorf("scan invite: %w", err)
	}
	if used != nil {
		inv.UsedAt = *used
	}
	if revoked != nil {
		inv.RevokedAt = *revoked
	}
	return inv, nil
}

// NewInvite is an invite to store.
type NewInvite struct {
	CodeHash    []byte
	DisplayName string
	Admin       bool
	ForUserID   int64 // 0 = a new person
	CreatedBy   int64 // 0 = the command line
	CreatedAt   time.Time
	ExpiresAt   time.Time
}

// invitesKeptFor is how long an invite nobody used stays listed after it expired or was revoked.
const invitesKeptFor = 30 * 24 * time.Hour

// InsertInvite stores an invite: ErrInviteTaken when the code hash is taken, ErrUserNotFound when the person
// it is for (or its author) does not exist. Invites that ended unused a month ago are cleaned up.
func (s *Store) InsertInvite(ctx context.Context, n NewInvite) (Invite, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return Invite{}, fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after a successful commit
	inv, err := scanInvite(tx.QueryRow(ctx, `
		INSERT INTO invites (code_hash, display_name, admin, for_user_id, created_by, created_at, expires_at)
		VALUES ($1, $2, $3, NULLIF($4::bigint, 0), NULLIF($5::bigint, 0), $6, $7)
		RETURNING `+inviteColumns, n.CodeHash, n.DisplayName, n.Admin, n.ForUserID, n.CreatedBy, n.CreatedAt, n.ExpiresAt))
	if err != nil {
		var pgErr *pgconn.PgError
		if errors.As(err, &pgErr) {
			switch pgErr.Code {
			case "23505": // unique_violation
				return Invite{}, ErrInviteTaken
			case "23503": // foreign_key_violation
				return Invite{}, ErrUserNotFound
			}
		}
		return Invite{}, fmt.Errorf("insert invite: %w", err)
	}
	if _, err := tx.Exec(ctx, `
		DELETE FROM invites WHERE used_at IS NULL
		  AND (revoked_at < $1::timestamptz - $2::interval OR expires_at < $1::timestamptz - $2::interval)`,
		n.CreatedAt, invitesKeptFor); err != nil {
		return Invite{}, fmt.Errorf("prune invites: %w", err)
	}
	if err := tx.Commit(ctx); err != nil {
		return Invite{}, fmt.Errorf("commit invite: %w", err)
	}
	return inv, nil
}

// InviteByHash returns the invite with this code hash, or ErrInviteNotFound.
func (s *Store) InviteByHash(ctx context.Context, hash []byte) (Invite, error) {
	return scanInvite(s.pool.QueryRow(ctx, `SELECT `+inviteColumns+` FROM invites WHERE code_hash = $1`, hash))
}

// InviteByID returns the invite, or ErrInviteNotFound.
func (s *Store) InviteByID(ctx context.Context, id int64) (Invite, error) {
	return scanInvite(s.pool.QueryRow(ctx, `SELECT `+inviteColumns+` FROM invites WHERE id = $1`, id))
}

// ListInvites returns the newest invites first: only those still open (unused, unrevoked, unexpired at now),
// or all of them with includeUsed.
func (s *Store) ListInvites(ctx context.Context, includeUsed bool, now time.Time, limit int) ([]Invite, error) {
	q := `SELECT ` + inviteColumns + ` FROM invites`
	args := []any{limit}
	if !includeUsed {
		q += ` WHERE used_at IS NULL AND revoked_at IS NULL AND expires_at > $2`
		args = append(args, now)
	}
	rows, err := s.pool.Query(ctx, q+` ORDER BY created_at DESC, id DESC LIMIT $1`, args...)
	if err != nil {
		return nil, fmt.Errorf("list invites: %w", err)
	}
	defer rows.Close()
	var out []Invite
	for rows.Next() {
		inv, err := scanInvite(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, inv)
	}
	return out, rows.Err()
}

// RevokeInvite ends an unused invite (again: no change): ErrInviteNotFound, or ErrInviteUsed once someone
// joined with it.
func (s *Store) RevokeInvite(ctx context.Context, id int64, at time.Time) error {
	tag, err := s.pool.Exec(ctx, `UPDATE invites SET revoked_at = COALESCE(revoked_at, $2) WHERE id = $1 AND used_at IS NULL`, id, at)
	if err != nil {
		return fmt.Errorf("revoke invite: %w", err)
	}
	if tag.RowsAffected() > 0 {
		return nil
	}
	if _, err := s.InviteByID(ctx, id); err != nil {
		return err
	}
	return ErrInviteUsed
}

// Redemption is an invite presented by a device.
type Redemption struct {
	CodeHash []byte
	Now      time.Time
	// NewSub is the login made for a new person, or for an existing one who has no login yet.
	NewSub string
	// DisplayName names a new person (an existing one keeps their name).
	DisplayName string
	// TokenHash is the session's token hash; the device's details are shown to the administrators.
	TokenHash      []byte
	InstallationID string
	DeviceName     string
	Platform       string
	// KeepSessions bounds a person's live sessions: the oldest beyond it end.
	KeepSessions int
}

// Redeemed is what a redemption did.
type Redeemed struct {
	Account AccountRow
	Invite  Invite
	Created bool // a new person (not a device of an existing one)
}

// sessionsKeptFor is how long an ended session stays recorded.
const sessionsKeptFor = 30 * 24 * time.Hour

// RedeemInvite spends the invite and opens a session, in one transaction: a new person gets an approved
// app-only user and a login of LocalIssuer (an administrator's when the invite says so); a device of an
// existing person gets a session of that person (and their login gains the administrator's mark when the
// invite has it). ErrInviteNotFound for an unknown code, ErrInviteSpent for one used, revoked or expired,
// ErrUserBlocked when the person it is for is blocked (the invite stays unused).
//
// Locks go users row first, then the invite, as DeleteUserData and MergeUsers take them.
func (s *Store) RedeemInvite(ctx context.Context, r Redemption) (Redeemed, error) {
	if r.NewSub == "" || len(r.TokenHash) == 0 {
		return Redeemed{}, errors.New("redeem invite: no login or token")
	}
	for attempt := 0; ; attempt++ {
		res, err := s.redeemOnce(ctx, r)
		if errors.Is(err, errRedeemMoved) && attempt < 2 {
			continue // the invite moved to another user meanwhile (a merge): judge it again
		}
		return res, err
	}
}

var errRedeemMoved = errors.New("the invite changed while it was redeemed")

func (s *Store) redeemOnce(ctx context.Context, r Redemption) (Redeemed, error) {
	tx, err := s.pool.Begin(ctx)
	if err != nil {
		return Redeemed{}, fmt.Errorf("begin: %w", err)
	}
	defer tx.Rollback(ctx) //nolint:errcheck // no-op after a successful commit

	var forUser int64
	if err := tx.QueryRow(ctx, `SELECT COALESCE(for_user_id, 0) FROM invites WHERE code_hash = $1`, r.CodeHash).Scan(&forUser); err != nil {
		if errors.Is(err, pgx.ErrNoRows) {
			return Redeemed{}, ErrInviteNotFound
		}
		return Redeemed{}, fmt.Errorf("read invite: %w", err)
	}
	if forUser != 0 {
		var access string
		err := tx.QueryRow(ctx, `SELECT COALESCE(access, 'pending') FROM users WHERE tg_user_id = $1 FOR UPDATE`, forUser).Scan(&access)
		switch {
		case errors.Is(err, pgx.ErrNoRows):
			return Redeemed{}, errRedeemMoved
		case err != nil:
			return Redeemed{}, fmt.Errorf("lock user: %w", err)
		case domain.Access(access) == domain.AccessBlocked:
			return Redeemed{}, ErrUserBlocked
		}
	}
	inv, err := scanInvite(tx.QueryRow(ctx, `SELECT `+inviteColumns+` FROM invites WHERE code_hash = $1 FOR UPDATE`, r.CodeHash))
	switch {
	case errors.Is(err, ErrInviteNotFound):
		return Redeemed{}, ErrInviteNotFound
	case err != nil:
		return Redeemed{}, err
	case inv.ForUserID != forUser:
		return Redeemed{}, errRedeemMoved
	case !inv.UsedAt.IsZero() || !inv.RevokedAt.IsZero() || !inv.ExpiresAt.After(r.Now):
		return Redeemed{}, ErrInviteSpent
	}

	userID, created := forUser, forUser == 0
	if created {
		if err := tx.QueryRow(ctx, `SELECT -nextval('app_user_seq')`).Scan(&userID); err != nil {
			return Redeemed{}, fmt.Errorf("next app user id: %w", err)
		}
		if _, err := tx.Exec(ctx, `INSERT INTO users (tg_user_id, first_name, access) VALUES ($1, NULLIF($2, ''), 'approved')`,
			userID, r.DisplayName); err != nil {
			return Redeemed{}, fmt.Errorf("insert user: %w", err)
		}
		if _, err := tx.Exec(ctx, `
			INSERT INTO accounts (sub, issuer, tg_user_id, display_name, last_seen_at, admin) VALUES ($1, $2, $3, $4, $5, $6)`,
			r.NewSub, LocalIssuer, userID, r.DisplayName, r.Now, inv.Admin); err != nil {
			return Redeemed{}, fmt.Errorf("insert account: %w", err)
		}
	} else {
		var sub string
		err := tx.QueryRow(ctx, `SELECT sub FROM accounts WHERE tg_user_id = $1 FOR UPDATE`, userID).Scan(&sub)
		switch {
		case errors.Is(err, pgx.ErrNoRows):
			// A person without a login yet (a Telegram user who never opened the app): this invite makes one.
			if _, err := tx.Exec(ctx, `
				INSERT INTO accounts (sub, issuer, tg_user_id, display_name, last_seen_at, admin)
				SELECT $1, $2, u.tg_user_id, COALESCE(NULLIF(u.first_name, ''), NULLIF($4, ''), ''), $5, $6
				FROM users u WHERE u.tg_user_id = $3`,
				r.NewSub, LocalIssuer, userID, r.DisplayName, r.Now, inv.Admin); err != nil {
				return Redeemed{}, fmt.Errorf("insert account: %w", err)
			}
		case err != nil:
			return Redeemed{}, fmt.Errorf("lock account: %w", err)
		case inv.Admin:
			if _, err := tx.Exec(ctx, `UPDATE accounts SET admin = TRUE WHERE tg_user_id = $1`, userID); err != nil {
				return Redeemed{}, fmt.Errorf("make admin: %w", err)
			}
		}
	}

	steps := []struct {
		what string
		sql  string
		args []any
	}{
		// The same installation signing in again: its old session ends.
		{"end the installation's session", `
			UPDATE sessions SET revoked_at = $3
			WHERE tg_user_id = $1 AND installation_id = $2 AND $2 <> '' AND revoked_at IS NULL`,
			[]any{userID, r.InstallationID, r.Now}},
		{"open the session", `
			INSERT INTO sessions (token_hash, tg_user_id, installation_id, device_name, platform, created_at, last_seen_at)
			VALUES ($1, $2, $3, $4, $5, $6, $6)`,
			[]any{r.TokenHash, userID, r.InstallationID, r.DeviceName, r.Platform, r.Now}},
		{"end the oldest sessions", `
			UPDATE sessions SET revoked_at = $3
			WHERE tg_user_id = $1 AND revoked_at IS NULL AND token_hash NOT IN (
				SELECT token_hash FROM sessions WHERE tg_user_id = $1 AND revoked_at IS NULL
				ORDER BY created_at DESC, token_hash LIMIT $2)`,
			[]any{userID, max(r.KeepSessions, 1), r.Now}},
		{"forget ended sessions", `DELETE FROM sessions WHERE tg_user_id = $1 AND revoked_at < $2::timestamptz - $3::interval`,
			[]any{userID, r.Now, sessionsKeptFor}},
		{"spend the invite", `UPDATE invites SET used_at = $2, used_by_user_id = $3 WHERE id = $1`,
			[]any{inv.ID, r.Now, userID}},
	}
	for _, st := range steps {
		if _, err := tx.Exec(ctx, st.sql, st.args...); err != nil {
			return Redeemed{}, fmt.Errorf("redeem invite: %s: %w", st.what, err)
		}
	}
	acc, err := scanAccount(tx.QueryRow(ctx, accountSelect+` WHERE a.tg_user_id = $1`, userID))
	if err != nil {
		return Redeemed{}, err
	}
	if err := tx.Commit(ctx); err != nil {
		return Redeemed{}, fmt.Errorf("commit redemption: %w", err)
	}
	inv.UsedAt, inv.UsedByUserID = r.Now, userID
	return Redeemed{Account: acc, Invite: inv, Created: created}, nil
}

// Session is one device session with the account it belongs to.
type Session struct {
	Account        AccountRow
	InstallationID string
	DeviceName     string
	Platform       string
	CreatedAt      time.Time
	LastSeenAt     time.Time
	RevokedAt      time.Time // zero = live
}

// SessionByHash returns the session with this token hash and its account, or ErrSessionNotFound (also when
// the person has no login any more).
func (s *Store) SessionByHash(ctx context.Context, hash []byte) (Session, error) {
	var ses Session
	var revoked *time.Time
	acc, err := scanAccount(s.pool.QueryRow(ctx, `
		SELECT `+accountColumns+`, s.installation_id, s.device_name, s.platform, s.created_at, s.last_seen_at, s.revoked_at
		FROM sessions s
		JOIN accounts a ON a.tg_user_id = s.tg_user_id
		JOIN users u ON u.tg_user_id = s.tg_user_id
		WHERE s.token_hash = $1`, hash),
		&ses.InstallationID, &ses.DeviceName, &ses.Platform, &ses.CreatedAt, &ses.LastSeenAt, &revoked)
	if errors.Is(err, ErrAccountNotFound) {
		return Session{}, ErrSessionNotFound
	}
	if err != nil {
		return Session{}, fmt.Errorf("session: %w", err)
	}
	ses.Account = acc
	if revoked != nil {
		ses.RevokedAt = *revoked
	}
	return ses, nil
}

// TouchSession records that the session was seen at `at` (and its login with it).
func (s *Store) TouchSession(ctx context.Context, hash []byte, at time.Time) error {
	if _, err := s.pool.Exec(ctx, `
		WITH t AS (UPDATE sessions SET last_seen_at = $2 WHERE token_hash = $1 RETURNING tg_user_id)
		UPDATE accounts a SET last_seen_at = $2 FROM t WHERE a.tg_user_id = t.tg_user_id`, hash, at); err != nil {
		return fmt.Errorf("touch session: %w", err)
	}
	return nil
}

// RevokeSession ends the session (again: no change) and drops the push registration of its device: a phone
// that signed out gets nothing more of the person's. An unknown token is no error.
func (s *Store) RevokeSession(ctx context.Context, hash []byte, at time.Time) error {
	if _, err := s.pool.Exec(ctx, `
		WITH s AS (
			UPDATE sessions SET revoked_at = COALESCE(revoked_at, $2) WHERE token_hash = $1
			RETURNING tg_user_id, installation_id)
		DELETE FROM devices d USING s
		WHERE d.tg_user_id = s.tg_user_id AND d.installation_id = s.installation_id AND s.installation_id <> ''`,
		hash, at); err != nil {
		return fmt.Errorf("revoke session: %w", err)
	}
	return nil
}

// endSessionsSQL ends every live session of a person ($1) at $2 and drops the push registrations of their
// devices; it returns how many sessions ended.
const endSessionsSQL = `
	WITH s AS (
		UPDATE sessions SET revoked_at = $2 WHERE tg_user_id = $1 AND revoked_at IS NULL
		RETURNING installation_id),
	d AS (
		DELETE FROM devices WHERE tg_user_id = $1 AND installation_id IN (SELECT installation_id FROM s WHERE installation_id <> ''))
	SELECT count(*) FROM s`

// endSessions runs endSessionsSQL in q (the pool, or the transaction of a block).
func endSessions(ctx context.Context, q interface {
	QueryRow(ctx context.Context, sql string, args ...any) pgx.Row
}, userID int64, at time.Time) (int64, error) {
	var n int64
	if err := q.QueryRow(ctx, endSessionsSQL, userID, at).Scan(&n); err != nil {
		return 0, fmt.Errorf("end sessions: %w", err)
	}
	return n, nil
}

// RevokeSessions ends every live session of a person (and drops their devices' push registrations): the
// operator's `foodbot sessions --user ID --revoke-all`. Returns how many ended; ErrUserNotFound for nobody.
func (s *Store) RevokeSessions(ctx context.Context, userID int64, at time.Time) (int64, error) {
	if _, err := s.GetUser(ctx, userID); err != nil {
		return 0, err
	}
	return endSessions(ctx, s.pool, userID, at)
}

// SessionInfo is one device session as the operator sees it (`foodbot sessions`), with whose it is.
type SessionInfo struct {
	UserID         int64
	Name           string
	Admin          bool // an administrator by invite
	InstallationID string
	DeviceName     string
	Platform       string
	CreatedAt      time.Time
	LastSeenAt     time.Time
	RevokedAt      time.Time // zero = live
}

// ListSessions returns device sessions, the most recently seen first: of one person (userID ≠ 0; with
// includeEnded also the ones that ended, which are kept sessionsKeptFor) or the live ones of everybody.
func (s *Store) ListSessions(ctx context.Context, userID int64, includeEnded bool, limit int) ([]SessionInfo, error) {
	q := `
		SELECT s.tg_user_id, COALESCE(NULLIF(a.display_name, ''), u.first_name, ''), COALESCE(a.admin, FALSE),
		       s.installation_id, s.device_name, s.platform, s.created_at, s.last_seen_at, s.revoked_at
		FROM sessions s
		JOIN users u ON u.tg_user_id = s.tg_user_id
		LEFT JOIN accounts a ON a.tg_user_id = s.tg_user_id
		WHERE ($1::bigint = 0 OR s.tg_user_id = $1) AND ($2 OR s.revoked_at IS NULL)
		ORDER BY s.last_seen_at DESC, s.created_at DESC
		LIMIT $3`
	rows, err := s.pool.Query(ctx, q, userID, includeEnded, limit)
	if err != nil {
		return nil, fmt.Errorf("list sessions: %w", err)
	}
	defer rows.Close()
	var out []SessionInfo
	for rows.Next() {
		var si SessionInfo
		var revoked *time.Time
		if err := rows.Scan(&si.UserID, &si.Name, &si.Admin, &si.InstallationID, &si.DeviceName, &si.Platform,
			&si.CreatedAt, &si.LastSeenAt, &revoked); err != nil {
			return nil, fmt.Errorf("scan session: %w", err)
		}
		if revoked != nil {
			si.RevokedAt = *revoked
		}
		out = append(out, si)
	}
	return out, rows.Err()
}
