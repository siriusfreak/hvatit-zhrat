package diary

import (
	"context"
	"errors"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

func custom(ops ...domain.PatchOp) PatchRef {
	return PatchRef{Custom: &domain.Patch{Ops: ops}}
}

// Edits by hand (ADR-0004 §4): instant, versioned, idempotent by the app's op id, one level of undo.
func TestInstantEditsAndUndo(t *testing.T) {
	e := newEnv(t, nil)
	e.run()
	ctx := context.Background()
	user := e.user("")
	v, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: "гречка с котлетой"})
	if err != nil {
		t.Fatal(err)
	}
	ready := e.waitStatus(user, v.ID, postgres.DraftReady)
	if k := ready.Entry.Items[0].Key; k != "i1" {
		t.Fatalf("the proposal's items have no keys: %q", k)
	}
	before := ready.Entry.TotalKcal // 300 g, 350 kcal

	got, dup, err := e.svc.ApplyPatch(ctx, user, v.ID, ready.Version, "op-1", custom(domain.PatchOp{Op: domain.OpSetGrams, Key: "i1", Grams: 150}))
	if err != nil || dup {
		t.Fatalf("set grams: %v dup=%v", err, dup)
	}
	if got.Status != postgres.DraftReady || got.Version != ready.Version+1 || !near(got.Entry.TotalKcal, before/2) ||
		got.Entry.Items[0].Source != domain.ItemSourceUser || !got.CanUndo() || got.LastOpID != "op-1" {
		t.Fatalf("after set grams: %s v%d %.1f kcal %s undo=%v", got.Status, got.Version, got.Entry.TotalKcal, got.Entry.Items[0].Source, got.CanUndo())
	}
	if last := got.Inputs[len(got.Inputs)-1]; last.Kind != inputPatch || !last.Done || !strings.Contains(last.Text, "→ 150 г") {
		t.Errorf("the edit is not in the inputs for the AI: %+v", last)
	}
	// A repeat after a lost answer: the same result, nothing applied twice.
	again, dup, err := e.svc.ApplyPatch(ctx, user, v.ID, ready.Version, "op-1", custom(domain.PatchOp{Op: domain.OpSetGrams, Key: "i1", Grams: 150}))
	if err != nil || !dup || again.Version != got.Version {
		t.Fatalf("repeat: %v dup=%v v%d", err, dup, again.Version)
	}
	// A version that moved on is stale.
	if _, _, err := e.svc.ApplyPatch(ctx, user, v.ID, ready.Version, "op-2", custom(domain.PatchOp{Op: domain.OpWater, WaterML: 200})); KindOf(err) != KindStale {
		t.Fatalf("stale: %v", err)
	}
	// The last item cannot go; an unknown key, or numbers out of bounds, are invalid.
	for name, ref := range map[string]PatchRef{
		"last item":   custom(domain.PatchOp{Op: domain.OpRemove, Key: "i1"}),
		"unknown key": custom(domain.PatchOp{Op: domain.OpSetGrams, Key: "i9", Grams: 10}),
		"bounds":      custom(domain.PatchOp{Op: domain.OpAdd, Item: &domain.MealItem{Name: "x", Grams: 10, Kcal: -1}}),
		"empty":       custom(),
		"no such id":  {ID: "r7"},
	} {
		if _, _, err := e.svc.ApplyPatch(ctx, user, v.ID, got.Version, "op-x", ref); KindOf(err) != KindInvalid {
			t.Errorf("%s: %v", name, err)
		}
	}
	if _, _, err := e.svc.ApplyPatch(ctx, user, v.ID, got.Version, "op-t", custom(domain.PatchOp{Op: domain.OpEatenAt, EatenAt: time.Now().Add(48 * time.Hour)})); KindOf(err) != KindInvalid {
		t.Errorf("a time in the future: %v", err)
	}

	// Add, rename, time: one patch.
	at := time.Now().Add(-2 * time.Hour).Truncate(time.Second)
	got2, _, err := e.svc.ApplyPatch(ctx, user, v.ID, got.Version, "op-3", custom(
		domain.PatchOp{Op: domain.OpAdd, Item: &domain.MealItem{Name: "Огурец", Grams: 100, Kcal: 15, ProteinG: 0.8, CarbsG: 3}},
		domain.PatchOp{Op: domain.OpDescription, Text: "Ужин"},
		domain.PatchOp{Op: domain.OpEatenAt, EatenAt: at},
	))
	if err != nil {
		t.Fatal(err)
	}
	if len(got2.Entry.Items) != 2 || got2.Entry.Items[1].Key != "i2" || got2.Entry.Description != "Ужин" || !got2.Entry.EatenAt.Equal(at) {
		t.Fatalf("add/rename/time: %+v", got2.Entry)
	}

	// Undo brings back the state before the last edit, once.
	u, err := e.svc.UndoPatch(ctx, user, v.ID, got2.Version, "undo-1")
	if err != nil {
		t.Fatal(err)
	}
	if len(u.Entry.Items) != 1 || !near(u.Entry.TotalKcal, before/2) || u.CanUndo() || u.Version != got2.Version+1 || len(u.Inputs) != len(got2.Inputs)-1 {
		t.Fatalf("undo: %d items %.1f kcal undo=%v v%d", len(u.Entry.Items), u.Entry.TotalKcal, u.CanUndo(), u.Version)
	}
	if _, err := e.svc.UndoPatch(ctx, user, v.ID, u.Version, "undo-2"); KindOf(err) != KindNothingToUndo {
		t.Fatalf("a second undo: %v", err)
	}
	if again, err := e.svc.UndoPatch(ctx, user, v.ID, got2.Version, "undo-1"); err != nil || again.Version != u.Version {
		t.Fatalf("a repeated undo: %v v%d", err, again.Version)
	}
	// Anything else changing the draft ends the undo.
	g3, _, err := e.svc.ApplyPatch(ctx, user, v.ID, u.Version, "op-4", custom(domain.PatchOp{Op: domain.OpWater, WaterML: 250}))
	if err != nil || !g3.CanUndo() {
		t.Fatal(err)
	}
	sp, err := e.svc.SetSplit(ctx, user, v.ID, g3.Version, 2)
	if err != nil || sp.CanUndo() {
		t.Fatalf("after a split: %v undo=%v", err, sp.CanUndo())
	}
	if _, err := e.svc.UndoPatch(ctx, user, v.ID, sp.Version, "undo-3"); KindOf(err) != KindNothingToUndo {
		t.Fatalf("undo after another change: %v", err)
	}

	// What was edited by hand is what gets saved.
	c, err := e.svc.ConfirmDraft(ctx, user, v.ID, sp.Version, time.Time{})
	if err != nil || len(c.Meals) != 2 || !near(c.Meals[0].TotalKcal+c.Meals[1].TotalKcal, before/2) {
		t.Fatalf("confirm: %v %+v", err, c.Meals)
	}
}

