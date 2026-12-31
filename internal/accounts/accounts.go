// Package accounts owns the app's accounts (docs/app/ADR-0001-app.md, A6–A8, «Слияние», «Удаление
// аккаунта»; ADR-0002, O3): who a login is in the diary, the access policy of new accounts, the Telegram
// import keys, moving the data an account made in the app into the Telegram diary, deleting an account, and
// the server's own login of HZ_AUTH=local — invites and device sessions (local.go).
//
// The identity provider (Keycloak or any OpenID Connect one) only proves who the person is; access lives in
// users.access. A new account is pending, unless its token carries the approve role (or the admin role); a
// linked Telegram user brings their own access; an invite makes an approved one. With a provider only
// AccountService.GetMe makes an account (ResolveOrCreate); a deleted one is not brought back by the tokens
// of the session that deleted it, and a deleted blocked one stays blocked (guard.go).
package accounts

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"slices"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/storage/objects"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// touchEvery bounds how often a call writes accounts.last_seen_at.
const touchEvery = 5 * time.Minute

// maxNameRunes bounds a display name (Keycloak's or the person's own).
const maxNameRunes = 64

// Policy is how a token's roles and a Telegram id translate into access and administration.
type Policy struct {
	ApproveRole string  // realm role that approves a new account at once (OIDC_APPROVE_ROLE)
	AdminRole   string  // realm role of the app's administrators (OIDC_ADMIN_ROLE)
	AdminTGIDs  []int64 // TELEGRAM_ADMIN_USERS: a Telegram admin who linked the app is an administrator there too
	// AIProvider is who recognises photos and texts on this server (GetServerInfo.ai_provider): an AI consent
	// given for another provider does not count (postgres.ConsentCovers). "" = not compared.
	AIProvider string
}

// Identity is what a verified token says about the person.
type Identity struct {
	Sub      string
	Issuer   string
	Name     string
	Username string
	Email    string
	Roles    []string
	IssuedAt time.Time // the token's iat; zero when it has none
}

var (
	// ErrNoAccount: the subject has no account and this call may not make one (only GetMe does).
	ErrNoAccount = errors.New("no account for this login")
	// ErrAccountDeleted: the subject deleted its account after this token was issued; signing in again
	// starts a new one.
	ErrAccountDeleted = errors.New("the account was deleted")
	// ErrTooManyAccounts: the subject deleted and remade its account too often today (hz-reason LIMIT).
	ErrTooManyAccounts = errors.New("the account was remade too often")
)

// Account is the resolved caller.
type Account struct {
	UserID      int64 // users.tg_user_id: the Telegram id, or negative for an app-only user
	Sub         string
	DisplayName string
	Username    string
	Email       string
	Access      domain.Access
	IsAdmin     bool
	Timezone    string
	Locale      string // users.locale: "ru" | "en", "" = never set (Russian)
	Consent     bool   // the AI consent is given (users.ai_consent_at), for the provider of Policy.AIProvider
	Created     bool   // this call created the account (first sight of the subject)
}

// Newcomer is what the administrators are told about a new account that waits for approval. Name and
// e-mail come from the token, and a person chooses both (a Google profile name, Keycloak's account console):
// EmailVerified says whether Keycloak checked the address; Username is the Keycloak login.
type Newcomer struct {
	UserID        int64
	Name          string
	Email         string
	EmailVerified bool
	Username      string
}

// Service is safe for concurrent use. Its in-memory guard (deleted subjects, notices to the administrators)
// is per instance: the API's gate and its AccountService share one (internal/rpc).
type Service struct {
	store  *postgres.Store
	objs   *objects.Client // nil: photos are not removed on deletion (logged)
	policy Policy
	log    *slog.Logger
	now    func() time.Time
	guard  *guard

	life         *Lifetime       // background photo removals run in it (SetLifetime)
	purgeBackoff []time.Duration // pauses between rounds of a photo removal; the last one repeats

	redeem *redeemLimiter // wrong invite codes (HZ_AUTH=local)
}

func New(store *postgres.Store, objs *objects.Client, policy Policy, log *slog.Logger) *Service {
	if log == nil {
		log = slog.Default()
	}
	return &Service{store: store, objs: objs, policy: policy, log: log, now: time.Now, guard: newGuard(),
		life: NewLifetime(), purgeBackoff: defaultPurgeBackoff, redeem: newRedeemLimiter()}
}

