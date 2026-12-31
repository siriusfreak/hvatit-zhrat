package accounts

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/base64"
	"encoding/binary"
	"errors"
	"fmt"
	"slices"
	"strings"
	"time"
	"unicode"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// The server's own login (HZ_AUTH=local, docs/app/ADR-0002-selfhost-opensource.md, O3), for a server
// without an identity provider: an administrator hands out one-time invites (AdminService.CreateInvite, or
// `foodbot invite` for the first administrator), a phone trades one for a device session
// (AuthService.RedeemInvite), and the session's token is the Bearer of every later call until the person
// signs out there (AccountService.SignOut), deletes the account, or the device signs in anew.
//
//   - An invite code is 12 characters of Crockford's base32 (60 bits from crypto/rand), shown as
//     XXXX-XXXX-XXXX and typed like the Telegram import key (case, spaces and dashes ignored, O as 0, I and L
//     as 1, Cyrillic look-alikes as Latin). It lives InviteTTL by default (InviteMinTTL..InviteMaxTTL) and
//     works once. Only its sha256 is stored.
//   - A session token is "hzs_" and 32 random bytes in base64url; only its sha256 is stored. Sessions do not
//     expire by time: in this mode the way back in after a session ends is a new invite, which for an
//     existing person only they themselves (an administrator, for their own second phone) or the operator
//     (`foodbot invite --for-user`) can make. A session ends when the device signs out, when the same
//     installation signs in anew, when the person is blocked (postgres.SetAccess: a lost or stolen phone is
//     cut off that way), when the operator ends it (`foodbot sessions --revoke-all`), or with the account.
//     Open streams notice within sessionRecheck (internal/rpc).
//   - An invite for an existing person's new device opens that person's diary, so an administrator may make
//     one only for themselves; for anyone else it is the operator's (ErrInviteNotYours). Administrators see
//     the counters of other people, never their diaries.
//   - Wrong codes are limited per client address and for the whole server (redeem.go): with 60 bits and a
//     handful of live invites, guessing is hopeless even without the limit; the limit keeps it so cheap.

const (
	InviteTTL    = 168 * time.Hour // 7 days
	InviteMinTTL = time.Hour
	InviteMaxTTL = 720 * time.Hour // 30 days
	inviteLen    = 12

	// SessionTokenPrefix starts every session token, so it is told from an OIDC access token (a JWS) at once.
	SessionTokenPrefix = "hzs_"
	sessionTokenBytes  = 32

	// sessionsPerPerson bounds the live device sessions of one person; the oldest end beyond it.
	sessionsPerPerson = 20
	// invitesListed bounds ListInvites.
	invitesListed = 200
)

var (
	// ErrInviteInvalid: the code is wrong, used, revoked or expired (one answer for all, so it tells nobody
	// which codes exist).
	ErrInviteInvalid = errors.New("the invite code is wrong, used, revoked or expired")
	// ErrInviteLimit: too many wrong codes from this address, or on the whole server, for now.
	ErrInviteLimit = errors.New("too many wrong invite codes")
	// ErrInviteUserBlocked: the person the invite is for is blocked; it stays unused.
	ErrInviteUserBlocked = errors.New("the person of this invite is blocked")
	// ErrInviteUserUnknown: CreateInvite for a person who does not exist.
	ErrInviteUserUnknown = errors.New("no such person")
	// ErrInviteTTL: a lifetime out of InviteMinTTL..InviteMaxTTL.
	ErrInviteTTL = fmt.Errorf("an invite lives %v to %v", InviteMinTTL, InviteMaxTTL)
	// ErrInviteNotYours: an administrator asked for a new device of someone else (only the operator may).
	ErrInviteNotYours = errors.New("a new device of another person is the operator's to invite")
	// ErrInviteNotFound, ErrInviteUsed: RevokeInvite of an unknown or an already used invite.
	ErrInviteNotFound = postgres.ErrInviteNotFound
	ErrInviteUsed     = postgres.ErrInviteUsed
	// ErrSessionInvalid: not a session token, or one nobody issued (or of a deleted account).
	ErrSessionInvalid = errors.New("unknown session")
	// ErrSessionEnded: the session was signed out (or replaced by a new sign-in of the same device, or ended
	// by the operator).
	ErrSessionEnded = errors.New("the session has ended")
	// ErrSessionBlocked: the session ended because an administrator blocked the person (errors.Is
	// ErrSessionEnded too).
	ErrSessionBlocked = fmt.Errorf("%w: the person is blocked", ErrSessionEnded)
)