// A chip with its correction is instant; one whose item was removed by hand since goes to the AI.
func TestRefinementPatchesOfAPhotoDraft(t *testing.T) {
	e := newEnv(t, nil)
	e.run()
	ctx := context.Background()
	user := e.user("")
	now := time.Now().Add(-time.Hour)
	v, _, err := e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{Keys: []string{e.photo(user, now), e.photo(user, now.Add(time.Minute))}, Origin: OriginCamera})
	if err != nil {
		t.Fatal(err)
	}
	ready := e.waitStatus(user, v.ID, postgres.DraftReady)
	if len(ready.RefinementPatches) != 2 || ready.RefinementPatches[0].ID != "r0" || ready.RefinementPatches[1].ID != "r1" ||
		ready.RefinementPatches[1].Ops[0].Key != "i2" {
		t.Fatalf("stored patches: %+v", ready.RefinementPatches)
	}
	// Remove the second dish by hand: «Без соуса» (remove i2) no longer fits.
	got, _, err := e.svc.ApplyPatch(ctx, user, v.ID, ready.Version, "op-1", custom(domain.PatchOp{Op: domain.OpRemove, Key: "i2"}))
	if err != nil {
		t.Fatal(err)
	}
	if _, _, err := e.svc.ApplyPatch(ctx, user, v.ID, got.Version, "op-2", PatchRef{ID: "r1"}); KindOf(err) != KindInvalid {
		t.Fatalf("a patch that no longer fits: %v", err)
	}
	// «Порция больше» still does, by id.
	big, _, err := e.svc.ApplyPatch(ctx, user, v.ID, got.Version, "op-3", PatchRef{ID: "r0"})
	if err != nil || !near(big.Entry.TotalKcal, 525) || len(big.Refinements) != 1 || big.Refinements[0] != "Без соуса" {
		t.Fatalf("r0: %v %.1f %v", err, big.Entry.TotalKcal, big.Refinements)
	}
	if turn := big.Thread[len(big.Thread)-1]; turn.Role != "user" || turn.Text != "Порция больше" {
		t.Errorf("the chip is not in the thread: %+v", turn)
	}
	// The old call with the stale chip: to the AI.
	r, ai, err := e.svc.ApplyRefinement(ctx, user, v.ID, big.Version, 0, nil)
	if err != nil || !ai || r.Status != postgres.DraftQueued {
		t.Fatalf("stale chip: %v ai=%v %s", err, ai, r.Status)
	}
	e.wait(user, v.ID, "ready again", func(v View) bool { return v.Status == postgres.DraftReady && v.Version > r.Version })
}

