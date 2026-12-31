package rpc

import (
	"context"
	"sync"
	"time"

	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
)

// aiQuota bounds what one account may ask of the model. Every call that starts a model run takes one from
// the account's bucket, which refills one run every aiRefill up to aiBurst; the calls that wait for the
// model inline (a receipt, a recipe, a receipt fix) run a few at a time per account and in all. The API
// key is shared with the household's other agents, so its rate limit and its budget are everybody's.
//
// The buckets live in the process: a restart refills them. What a person creates is bounded in the
// database as well (diary.Options.DraftsPerDay, QueuedPerUser).
type aiQuota struct {
	burst      float64
	refill     time.Duration
	inline     chan struct{}
	perAccount int
	now        func() time.Time

	mu      sync.Mutex
	buckets map[int64]*aiBucket
	running map[int64]int
}

type aiBucket struct {
	runs float64
	at   time.Time
}

const (
	aiBurst         = 60              // runs an account may start at once (a day's backlog of corrections)
	aiRefill        = 4 * time.Minute // one run back every aiRefill: 360 a day
	aiInlineAtOnce  = 4               // inline model calls in all
	aiInlinePerUser = 2               // inline model calls of one account
)

var (
	msgAIQuota = i18n.T("Слишком много запросов к ИИ подряд — подождите несколько минут и попробуйте снова", "Too many AI requests in a row — wait a few minutes and try again")
	msgAIBusy  = i18n.T("ИИ сейчас занят другими запросами — попробуйте через минуту", "The AI is busy with other requests right now — try again in a minute")
)

func newAIQuota(now func() time.Time) *aiQuota {
	if now == nil {
		now = time.Now
	}
	return &aiQuota{burst: aiBurst, refill: aiRefill, inline: make(chan struct{}, aiInlineAtOnce), perAccount: aiInlinePerUser,
		now: now, buckets: map[int64]*aiBucket{}, running: map[int64]int{}}
}

// take spends one run of the account; false when its bucket is empty.
func (q *aiQuota) take(userID int64) bool {
	q.mu.Lock()
	defer q.mu.Unlock()
	now := q.now()
	b := q.buckets[userID]
	if b == nil {
		if len(q.buckets) > 10_000 {
			q.forgetFull(now)
		}
		b = &aiBucket{runs: q.burst, at: now}
		q.buckets[userID] = b
	}
	if d := now.Sub(b.at); d > 0 {
		b.runs = min(q.burst, b.runs+float64(d)/float64(q.refill))
		b.at = now
	}
	if b.runs < 1 {
		return false
	}
	b.runs--
	return true
}

// forgetFull drops the buckets that have refilled completely: they would start full again anyway.
func (q *aiQuota) forgetFull(now time.Time) {
	for id, b := range q.buckets {
		if b.runs+float64(now.Sub(b.at))/float64(q.refill) >= q.burst {
			delete(q.buckets, id)
		}
	}
}

// inlineTurn waits for a turn of an inline model call: one of the account's (refused at once beyond
// aiInlinePerUser) and one of all (waited for while ctx allows).
func (q *aiQuota) inlineTurn(ctx context.Context, userID int64) (func(), error) {
	q.mu.Lock()
	if q.running[userID] >= q.perAccount {
		q.mu.Unlock()
		return nil, status.Error(codes.ResourceExhausted, say(ctx, msgAIBusy))
	}
	q.running[userID]++
	q.mu.Unlock()
	leave := func() {
		q.mu.Lock()
		if q.running[userID]--; q.running[userID] <= 0 {
			delete(q.running, userID)
		}
		q.mu.Unlock()
	}
	select {
	case q.inline <- struct{}{}:
	case <-ctx.Done():
		leave()
		return nil, status.FromContextError(ctx.Err()).Err()
	}
	return func() {
		<-q.inline
		leave()
	}, nil
}

// spendAI takes one model run of the caller (no quota configured: nothing to take).
func (d *Deps) spendAI(ctx context.Context, c Caller) error {
	if d == nil || d.quota == nil {
		return nil
	}
	if !d.quota.take(c.UserID) {
		diaryLog(d).WarnContext(ctx, "rpc: AI quota of an account spent", "user", c.UserID)
		return StatusReason(ctx, codes.ResourceExhausted, hzv1.Reason_REASON_LIMIT, say(ctx, msgAIQuota))
	}
	return nil
}

// inlineAI is spendAI and a turn of an inline model call; release gives the turn back.
func (d *Deps) inlineAI(ctx context.Context, c Caller) (release func(), err error) {
	if err := d.spendAI(ctx, c); err != nil {
		return nil, err
	}
	if d == nil || d.quota == nil {
		return func() {}, nil
	}
	return d.quota.inlineTurn(ctx, c.UserID)
}
