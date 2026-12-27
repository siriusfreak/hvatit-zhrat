package diary

import (
	"context"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// DraftEvent says that a draft of the user changed (created, processed,
// corrected, confirmed, rejected): read it again.
type DraftEvent struct {
	UserID  int64
	DraftID int64
	// Resync: events may have been missed (the subscriber fell behind, or the
	// LISTEN connection was down) — re-read every open draft.
	Resync bool
}

// subBuffer is how far a subscriber may fall behind before it gets a Resync
// instead of every event.
const subBuffer = 64

// MaxWatchers bounds one person's subscriptions (WatchDrafts streams): a phone
// or two and a tablet. A new one beyond it closes the oldest, whose app
// reconnects if it is still there. Every event costs each subscription its own
// reads, so their number is what an account could multiply the database work by.
const MaxWatchers = 4

type subscriber struct {
	ch   chan DraftEvent
	lost bool   // an event did not fit: send a Resync first
	seq  uint64 // order of subscription, to find the oldest
}

// hub fans draft events out to the subscribers of their user.
type hub struct {
	mu   sync.Mutex
	subs map[int64]map[*subscriber]struct{}
	seq  uint64
}

func newHub() *hub { return &hub{subs: make(map[int64]map[*subscriber]struct{})} }

// subscribe adds a subscriber; one beyond MaxWatchers closes the user's oldest (its channel closes while
// its context is still alive: Watch's caller tells the two apart).
func (h *hub) subscribe(userID int64) *subscriber {
	s := &subscriber{ch: make(chan DraftEvent, subBuffer)}
	h.mu.Lock()
	defer h.mu.Unlock()
	h.seq++
	s.seq = h.seq
	subs := h.subs[userID]
	if subs == nil {
		subs = make(map[*subscriber]struct{})
		h.subs[userID] = subs
	}
	for len(subs) >= MaxWatchers {
		var oldest *subscriber
		for o := range subs {
			if oldest == nil || o.seq < oldest.seq {
				oldest = o
			}
		}
		delete(subs, oldest)
		close(oldest.ch)
	}
	subs[s] = struct{}{}
	return s
}

func (h *hub) unsubscribe(userID int64, s *subscriber) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if subs := h.subs[userID]; subs != nil {
		if _, ok := subs[s]; ok {
			delete(subs, s)
			close(s.ch)
		}
		if len(subs) == 0 {
			delete(h.subs, userID)
		}
	}
}

// deliver never blocks: a slow subscriber loses events and gets a Resync.
func deliver(s *subscriber, ev DraftEvent) {
	if s.lost {
		select {
		case s.ch <- DraftEvent{UserID: ev.UserID, Resync: true}:
			s.lost = false
		default:
			return
		}
	}
	select {
	case s.ch <- ev:
	default:
		s.lost = true
	}
}

func (h *hub) publish(ev DraftEvent) {
	h.mu.Lock()
	defer h.mu.Unlock()
	for s := range h.subs[ev.UserID] {
		deliver(s, ev)
	}
}

func (h *hub) resyncAll() {
	h.mu.Lock()
	defer h.mu.Unlock()
	for userID, subs := range h.subs {
		for s := range subs {
			deliver(s, DraftEvent{UserID: userID, Resync: true})
		}
	}
}

// Watch subscribes to the changes of the user's drafts until ctx ends, when
// the channel is closed. Events of other processes arrive through LISTEN. The
// channel also closes, with ctx still alive, when the user opened more than
// MaxWatchers subscriptions after this one.
func (s *Service) Watch(ctx context.Context, userID int64) <-chan DraftEvent {
	sub := s.hub.subscribe(userID)
	go func() {
		<-ctx.Done()
		s.hub.unsubscribe(userID, sub)
	}()
	return sub.ch
}

// changed publishes a change made by this process. While the LISTEN
// connection is up it delivers every change itself (ours included), so the
// local publish is only for when it is not.
func (s *Service) changed(userID, draftID int64) {
	if !s.listening.Load() {
		s.hub.publish(DraftEvent{UserID: userID, DraftID: draftID})
	}
}

// listen keeps a dedicated connection LISTENing on hz_drafts and reconnects
// with backoff. After a reconnect every subscriber gets a Resync: what
// happened in between was not heard.
func (s *Service) listen(ctx context.Context) {
	backoff := time.Second
	heardBefore := false
	for ctx.Err() == nil {
		conn, err := pgx.Connect(ctx, s.opts.DatabaseURL)
		if err == nil {
			if _, err = conn.Exec(ctx, "LISTEN "+postgres.DraftNotifyChannel); err != nil {
				closeConn(conn)
			}
		}
		if err != nil {
			if ctx.Err() != nil {
				return
			}
			s.log.Warn("drafts: LISTEN connection failed, retrying", "err", err, "in", backoff.String())
			if !sleepCtx(ctx, backoff) {
				return
			}
			backoff = min(2*backoff, 30*time.Second)
			continue
		}
		s.listening.Store(true)
		s.listenOnce.Do(func() { close(s.listenReady) })
		if heardBefore {
			s.hub.resyncAll()
			s.log.Info("drafts: LISTEN connection restored")
		}
		heardBefore = true
		backoff = time.Second
		for {
			n, err := conn.WaitForNotification(ctx)
			if err != nil {
				if ctx.Err() == nil {
					s.log.Warn("drafts: LISTEN connection lost", "err", err)
				}
				break
			}
			if userID, draftID, ok := parsePayload(n.Payload); ok {
				s.hub.publish(DraftEvent{UserID: userID, DraftID: draftID})
			}
		}
		s.listening.Store(false)
		// Changes made here while reconnecting are published locally; the
		// others' are lost, hence the Resync after the reconnect.
		s.hub.resyncAll()
		closeConn(conn)
	}
}

func closeConn(conn *pgx.Conn) {
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	_ = conn.Close(ctx)
}

// parsePayload reads "<user_id>:<draft_id>".
func parsePayload(p string) (userID, draftID int64, ok bool) {
	u, d, found := strings.Cut(p, ":")
	if !found {
		return 0, 0, false
	}
	userID, err1 := strconv.ParseInt(u, 10, 64)
	draftID, err2 := strconv.ParseInt(d, 10, 64)
	return userID, draftID, err1 == nil && err2 == nil
}

func sleepCtx(ctx context.Context, d time.Duration) bool {
	t := time.NewTimer(d)
	defer t.Stop()
	select {
	case <-ctx.Done():
		return false
	case <-t.C:
		return true
	}
}