// Two chips in a row: after the first, the second moves to place 0 and is applied by the id the view gives
// there; undo brings both back with their old ids.
func TestTwoChipsInARow(t *testing.T) {
	e := newEnv(t, nil)
	e.run()
	ctx := context.Background()
	user := e.user("")
	now := time.Now().Add(-time.Hour)
	v, _, err := e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{Keys: []string{e.photo(user, now), e.photo(user, now.Add(time.Minute))}, Origin: OriginCamera})
	if err != nil {
		t.Fatal(err)
	}
	ready := e.waitStatus(user, v.ID, postgres.DraftReady)
	first, _, err := e.svc.ApplyPatch(ctx, user, v.ID, ready.Version, "c1", PatchRef{ID: "r0"})
	if err != nil {
		t.Fatal(err)
	}
	if len(first.Refinements) != 1 || first.Refinements[0] != "Без соуса" || len(first.RefinementPatches) != 1 || first.RefinementPatches[0].ID != "r0" {
		t.Fatalf("after r0: %v %+v", first.Refinements, first.RefinementPatches)
	}
	if _, _, err := e.svc.ApplyPatch(ctx, user, v.ID, first.Version, "c-old", PatchRef{ID: "r1"}); KindOf(err) != KindInvalid {
		t.Fatalf("the old id of the moved chip: %v", err)
	}
	second, _, err := e.svc.ApplyPatch(ctx, user, v.ID, first.Version, "c2", PatchRef{ID: first.RefinementPatches[0].ID})
	if err != nil {
		t.Fatal(err)
	}
	if len(second.Refinements) != 0 || len(second.Entry.Items) != 1 || second.Entry.Items[0].Key != "i1" {
		t.Fatalf("«Без соуса» after «Порция больше»: %v %+v", second.Refinements, second.Entry.Items)
	}
	if turn := second.Thread[len(second.Thread)-1]; turn.Text != "Без соуса" {
		t.Errorf("the thread names %q", turn.Text)
	}
	back, err := e.svc.UndoPatch(ctx, user, v.ID, second.Version, "u1")
	if err != nil || len(back.RefinementPatches) != 1 || back.RefinementPatches[0].ID != "r0" || len(back.Entry.Items) != 2 {
		t.Fatalf("undo: %v %+v", err, back.RefinementPatches)
	}
}

