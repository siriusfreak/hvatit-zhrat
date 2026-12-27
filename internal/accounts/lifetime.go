package accounts

import (
	"context"
	"sync"
	"time"
)

// Lifetime is the span of a process's background work — here the photo removals of deleted accounts
// (PurgeLater). Work started with Go gets its context; End cancels it and waits for the work to wind down
// (a removal then logs the keys it leaves), so nothing is cut off silently when the process exits.
type Lifetime struct {
	ctx    context.Context
	cancel context.CancelFunc
	mu     sync.Mutex
	ended  bool
	wg     sync.WaitGroup
}

func NewLifetime() *Lifetime {
	ctx, cancel := context.WithCancel(context.Background())
	return &Lifetime{ctx: ctx, cancel: cancel}
}

// Go runs f in the background with the lifetime's context. Once End was called, f runs right here with a
// context that is already over.
func (l *Lifetime) Go(f func(ctx context.Context)) {
	l.mu.Lock()
	if l.ended {
		l.mu.Unlock()
		f(l.ctx)
		return
	}
	l.wg.Add(1)
	l.mu.Unlock()
	go func() {
		defer l.wg.Done()
		f(l.ctx)
	}()
}

// End cancels the background work and waits at most timeout for it to return; false when some did not.
func (l *Lifetime) End(timeout time.Duration) bool {
	l.mu.Lock()
	l.ended = true
	l.mu.Unlock()
	l.cancel()
	done := make(chan struct{})
	go func() {
		l.wg.Wait()
		close(done)
	}()
	select {
	case <-done:
		return true
	case <-time.After(timeout):
		return false
	}
}