// SetClock replaces time.Now (tests, and rpc.Deps.Now).
func (s *Service) SetClock(now func() time.Time) {
	if now != nil {
		s.now = now
	}
}

// SetLifetime runs the background photo removals (PurgeLater) in l, whose End the process calls on its way
// out: what they have not removed by then is logged key by key. Call it before the service is used; without
// it they run until done.
func (s *Service) SetLifetime(l *Lifetime) {
	if l != nil {
		s.life = l
	}
}

// IsAdmin reports whether a user with these roles administers the app: a Telegram id of
// TELEGRAM_ADMIN_USERS or the admin role. (An administrator by invite is marked on the login itself,
// postgres.AccountRow.Admin.)
func (s *Service) IsAdmin(userID int64, roles []string) bool {
	return slices.Contains(s.policy.AdminTGIDs, userID) || hasRole(roles, s.policy.AdminRole)
}

func hasRole(roles []string, role string) bool {
	return role != "" && slices.Contains(roles, role)
}

// Resolve finds the account of a token's subject: ErrNoAccount when there is none, ErrAccountDeleted when
// the subject deleted it after the token was issued. Only GetMe makes an account (ResolveOrCreate), so a
// photo upload or a Health sync that lands after a deletion does not bring the account — and the name
// and e-mail — back. A pending account whose token gained the approve or the admin role is approved now; a
// blocked one stays blocked unless it is an administrator's. Administrators are always approved, as in
// the bot. last_seen_at (and Keycloak's username and e-mail, unless blocked) are refreshed at most every
// five minutes.
func (s *Service) Resolve(ctx context.Context, id Identity) (Account, error) {
	return s.resolve(ctx, id, false)
}

// ResolveOrCreate is Resolve that makes the account on first sight — AccountService.GetMe, "the first call
// after a Keycloak login" of the contract: an app-only user with access pending, or approved when the token
// carries the approve or the admin role, or while the door is open (`foodbot open-signup`). A subject that deleted its account gets a new one only with a
// token issued after the deletion (a new login or refresh), and not after recreateLimit deletions a day
// (ErrTooManyAccounts).
func (s *Service) ResolveOrCreate(ctx context.Context, id Identity) (Account, error) {
	return s.resolve(ctx, id, true)
}

func (s *Service) resolve(ctx context.Context, id Identity, create bool) (Account, error) {
	if id.Sub == "" {
		return Account{}, errors.New("resolve: empty subject")
	}
	row, err := s.store.AccountBySub(ctx, id.Sub)
	created := false
	if errors.Is(err, postgres.ErrAccountNotFound) {
		if err := s.mayCreate(id, create); err != nil {
			return Account{}, err
		}
		access := domain.AccessPending
		if hasRole(id.Roles, s.policy.ApproveRole) || hasRole(id.Roles, s.policy.AdminRole) {
			access = domain.AccessApproved
		}
		row, created, err = s.store.CreateAppAccount(ctx, postgres.NewAppAccount{
			Sub: id.Sub, Issuer: id.Issuer, Username: id.Username, DisplayName: DisplayNameOf(id), Email: id.Email,
			Access: access,
		})
	}
	if err != nil {
		return Account{}, fmt.Errorf("resolve %s: %w", id.Sub, err)
	}
	if created {
		s.log.InfoContext(ctx, "accounts: new app account", "user", row.UserID, "access", string(row.Access))
	}

	isAdmin := s.IsAdmin(row.UserID, id.Roles) || row.Admin
	promote := row.Access != domain.AccessApproved &&
		(isAdmin || (row.Access == domain.AccessPending && hasRole(id.Roles, s.policy.ApproveRole)))
	if promote {
		if err := s.store.SetAccess(ctx, row.UserID, domain.AccessApproved); err != nil {
			return Account{}, fmt.Errorf("approve %d: %w", row.UserID, err)
		}
		s.log.InfoContext(ctx, "accounts: approved by role", "user", row.UserID, "admin", isAdmin)
		row.Access = domain.AccessApproved
	}

	// A blocked account's record stays as the administrator left it: a deleted one keeps no name or
	// e-mail (postgres.DeleteAccountData), and signing in again must not store them anew.
	fresh := row.Access != domain.AccessBlocked
	changed := fresh && ((id.Username != "" && row.Username != id.Username) || (id.Email != "" && row.Email != id.Email))
	if !created && (row.LastSeenAt.IsZero() || s.now().Sub(row.LastSeenAt) >= touchEvery || changed) {
		username, email := row.Username, row.Email
		if fresh {
			username, email = orKeep(id.Username, row.Username), orKeep(id.Email, row.Email)
		}
		if err := s.store.TouchAccount(ctx, id.Sub, username, email); err != nil {
			// Bookkeeping only: the call itself goes on.
			s.log.WarnContext(ctx, "accounts: touch failed", "user", row.UserID, "err", err)
		} else {
			row.Username, row.Email = username, email
		}
	}
	return s.accountOf(row, isAdmin, created), nil
}