// A removed item's key is never given to an item added later: a stored chip patch that names it stops
// fitting instead of hitting the newcomer.
func TestRemovedKeyIsNotReused(t *testing.T) {
	e := newEnv(t, nil)
	e.run()
	ctx := context.Background()
	user := e.user("")
	now := time.Now().Add(-time.Hour)
	v, _, err := e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{Keys: []string{e.photo(user, now), e.photo(user, now.Add(time.Minute))}, Origin: OriginCamera})
	if err != nil {
		t.Fatal(err)
	}
	ready := e.waitStatus(user, v.ID, postgres.DraftReady)
	gone, _, err := e.svc.ApplyPatch(ctx, user, v.ID, ready.Version, "k1", custom(domain.PatchOp{Op: domain.OpRemove, Key: "i2"}))
	if err != nil {
		t.Fatal(err)
	}
	added, _, err := e.svc.ApplyPatch(ctx, user, v.ID, gone.Version, "k2", custom(domain.PatchOp{Op: domain.OpAdd,
		Item: &domain.MealItem{Name: "Чай", Grams: 200, Kcal: 2, CarbsG: 0.4}}))
	if err != nil {
		t.Fatal(err)
	}
	if k := added.Entry.Items[len(added.Entry.Items)-1].Key; k != "i3" {
		t.Fatalf("the new item's key = %s, want i3", k)
	}
	if _, _, err := e.svc.ApplyPatch(ctx, user, v.ID, added.Version, "k3", PatchRef{ID: "r1"}); KindOf(err) != KindInvalid {
		t.Fatalf("«Без соуса» (remove i2) must not fit the new item: %v", err)
	}
}

// The question inside a proposal: an option with its correction is instant, the default only clears it.
func TestQuestionOptionPatches(t *testing.T) {
	e := newEnv(t, nil)
	e.run()
	ctx := context.Background()
	user := e.user("")
	v, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: "пельмени #question"})
	if err != nil {
		t.Fatal(err)
	}
	ready := e.waitStatus(user, v.ID, postgres.DraftReady)
	q := ready.Question
	if q == nil || len(q.OptionPatches) != 3 || q.OptionPatches[0].ID != "q0" || q.OptionPatches[1].ID != "q1" || q.OptionPatches[2].ID != "" || ready.Confident {
		t.Fatalf("question: %+v confident=%v", q, ready.Confident)
	}
	half, ai, err := e.svc.AnswerQuestion(ctx, user, v.ID, ready.Version, 1, "", func() error { return errors.New("no AI here") })
	if err != nil || ai || half.Question != nil || !near(half.Entry.TotalKcal, ready.Entry.TotalKcal/2) || !half.Confident {
		t.Fatalf("instant answer: %v ai=%v %+v", err, ai, half.Entry)
	}
	u, err := e.svc.UndoPatch(ctx, user, v.ID, half.Version, "u1")
	if err != nil || u.Question == nil || len(u.Question.OptionPatches) != 3 {
		t.Fatalf("undo brings the question back: %v %+v", err, u.Question)
	}
	def, ai, err := e.svc.AnswerQuestion(ctx, user, v.ID, u.Version, 0, "", nil)
	if err != nil || ai || def.Question != nil || def.Entry.TotalKcal != ready.Entry.TotalKcal || def.Entry.Confidence != domain.ConfidenceHigh {
		t.Fatalf("the default option: %v ai=%v %+v", err, ai, def.Entry)
	}
}

