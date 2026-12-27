package accounts

import (
	"fmt"
	"testing"
	"time"
)

func TestGuardDeletions(t *testing.T) {
	g := newGuard()
	t0 := time.Date(2026, 12, 26, 10, 0, 0, 0, time.UTC)
	if _, n := g.deletions("a", t0); n != 0 {
		t.Fatal("nothing deleted yet")
	}
	g.noteDeleted("a", t0)
	g.noteDeleted("a", t0.Add(time.Hour))
	if last, n := g.deletions("a", t0.Add(2*time.Hour)); n != 2 || !last.Equal(t0.Add(time.Hour)) {
		t.Fatalf("two deletions: last %v, n %d", last, n)
	}
	if _, n := g.deletions("b", t0); n != 0 {
		t.Fatal("another subject")
	}
	// A day after the first one, only the second counts; a day after that, none.
	if _, n := g.deletions("a", t0.Add(24*time.Hour)); n != 1 {
		t.Fatalf("a day later: %d", n)
	}
	if _, n := g.deletions("a", t0.Add(25*time.Hour)); n != 0 {
		t.Fatalf("two days later: %d", n)
	}
	// More than recreateLimit deletions: the newest recreateLimit are kept.
	for i := range recreateLimit + 2 {
		g.noteDeleted("c", t0.Add(time.Duration(i)*time.Minute))
	}
	if last, n := g.deletions("c", t0.Add(time.Hour)); n != recreateLimit || !last.Equal(t0.Add(time.Duration(recreateLimit+1)*time.Minute)) {
		t.Fatalf("capped: last %v, n %d", last, n)
	}
}

func TestGuardNotices(t *testing.T) {
	g := newGuard()
	t0 := time.Date(2026, 12, 26, 10, 0, 0, 0, time.UTC)
	if ok, _ := g.allowNotice("a", t0); !ok {
		t.Fatal("the first notice about a login goes out")
	}
	if ok, why := g.allowNotice("a", t0.Add(time.Hour)); ok || why == "" {
		t.Fatal("the same login again within a day: no second notice")
	}
	if ok, _ := g.allowNotice("a", t0.Add(24*time.Hour)); !ok {
		t.Fatal("a day later it may be told again")
	}
	// At most noticesPerHour for everyone together (one of them went out at t0+24h).
	sent := 1
	for i := range noticesPerHour + 5 {
		if ok, _ := g.allowNotice(fmt.Sprintf("crowd-%d", i), t0.Add(24*time.Hour+time.Duration(i)*time.Second)); ok {
			sent++
		}
	}
	if sent != noticesPerHour {
		t.Fatalf("an hour of fresh logins: %d notices, want %d", sent, noticesPerHour)
	}
	// The next hour has room again; a refused login was not counted as told.
	if ok, _ := g.allowNotice("crowd-14", t0.Add(25*time.Hour+time.Minute)); !ok {
		t.Fatal("a refused notice must not use up the login's day")
	}
}

func TestGuardMemoryIsBounded(t *testing.T) {
	g := newGuard()
	t0 := time.Date(2026, 12, 26, 10, 0, 0, 0, time.UTC)
	for i := range guardMaxSubjects + 50 {
		at := t0.Add(time.Duration(i) * time.Millisecond)
		g.noteDeleted(fmt.Sprintf("s-%d", i), at)
		g.noticed[fmt.Sprintf("s-%d", i)] = at
	}
	g.pruneNoticed(t0.Add(time.Hour))
	if len(g.deleted) > guardMaxSubjects || len(g.noticed) > guardMaxSubjects {
		t.Fatalf("remembered %d deletions, %d notices", len(g.deleted), len(g.noticed))
	}
	// The oldest go first.
	if _, n := g.deletions("s-0", t0.Add(time.Hour)); n != 0 {
		t.Fatal("the oldest deletion should have been forgotten")
	}
	if _, n := g.deletions(fmt.Sprintf("s-%d", guardMaxSubjects+49), t0.Add(time.Hour)); n != 1 {
		t.Fatal("the newest deletion must stay")
	}
	// Expired entries go before anything else.
	g2 := newGuard()
	g2.noteDeleted("old", t0)
	for i := range guardMaxSubjects {
		g2.noteDeleted(fmt.Sprintf("n-%d", i), t0.Add(25*time.Hour))
	}
	if len(g2.deleted) != guardMaxSubjects {
		t.Fatalf("after pruning the expired one: %d", len(g2.deleted))
	}
	if _, ok := g2.deleted["old"]; ok {
		t.Fatal("the expired deletion must go first")
	}
}