// NewInviteCode draws an invite code: 12 characters of Crockford's base32, 60 bits from crypto/rand.
func NewInviteCode() (string, error) {
	var b [8]byte
	if _, err := rand.Read(b[:]); err != nil {
		return "", fmt.Errorf("random: %w", err)
	}
	v := binary.BigEndian.Uint64(b[:])
	out := make([]byte, inviteLen)
	for i := inviteLen - 1; i >= 0; i-- {
		out[i] = crockford[v&31]
		v >>= 5
	}
	return string(out), nil
}

// FormatInviteCode shows a normalised invite code as XXXX-XXXX-XXXX.
func FormatInviteCode(norm string) string {
	if len(norm) != inviteLen {
		return norm
	}
	return norm[:4] + "-" + norm[4:8] + "-" + norm[8:]
}

// NormalizeInviteCode is NormalizeCode for invites: 12 characters, also out of a whole join link
// (…/join#code=XXXX-XXXX-XXXX).
func NormalizeInviteCode(s string) (string, bool) { return normalizeCode(s, inviteLen) }

// JoinURL is the link of an invite: the code in the fragment, which browsers never send, so it stays out of
// every access log on the way (the page reads it with its own script).
func JoinURL(publicBaseURL, code string) string {
	return strings.TrimRight(publicBaseURL, "/") + "/join#code=" + code
}

// NewSessionToken draws a session token and returns it with the hash that is stored.
func NewSessionToken() (token string, hash []byte, err error) {
	var b [sessionTokenBytes]byte
	if _, err := rand.Read(b[:]); err != nil {
		return "", nil, fmt.Errorf("random: %w", err)
	}
	token = SessionTokenPrefix + base64.RawURLEncoding.EncodeToString(b[:])
	h := sha256.Sum256([]byte(token))
	return token, h[:], nil
}

// SessionTokenHash checks the form of a session token and returns its hash; ok is false for anything that
// is not one.
func SessionTokenHash(token string) (hash []byte, ok bool) {
	rest, found := strings.CutPrefix(token, SessionTokenPrefix)
	if !found || len(rest) != base64.RawURLEncoding.EncodedLen(sessionTokenBytes) {
		return nil, false
	}
	if b, err := base64.RawURLEncoding.DecodeString(rest); err != nil || len(b) != sessionTokenBytes {
		return nil, false
	}
	h := sha256.Sum256([]byte(token))
	return h[:], true
}

// InviteParams describe a new invite.
type InviteParams struct {
	DisplayName string        // how the person is called until they choose; "" = they choose
	Admin       bool          // the person becomes an administrator
	TTL         time.Duration // 0 = InviteTTL
	// ForUserID: 0 = a new person; else a new device of this person — the administrator's own (CreatedBy),
	// or anyone's from the command line.
	ForUserID int64
	CreatedBy int64 // the administrator; 0 = the command line (the operator)
}