// An empty draft can be filled by hand: only added items.
func TestFillAnEmptyDraftByHand(t *testing.T) {
	e := newEnv(t, nil)
	e.run()
	ctx := context.Background()
	user := e.user("")
	v, _, err := e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{Keys: []string{e.photo(user, time.Time{})}, Hint: "receipt", Origin: OriginCamera})
	if err != nil {
		t.Fatal(err)
	}
	nf := e.waitStatus(user, v.ID, postgres.DraftNotFood)
	if _, _, err := e.svc.ApplyPatch(ctx, user, v.ID, nf.Version, "o1", custom(domain.PatchOp{Op: domain.OpWater, WaterML: 100})); KindOf(err) != KindInvalid {
		t.Fatalf("only adding fills a draft: %v", err)
	}
	got, _, err := e.svc.ApplyPatch(ctx, user, v.ID, nf.Version, "o2", custom(
		domain.PatchOp{Op: domain.OpAdd, Item: &domain.MealItem{Name: "Яблоко", Grams: 150, Kcal: 78, CarbsG: 21}},
		domain.PatchOp{Op: domain.OpAdd, Item: &domain.MealItem{Name: "Кефир", Grams: 200, Kcal: 100, ProteinG: 6, FatG: 5, CarbsG: 8}}))
	if err != nil {
		t.Fatal(err)
	}
	if got.Status != postgres.DraftReady || got.Entry.Description != "Яблоко, Кефир" || got.Entry.Source != domain.SourcePhoto || got.AgentText != "" {
		t.Fatalf("filled: %s %+v %q", got.Status, got.Entry, got.AgentText)
	}
	u, err := e.svc.UndoPatch(ctx, user, v.ID, got.Version, "u")
	if err != nil || u.Status != postgres.DraftNotFood || u.Entry != nil {
		t.Fatalf("undo of a fill: %v %s", err, u.Status)
	}
}

// Photos taken by hand join the draft of the same meal, a saved meal of that time, or neither; they can be
// split off again (ADR-0004 §5).
func TestManualPhotosJoinAndDetach(t *testing.T) {
	e := newEnv(t, nil)
	var mu sync.Mutex
	var captions []string
	e.svc.testRunner = &hookRunner{hook: func(_ context.Context, in agent.ProcessInput) (agent.ProcessResult, bool, error) {
		mu.Lock()
		captions = append(captions, in.Caption)
		mu.Unlock()
		return agent.ProcessResult{}, false, nil
	}}
	e.run()
	ctx := context.Background()
	user := e.user("Europe/Berlin")
	lunch := time.Now().Add(-3 * time.Hour).Truncate(time.Second)

	first, err := e.svc.SubmitPhotos(ctx, user, PhotoGroup{ClientGroupID: "g1", Keys: []string{e.photo(user, lunch)}, Origin: OriginCamera, JoinNearby: true})
	if err != nil || first.Joined {
		t.Fatalf("first: %v joined=%v", err, first.Joined)
	}
	ready := e.waitStatus(user, first.ID, postgres.DraftReady)

	// 20 minutes later: the same meal.
	dessert := e.photo(user, lunch.Add(20*time.Minute))
	j, err := e.svc.SubmitPhotos(ctx, user, PhotoGroup{ClientGroupID: "g2", Keys: []string{dessert}, Caption: "десерт", Origin: OriginGallery, JoinNearby: true})
	if err != nil || !j.Joined || j.ID != first.ID || j.JoinedMealID != 0 || len(j.Joins) != 1 || j.Joins[0].ClientGroupID != "g2" {
		t.Fatalf("join: %v %+v", err, j.desc())
	}
	joined := e.wait(user, first.ID, "re-run", func(v View) bool { return v.Status == postgres.DraftReady && v.Version > ready.Version+1 })
	// The fake: a dish per new photo, and the join's words as a correction.
	if len(joined.ImageKeys) != 2 || len(joined.Entry.Items) != 3 {
		t.Fatalf("joined draft: %d photos, %d items", len(joined.ImageKeys), len(joined.Entry.Items))
	}
	mu.Lock()
	last := captions[len(captions)-1]
	mu.Unlock()
	if !containsAll(last, "Человек сам добавил", "присоединило их по времени", "десерт") {
		t.Errorf("the run was not told: %q", last)
	}
	// A repeat finds the joined draft.
	again, err := e.svc.SubmitPhotos(ctx, user, PhotoGroup{ClientGroupID: "g2", Keys: []string{dessert}, Origin: OriginGallery, JoinNearby: true})
	if err != nil || !again.Duplicate || !again.Joined || again.ID != first.ID {
		t.Fatalf("repeat: %v %+v", err, again.desc())
	}
	// Without join_nearby, far away in time, or found by the app itself: a draft of its own.
	for name, g := range map[string]PhotoGroup{
		"no join":      {Keys: []string{e.photo(user, lunch.Add(10*time.Minute))}, Origin: OriginCamera},
		"three hours":  {Keys: []string{e.photo(user, lunch.Add(4*time.Hour))}, Origin: OriginCamera, JoinNearby: true},
		"auto":         {Keys: []string{e.photo(user, lunch.Add(5*time.Minute))}, Origin: OriginAuto, JoinNearby: true},
		"no time":      {Keys: []string{e.photo(user, time.Time{})}, Origin: OriginShare, JoinNearby: true},
		"receipt hint": {Keys: []string{e.photo(user, lunch.Add(5*time.Minute))}, Origin: OriginCamera, Hint: "receipt", JoinNearby: true},
	} {
		s, err := e.svc.SubmitPhotos(ctx, user, g)
		if err != nil || s.Joined || s.ID == first.ID {
			t.Errorf("%s: %v joined=%v", name, err, s.Joined)
			continue
		}
		_, _, _ = e.svc.RejectDraft(ctx, user, s.ID, "other", false)
	}

	// Split off again: the join's photo goes to a draft of its own, the first is re-analysed without it.
	det, err := e.svc.DetachPhotos(ctx, user, first.ID, "g2", nil, "g3")
	if err != nil {
		t.Fatal(err)
	}
	if det.From.ID != first.ID || len(det.From.ImageKeys) != 1 || len(det.From.Joins) != 0 || det.From.Status != postgres.DraftQueued {
		t.Fatalf("source after detach: %+v", det.From.Draft)
	}
	if det.Detached.ID == first.ID || len(det.Detached.ImageKeys) != 1 || det.Detached.ImageKeys[0] != dessert || det.Detached.Origin != OriginGallery || det.Detached.Caption != "десерт" {
		t.Fatalf("detached: %+v", det.Detached.Draft)
	}
	// The join's group id now names the detached draft; the detach repeats safely.
	moved, err := e.svc.SubmitPhotos(ctx, user, PhotoGroup{ClientGroupID: "g2", Keys: []string{dessert}, JoinNearby: true})
	if err != nil || moved.ID != det.Detached.ID {
		t.Fatalf("the group's draft after detach: %v %d", err, moved.ID)
	}
	rep, err := e.svc.DetachPhotos(ctx, user, first.ID, "g2", nil, "g3")
	if err != nil || rep.Detached.ID != det.Detached.ID {
		t.Fatalf("repeat detach: %v", err)
	}
	// Nothing left to split off: the last photo of a photo draft stays.
	e.waitStatus(user, first.ID, postgres.DraftReady)
	if _, err := e.svc.DetachPhotos(ctx, user, first.ID, "", det.From.ImageKeys, "g4"); KindOf(err) != KindInvalid {
		t.Fatalf("detach every photo: %v", err)
	}
}

