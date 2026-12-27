package accounts

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"errors"
	"fmt"
	"net/url"
	"strings"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// The Telegram import key (ADR-0001, A8): the bot's /app hands out a one-time code, the app presents it
// to AccountService.LinkTelegram.
const (
	LinkCodeTTL        = 15 * time.Minute
	linkCodesLive      = 3 // live keys per Telegram user; a fourth retires the oldest
	linkAttemptsMax    = 5 // wrong keys per Keycloak subject…
	linkAttemptsWindow = 10 * time.Minute
	codeLen            = 8
)

// crockford is Crockford's base32 alphabet: digits and letters without I, L, O and U, so a code read
// aloud or typed from a phone screen has nothing to confuse.
const crockford = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"

var (
	// ErrLinkCodeInvalid: the key is wrong, used or expired (hz-reason LINK_CODE_INVALID).
	ErrLinkCodeInvalid = errors.New("the import key is wrong, used or expired")
	// ErrLinkLimit: too many wrong keys from this account in ten minutes (LIMIT).
	ErrLinkLimit = errors.New("too many wrong import keys")
	// ErrAlreadyLinked: this account or that Telegram user is linked elsewhere (ALREADY_LINKED).
	ErrAlreadyLinked = errors.New("already linked")
	// ErrTelegramBlocked: the Telegram user behind the key is blocked; their diary cannot be imported.
	ErrTelegramBlocked = errors.New("the telegram user is blocked")
	// ErrAccountBlocked: a blocked account cannot get access by linking.
	ErrAccountBlocked = errors.New("the account is blocked")
)

// LinkPreview is what a link would move and join (LinkTelegramResponse.preview).
type LinkPreview struct {
	App           postgres.DataCounts // what the account made in the app and would be moved
	TelegramMeals int
	TelegramSince time.Time // first meal of the Telegram diary (or the first contact with the bot)
	TelegramName  string
}

// NeedsConfirmError: the key is good and the link would bind this login to that Telegram diary (moving
// whatever the account made in the app into it); nothing happens until the person confirms with
// confirm = true (hz-reason NEEDS_CONFIRM). It is the answer to every call without confirm, also for an
// account with no data at all: a key alone must never bind a login to someone's diary, because the app
// asks for the preview by itself as soon as a key is typed, pasted or filled in from a link.
type NeedsConfirmError struct{ Preview LinkPreview }

func (e *NeedsConfirmError) Error() string {
	return "linking moves the app's data: confirmation needed"
}

// LinkResult is a done link.
type LinkResult struct {
	UserID  int64 // the Telegram user the account belongs to now
	Preview LinkPreview
	// Merged: this very call bound the login to the Telegram user (not a repeat of a done link, nor a key of
	// the Telegram user the account already is): the Telegram user is told about it.
	Merged bool
}

// NewCode draws a key: 8 Crockford base32 characters, 40 bits from crypto/rand.
func NewCode() (string, error) {
	var b [5]byte
	if _, err := rand.Read(b[:]); err != nil {
		return "", fmt.Errorf("random: %w", err)
	}
	v := uint64(b[0])<<32 | uint64(b[1])<<24 | uint64(b[2])<<16 | uint64(b[3])<<8 | uint64(b[4])
	out := make([]byte, codeLen)
	for i := codeLen - 1; i >= 0; i-- {
		out[i] = crockford[v&31]
		v >>= 5
	}
	return string(out), nil
}

// FormatCode shows a normalised key as XXXX-XXXX.
func FormatCode(norm string) string {
	if len(norm) != codeLen {
		return norm
	}
	return norm[:4] + "-" + norm[4:]
}

