package postgres

import (
	"context"
	"net/url"
	"os"
	"sync"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// doorStore is a store on a schema of its own: the door is one for the whole server, and the other packages'
// tests make pending accounts in the shared database at the same time.
func doorStore(t *testing.T) (*Store, context.Context) {
	t.Helper()
	shared, ctx := testStore(t)
	schema := "door_" + time.Now().UTC().Format("20060102150405_000000000")
	if _, err := shared.pool.Exec(ctx, `CREATE SCHEMA `+schema); err != nil {
		t.Fatal(err)
	}
	u, err := url.Parse(os.Getenv("FOODBOT_TEST_DATABASE_URL"))
	if err != nil {
		t.Fatal(err)
	}
	q := u.Query()
	q.Set("search_path", schema)
	u.RawQuery = q.Encode()
	s, err := NewStore(ctx, u.String())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		_ = s.Close()
		_, _ = shared.pool.Exec(context.Background(), `DROP SCHEMA `+schema+` CASCADE`)
	})
	return s, ctx
}

func TestOpenSignup(t *testing.T) {
	s, ctx := doorStore(t)
	add := func(sub string, access domain.Access) AccountRow {
		t.Helper()
		row, _, err := s.CreateAppAccount(ctx, NewAppAccount{Sub: sub, Issuer: "iss", DisplayName: sub, Access: access})
		if err != nil {
			t.Fatal(err)
		}
		return row
	}
	used := func() int {
		t.Helper()
		o, _, err := s.OpenSignup(ctx)
		if err != nil {
			t.Fatal(err)
		}
		return o.Used
	}

	if _, ok, err := s.OpenSignup(ctx); ok || err != nil {
		t.Fatalf("a door nobody opened: %v %v", ok, err)
	}
	if a := add("before", domain.AccessPending); a.Access != domain.AccessPending {
		t.Fatalf("closed door let in: %s", a.Access)
	}

	// 20 people at once for 5 places: exactly 5 get in.
	if o, err := s.SetOpenSignup(ctx, 5, time.Now().Add(time.Hour)); err != nil || !o.Open(time.Now()) || o.Slots != 5 {
		t.Fatalf("open: %+v %v", o, err)
	}
	var wg sync.WaitGroup
	var mu sync.Mutex
	in := 0
	for i := 0; i < 20; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			row, created, err := s.CreateAppAccount(ctx, NewAppAccount{Sub: uniq("rush") + string(rune('a'+i)), Issuer: "iss", Access: domain.AccessPending})
			mu.Lock()
			defer mu.Unlock()
			if err != nil || !created {
				t.Errorf("rush: %v %v", created, err)
			}
			if row.Access == domain.AccessApproved {
				in++
			}
		}()
	}
	wg.Wait()
	if in != 5 || used() != 5 {
		t.Fatalf("%d got in, %d places taken, want 5", in, used())
	}

	// One person's simultaneous first calls take one place; whoever is approved anyway, and those here, take none.
	if _, err := s.SetOpenSignup(ctx, 5, time.Now().Add(time.Hour)); err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 8; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			row, _, err := s.CreateAppAccount(ctx, NewAppAccount{Sub: "same", Issuer: "iss", Access: domain.AccessPending})
			if err != nil || row.Access != domain.AccessApproved {
				t.Errorf("same: %+v %v", row, err)
			}
		}()
	}
	wg.Wait()
	add("role", domain.AccessApproved)
	if a := add("before", domain.AccessPending); a.Access != domain.AccessPending {
		t.Fatalf("an account from before the door: %s", a.Access)
	}
	if n := used(); n != 1 {
		t.Fatalf("%d places taken, want 1", n)
	}

	if err := s.CloseOpenSignup(ctx); err != nil {
		t.Fatal(err)
	}
	if a := add("after", domain.AccessPending); a.Access != domain.AccessPending {
		t.Fatalf("closed door let in: %s", a.Access)
	}
	if o, _, _ := s.OpenSignup(ctx); o.Open(time.Now()) || o.Used != 1 {
		t.Fatalf("closed: %+v", o)
	}
	if _, err := s.SetOpenSignup(ctx, 5, time.Now().Add(-time.Second)); err != nil {
		t.Fatal(err)
	}
	if a := add("late", domain.AccessPending); a.Access != domain.AccessPending {
		t.Fatalf("a door past its time let in: %s", a.Access)
	}
}