func (s Submitted) desc() string {
	return s.Status + " joined=" + map[bool]string{true: "yes", false: "no"}[s.Joined]
}

// With no open draft near, photos join a saved meal of that time as an edit; splitting them off rejects that
// edit and leaves the meal alone.
func TestManualPhotosJoinASavedMeal(t *testing.T) {
	e := newEnv(t, nil)
	e.run()
	ctx := context.Background()
	user := e.user("")
	dinner := time.Now().Add(-5 * time.Hour).Truncate(time.Second)
	v, _, err := e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{Keys: []string{e.photo(user, dinner)}, Origin: OriginCamera})
	if err != nil {
		t.Fatal(err)
	}
	ready := e.waitStatus(user, v.ID, postgres.DraftReady)
	c, err := e.svc.ConfirmDraft(ctx, user, v.ID, ready.Version, time.Time{})
	if err != nil {
		t.Fatal(err)
	}
	meal := c.Meals[0]

	j, err := e.svc.SubmitPhotos(ctx, user, PhotoGroup{ClientGroupID: "m1", Keys: []string{e.photo(user, dinner.Add(30*time.Minute))}, Origin: OriginCamera, JoinNearby: true})
	if err != nil || !j.Joined || j.JoinedMealID != meal.ID || j.Origin != OriginEdit || j.EditMealID != meal.ID || len(j.ImageKeys) != 2 {
		t.Fatalf("join a saved meal: %v %+v", err, j.desc())
	}
	edit := e.waitStatus(user, j.ID, postgres.DraftReady)
	if edit.EditBefore == nil || len(edit.Entry.Items) != 2 {
		t.Fatalf("edit draft: %+v", edit.Entry)
	}
	// Another photo near it joins that open edit draft.
	j2, err := e.svc.SubmitPhotos(ctx, user, PhotoGroup{ClientGroupID: "m2", Keys: []string{e.photo(user, dinner.Add(40*time.Minute))}, Origin: OriginCamera, JoinNearby: true})
	if err != nil || !j2.Joined || j2.ID != j.ID {
		t.Fatalf("join the edit draft: %v %+v", err, j2.desc())
	}
	e.wait(user, j.ID, "ready again", func(v View) bool { return v.Status == postgres.DraftReady && v.Version > edit.Version })

	// The meal's own photo never moves.
	if _, err := e.svc.DetachPhotos(ctx, user, j.ID, "", meal.ImageKeys, "x"); KindOf(err) != KindInvalid {
		t.Fatalf("detach the meal's photo: %v", err)
	}
	d1, err := e.svc.DetachPhotos(ctx, user, j.ID, "m2", nil, "m2-split")
	if err != nil || d1.From.Status != postgres.DraftQueued {
		t.Fatalf("detach the second join: %v %s", err, d1.From.Status)
	}
	e.waitStatus(user, j.ID, postgres.DraftReady)
	d2, err := e.svc.DetachPhotos(ctx, user, j.ID, "m1", nil, "m1-split")
	if err != nil || d2.From.Status != postgres.DraftRejected || d2.Detached.Status != postgres.DraftQueued {
		t.Fatalf("detach the last join of an edit: %v %s %s", err, d2.From.Status, d2.Detached.Status)
	}
	m, err := e.store.GetMeal(ctx, meal.ID, user)
	if err != nil || m.TotalKcal != meal.TotalKcal || len(m.ImageKeys) != 1 {
		t.Fatalf("the meal changed: %v %+v", err, m)
	}
	// A repeat of the first group (a resumed job) finds the draft its photos are in now, not the rejected edit.
	again, err := e.svc.SubmitPhotos(ctx, user, PhotoGroup{ClientGroupID: "m1", Keys: j.ImageKeys[1:], Origin: OriginCamera, JoinNearby: true})
	if err != nil || again.ID != d2.Detached.ID || again.Joined || !again.Duplicate {
		t.Fatalf("repeat after detach: %v %d (want %d) joined=%v", err, again.ID, d2.Detached.ID, again.Joined)
	}
}

