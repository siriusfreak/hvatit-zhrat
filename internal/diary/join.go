package diary

import (
	"context"
	"errors"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// Photos taken, picked or shared by hand join the draft of the same meal (docs/app/ADR-0004 §5): an open
// draft within JoinWindow of their capture times, else a saved meal of that time as an EDIT draft. The
// person sees which and can split them off again (DetachPhotos).

const (
	// JoinWindow is the largest gap between the photos and a draft (or a saved meal) they join.
	JoinWindow = 45 * time.Minute
	// JoinMaxSpan bounds the time a draft spans with the joined photos.
	JoinMaxSpan = 3 * time.Hour
	// joinLookBack is how old a draft photos may still join.
	joinLookBack = 72 * time.Hour
)

// Submitted is the outcome of SubmitPhotos.
type Submitted struct {
	View
	Duplicate    bool  // the client group id was seen before: View is what it made (or joined)
	Joined       bool  // the photos joined an existing draft (or a saved meal, JoinedMealID) instead of making one
	JoinedMealID int64 // they joined a saved meal: View is an EDIT draft of it
}

// SubmitPhotos is SubmitPhotoGroup with the answer of a group that may join (PhotoGroup.JoinNearby).
func (s *Service) SubmitPhotos(ctx context.Context, userID int64, g PhotoGroup) (Submitted, error) {
	cgid := clipRunes(strings.TrimSpace(g.ClientGroupID), maxGroupIDLen)
	if cgid != "" {
		d, err := s.store.DraftByClientGroup(ctx, userID, cgid)
		switch {
		case err == nil:
			v, err := s.view(ctx, d)
			if err != nil {
				return Submitted{}, err
			}
			out := Submitted{View: v, Duplicate: true}
			if hasJoin(d, cgid) { // not when the photos were split off into a draft of their own since
				out.Joined = true
				if d.ClientGroupID == cgid {
					out.JoinedMealID = d.EditMealID
				}
			}
			return out, nil
		case !errors.Is(err, postgres.ErrDraftNotFound):
			return Submitted{}, err
		}
	}
	origin := g.Origin
	if origin == "" {
		origin = OriginGallery
	}
	switch origin {
	case OriginAuto, OriginCamera, OriginGallery, OriginShare:
	default:
		return Submitted{}, fail(KindInvalid, msgBadOrigin)
	}
	keys := uniqueKeys(g.Keys)
	if len(keys) == 0 || len(keys) > s.opts.MaxPhotos {
		return Submitted{}, failf(KindInvalid, msgPhotoCount, s.opts.MaxPhotos)
	}
	keys, times, err := s.ownedPhotos(ctx, userID, keys)
	if err != nil {
		return Submitted{}, err
	}
	caption := clipRunes(strings.TrimSpace(g.Caption), maxCaptionRunes)
	from, _ := timeRange(times)
	hint := clipRunes(g.Hint, 32)
	if g.JoinNearby && origin != OriginAuto && !from.IsZero() && hint != "receipt" && hint != "scale" {
		out, ok, err := s.join(ctx, userID, cgid, origin, caption, g.Timezone, keys, times)
		if err != nil || ok {
			return out, err
		}
	}
	v, dup, err := s.submitNew(ctx, userID, g, cgid, origin, keys, times, caption)
	return Submitted{View: v, Duplicate: dup}, err
}

func hasJoin(d postgres.Draft, cgid string) bool {
	for _, j := range d.Joins {
		if j.ClientGroupID == cgid {
			return true
		}
	}
	return false
}

// span is the time a draft covers: its photos' capture times, or the point it was given (text, voice, an
// edit of a saved meal), or when it was made.
func span(d postgres.Draft) (time.Time, time.Time) {
	from, to := d.CapturedFrom, d.CapturedTo
	if from.IsZero() {
		from = d.CreatedAt
	}
	if to.IsZero() || to.Before(from) {
		to = from
	}
	switch d.Origin {
	case OriginText, OriginVoice, OriginEdit:
		return from, from
	}
	return from, to
}

// gap is the time between two intervals (0 when they overlap).
func gap(aFrom, aTo, bFrom, bTo time.Time) time.Duration {
	switch {
	case bFrom.After(aTo):
		return bFrom.Sub(aTo)
	case aFrom.After(bTo):
		return aFrom.Sub(bTo)
	}
	return 0
}

// join puts the group into the nearest open draft of the same meal, else into an EDIT draft of a saved meal
// of that time; ok = false when there is neither (the caller makes a new draft).
func (s *Service) join(ctx context.Context, userID int64, cgid, origin, caption, tz string, keys []string, times []time.Time) (Submitted, bool, error) {
	from, to := timeRange(times)
	cands, err := s.store.DraftJoinCandidates(ctx, userID, s.now().Add(-joinLookBack))
	if err != nil {
		return Submitted{}, false, err
	}
	type pick struct {
		d   postgres.Draft
		gap time.Duration
		to  time.Time
	}
	var picks []pick
	for _, d := range cands {
		df, dt := span(d)
		g := gap(from, to, df, dt)
		lo, hi := df, dt
		if from.Before(lo) {
			lo = from
		}
		if to.After(hi) {
			hi = to
		}
		if g > JoinWindow || hi.Sub(lo) > JoinMaxSpan {
			continue
		}
		fresh := 0
		for _, k := range keys {
			if !slices.Contains(d.ImageKeys, k) {
				fresh++
			}
		}
		if len(d.ImageKeys)+fresh > s.opts.MaxPhotos {
			continue
		}
		picks = append(picks, pick{d: d, gap: g, to: dt})
	}
	slices.SortStableFunc(picks, func(a, b pick) int {
		if a.gap != b.gap {
			return int(a.gap - b.gap)
		}
		return b.to.Compare(a.to)
	})
	for _, p := range picks {
		v, err := s.joinDraft(ctx, userID, p.d.ID, cgid, origin, caption, keys, times)
		if err == nil {
			return Submitted{View: v, Joined: true, JoinedMealID: 0}, true, nil
		}
		if k := KindOf(err); k == KindState || k == KindInvalid || k == KindNotFound {
			continue // it changed meanwhile (confirmed, rejected, full): the next one, or a draft of their own
		}
		return Submitted{}, false, err
	}

	meals, err := s.store.MealsNear(ctx, userID, from.Add(-JoinWindow), to.Add(JoinWindow))
	if err != nil || len(meals) == 0 {
		return Submitted{}, false, err
	}
	v, err := s.joinMeal(ctx, userID, meals[0].ID, cgid, origin, caption, tz, keys, times)
	if err != nil {
		if k := KindOf(err); k == KindNotFound {
			return Submitted{}, false, nil
		}
		return Submitted{}, false, err
	}
	return Submitted{View: v, Joined: true, JoinedMealID: meals[0].ID}, true, nil
}

// joinDraft adds the group to an open draft: like AddPhotos, plus the join itself (the run is told the
// person added them by hand; DetachPhotos can split them off) and the alias of its group id. No daily
// limit is spent: no new draft is made.
func (s *Service) joinDraft(ctx context.Context, userID, draftID int64, cgid, origin, caption string, keys []string, times []time.Time) (View, error) {
	now := s.now()
	queued := false
	d, err := s.mutate(ctx, userID, draftID, func(tx *postgres.DraftTx, d *postgres.Draft) error {
		queued = false
		switch d.Status {
		case postgres.DraftQueued, postgres.DraftProcessing, postgres.DraftReady, postgres.DraftNeedsAnswer, postgres.DraftFailed:
		default:
			return stateError(d.Status)
		}
		var add []string
		var addTimes []time.Time
		for i, k := range keys {
			if !slices.Contains(d.ImageKeys, k) {
				add = append(add, k)
				addTimes = append(addTimes, times[i])
			}
		}
		if len(add) == 0 {
			return fail(KindInvalid, msgDetachNothing) // nothing new: the caller makes no draft either
		}
		if len(d.ImageKeys)+len(add) > s.opts.MaxPhotos {
			return failf(KindInvalid, msgTooManyPhotos, len(d.ImageKeys))
		}
		d.Inputs = append(d.Inputs, postgres.DraftInput{Kind: inputPhotos, Text: caption, ImageKeys: add, At: now, Join: cgid})
		if caption != "" {
			d.Thread = append(d.Thread, postgres.DraftTurn{Role: "user", Text: caption, At: now})
		}
		d.Joins = append(d.Joins, postgres.DraftJoin{ClientGroupID: cgid, Keys: add, Origin: origin, Caption: caption, At: now})
		d.ImageKeys, d.PhotoTimes = sortByTime(append(d.ImageKeys, add...), append(append([]time.Time(nil), d.PhotoTimes...), addTimes...))
		from, to := timeRange(d.PhotoTimes)
		switch d.Origin {
		case OriginText, OriginVoice, OriginEdit:
			if d.CapturedFrom.IsZero() {
				d.CapturedFrom, d.CapturedTo = from, to
			}
		default:
			d.CapturedFrom, d.CapturedTo = from, to
		}
		if d.Status != postgres.DraftQueued && d.Status != postgres.DraftProcessing {
			requeue(d)
			queued = true
		}
		return tx.SetGroupAlias(userID, cgid, d.ID)
	})
	if err != nil {
		return View{}, err
	}
	if queued {
		s.kick()
	}
	return s.view(ctx, d)
}

// joinMeal makes an EDIT draft of a saved meal with the group's photos (the group's id is the draft's own,
// so a repeat finds it); the meal's photos come along as an edit of it does.
func (s *Service) joinMeal(ctx context.Context, userID, mealID int64, cgid, origin, caption, tz string, keys []string, times []time.Time) (View, error) {
	meal, err := s.store.GetMeal(ctx, mealID, userID)
	if errors.Is(err, postgres.ErrMealNotFound) {
		return View{}, fail(KindNotFound, msgMealNotFound)
	}
	if err != nil {
		return View{}, err
	}
	mealKeys := uniqueKeys(meal.ImageKeys)
	ups, err := s.store.UploadsByKeys(ctx, userID, mealKeys)
	if err != nil {
		return View{}, err
	}
	var add []string
	var addTimes []time.Time
	for i, k := range keys {
		if !slices.Contains(mealKeys, k) {
			add = append(add, k)
			addTimes = append(addTimes, times[i])
		}
	}
	if len(add) == 0 || len(mealKeys)+len(add) > s.opts.MaxPhotos {
		return View{}, fail(KindNotFound, msgMealNotFound) // nothing to add, or no room: a draft of their own
	}
	allKeys := append(append([]string(nil), mealKeys...), add...)
	allTimes := make([]time.Time, 0, len(allKeys))
	for _, k := range mealKeys {
		allTimes = append(allTimes, ups[k].TakenAt)
	}
	allTimes = append(allTimes, addTimes...)
	allKeys, allTimes = sortByTime(allKeys, allTimes)
	now := s.now()
	inputs := []postgres.DraftInput{{Kind: inputEdit, ImageKeys: mealKeys, At: now}, {Kind: inputPhotos, Text: caption, ImageKeys: add, At: now, Join: cgid}}
	var thread []postgres.DraftTurn
	if caption != "" {
		thread = []postgres.DraftTurn{{Role: "user", Text: caption, At: now}}
	}
	v, _, err := s.insert(ctx, postgres.NewDraft{
		UserID:        userID,
		ClientGroupID: cgid,
		Origin:        OriginEdit,
		Inputs:        inputs,
		ImageKeys:     allKeys,
		PhotoTimes:    allTimes,
		CapturedFrom:  meal.EatenAt,
		CapturedTo:    meal.EatenAt,
		Timezone:      tz,
		Caption:       caption,
		EditMealID:    meal.ID,
		Thread:        thread,
		StatusLine:    lineQueued.RU,
		Joins:         []postgres.DraftJoin{{ClientGroupID: cgid, Keys: add, Origin: origin, Caption: caption, At: now}},
	})
	return v, err
}

// submitNew makes the group's own draft (SubmitPhotoGroup as it always was).
func (s *Service) submitNew(ctx context.Context, userID int64, g PhotoGroup, cgid, origin string, keys []string, times []time.Time, caption string) (View, bool, error) {
	from, to := timeRange(times)
	now := s.now()
	nd := postgres.NewDraft{
		UserID:        userID,
		ClientGroupID: cgid,
		Origin:        origin,
		Hint:          clipRunes(g.Hint, 32),
		Inputs:        []postgres.DraftInput{{Kind: inputPhotos, Text: caption, ImageKeys: keys, At: now}},
		ImageKeys:     keys,
		PhotoTimes:    times,
		CapturedFrom:  from,
		CapturedTo:    to,
		Timezone:      g.Timezone,
		Caption:       caption,
		StatusLine:    lineQueued.RU,
	}
	if caption != "" {
		nd.Thread = []postgres.DraftTurn{{Role: "user", Text: caption, At: now}}
	}
	if origin == OriginAuto {
		nd.DailyLimit = s.opts.AutoDraftsPerDay
	}
	return s.insert(ctx, nd)
}

// Detached is the outcome of DetachPhotos.
type Detached struct {
	From     View // the draft the photos left: re-analysed, or rejected when nothing of its own remained
	Detached View // the new draft of those photos
}

// DetachPhotos splits photos off a draft into a new draft of their own: the photos of one join (joinID), or
// photos by key. The meal photos of an EDIT draft never move. cgid is the new draft's idempotency key.
func (s *Service) DetachPhotos(ctx context.Context, userID, draftID int64, joinID string, photoKeys []string, cgid string) (Detached, error) {
	joinID = strings.TrimSpace(joinID)
	cgid = clipRunes(strings.TrimSpace(cgid), maxGroupIDLen)
	photoKeys = uniqueKeys(photoKeys)
	if joinID == "" && len(photoKeys) == 0 {
		return Detached{}, fail(KindInvalid, msgDetachNothing)
	}
	if cgid != "" {
		// A repeat after a lost answer: the new draft is already there.
		if nd, err := s.store.DraftByClientGroup(ctx, userID, cgid); err == nil && nd.ID != draftID {
			from, err := s.GetDraft(ctx, userID, draftID)
			if err != nil {
				return Detached{}, err
			}
			dv, err := s.view(ctx, nd)
			return Detached{From: from, Detached: dv}, err
		} else if err != nil && !errors.Is(err, postgres.ErrDraftNotFound) {
			return Detached{}, err
		}
	}
	now := s.now()
	var newDraft postgres.Draft
	created, queued := false, false
	d, err := s.mutate(ctx, userID, draftID, func(tx *postgres.DraftTx, d *postgres.Draft) error {
		created, queued = false, false
		switch d.Status {
		case postgres.DraftConfirmed, postgres.DraftRejected:
			return stateError(d.Status)
		}
		nd, existing, reject, moved, err := detachTx(tx, d, detachSpec{joinID: joinID, keys: photoKeys, cgid: cgid}, now)
		if err != nil {
			return err
		}
		newDraft, created = nd, !existing
		if reject {
			return nil
		}
		d.Inputs = append(d.Inputs, postgres.DraftInput{Kind: inputDetach, At: now,
			Text: "Фото (" + strconv.Itoa(moved) + " шт.) убраны из этого приёма: человек сказал, что это отдельный приём. Пересчитай без них."})
		requeue(d)
		queued = true
		return nil
	})
	if err != nil {
		return Detached{}, err
	}
	if created {
		s.changed(userID, newDraft.ID)
	}
	if queued || created {
		s.kick()
	}
	from, err := s.view(ctx, d)
	if err != nil {
		return Detached{}, err
	}
	dv, err := s.view(ctx, newDraft)
	return Detached{From: from, Detached: dv}, err
}

// detachSpec names what detachTx moves: the photos of one join, or photos by key. receiptID > 0 makes the
// new draft a finished RECEIPT draft of that receipt (the run that saved it already read the photos), else
// it is queued for the AI.
type detachSpec struct {
	joinID    string
	keys      []string
	cgid      string
	receiptID int64
	agentText string // the receipt draft's words
}

// detachTx moves photos of d into a new draft of their own, inside d's transaction: d loses them (its
// inputs, joins, proposal photos and photo notes too) and is rejected when nothing of the person's is left
// (an edit made only by joins). The meal photos of an EDIT draft never move. The caller re-queues d when it
// is not rejected and its proposal must be recomputed.
func detachTx(tx *postgres.DraftTx, d *postgres.Draft, spec detachSpec, now time.Time) (nd postgres.Draft, existing, reject bool, moved int, err error) {
	joinID := spec.joinID
	isEdit := d.Origin == OriginEdit || d.EditMealID > 0
	mealPhotos := map[string]bool{}
	if isEdit {
		for _, in := range d.Inputs {
			if in.Kind == inputEdit {
				for _, k := range in.ImageKeys {
					mealPhotos[k] = true
				}
			}
		}
	}
	origin, caption := OriginGallery, ""
	var move []string
	if joinID != "" {
		i := slices.IndexFunc(d.Joins, func(j postgres.DraftJoin) bool { return j.ClientGroupID == joinID })
		if i < 0 {
			return nd, false, false, 0, fail(KindInvalid, msgDetachNothing)
		}
		origin, caption = d.Joins[i].Origin, d.Joins[i].Caption
		move = d.Joins[i].Keys
	} else {
		move = spec.keys
	}
	moving := map[string]bool{}
	for _, k := range move {
		if slices.Contains(d.ImageKeys, k) && !mealPhotos[k] {
			moving[k] = true
		}
	}
	if len(moving) == 0 {
		return nd, false, false, 0, fail(KindInvalid, msgDetachNothing)
	}

	// What stays.
	var keep, movedKeys []string
	var keepTimes, movedTimes []time.Time
	for i, k := range d.ImageKeys {
		var t time.Time
		if i < len(d.PhotoTimes) {
			t = d.PhotoTimes[i]
		}
		if moving[k] {
			movedKeys, movedTimes = append(movedKeys, k), append(movedTimes, t)
		} else {
			keep, keepTimes = append(keep, k), append(keepTimes, t)
		}
	}
	var inputs []postgres.DraftInput
	ownText := false
	for _, in := range d.Inputs {
		in.ImageKeys = slices.DeleteFunc(slices.Clone(in.ImageKeys), func(k string) bool { return moving[k] })
		if in.Join != "" && in.Join == joinID {
			continue // the join's words go with its photos
		}
		if len(in.ImageKeys) == 0 && strings.TrimSpace(in.Text) == "" && in.Kind != inputEdit {
			continue
		}
		in.Described = false
		if strings.TrimSpace(in.Text) != "" && in.Kind != inputReject && in.Kind != inputPatch && in.Kind != inputDetach {
			ownText = true
		}
		inputs = append(inputs, in)
	}
	var joins []postgres.DraftJoin
	for _, j := range d.Joins {
		if j.ClientGroupID == joinID {
			continue
		}
		j.Keys = slices.DeleteFunc(slices.Clone(j.Keys), func(k string) bool { return moving[k] })
		if len(j.Keys) > 0 {
			joins = append(joins, j)
		}
	}
	ownPhotos := 0
	for _, k := range keep {
		if !mealPhotos[k] {
			ownPhotos++
		}
	}
	switch {
	case isEdit:
		reject = !ownText && ownPhotos == 0 // an edit made only by joins: nothing of the person's is left
	case len(keep) == 0 && !ownText:
		// A draft of photos only: nothing would be left (a text or voice draft keeps its words).
		return nd, false, false, 0, fail(KindInvalid, msgDetachNothing)
	}

	newDraft := postgres.NewDraft{
		UserID:        d.UserID,
		ClientGroupID: spec.cgid,
		Origin:        origin,
		Inputs:        []postgres.DraftInput{{Kind: inputPhotos, Text: caption, ImageKeys: movedKeys, At: now}},
		ImageKeys:     movedKeys,
		PhotoTimes:    movedTimes,
		CapturedFrom:  first(timeRange(movedTimes)),
		CapturedTo:    second(timeRange(movedTimes)),
		Timezone:      d.Timezone,
		Caption:       caption,
		Thread:        threadOf(caption, now),
		StatusLine:    lineQueued.RU,
	}
	if spec.receiptID > 0 {
		newDraft.Hint, newDraft.StatusLine = "receipt", ""
		newDraft.Inputs[0].Done, newDraft.Inputs[0].Described = true, true
	}
	nd, existing, err = tx.InsertDraft(newDraft)
	if err != nil {
		return nd, false, false, 0, err
	}
	if spec.receiptID > 0 && !existing {
		if nd, err = tx.SettleReceiptDraft(d.UserID, nd.ID, spec.receiptID, spec.agentText); err != nil {
			return nd, false, false, 0, err
		}
	}
	if joinID != "" {
		if err := tx.SetGroupAlias(d.UserID, joinID, nd.ID); err != nil {
			return nd, false, false, 0, err
		}
	}

	d.ImageKeys, d.PhotoTimes, d.Inputs, d.Joins = keep, keepTimes, inputs, joins
	if d.Entry != nil {
		e := *d.Entry
		e.ImageKeys = slices.DeleteFunc(slices.Clone(e.ImageKeys), func(k string) bool { return moving[k] })
		d.Entry = &e
	}
	d.VisionNotes = ""
	if reject {
		d.Inputs = append(d.Inputs, postgres.DraftInput{Kind: inputReject, Text: "other", At: now, Done: true})
		d.Status, d.StatusLine, d.Worker, d.ClaimedAt = postgres.DraftRejected, "", "", time.Time{}
	}
	return nd, existing, reject, len(movedKeys), nil
}

func first(a, _ time.Time) time.Time  { return a }
func second(_, b time.Time) time.Time { return b }

func threadOf(caption string, at time.Time) []postgres.DraftTurn {
	if caption == "" {
		return nil
	}
	return []postgres.DraftTurn{{Role: "user", Text: caption, At: at}}
}
