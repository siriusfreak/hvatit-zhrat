package accounts

import (
	"slices"
	"sync"
	"time"
)

// The guard is the part of the account policy that the database cannot hold once an account is gone: which
// subjects deleted their account lately, and which new accounts the administrators were already told about.
// It lives in the process (the API runs one), so a restart forgets it — which only ever lets a little more
// through, never locks anyone out. A deleted blocked account needs none of it: its block stays in the
// database (postgres.DeleteAccountData).
const (
	// deletionMemory is how long a deletion is remembered: far beyond an access token's lifetime (Keycloak's
	// are minutes), so every token of the session that deleted the account has expired by then.
	deletionMemory = 24 * time.Hour
	// recreateLimit: a subject that deleted its account this many times within deletionMemory gets no new
	// one until the oldest of those deletions is that old. Every new account stores the name and e-mail
	// from Keycloak again and may tell the administrators.
	recreateLimit = 3
	// noticeEvery: the administrators hear about a subject's new account at most once in this time…
	noticeEvery = 24 * time.Hour
	// …and about noticesPerHour new accounts an hour all together: a crowd of fresh logins must not flood
	// their Telegram (the bot's own chat limits). Accounts beyond it still wait in /pending.
	noticesPerHour = 10
	// guardMaxSubjects bounds what the guard remembers; past it the oldest entries are forgotten first.
	guardMaxSubjects = 10_000
)

type guard struct {
	mu      sync.Mutex
	deleted map[string][]time.Time // subject → its deletions within deletionMemory, oldest first
	noticed map[string]time.Time   // subject → the last notice about it
	notices []time.Time            // every notice within the last hour, oldest first
}

func newGuard() *guard {
	return &guard{deleted: map[string][]time.Time{}, noticed: map[string]time.Time{}}
}

// noteDeleted remembers that the subject deleted its account at now.
func (g *guard) noteDeleted(sub string, now time.Time) {
	g.mu.Lock()
	defer g.mu.Unlock()
	times := append(recent(g.deleted[sub], now, deletionMemory), now)
	if len(times) > recreateLimit {
		times = times[len(times)-recreateLimit:]
	}
	g.deleted[sub] = times
	if len(g.deleted) > guardMaxSubjects {
		g.pruneDeleted(now)
	}
}

// deletions returns the subject's last deletion within deletionMemory and how many there were.
func (g *guard) deletions(sub string, now time.Time) (last time.Time, n int) {
	g.mu.Lock()
	defer g.mu.Unlock()
	times := recent(g.deleted[sub], now, deletionMemory)
	if len(times) == 0 {
		delete(g.deleted, sub)
		return time.Time{}, 0
	}
	g.deleted[sub] = times
	return times[len(times)-1], len(times)
}

// allowNotice decides whether the administrators may hear about the subject's new account now, and if so
// counts the notice. why says what held it back.
func (g *guard) allowNotice(sub string, now time.Time) (ok bool, why string) {
	g.mu.Lock()
	defer g.mu.Unlock()
	if last, seen := g.noticed[sub]; seen && now.Sub(last) < noticeEvery {
		return false, "this login was announced within a day"
	}
	g.notices = recent(g.notices, now, time.Hour)
	if len(g.notices) >= noticesPerHour {
		return false, "too many new accounts this hour"
	}
	g.notices = append(g.notices, now)
	g.noticed[sub] = now
	if len(g.noticed) > guardMaxSubjects {
		g.pruneNoticed(now)
	}
	return true, ""
}

// recent keeps the times (oldest first) that are younger than window.
func recent(times []time.Time, now time.Time, window time.Duration) []time.Time {
	i := 0
	for i < len(times) && now.Sub(times[i]) >= window {
		i++
	}
	return times[i:]
}

// pruneDeleted forgets expired deletions, then, while still too many, the subjects of the oldest ones.
func (g *guard) pruneDeleted(now time.Time) {
	for sub, times := range g.deleted {
		if times = recent(times, now, deletionMemory); len(times) == 0 {
			delete(g.deleted, sub)
		} else {
			g.deleted[sub] = times
		}
	}
	if over := len(g.deleted) - guardMaxSubjects; over > 0 {
		last := func(sub string) time.Time { t := g.deleted[sub]; return t[len(t)-1] }
		for _, sub := range oldestFirst(g.deleted, last)[:over] {
			delete(g.deleted, sub)
		}
	}
}

// pruneNoticed forgets notices older than noticeEvery, then, while still too many, the oldest ones.
func (g *guard) pruneNoticed(now time.Time) {
	for sub, at := range g.noticed {
		if now.Sub(at) >= noticeEvery {
			delete(g.noticed, sub)
		}
	}
	if over := len(g.noticed) - guardMaxSubjects; over > 0 {
		for _, sub := range oldestFirst(g.noticed, func(sub string) time.Time { return g.noticed[sub] })[:over] {
			delete(g.noticed, sub)
		}
	}
}

func oldestFirst[V any](m map[string]V, at func(string) time.Time) []string {
	subs := make([]string, 0, len(m))
	for sub := range m {
		subs = append(subs, sub)
	}
	slices.SortFunc(subs, func(a, b string) int { return at(a).Compare(at(b)) })
	return subs
}