// A photo that joined a text draft can be split off again: the draft keeps its words.
func TestDetachFromATextDraft(t *testing.T) {
	e := newEnv(t, nil)
	e.run()
	ctx := context.Background()
	user := e.user("")
	v, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: "суп"})
	if err != nil {
		t.Fatal(err)
	}
	ready := e.waitStatus(user, v.ID, postgres.DraftReady)
	j, err := e.svc.SubmitPhotos(ctx, user, PhotoGroup{ClientGroupID: "t1", Keys: []string{e.photo(user, time.Now().Add(-5*time.Minute))}, Origin: OriginCamera, JoinNearby: true})
	if err != nil || !j.Joined || j.ID != v.ID {
		t.Fatalf("join a text draft: %v %+v", err, j.desc())
	}
	e.wait(user, v.ID, "re-run", func(x View) bool { return x.Status == postgres.DraftReady && x.Version > ready.Version+1 })
	det, err := e.svc.DetachPhotos(ctx, user, v.ID, "t1", nil, "t1-split")
	if err != nil {
		t.Fatalf("detach from a text draft: %v", err)
	}
	if det.From.Status != postgres.DraftQueued || len(det.From.ImageKeys) != 0 || len(det.Detached.ImageKeys) != 1 {
		t.Fatalf("after detach: %s %d photos, detached %d", det.From.Status, len(det.From.ImageKeys), len(det.Detached.ImageKeys))
	}
	back := e.waitStatus(user, v.ID, postgres.DraftReady)
	if back.Entry == nil || len(back.Entry.ImageKeys) != 0 {
		t.Fatalf("the text draft after detach: %+v", back.Entry)
	}
}

