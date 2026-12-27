package objects

import (
	"context"
	"errors"
	"testing"
	"time"
)

// The degraded-mode contract: an unreachable backend must never be fatal,
// must fail fast once known-down, and must report every transition exactly
// once via OnChange (never for the initial probe).
func TestDegradedMode(t *testing.T) {
	// 127.0.0.1:1 — nothing listens there; connections are refused instantly.
	c, err := New(Config{Endpoint: "127.0.0.1:1", AccessKey: "a", SecretKey: "b", Bucket: "foodbot"})
	if err != nil {
		t.Fatalf("New must not fail on an unreachable endpoint (config only): %v", err)
	}
	if c.Available() {
		t.Fatal("fresh client must not claim availability before a probe")
	}

	var transitions []bool
	got := make(chan bool, 8)
	c.OnChange(func(up bool, _ error) { got <- up })

	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()

	// Initial probe fails → down, NO transition alert (it's the first state).
	if err := c.EnsureBucket(ctx); err == nil {
		t.Fatal("EnsureBucket against a closed port must fail")
	}
	if c.Available() {
		t.Fatal("must be unavailable after a failed probe")
	}
	select {
	case up := <-got:
		t.Fatalf("initial probe must not fire OnChange, got up=%v", up)
	case <-time.After(150 * time.Millisecond):
	}

	// Known-down: operations fail fast without touching the network.
	start := time.Now()
	if _, err := c.PutPhoto(ctx, 1, []byte("x"), "image/jpeg"); !errors.Is(err, ErrUnavailable) {
		t.Fatalf("PutPhoto while down: want ErrUnavailable, got %v", err)
	}
	if _, _, err := c.Get(ctx, "meals/1/x.jpg"); !errors.Is(err, ErrUnavailable) {
		t.Fatalf("Get while down: want ErrUnavailable, got %v", err)
	}
	if d := time.Since(start); d > 200*time.Millisecond {
		t.Fatalf("fail-fast path took %v, expected no network round-trip", d)
	}

	// Caller-side context errors must not flip state.
	c.record(context.Canceled)
	c.record(context.DeadlineExceeded)
	if c.Available() {
		t.Fatal("context errors must not change availability")
	}

	// Recovery → exactly one up=true alert; outage → exactly one up=false.
	c.record(nil)
	transitions = append(transitions, waitFor(t, got))
	c.record(nil) // still up: no duplicate alert
	select {
	case up := <-got:
		t.Fatalf("duplicate transition alert: up=%v", up)
	case <-time.After(150 * time.Millisecond):
	}
	c.record(errors.New("503 Service Temporarily Unavailable"))
	transitions = append(transitions, waitFor(t, got))

	if len(transitions) != 2 || transitions[0] != true || transitions[1] != false {
		t.Fatalf("want transitions [up down], got %v", transitions)
	}
	up, lastErr, _ := c.Status()
	if up || lastErr == nil {
		t.Fatalf("Status after outage: up=%v lastErr=%v", up, lastErr)
	}
}

func waitFor(t *testing.T, ch <-chan bool) bool {
	t.Helper()
	select {
	case v := <-ch:
		return v
	case <-time.After(2 * time.Second):
		t.Fatal("expected an OnChange transition, got none")
		return false
	}
}