// cyrillicLookalikes are letters a Russian keyboard types for the Latin ones of a key («НZ7К» for «HZ7K»).
var cyrillicLookalikes = map[rune]rune{
	'А': 'A', 'В': 'B', 'Е': 'E', 'К': 'K', 'М': 'M', 'Н': 'H', 'О': 'O', 'Р': 'P', 'С': 'C', 'Т': 'T',
	'Х': 'X', 'У': 'Y', 'З': '3',
	'а': 'A', 'в': 'B', 'е': 'E', 'к': 'K', 'м': 'M', 'н': 'H', 'о': 'O', 'р': 'P', 'с': 'C', 'т': 'T',
	'х': 'X', 'у': 'Y', 'з': '3',
}

// NormalizeCode turns what a person typed into the stored form: spaces and dashes go, letters are upper
// case (Cyrillic look-alikes become their Latin twins), O reads as 0 and I or L as 1. A whole link
// (…/link?code=XXXX-XXXX) is accepted too. ok is false unless exactly 8 characters of the alphabet remain.
func NormalizeCode(s string) (string, bool) { return normalizeCode(s, codeLen) }

// normalizeCode is NormalizeCode for a code of n characters (the import key's 8, an invite's 12).
func normalizeCode(s string, n int) (string, bool) {
	s = strings.TrimSpace(s)
	if i := strings.Index(s, "code="); i >= 0 {
		rest := s[i+len("code="):]
		if j := strings.IndexAny(rest, "&# \n"); j >= 0 {
			rest = rest[:j]
		}
		if v, err := url.QueryUnescape(rest); err == nil {
			rest = v
		}
		s = rest
	}
	var b strings.Builder
	for _, r := range s {
		switch {
		case r == ' ' || r == '-' || r == '\t' || r == '\u00a0' || r == '\u2009' || r == '\u2013' || r == '\u2014':
			continue
		case r >= 'a' && r <= 'z':
			r -= 'a' - 'A'
		}
		if l, ok := cyrillicLookalikes[r]; ok {
			r = l
		}
		switch r {
		case 'O':
			r = '0'
		case 'I', 'L':
			r = '1'
		}
		if r > 0x7f || !strings.ContainsRune(crockford, r) {
			return "", false
		}
		b.WriteRune(r)
	}
	if b.Len() != n {
		return "", false
	}
	return b.String(), true
}

func hashCode(norm string) []byte {
	h := sha256.Sum256([]byte(norm))
	return h[:]
}

// CreateLinkCode makes an import key for a Telegram user (the bot's /app) and returns it as XXXX-XXXX with
// its expiry. Only the sha256 of the key is stored; at most three keys of a user are alive at a time.
func (s *Service) CreateLinkCode(ctx context.Context, tgUserID int64) (string, time.Time, error) {
	if tgUserID <= 0 {
		return "", time.Time{}, fmt.Errorf("link code: %d is not a Telegram user", tgUserID)
	}
	now := s.now()
	expires := now.Add(LinkCodeTTL)
	for attempt := 0; ; attempt++ {
		norm, err := NewCode()
		if err != nil {
			return "", time.Time{}, err
		}
		err = s.store.InsertLinkCode(ctx, tgUserID, hashCode(norm), now, expires, linkCodesLive)
		if errors.Is(err, postgres.ErrLinkCodeTaken) && attempt < 3 {
			continue
		}
		if err != nil {
			return "", time.Time{}, fmt.Errorf("link code: %w", err)
		}
		return FormatCode(norm), expires, nil
	}
}