// mayCreate decides whether a subject without an account gets one from this call.
func (s *Service) mayCreate(id Identity, create bool) error {
	last, deletions := s.guard.deletions(id.Sub, s.now())
	// iat has whole seconds: a token from the second of the deletion counts as older.
	if deletions > 0 && !id.IssuedAt.After(last.Truncate(time.Second)) {
		return ErrAccountDeleted
	}
	if !create {
		return ErrNoAccount
	}
	if deletions >= recreateLimit {
		return ErrTooManyAccounts
	}
	return nil
}

// AllowAdminNotice says whether the administrators may be told now that the subject's new account waits for
// approval, and counts the notice if so: once a day per subject and noticesPerHour all together. why
// explains a refusal, for the log.
func (s *Service) AllowAdminNotice(sub string) (ok bool, why string) {
	return s.guard.allowNotice(sub, s.now())
}

// ResolveDev is the caller of a server without login (HZ_AUTH=off): one user for every call, created
// approved with consent, and an administrator so the admin screens can be tried locally.
func (s *Service) ResolveDev(ctx context.Context, userID int64) (Account, error) {
	row, err := s.store.EnsureDevAccount(ctx, userID)
	if err != nil {
		return Account{}, fmt.Errorf("dev account: %w", err)
	}
	return s.accountOf(row, true, false), nil
}

func (s *Service) accountOf(row postgres.AccountRow, isAdmin, created bool) Account {
	return Account{
		UserID:      row.UserID,
		Sub:         row.Sub,
		DisplayName: row.DisplayName,
		Username:    row.Username,
		Email:       row.Email,
		Access:      row.Access,
		IsAdmin:     isAdmin,
		Timezone:    row.Timezone,
		Locale:      row.Locale,
		Consent:     !row.ConsentAt.IsZero() && postgres.ConsentCovers(row.ConsentProvider, s.policy.AIProvider),
		Created:     created,
	}
}

func orKeep(fresh, old string) string {
	if fresh == "" {
		return old
	}
	return fresh
}

// DisplayNameOf picks how a new account is called: the name from Keycloak, else the username, else the
// e-mail's local part.
func DisplayNameOf(id Identity) string {
	for _, v := range []string{id.Name, id.Username, strings.SplitN(id.Email, "@", 2)[0]} {
		if v = CleanName(v); v != "" {
			return v
		}
	}
	return "Без имени"
}

// CleanName trims a display name, drops control characters and cuts it to 64 characters.
func CleanName(s string) string {
	s = strings.Map(func(r rune) rune {
		if r < 0x20 || r == 0x7f || (r >= 0x80 && r < 0xa0) {
			return ' '
		}
		return r
	}, s)
	s = strings.Join(strings.Fields(s), " ")
	if utf8.RuneCountInString(s) > maxNameRunes {
		s = strings.TrimSpace(string([]rune(s)[:maxNameRunes]))
	}
	return s
}

// DeleteAccount deletes the user's diary (a linked Telegram user's too: the app warns about it) and the
// account in one transaction — a blocked account leaves only the record of its block
// (postgres.DeleteAccountData) — and returns the photo keys to remove from storage (PurgeLater) once the
// caller no longer needs to wait. Keycloak keeps the login itself; the tokens it issued until now do not
// make a new account (Resolve). When the login was linked to a Telegram diary meanwhile (the call resolved
// it a moment before the link committed), nothing is deleted: postgres.ErrAccountMoved.
func (s *Service) DeleteAccount(ctx context.Context, userID int64, sub string) ([]string, error) {
	d, err := s.store.DeleteAccountData(ctx, userID, sub)
	if err != nil {
		return nil, fmt.Errorf("delete account %d: %w", userID, err)
	}
	if !d.KeptBlock && sub != "" {
		s.guard.noteDeleted(sub, s.now())
	}
	s.log.InfoContext(ctx, "accounts: account deleted", "user", userID, "photos", len(d.Keys), "block_kept", d.KeptBlock)
	return d.Keys, nil
}
