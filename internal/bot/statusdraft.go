package bot

import (
	"context"
	"fmt"
	"sync"
	"time"
)

// heartbeatEvery — how often the live status draft is re-sent. Telegram drops
// an ephemeral draft ~30 s after its last update, so anything shorter keeps the
// "thinking…" bubble alive through long vision/reasoning calls.
const heartbeatEvery = 12 * time.Second

// heartbeats maps draftID → statusDraft so finalize() can stop the heartbeat
// right before the final message goes out. (A draft re-sent AFTER the answer
// would pop the bubble back up for another 30 s.)
var heartbeats sync.Map

// statusDraft owns one ephemeral status draft for a turn: it dedups status
// updates and re-sends the current status with an elapsed-time suffix every
// heartbeatEvery, so the user always sees that work is in progress.
type statusDraft struct {
	s       *Service
	ctx     context.Context
	chatID  int64
	draftID int64
	started time.Time

	mu      sync.Mutex
	last    string
	stopped bool
	stopCh  chan struct{}
}

// newStatusDraft starts a heartbeat for draftID. draftID == 0 (no draft could
// be created) yields an inert object whose methods are safe no-ops.
func (s *Service) newStatusDraft(ctx context.Context, chatID, draftID int64) *statusDraft {
	d := &statusDraft{
		s:       s,
		ctx:     ctx,
		chatID:  chatID,
		draftID: draftID,
		started: time.Now(),
		stopCh:  make(chan struct{}),
	}
	if draftID == 0 {
		d.stopped = true
		return d
	}
	heartbeats.Store(draftID, d)
	go d.loop()
	return d
}

// set publishes a new status line (no-op if empty, unchanged, or stopped).
func (d *statusDraft) set(status string) {
	d.mu.Lock()
	if d.stopped || status == "" || status == d.last {
		d.mu.Unlock()
		return
	}
	d.last = status
	d.mu.Unlock()
	d.send(status)
}

func (d *statusDraft) send(text string) {
	if err := d.s.tg.SendRichDraft(d.ctx, d.chatID, d.draftID, text, false); err != nil {
		d.s.logger.Debug("status draft failed", "err", err)
	}
}

func (d *statusDraft) loop() {
	t := time.NewTicker(heartbeatEvery)
	defer t.Stop()
	for {
		select {
		case <-d.stopCh:
			return
		case <-d.ctx.Done():
			return
		case <-t.C:
			d.mu.Lock()
			if d.stopped {
				d.mu.Unlock()
				return
			}
			last := d.last
			d.mu.Unlock()
			if last == "" {
				last = "🤔 Думаю…"
			}
			d.send(fmt.Sprintf("%s <i>· %d с</i>", last, int(time.Since(d.started).Seconds())))
		}
	}
}

// stop ends the heartbeat (idempotent).
func (d *statusDraft) stop() {
	d.mu.Lock()
	if d.stopped {
		d.mu.Unlock()
		return
	}
	d.stopped = true
	close(d.stopCh)
	d.mu.Unlock()
	heartbeats.Delete(d.draftID)
}

// stopHeartbeat stops the heartbeat registered for draftID, if any.
func stopHeartbeat(draftID int64) {
	if draftID == 0 {
		return
	}
	if v, ok := heartbeats.Load(draftID); ok {
		v.(*statusDraft).stop()
	}
}
