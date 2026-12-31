package diary

import (
	"context"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// mutate runs fn on the draft under its row lock (postgres.DraftMutate),
// maps the store's errors and publishes the change.
func (s *Service) mutate(ctx context.Context, userID, draftID int64, fn func(tx *postgres.DraftTx, d *postgres.Draft) error) (postgres.Draft, error) {
	d, written, err := s.store.DraftMutate(ctx, userID, draftID, fn)
	if errors.Is(err, postgres.ErrDraftNotFound) {
		return postgres.Draft{}, fail(KindNotFound, msgDraftNotFound)
	}
	if err != nil {
		return postgres.Draft{}, err
	}
	if written {
		s.changed(d.UserID, d.ID)
	}
	return d, nil
}

// stateError explains why a draft in this status cannot take the action.
func stateError(status string) error {
	switch status {
	case postgres.DraftQueued, postgres.DraftProcessing:
		return fail(KindState, msgBusy)
	case postgres.DraftConfirmed:
		return fail(KindState, msgConfirmed)
	case postgres.DraftRejected:
		return fail(KindState, msgRejected)
	}
	return fail(KindState, msgAmendState)
}

// confirmStateError explains why a draft in this status cannot be confirmed.
func confirmStateError(status string) error {
	switch status {
	case postgres.DraftReceipt:
		return fail(KindState, msgReceiptNoConfirm)
	case postgres.DraftNotFood:
		return fail(KindState, msgNotFoodNoConfirm)
	case postgres.DraftFailed:
		return fail(KindState, msgFailedNoConfirm)
	}
	return stateError(status)
}

// requeue puts the draft back in the queue for a fresh AI run.
func requeue(d *postgres.Draft) {
	d.Status = postgres.DraftQueued
	d.Attempts = 0
	d.Error = ""
	d.StatusLine = lineQueued.RU
	d.Worker = ""
	d.ClaimedAt = time.Time{}
}

// AmendDraft adds a correction in words ("и ещё хлеб", "соус не ел") and
// re-runs the AI with the whole draft.
func (s *Service) AmendDraft(ctx context.Context, userID, draftID int64, version int, text string) (View, error) {
	text = clipRunes(strings.TrimSpace(text), maxTextRunes)
	if text == "" {
		return View{}, fail(KindInvalid, msgEmptyText)
	}
	now := s.now()
	d, err := s.mutate(ctx, userID, draftID, func(_ *postgres.DraftTx, d *postgres.Draft) error {
		if d.Version != version {
			return fail(KindStale, msgStale)
		}
		switch d.Status {
		case postgres.DraftReady, postgres.DraftNeedsAnswer, postgres.DraftNotFood, postgres.DraftFailed, postgres.DraftReceipt:
		default:
			return stateError(d.Status)
		}
		d.Inputs = append(d.Inputs, postgres.DraftInput{Kind: inputAmend, Text: text, At: now})
		d.Thread = append(d.Thread, postgres.DraftTurn{Role: "user", Text: text, At: now})
		requeue(d)
		return nil
	})
	if err != nil {
		return View{}, err
	}
	s.kick()
	return s.view(ctx, d)
}

// AnswerQuestion answers the draft's question with one of its options
// (option >= 0) or with free text, and re-runs the AI. An option that
// carries its correction (ADR-0004) on a ready proposal is applied at once
// instead, without the AI (ai = false). gate runs before the AI is asked.
func (s *Service) AnswerQuestion(ctx context.Context, userID, draftID int64, version, option int, text string, gate AIGate) (v View, ai bool, err error) {
	text = clipRunes(strings.TrimSpace(text), maxTextRunes)
	now := s.now()
	lang := s.langOf(ctx, userID)
	d, err := s.mutate(ctx, userID, draftID, func(_ *postgres.DraftTx, d *postgres.Draft) error {
		ai = false
		if d.Version != version {
			return fail(KindStale, msgStale)
		}
		if d.Status != postgres.DraftReady && d.Status != postgres.DraftNeedsAnswer {
			return stateError(d.Status)
		}
		q := d.Question
		if q == nil {
			return fail(KindState, msgNoQuestion)
		}
		answer := text
		if option >= 0 && option < len(q.Options) {
			answer = q.Options[option]
			if p, ok := storedPatch(d, "q", option); ok && instantFits(d, p) {
				return s.applyInstant(d, p, "q", option, "", now, lang)
			}
		}
		if answer == "" {
			return fail(KindInvalid, msgAnswerEmpty)
		}
		if gate != nil {
			if err := gate(); err != nil {
				return err
			}
		}
		ai = true
		d.Inputs = append(d.Inputs, postgres.DraftInput{Kind: inputAnswer, Text: fmt.Sprintf("Ответ на вопрос «%s»: %s", q.Text, answer), At: now})
		d.Thread = append(d.Thread, postgres.DraftTurn{Role: "user", Text: answer, At: now})
		d.Question = nil
		requeue(d)
		return nil
	})
	if err != nil {
		return View{}, false, err
	}
	if ai {
		s.kick()
	}
	v, err = s.view(ctx, d)
	return v, ai, err
}

// ApplyRefinement applies one of the draft's one-tap clarifications: at
// once, without the AI, when the chip carries its correction (ADR-0004) and
// it still fits the proposal (ai = false); otherwise the AI re-runs with the
// chip's words, gate first.
func (s *Service) ApplyRefinement(ctx context.Context, userID, draftID int64, version, index int, gate AIGate) (v View, ai bool, err error) {
	now := s.now()
	lang := s.langOf(ctx, userID)
	d, err := s.mutate(ctx, userID, draftID, func(_ *postgres.DraftTx, d *postgres.Draft) error {
		ai = false
		if d.Version != version {
			return fail(KindStale, msgStale)
		}
		if d.Status != postgres.DraftReady && d.Status != postgres.DraftNeedsAnswer {
			return stateError(d.Status)
		}
		if index < 0 || index >= len(d.Refinements) {
			return fail(KindInvalid, msgNoRefinement)
		}
		if p, ok := storedPatch(d, "r", index); ok && instantFits(d, p) {
			return s.applyInstant(d, p, "r", index, "", now, lang)
		}
		if gate != nil {
			if err := gate(); err != nil {
				return err
			}
		}
		ai = true
		r := d.Refinements[index]
		d.Inputs = append(d.Inputs, postgres.DraftInput{Kind: inputRefine, Text: r, At: now})
		d.Thread = append(d.Thread, postgres.DraftTurn{Role: "user", Text: r, At: now})
		requeue(d)
		return nil
	})
	if err != nil {
		return View{}, false, err
	}
	if ai {
		s.kick()
	}
	v, err = s.view(ctx, d)
	return v, ai, err
}

// AddPhotos joins late photos of the same meal to a draft. Keys it already
// has are ignored. A draft being processed keeps going and runs once more
// with the new photos when that run ends.
func (s *Service) AddPhotos(ctx context.Context, userID, draftID int64, keys []string) (View, error) {
	keys = uniqueKeys(keys)
	if len(keys) == 0 || len(keys) > s.opts.MaxPhotos {
		return View{}, failf(KindInvalid, msgPhotoCount, s.opts.MaxPhotos)
	}
	keys, times, err := s.ownedPhotos(ctx, userID, keys)
	if err != nil {
		return View{}, err
	}
	now := s.now()
	queued := false
	d, err := s.mutate(ctx, userID, draftID, func(_ *postgres.DraftTx, d *postgres.Draft) error {
		if d.Status == postgres.DraftConfirmed || d.Status == postgres.DraftRejected {
			return stateError(d.Status)
		}
		have := make(map[string]bool, len(d.ImageKeys))
		for _, k := range d.ImageKeys {
			have[k] = true
		}
		var add []string
		var addTimes []time.Time
		for i, k := range keys {
			if !have[k] {
				add = append(add, k)
				addTimes = append(addTimes, times[i])
			}
		}
		if len(add) == 0 {
			return postgres.ErrDraftUnchanged
		}
		if len(d.ImageKeys)+len(add) > s.opts.MaxPhotos {
			return failf(KindInvalid, msgTooManyPhotos, len(d.ImageKeys))
		}
		d.Inputs = append(d.Inputs, postgres.DraftInput{Kind: inputPhotos, ImageKeys: add, At: now})
		d.ImageKeys, d.PhotoTimes = sortByTime(append(d.ImageKeys, add...), append(append([]time.Time(nil), d.PhotoTimes...), addTimes...))
		// A photo draft spans its photos; a text, voice or edit draft keeps the
		// time it was given unless it had none.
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
		return nil
	})
	if err != nil {
		return View{}, err
	}
	if queued {
		s.kick()
	}
	return s.view(ctx, d)
}

// SetSplit spreads the proposal over 2..14 days, or back to one (1). No AI.
func (s *Service) SetSplit(ctx context.Context, userID, draftID int64, version, days int) (View, error) {
	switch {
	case days == 1:
		days = 0
	case days < 2 || days > 14:
		return View{}, fail(KindInvalid, msgSplitDays)
	}
	d, err := s.mutate(ctx, userID, draftID, func(_ *postgres.DraftTx, d *postgres.Draft) error {
		if d.Version != version {
			return fail(KindStale, msgStale)
		}
		if d.EditMealID > 0 || d.Origin == OriginEdit {
			return fail(KindState, msgSplitEdit)
		}
		if (d.Status != postgres.DraftReady && d.Status != postgres.DraftNeedsAnswer) || d.Entry == nil {
			return fail(KindState, msgSplitState)
		}
		d.SplitDays = days
		return nil
	})
	if err != nil {
		return View{}, err
	}
	return s.view(ctx, d)
}

// RetryDraft re-runs a failed draft, or one judged "not food", from its
// stored inputs.
func (s *Service) RetryDraft(ctx context.Context, userID, draftID int64) (View, error) {
	d, err := s.mutate(ctx, userID, draftID, func(_ *postgres.DraftTx, d *postgres.Draft) error {
		if d.Status != postgres.DraftFailed && d.Status != postgres.DraftNotFood {
			if d.Status == postgres.DraftQueued || d.Status == postgres.DraftProcessing {
				return fail(KindState, msgBusy)
			}
			return fail(KindState, msgNoRetry)
		}
		if d.Status == postgres.DraftNotFood {
			// The verdict may have been the vision's: look at the photos again.
			for i := range d.Inputs {
				d.Inputs[i].Described = false
			}
			d.VisionNotes = ""
		}
		if len(pendingInputs(d.Inputs)) == 0 {
			for i := len(d.Inputs) - 1; i >= 0; i-- {
				if rerunnable(d.Inputs[i].Kind) {
					d.Inputs[i].Done = false
					break
				}
			}
		}
		requeue(d)
		return nil
	})
	if err != nil {
		return View{}, err
	}
	s.kick()
	return s.view(ctx, d)
}

// Confirmed is a draft saved into the diary.
type Confirmed struct {
	Draft View
	Meals []domain.MealEntry // in the order saved (split days: day 1 first); none for a water-only draft
	// Water are the water entries confirming wrote (Draft.WaterIDs): a water-only draft's, or a meal's water
	// from a container (ADR-0005).
	Water []postgres.WaterEntry
}

// ConfirmDraft saves the proposal. version must be the draft's current one:
// the person approves exactly what they saw. A zero eatenAt keeps the
// proposal's time. Repeating a confirmation that already went through (the
// answer got lost) returns the saved result again.
func (s *Service) ConfirmDraft(ctx context.Context, userID, draftID int64, version int, eatenAt time.Time) (Confirmed, error) {
	if err := s.checkEatenAt(eatenAt); err != nil {
		return Confirmed{}, err
	}
	return s.confirm(ctx, userID, draftID, version, eatenAt, threadConfirmed)
}

func (s *Service) confirm(ctx context.Context, userID, draftID int64, version int, eatenAt time.Time, note string) (Confirmed, error) {
	mealChanged := false
	d, err := s.mutate(ctx, userID, draftID, func(tx *postgres.DraftTx, d *postgres.Draft) error {
		mealChanged = false
		if d.Status == postgres.DraftConfirmed && d.Version == version+1 {
			return postgres.ErrDraftUnchanged // our own earlier confirmation
		}
		if d.Version != version {
			return fail(KindStale, msgStale)
		}
		if d.Status != postgres.DraftReady && d.Status != postgres.DraftNeedsAnswer {
			return confirmStateError(d.Status)
		}
		if d.Entry == nil {
			return fail(KindState, msgNothingToSave)
		}
		entry := *d.Entry
		entry.TGUserID = userID
		entry.RawAgentJSON = nil
		if !eatenAt.IsZero() {
			entry.EatenAt = eatenAt
		}
		if entry.EatenAt.IsZero() {
			entry.EatenAt = defaultEatenAt(*d)
		}
		ids, waterIDs, err := s.save(tx, d, entry, note)
		if errors.Is(err, postgres.ErrMealChanged) {
			redoEdit(d)
			mealChanged = true
			return nil
		}
		if err != nil {
			return err
		}
		d.Status = postgres.DraftConfirmed
		d.MealIDs = ids
		d.WaterIDs = waterIDs
		d.StatusLine = ""
		return nil
	})
	if err != nil {
		return Confirmed{}, err
	}
	if mealChanged {
		s.kick()
		return Confirmed{}, fail(KindStale, msgMealChanged)
	}
	meals, err := s.store.DraftMeals(ctx, userID, d.MealIDs)
	if err != nil {
		return Confirmed{}, err
	}
	out := Confirmed{}
	for _, id := range d.MealIDs {
		if m, ok := meals[id]; ok {
			out.Meals = append(out.Meals, m)
		}
	}
	if out.Water, err = s.store.WaterByIDs(ctx, userID, d.WaterIDs); err != nil {
		return Confirmed{}, err
	}
	if out.Draft, err = s.view(ctx, d); err != nil {
		return Confirmed{}, err
	}
	return out, nil
}

// redoEdit sends an EDIT draft back to the AI because its meal was written
// after the edit was prepared (the diary screen, the bot, another device or
// edit): saving the old proposal would undo that. The new run starts from the
// meal as it is now, with everything the person asked for (without a
// proposal every input's words go along, composeCaption).
func redoEdit(d *postgres.Draft) {
	d.Entry, d.Question, d.Refinements, d.SplitDays, d.Confident, d.AgentText = nil, nil, nil, 0, false, ""
	d.RefinementPatches = nil
	requeue(d)
	d.StatusLine = lineMealChanged.RU
}

// save writes the confirmed proposal inside the draft's transaction: the
// update of the edited meal, or the new meal(s) with their water and the
// correction thread. An edit is saved only over the version of the meal it
// was prepared from (postgres.ErrMealChanged otherwise).
func (s *Service) save(tx *postgres.DraftTx, d *postgres.Draft, entry domain.MealEntry, note string) (mealIDs, waterIDs []int64, err error) {
	if d.EditMealID > 0 || d.Origin == OriginEdit {
		if d.EditMealID == 0 {
			return nil, nil, fail(KindState, msgMealGone)
		}
		entry.ID = d.EditMealID
		if err := tx.UpdateMeal(entry); err != nil {
			if errors.Is(err, postgres.ErrMealNotFound) {
				return nil, nil, fail(KindState, msgMealGone)
			}
			return nil, nil, err
		}
		for _, t := range d.Thread {
			if err := tx.AppendThreadTurn(entry.ID, t.Role, t.Text, nil); err != nil {
				return nil, nil, err
			}
		}
		editNote := threadEditConfirm
		if note == threadAutoConfirm {
			editNote = note
		}
		if err := tx.AppendThreadTurn(entry.ID, "user", editNote, nil); err != nil {
			return nil, nil, err
		}
		return []int64{entry.ID}, nil, nil
	}

	var from postgres.WaterFrom
	if w := entry.Water; w != nil {
		from = postgres.WaterFrom{ContainerID: w.ContainerID, Fraction: w.Fraction}
		if w.WaterOnly {
			// Water and nothing else (ADR-0005 §4.3): one water entry, no meal and no thread (the draft keeps its own).
			if entry.WaterML < domain.MinPourML {
				return nil, nil, fail(KindState, msgNothingToSave)
			}
			id, err := tx.AddWaterFrom(d.UserID, entry.WaterML, entry.EatenAt, 0, from)
			if err != nil {
				return nil, nil, err
			}
			return []int64{}, []int64{id}, nil
		}
	}

	parts := []domain.MealEntry{entry}
	if d.SplitDays > 1 {
		parts = SplitMeal(entry, d.SplitDays, loadLocation(d.Timezone))
		if note == threadConfirmed {
			note = fmt.Sprintf(threadSplitConfirm, d.SplitDays)
		}
	}
	ids := make([]int64, 0, len(parts))
	for _, p := range parts {
		p.ID = 0
		id, err := tx.InsertMeal(p)
		if err != nil {
			return nil, nil, err
		}
		ids = append(ids, id)
		if p.WaterML > 0 {
			part := from
			if part.Fraction > 0 && len(parts) > 1 {
				part.Fraction /= float64(len(parts)) // a meal over several days: the share of the container too
			}
			wid, err := tx.AddWaterFrom(d.UserID, p.WaterML, p.EatenAt, id, part)
			if err != nil {
				return nil, nil, err
			}
			if from.ContainerID > 0 {
				waterIDs = append(waterIDs, wid)
			}
		}
	}
	for _, t := range d.Thread {
		if err := tx.AppendThreadTurn(ids[0], t.Role, t.Text, nil); err != nil {
			return nil, nil, err
		}
	}
	if err := tx.AppendThreadTurn(ids[0], "user", note, nil); err != nil {
		return nil, nil, err
	}
	return ids, waterIDs, nil
}

// DraftRef names a draft and the version the person saw.
type DraftRef struct {
	ID      int64
	Version int
}

// ConfirmResult is the outcome of one draft of ConfirmDrafts.
type ConfirmResult struct {
	DraftID  int64
	MealIDs  []int64
	WaterIDs []int64
	Err      error // nil = saved
}

// ConfirmDrafts confirms each draft independently («Подтвердить все»): one
// that changed or failed does not stop the others. A draft named twice is
// confirmed once; the call stops when its caller has gone.
func (s *Service) ConfirmDrafts(ctx context.Context, userID int64, refs []DraftRef) ([]ConfirmResult, int, error) {
	out := make([]ConfirmResult, 0, len(refs))
	seen := make(map[int64]bool, len(refs))
	for _, r := range refs {
		if seen[r.ID] {
			continue
		}
		seen[r.ID] = true
		if err := ctx.Err(); err != nil {
			return nil, 0, err
		}
		res := ConfirmResult{DraftID: r.ID}
		c, err := s.confirm(ctx, userID, r.ID, r.Version, time.Time{}, threadConfirmed)
		if err != nil {
			if ctx.Err() != nil {
				return nil, 0, ctx.Err()
			}
			res.Err = err
		} else {
			res.MealIDs, res.WaterIDs = c.Draft.MealIDs, c.Draft.WaterIDs
		}
		out = append(out, res)
	}
	n, err := s.store.DraftOpenCount(ctx, userID)
	if err != nil {
		return nil, 0, err
	}
	return out, n, nil
}

// RejectDraft hides a draft; deleteReceipt also deletes the receipt a
// RECEIPT draft saved. Rejecting twice is not an error.
func (s *Service) RejectDraft(ctx context.Context, userID, draftID int64, reason string, deleteReceipt bool) (View, int, error) {
	now := s.now()
	d, err := s.mutate(ctx, userID, draftID, func(tx *postgres.DraftTx, d *postgres.Draft) error {
		if d.Status == postgres.DraftConfirmed {
			return fail(KindState, msgConfirmed)
		}
		dropReceipt := deleteReceipt && d.ReceiptID > 0
		if d.Status == postgres.DraftRejected && !dropReceipt {
			return postgres.ErrDraftUnchanged
		}
		if dropReceipt {
			if _, err := tx.DeleteReceipt(d.ReceiptID, userID); err != nil {
				return err
			}
			d.ReceiptID = 0
		}
		d.Inputs = append(d.Inputs, postgres.DraftInput{Kind: inputReject, Text: reason, At: now, Done: true})
		d.Status = postgres.DraftRejected
		d.StatusLine = ""
		d.Worker = ""
		d.ClaimedAt = time.Time{}
		return nil
	})
	if err != nil {
		return View{}, 0, err
	}
	v, err := s.view(ctx, d)
	if err != nil {
		return View{}, 0, err
	}
	n, err := s.store.DraftOpenCount(ctx, userID)
	return v, n, err
}

// defaultEatenAt is when a draft's meal happened unless someone said
// otherwise: the first photo's capture time, else when it was submitted.
func defaultEatenAt(d postgres.Draft) time.Time {
	if !d.CapturedFrom.IsZero() {
		return d.CapturedFrom
	}
	return d.CreatedAt
}

// rerunnable is an input kind a run can be made of again (not a rejection,
// not an instant edit the AI only reads as history).
func rerunnable(kind string) bool {
	return kind != inputReject && kind != inputPatch
}

// pendingInputs are the indexes of the inputs no successful run has covered.
func pendingInputs(inputs []postgres.DraftInput) []int {
	var out []int
	for i, in := range inputs {
		if !in.Done && in.Kind != inputReject {
			out = append(out, i)
		}
	}
	return out
}

func loadLocation(tz string) *time.Location {
	if tz == "" {
		return time.UTC
	}
	loc, err := time.LoadLocation(tz)
	if err != nil {
		return time.UTC
	}
	return loc
}