// LinkTelegram binds the account to the Telegram user who got the key from the bot; data the account made
// in the app moves into the Telegram diary. Without confirm nothing happens: a good key answers a
// *NeedsConfirmError with the preview (whose diary it is, what would move), whatever the account holds.
// Errors: ErrLinkLimit, ErrLinkCodeInvalid, ErrAlreadyLinked, ErrTelegramBlocked, ErrAccountBlocked.
// Repeating a link that succeeded (the answer was lost) succeeds, with or without confirm.
//
// The limit of linkAttemptsMax wrong keys in linkAttemptsWindow holds for calls at the same time too: every
// attempt takes a slot before its key is judged (postgres.ReserveLinkAttempt), and gives it back unless the
// key was wrong — a right key, a repeat, a refusal for another reason or a server error count nothing.
func (s *Service) LinkTelegram(ctx context.Context, acc Account, code string, confirm bool) (LinkResult, error) {
	if acc.Access == domain.AccessBlocked {
		return LinkResult{}, ErrAccountBlocked
	}
	now := s.now()
	ok, err := s.store.ReserveLinkAttempt(ctx, acc.Sub, now, now.Add(-linkAttemptsWindow), linkAttemptsMax)
	if err != nil {
		return LinkResult{}, err
	}
	if !ok {
		return LinkResult{}, ErrLinkLimit
	}
	res, wrong, err := s.link(ctx, acc, code, confirm, now)
	if wrong != "" {
		s.log.InfoContext(ctx, "accounts: wrong import key", "user", acc.UserID, "why", wrong)
		return LinkResult{}, ErrLinkCodeInvalid
	}
	// Not a wrong key: the slot goes back, also when the caller has gone meanwhile.
	rctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), 10*time.Second)
	defer cancel()
	if rerr := s.store.ReleaseLinkAttempt(rctx, acc.Sub, now); rerr != nil {
		s.log.WarnContext(ctx, "accounts: link attempt not given back (it counts as a wrong key)", "user", acc.UserID, "err", rerr)
	}
	return res, err
}

// link judges the key and does the link. wrong is set (why, for the log) when the key itself is wrong, used,
// expired or of no known Telegram user: that is what the limit counts.
func (s *Service) link(ctx context.Context, acc Account, code string, confirm bool, now time.Time) (res LinkResult, wrong string, err error) {
	norm, ok := NormalizeCode(code)
	if !ok {
		return LinkResult{}, "malformed", nil
	}
	hash := hashCode(norm)
	lc, err := s.store.LinkCode(ctx, hash)
	if errors.Is(err, postgres.ErrLinkCodeUnknown) {
		return LinkResult{}, "unknown", nil
	}
	if err != nil {
		return LinkResult{}, "", err
	}
	if !lc.UsedAt.IsZero() {
		// Used by this account, which now is that Telegram user: a repeat of a done link (the answer was
		// lost). The database decides, not acc, which may have been resolved just before the link committed.
		if lc.UsedBySub == acc.Sub {
			if row, err := s.store.AccountBySub(ctx, acc.Sub); err == nil && row.UserID == lc.TGUserID {
				res, err := s.linked(ctx, lc.TGUserID)
				return res, "", err
			}
		}
		return LinkResult{}, "used", nil
	}
	if !lc.ExpiresAt.After(now) {
		return LinkResult{}, "expired", nil
	}
	if lc.TGUserID == acc.UserID {
		// Linked to this very Telegram user before (another key): nothing to move.
		if err := s.store.MarkLinkCodeUsed(ctx, hash, acc.Sub, now); err != nil {
			return LinkResult{}, "", err
		}
		res, err := s.linked(ctx, lc.TGUserID)
		return res, "", err
	}
	if acc.UserID > 0 {
		return LinkResult{}, "", ErrAlreadyLinked
	}

	tg, err := s.store.GetUser(ctx, lc.TGUserID)
	if errors.Is(err, postgres.ErrUserNotFound) {
		return LinkResult{}, "no telegram user", nil
	}
	if err != nil {
		return LinkResult{}, "", err
	}
	if tg.Access == domain.AccessBlocked {
		return LinkResult{}, "", ErrTelegramBlocked
	}
	if row, err := s.store.AccountByUserID(ctx, lc.TGUserID); err == nil {
		if row.Sub == acc.Sub {
			// A repeat of this very call committed the link a moment ago (the app retried): that is success.
			res, err := s.linked(ctx, lc.TGUserID)
			return res, "", err
		}
		return LinkResult{}, "", ErrAlreadyLinked
	} else if !errors.Is(err, postgres.ErrAccountNotFound) {
		return LinkResult{}, "", err
	}

	preview, err := s.preview(ctx, acc.UserID, tg)
	if err != nil {
		return LinkResult{}, "", err
	}
	if !confirm {
		// Only a confirmed call binds the login, empty account or not (see NeedsConfirmError).
		return LinkResult{Preview: preview}, "", &NeedsConfirmError{Preview: preview}
	}

	err = s.store.MergeUsers(ctx, postgres.MergeParams{From: acc.UserID, Into: lc.TGUserID, Sub: acc.Sub, CodeHash: hash, Now: now})
	switch {
	case errors.Is(err, postgres.ErrLinkCodeUsed):
		// A repeat of this very call that won the race (a retry after a network error) used the key:
		// that is success. Used by anyone else is not.
		if again, gerr := s.store.LinkCode(ctx, hash); gerr == nil && again.UsedBySub == acc.Sub {
			if row, aerr := s.store.AccountBySub(ctx, acc.Sub); aerr == nil && row.UserID == again.TGUserID {
				res, err := s.linked(ctx, again.TGUserID)
				return res, "", err
			}
		}
		return LinkResult{}, "", ErrLinkCodeInvalid
	case errors.Is(err, postgres.ErrLinkCodeUnknown), errors.Is(err, postgres.ErrLinkCodeExpired):
		// Gone or expired a moment ago: not this person's typo, nothing counted.
		return LinkResult{}, "", ErrLinkCodeInvalid
	case errors.Is(err, postgres.ErrAccountLinked):
		return LinkResult{}, "", ErrAlreadyLinked
	case errors.Is(err, postgres.ErrTelegramBlocked):
		return LinkResult{}, "", ErrTelegramBlocked
	case err != nil:
		return LinkResult{}, "", fmt.Errorf("merge %d into %d: %w", acc.UserID, lc.TGUserID, err)
	}
	s.log.InfoContext(ctx, "accounts: linked to Telegram", "from", acc.UserID, "into", lc.TGUserID,
		"meals", preview.App.Meals, "water", preview.App.Water, "activities", preview.App.Activities, "receipts", preview.App.Receipts,
		"weights", preview.App.Weights, "photos", preview.App.Photos, "drafts", preview.App.Drafts, "step_days", preview.App.StepDays)
	return LinkResult{UserID: lc.TGUserID, Preview: preview, Merged: true}, "", nil
}