// CreateInvite makes an invite and returns it with its code, formatted XXXX-XXXX-XXXX: shown once, only its
// hash is stored. Errors: ErrInviteTTL, ErrInviteNotYours, ErrInviteUserUnknown, ErrInviteUserBlocked.
func (s *Service) CreateInvite(ctx context.Context, p InviteParams) (postgres.Invite, string, error) {
	ttl := p.TTL
	if ttl == 0 {
		ttl = InviteTTL
	}
	if ttl < InviteMinTTL || ttl > InviteMaxTTL {
		return postgres.Invite{}, "", ErrInviteTTL
	}
	// A device invite is a session as that person, their diary included: an administrator gets one only for
	// themselves (a second phone). Anyone else's, and an administrator who lost every phone, go through the
	// operator, who has the database anyway.
	if p.ForUserID != 0 && p.CreatedBy != 0 && p.ForUserID != p.CreatedBy {
		s.log.WarnContext(ctx, "accounts: an administrator asked for a device invite of another person, refused",
			"by", p.CreatedBy, "for_user", p.ForUserID)
		return postgres.Invite{}, "", ErrInviteNotYours
	}
	if p.ForUserID != 0 {
		u, err := s.store.GetUser(ctx, p.ForUserID)
		switch {
		case errors.Is(err, postgres.ErrUserNotFound):
			return postgres.Invite{}, "", ErrInviteUserUnknown
		case err != nil:
			return postgres.Invite{}, "", fmt.Errorf("invite: read user %d: %w", p.ForUserID, err)
		case u.Access == domain.AccessBlocked:
			return postgres.Invite{}, "", ErrInviteUserBlocked
		}
	}
	now := s.now()
	for attempt := 0; ; attempt++ {
		norm, err := NewInviteCode()
		if err != nil {
			return postgres.Invite{}, "", err
		}
		inv, err := s.store.InsertInvite(ctx, postgres.NewInvite{
			CodeHash: hashCode(norm), DisplayName: CleanName(p.DisplayName), Admin: p.Admin, ForUserID: p.ForUserID,
			CreatedBy: p.CreatedBy, CreatedAt: now, ExpiresAt: now.Add(ttl),
		})
		switch {
		case errors.Is(err, postgres.ErrInviteTaken) && attempt < 3:
			continue
		case errors.Is(err, postgres.ErrUserNotFound):
			return postgres.Invite{}, "", ErrInviteUserUnknown // gone a moment ago
		case err != nil:
			return postgres.Invite{}, "", fmt.Errorf("invite: %w", err)
		}
		s.log.InfoContext(ctx, "accounts: invite created", "invite", inv.ID, "admin", inv.Admin, "for_user", inv.ForUserID,
			"by", inv.CreatedBy, "expires", inv.ExpiresAt)
		return inv, FormatInviteCode(norm), nil
	}
}

// ListInvites returns the newest invites: the open ones, or all with includeUsed.
func (s *Service) ListInvites(ctx context.Context, includeUsed bool) ([]postgres.Invite, error) {
	return s.store.ListInvites(ctx, includeUsed, s.now(), invitesListed)
}

// RevokeInvite ends an unused invite: ErrInviteNotFound, ErrInviteUsed.
func (s *Service) RevokeInvite(ctx context.Context, id int64) error {
	if err := s.store.RevokeInvite(ctx, id, s.now()); err != nil {
		return err
	}
	s.log.InfoContext(ctx, "accounts: invite revoked", "invite", id)
	return nil
}

// RedeemRequest is an invite presented by a device.
type RedeemRequest struct {
	Code           string // as typed or pasted; a whole join link is fine
	DisplayName    string // how a new person wants to be called; "" = the invite's name
	InstallationID string // stable per install; "" = unknown
	DeviceName     string // «iPhone Саши»
	Platform       string // ios | android | desktop | ""
	ClientIP       string // for the limit of wrong codes; "" = unknown
}

// Redemption is a redeemed invite: the account and the token of its new session (shown once).
type Redemption struct {
	Account Account
	Token   string
	Created bool // a new person (not a new device of someone)
}