// A receipt photographed by hand near a meal joins its draft by time; the run that reads it saves the
// receipt, and it is split off into a RECEIPT draft of its own: the meal's draft stays as it was.
func TestAReceiptThatJoinedIsSplitOff(t *testing.T) {
	e := newEnv(t, nil)
	ctx := context.Background()
	e.svc.enricher = enricherFunc(func(context.Context, int64, int64) (agent.EnrichResult, error) { return agent.EnrichResult{}, nil })
	e.svc.testRunner = &hookRunner{hook: func(_ context.Context, in agent.ProcessInput) (agent.ProcessResult, bool, error) {
		if !strings.Contains(in.Caption, "Человек сам добавил") {
			return agent.ProcessResult{}, false, nil
		}
		if !strings.Contains(in.Caption, "кассовый чек") {
			t.Errorf("the run is not told about receipts: %q", in.Caption)
		}
		r := domain.Receipt{TGUserID: in.UserID, PurchasedAt: time.Now(), Store: "REWE", Total: 3.5, Currency: "€",
			Source: domain.ReceiptSourcePhoto, ImageKeys: in.ImageKeys,
			Items: []domain.ReceiptItem{{RawName: "MILCH", Name: "Молоко", Category: "молочное", Quantity: 1, Price: 1.19}}}
		id, _, err := e.store.InsertReceipt(ctx, r)
		r.ID = id
		return agent.ProcessResult{Receipt: &r}, true, err
	}}
	e.run()
	user := e.user("")
	lunch := time.Now().Add(-2 * time.Hour).Truncate(time.Second)
	first, err := e.svc.SubmitPhotos(ctx, user, PhotoGroup{ClientGroupID: "r1", Keys: []string{e.photo(user, lunch)}, Origin: OriginCamera, JoinNearby: true})
	if err != nil {
		t.Fatal(err)
	}
	ready := e.waitStatus(user, first.ID, postgres.DraftReady)
	receipt := e.photo(user, lunch.Add(15*time.Minute))
	j, err := e.svc.SubmitPhotos(ctx, user, PhotoGroup{ClientGroupID: "r2", Keys: []string{receipt}, Origin: OriginCamera, JoinNearby: true})
	if err != nil || !j.Joined || j.ID != first.ID {
		t.Fatalf("join: %v %+v", err, j.desc())
	}
	after := e.wait(user, first.ID, "run with the receipt", func(v View) bool { return v.Status == postgres.DraftReady && v.Version > ready.Version+1 })
	if len(after.ImageKeys) != 1 || len(after.Joins) != 0 || after.ReceiptID != 0 || after.Receipt != nil ||
		after.Entry == nil || after.Entry.TotalKcal != ready.Entry.TotalKcal || len(after.Entry.ImageKeys) != 1 {
		t.Fatalf("the meal's draft after the receipt: photos=%d joins=%d receipt=%d %+v", len(after.ImageKeys), len(after.Joins), after.ReceiptID, after.Entry)
	}
	rd, err := e.store.DraftByClientGroup(ctx, user, "r2")
	if err != nil || rd.ID == first.ID || rd.Status != postgres.DraftReceipt || rd.ReceiptID == 0 || len(rd.ImageKeys) != 1 || rd.ImageKeys[0] != receipt {
		t.Fatalf("the receipt's draft: %v %+v", err, rd)
	}
	rv, err := e.svc.GetDraft(ctx, user, rd.ID)
	if err != nil || rv.Receipt == nil || rv.Receipt.Store != "REWE" {
		t.Fatalf("receipt view: %v %+v", err, rv.Receipt)
	}
}