// linked is the answer for an account that is linked to the Telegram user already.
func (s *Service) linked(ctx context.Context, tgUserID int64) (LinkResult, error) {
	tg, err := s.store.GetUser(ctx, tgUserID)
	if err != nil {
		return LinkResult{}, err
	}
	preview, err := s.preview(ctx, 0, tg)
	if err != nil {
		return LinkResult{}, err
	}
	return LinkResult{UserID: tgUserID, Preview: preview}, nil
}

// preview counts the account's own data (appUser 0 = none) and summarises the Telegram diary.
func (s *Service) preview(ctx context.Context, appUser int64, tg domain.User) (LinkPreview, error) {
	var p LinkPreview
	if appUser != 0 {
		c, err := s.store.UserDataCounts(ctx, appUser)
		if err != nil {
			return LinkPreview{}, err
		}
		p.App = c
	}
	c, err := s.store.UserDataCounts(ctx, tg.TGUserID)
	if err != nil {
		return LinkPreview{}, err
	}
	p.TelegramMeals = c.Meals
	p.TelegramSince = c.FirstMealAt
	if p.TelegramSince.IsZero() {
		p.TelegramSince = tg.CreatedAt
	}
	p.TelegramName = telegramName(tg)
	return p, nil
}

func telegramName(u domain.User) string {
	name := strings.TrimSpace(u.FirstName)
	if un := strings.TrimSpace(u.Username); un != "" {
		if name == "" {
			return "@" + un
		}
		return name + " (@" + un + ")"
	}
	return name
}