// RedeemInvite trades an invite for a device session. A new person gets an approved account (an
// administrator's when the invite says so); a device of an existing person, a session of theirs. Errors:
// ErrInviteLimit (before the code is looked at), ErrInviteInvalid, ErrInviteUserBlocked.
//
// Every attempt takes a slot of the limit before its code is judged and gives it back unless the code was
// wrong, so calls at the same time cannot slip past it.
func (s *Service) RedeemInvite(ctx context.Context, r RedeemRequest) (Redemption, error) {
	now := s.now()
	release, why := s.redeem.reserve(r.ClientIP, now)
	if release == nil {
		s.log.WarnContext(ctx, "accounts: invite attempt refused by the limit", "client", clientKey(r.ClientIP), "why", why)
		return Redemption{}, ErrInviteLimit
	}
	res, wrong, err := s.redeemInvite(ctx, r, now)
	if wrong != "" {
		s.log.InfoContext(ctx, "accounts: wrong invite code", "client", clientKey(r.ClientIP), "why", wrong)
		return Redemption{}, ErrInviteInvalid
	}
	release()
	return res, err
}

// redeemInvite judges the code and redeems it. wrong is set (why, for the log) when the code itself is
// wrong, used, revoked or expired: that is what the limit counts.
func (s *Service) redeemInvite(ctx context.Context, r RedeemRequest, now time.Time) (res Redemption, wrong string, err error) {
	norm, ok := NormalizeInviteCode(r.Code)
	if !ok {
		return Redemption{}, "malformed", nil
	}
	hash := hashCode(norm)
	inv, err := s.store.InviteByHash(ctx, hash)
	switch {
	case errors.Is(err, postgres.ErrInviteNotFound):
		return Redemption{}, "unknown", nil
	case err != nil:
		return Redemption{}, "", err
	case subtle.ConstantTimeCompare(inv.CodeHash, hash) != 1:
		return Redemption{}, "unknown", nil
	case !inv.UsedAt.IsZero():
		return Redemption{}, "used", nil
	case !inv.RevokedAt.IsZero():
		return Redemption{}, "revoked", nil
	case !inv.ExpiresAt.After(now):
		return Redemption{}, "expired", nil
	}
	name := CleanName(r.DisplayName)
	if name == "" {
		name = inv.DisplayName
	}
	if name == "" {
		// Stored as data and shown back as Me.display_name: in the language of the person redeeming.
		name = i18n.From(ctx).Pick("Без имени", "No name")
	}
	token, tokenHash, err := NewSessionToken()
	if err != nil {
		return Redemption{}, "", err
	}
	sub, err := newLocalSub()
	if err != nil {
		return Redemption{}, "", err
	}
	done, err := s.store.RedeemInvite(ctx, postgres.Redemption{
		CodeHash: hash, Now: now, NewSub: sub, DisplayName: name, TokenHash: tokenHash,
		InstallationID: cleanDeviceField(r.InstallationID, 128), DeviceName: CleanName(r.DeviceName),
		Platform: cleanDeviceField(r.Platform, 16), KeepSessions: sessionsPerPerson,
	})
	switch {
	case errors.Is(err, postgres.ErrInviteNotFound):
		return Redemption{}, "gone", nil
	case errors.Is(err, postgres.ErrInviteSpent):
		return Redemption{}, "spent meanwhile", nil
	case errors.Is(err, postgres.ErrUserBlocked):
		return Redemption{}, "", ErrInviteUserBlocked
	case err != nil:
		return Redemption{}, "", fmt.Errorf("redeem invite %d: %w", inv.ID, err)
	}
	isAdmin := s.IsAdmin(done.Account.UserID, nil) || done.Account.Admin
	s.log.InfoContext(ctx, "accounts: invite redeemed", "invite", inv.ID, "user", done.Account.UserID, "new_person", done.Created,
		"admin", isAdmin, "platform", r.Platform)
	return Redemption{Account: s.accountOf(done.Account, isAdmin, done.Created), Token: token, Created: done.Created}, "", nil
}

// newLocalSub names a login made by an invite: "local:" and 16 random bytes in hex.
func newLocalSub() (string, error) {
	var b [16]byte
	if _, err := rand.Read(b[:]); err != nil {
		return "", fmt.Errorf("random: %w", err)
	}
	return fmt.Sprintf("local:%x", b), nil
}

