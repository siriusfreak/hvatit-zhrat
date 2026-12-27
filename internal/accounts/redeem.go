package accounts

import (
	"net/netip"
	"slices"
	"sync"
	"time"
)

// The limit of wrong invite codes (RedeemInvite): per client — an IPv4 address, or the /56 network of an
// IPv6 one (what a home connection is delegated; a single client can fill it with addresses) — and for the
// whole server. Over the server's count only the clients that already sent a wrong code in the window are
// held back: anyone else still gets in, so nobody can lock the sign-in of a whole server by sending wrong
// codes from many addresses. Guessing stays hopeless either way: 60 bits against a handful of live invites.
// The limit lives in the process, like the guard: a restart forgets it, which lets a little more through and
// never locks anyone out. Bounds and window are fields so a test can tighten them.
const (
	redeemWindow       = 15 * time.Minute
	redeemPerClient    = 10  // wrong codes of one client per window: plenty for typos
	redeemGlobal       = 300 // wrong codes of everybody per window, beyond which those who erred wait
	redeemMaxClients   = 10_000
	redeemIPv6Prefix   = 56
	unknownClientKeyID = "unknown"
)

type redeemLimiter struct {
	mu        sync.Mutex
	window    time.Duration
	perClient int
	global    int
	clients   map[string][]time.Time // client key → wrong attempts within the window, oldest first
	all       []time.Time
}

func newRedeemLimiter() *redeemLimiter {
	return &redeemLimiter{window: redeemWindow, perClient: redeemPerClient, global: redeemGlobal, clients: map[string][]time.Time{}}
}

// SetRedeemLimits replaces the limit of wrong invite codes: perClient per client address, global for the
// server, both within window (tests).
func (s *Service) SetRedeemLimits(perClient, global int, window time.Duration) {
	s.redeem.mu.Lock()
	defer s.redeem.mu.Unlock()
	s.redeem.perClient, s.redeem.global, s.redeem.window = max(perClient, 1), max(global, 1), max(window, time.Second)
}

// clientKey is what the limit counts by: the address for IPv4, the /56 for IPv6, "unknown" without one.
func clientKey(ip string) string {
	a, err := netip.ParseAddr(ip)
	if err != nil {
		if ip == "" {
			return unknownClientKeyID
		}
		return ip
	}
	a = a.Unmap()
	if a.Is6() {
		if p, err := a.Prefix(redeemIPv6Prefix); err == nil {
			return p.String()
		}
	}
	return a.String()
}

// reserve takes a slot for one attempt: release gives it back (the code was right, or the attempt failed
// for another reason). release is nil when the client is at its limit, or the server at its and this client
// sent a wrong code in the window already; why says which.
func (l *redeemLimiter) reserve(ip string, now time.Time) (release func(), why string) {
	key := clientKey(ip)
	l.mu.Lock()
	defer l.mu.Unlock()
	l.all = recent(l.all, now, l.window)
	mine := recent(l.clients[key], now, l.window)
	switch {
	case len(mine) >= l.perClient:
		l.clients[key] = mine
		return nil, "client"
	case len(l.all) >= l.global && len(mine) > 0:
		l.clients[key] = mine
		return nil, "server"
	}
	l.clients[key] = append(mine, now)
	l.all = append(l.all, now)
	if over := len(l.all) - 2*l.global; over > 0 {
		// Past the count only "at or over the limit" matters: the newest keep it, memory stays bounded while
		// fresh addresses keep coming.
		l.all = slices.Delete(l.all, 0, over)
	}
	if len(l.clients) > redeemMaxClients {
		l.prune(now)
	}
	var once sync.Once
	return func() {
		once.Do(func() {
			l.mu.Lock()
			defer l.mu.Unlock()
			l.clients[key] = dropOne(l.clients[key], now)
			if len(l.clients[key]) == 0 {
				delete(l.clients, key)
			}
			l.all = dropOne(l.all, now)
		})
	}, ""
}

// prune forgets clients without attempts in the window, then, while still too many, the oldest ones.
func (l *redeemLimiter) prune(now time.Time) {
	for k, times := range l.clients {
		if times = recent(times, now, l.window); len(times) == 0 {
			delete(l.clients, k)
		} else {
			l.clients[k] = times
		}
	}
	if over := len(l.clients) - redeemMaxClients; over > 0 {
		last := func(k string) time.Time { t := l.clients[k]; return t[len(t)-1] }
		for _, k := range oldestFirst(l.clients, last)[:over] {
			delete(l.clients, k)
		}
	}
}

// dropOne removes one occurrence of at (the most recent one) from times.
func dropOne(times []time.Time, at time.Time) []time.Time {
	for i := len(times) - 1; i >= 0; i-- {
		if times[i].Equal(at) {
			return slices.Delete(times, i, i+1)
		}
	}
	return times
}
