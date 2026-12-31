package diary

import (
	"context"
	"errors"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// PhotoInfo is one photo of a draft as the app shows it.
type PhotoInfo struct {
	Key     string
	TakenAt time.Time // zero = unknown
	Width   int       // 0 = unknown
	Height  int
}

// View is a draft with what the API shows next to it.
type View struct {
	postgres.Draft
	Photos     []PhotoInfo
	Receipt    *domain.Receipt   // RECEIPT drafts, and photo drafts that also held a receipt
	EditBefore *domain.MealEntry // EDIT drafts: the saved meal as it is now
	// PhotoDims has the size of every photo of the draft and of its proposal.
	PhotoDims map[string]PhotoInfo
}

// GetDraft returns one of the user's drafts.
func (s *Service) GetDraft(ctx context.Context, userID, draftID int64) (View, error) {
	d, err := s.store.DraftGet(ctx, userID, draftID)
	if errors.Is(err, postgres.ErrDraftNotFound) {
		return View{}, fail(KindNotFound, msgDraftNotFound)
	}
	if err != nil {
		return View{}, err
	}
	return s.view(ctx, d)
}

// ListDrafts returns the user's open drafts (or all of them), newest capture
// first, and how many wait for the person.
func (s *Service) ListDrafts(ctx context.Context, userID int64, includeClosed bool, limit int) ([]View, int, error) {
	if limit <= 0 {
		limit = 50
	}
	if limit > 200 {
		limit = 200
	}
	drafts, err := s.store.DraftList(ctx, userID, includeClosed, limit)
	if err != nil {
		return nil, 0, err
	}
	views, err := s.views(ctx, userID, drafts)
	if err != nil {
		return nil, 0, err
	}
	n, err := s.store.DraftOpenCount(ctx, userID)
	if err != nil {
		return nil, 0, err
	}
	return views, n, nil
}

// OpenCount is how many drafts wait for the person (ready, needs_answer,
// failed).
func (s *Service) OpenCount(ctx context.Context, userID int64) (int, error) {
	return s.store.DraftOpenCount(ctx, userID)
}

// ClosedSince returns the user's drafts confirmed or rejected at or after
// since, oldest change first: a watcher that may have missed changes (a
// Resync event) re-sends them along with the open drafts, so the app learns
// that they left the inbox.
func (s *Service) ClosedSince(ctx context.Context, userID int64, since time.Time) ([]View, error) {
	drafts, err := s.store.DraftListClosedSince(ctx, userID, since, 200)
	if err != nil {
		return nil, err
	}
	return s.views(ctx, userID, drafts)
}

func (s *Service) view(ctx context.Context, d postgres.Draft) (View, error) {
	vs, err := s.views(ctx, d.UserID, []postgres.Draft{d})
	if err != nil {
		return View{}, err
	}
	return vs[0], nil
}

// views loads, in one query each, the receipts, the edited meals and the
// photo sizes the drafts refer to.
func (s *Service) views(ctx context.Context, userID int64, drafts []postgres.Draft) ([]View, error) {
	var receiptIDs, mealIDs []int64
	var keys []string
	for _, d := range drafts {
		if d.ReceiptID > 0 {
			receiptIDs = append(receiptIDs, d.ReceiptID)
		}
		if d.EditMealID > 0 {
			mealIDs = append(mealIDs, d.EditMealID)
		}
		keys = append(keys, d.ImageKeys...)
		if d.Entry != nil {
			keys = append(keys, d.Entry.ImageKeys...)
		}
	}
	receipts, err := s.store.DraftReceipts(ctx, userID, receiptIDs)
	if err != nil {
		return nil, err
	}
	meals, err := s.store.DraftMeals(ctx, userID, mealIDs)
	if err != nil {
		return nil, err
	}
	uploads, err := s.store.UploadsByKeys(ctx, userID, keys)
	if err != nil {
		return nil, err
	}
	var containerIDs []int64
	for _, d := range drafts {
		if d.Entry != nil && d.Entry.Water != nil && d.Entry.Water.ContainerID > 0 {
			containerIDs = append(containerIDs, d.Entry.Water.ContainerID)
		}
	}
	containers, err := s.store.ContainersByID(ctx, userID, containerIDs)
	if err != nil {
		return nil, err
	}
	out := make([]View, 0, len(drafts))
	for _, d := range drafts {
		v := View{Draft: d, PhotoDims: map[string]PhotoInfo{}}
		for i, k := range d.ImageKeys {
			p := PhotoInfo{Key: k}
			if i < len(d.PhotoTimes) {
				p.TakenAt = d.PhotoTimes[i]
			}
			if u, ok := uploads[k]; ok {
				p.Width, p.Height = u.Width, u.Height
				if p.TakenAt.IsZero() {
					p.TakenAt = u.TakenAt
				}
			}
			v.Photos = append(v.Photos, p)
			v.PhotoDims[k] = p
		}
		if d.Entry != nil {
			for _, k := range d.Entry.ImageKeys {
				if _, ok := v.PhotoDims[k]; !ok {
					p := PhotoInfo{Key: k}
					if u, ok := uploads[k]; ok {
						p.Width, p.Height, p.TakenAt = u.Width, u.Height, u.TakenAt
					}
					v.PhotoDims[k] = p
				}
			}
		}
		if d.Entry != nil && d.Entry.Water != nil {
			// The container's current name (renamed since the proposal); a deleted one keeps its own.
			if c, ok := containers[d.Entry.Water.ContainerID]; ok && !c.Deleted() && c.Name != d.Entry.Water.Name {
				e := *d.Entry
				w := *e.Water
				w.Name = c.Name
				e.Water = &w
				v.Entry = &e
			}
		}
		if r, ok := receipts[d.ReceiptID]; ok && d.ReceiptID > 0 {
			r := r
			v.Receipt = &r
		}
		if m, ok := meals[d.EditMealID]; ok && d.EditMealID > 0 {
			m := m
			v.EditBefore = &m
		}
		out = append(out, v)
	}
	return out, nil
}