// cleanDeviceField trims an identifier of the device and drops it when it has control characters or is
// longer than n bytes.
func cleanDeviceField(s string, n int) string {
	s = strings.TrimSpace(s)
	if len(s) > n || strings.IndexFunc(s, unicode.IsControl) >= 0 {
		return ""
	}
	return s
}

// ResolveSession finds the account of a session token and returns it with the token's hash (for SignOut and
// CheckSession). ErrSessionInvalid for a token nobody issued, ErrSessionEnded for one that ended
// (ErrSessionBlocked when a block ended it). last_seen_at is written at most every five minutes.
func (s *Service) ResolveSession(ctx context.Context, token string) (Account, []byte, error) {
	hash, ok := SessionTokenHash(strings.TrimSpace(token))
	if !ok {
		return Account{}, nil, ErrSessionInvalid
	}
	a, err := s.CheckSession(ctx, hash)
	if err != nil {
		return Account{}, nil, err
	}
	return a, hash, nil
}

// CheckSession is ResolveSession by the token's hash: an open stream asks it again and again, so a session
// that ended, or a person who was blocked, does not keep receiving.
func (s *Service) CheckSession(ctx context.Context, hash []byte) (Account, error) {
	ses, err := s.store.SessionByHash(ctx, hash)
	switch {
	case errors.Is(err, postgres.ErrSessionNotFound):
		return Account{}, ErrSessionInvalid
	case err != nil:
		return Account{}, fmt.Errorf("session: %w", err)
	case !ses.RevokedAt.IsZero() && ses.Account.Access == domain.AccessBlocked:
		return Account{}, ErrSessionBlocked
	case !ses.RevokedAt.IsZero():
		return Account{}, ErrSessionEnded
	}
	if now := s.now(); now.Sub(ses.LastSeenAt) >= touchEvery {
		if err := s.store.TouchSession(ctx, hash, now); err != nil {
			s.log.WarnContext(ctx, "accounts: session touch failed", "user", ses.Account.UserID, "err", err)
		}
	}
	row := ses.Account
	// A Telegram id of TELEGRAM_ADMIN_USERS is always allowed, as in the bot and with a provider (resolve).
	// An administrator by invite is not: another administrator's block stands.
	if row.Access != domain.AccessApproved && slices.Contains(s.policy.AdminTGIDs, row.UserID) {
		if err := s.store.SetAccess(ctx, row.UserID, domain.AccessApproved); err != nil {
			return Account{}, fmt.Errorf("approve %d: %w", row.UserID, err)
		}
		row.Access = domain.AccessApproved
	}
	return s.accountOf(row, s.IsAdmin(row.UserID, nil) || row.Admin, false), nil
}

// SignOut ends the session with this token hash (and the push registration of its device).
func (s *Service) SignOut(ctx context.Context, hash []byte) error {
	if len(hash) == 0 {
		return nil
	}
	return s.store.RevokeSession(ctx, hash, s.now())
}

// sessionsListed bounds ListSessions.
const sessionsListed = 500

// ListSessions lists device sessions for the operator: one person's (userID ≠ 0, ended ones too) or the live
// ones of everybody.
func (s *Service) ListSessions(ctx context.Context, userID int64) ([]postgres.SessionInfo, error) {
	return s.store.ListSessions(ctx, userID, userID != 0, sessionsListed)
}

// RevokeSessions ends every live session of a person (the operator's way to cut off a lost phone without a
// block): ErrInviteUserUnknown for nobody.
func (s *Service) RevokeSessions(ctx context.Context, userID int64) (int64, error) {
	n, err := s.store.RevokeSessions(ctx, userID, s.now())
	if errors.Is(err, postgres.ErrUserNotFound) {
		return 0, ErrInviteUserUnknown
	}
	if err != nil {
		return 0, err
	}
	s.log.InfoContext(ctx, "accounts: sessions ended by the operator", "user", userID, "sessions", n)
	return n, nil
}
