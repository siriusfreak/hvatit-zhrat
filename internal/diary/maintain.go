package diary

import (
	"context"
	"errors"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// maintain runs once at start (drafts left in processing by a process that
// died) and then every MaintainEvery: stale claims back to the queue, and
// the auto-confirmation of confident drafts.
func (s *Service) maintain(ctx context.Context) {
	s.maintainOnce(ctx)
	t := time.NewTicker(s.opts.MaintainEvery)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-t.C:
			s.maintainOnce(ctx)
		}
	}
}

func (s *Service) maintainOnce(ctx context.Context) {
	s.reclaimStale(ctx)
	s.autoConfirm(ctx)
}

// reclaimStale re-queues drafts whose worker vanished (a crash, a kill; a
// normal shutdown puts them back itself) and fails those that keep losing it.
func (s *Service) reclaimStale(ctx context.Context) {
	refs, err := s.store.DraftRequeueStale(ctx, s.opts.StaleAfter, s.opts.MaxAttempts, msgGaveUp.RU, lineRetrying.RU)
	if err != nil {
		if ctx.Err() == nil {
			s.log.Warn("drafts: stale reclaim failed", "err", err)
		}
		return
	}
	queued := false
	for _, r := range refs {
		s.log.Warn("drafts: stale processing draft reclaimed", "draft", r.ID, "user", r.UserID, "status", r.Status)
		s.changed(r.UserID, r.ID)
		queued = queued || r.Status == postgres.DraftQueued
	}
	if queued {
		s.kick()
	}
}

// autoConfirm saves the drafts their owners let the server confirm by itself
// (users.auto_confirm_hours > 0): confident, no question, ready long enough.
func (s *Service) autoConfirm(ctx context.Context) {
	refs, err := s.store.DraftAutoConfirmCandidates(ctx, 100)
	if err != nil {
		if ctx.Err() == nil {
			s.log.Warn("drafts: auto-confirm query failed", "err", err)
		}
		return
	}
	for _, r := range refs {
		// The owner may have been blocked since the query (an administrator's click): checked again right
		// before the server writes into their diary on its own.
		owner, err := s.store.DraftOwnerOf(ctx, r.UserID)
		if err != nil || owner.Access != domain.AccessApproved || !s.consents(owner) {
			if err != nil && ctx.Err() == nil && !errors.Is(err, postgres.ErrUserNotFound) {
				s.log.Warn("drafts: auto-confirm owner check failed", "draft", r.ID, "user", r.UserID, "err", err)
			}
			continue
		}
		c, err := s.confirm(ctx, r.UserID, r.ID, r.Version, time.Time{}, threadAutoConfirm)
		if err != nil {
			if ctx.Err() != nil {
				return
			}
			// Changed meanwhile (the person acted, a re-run started): next time.
			if k := KindOf(err); k == KindStale || k == KindState {
				continue
			}
			s.log.Warn("drafts: auto-confirm failed", "draft", r.ID, "user", r.UserID, "err", err)
			continue
		}
		s.log.Info("drafts: auto-confirmed", "draft", r.ID, "user", r.UserID, "meals", c.Draft.MealIDs)
	}
}
