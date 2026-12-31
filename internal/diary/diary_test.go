package diary

import (
	"context"
	"errors"
	"fmt"
	"slices"
	"sort"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// hookRunner is the fake agent with a hook in front of every call.
type hookRunner struct {
	hook  func(ctx context.Context, in agent.ProcessInput) (agent.ProcessResult, bool, error)
	calls atomic.Int64
}

func (h *hookRunner) Process(ctx context.Context, in agent.ProcessInput) (agent.ProcessResult, error) {
	h.calls.Add(1)
	if h.hook != nil {
		if res, handled, err := h.hook(ctx, in); handled || err != nil {
			return res, err
		}
	}
	return fakeAgent{}.Process(ctx, in)
}

func (h *hookRunner) EndSession(context.Context, int64, string) error { return nil }

func TestPhotoDraftToDiary(t *testing.T) {
	e := newEnv(t, nil)
	e.run()
	ctx := context.Background()
	msk, _ := time.LoadLocation("Europe/Moscow")
	user := e.user("Europe/Moscow")
	t1 := time.Date(2026, 12, 25, 13, 5, 0, 0, msk)
	t2 := t1.Add(7 * time.Minute)
	k2 := e.photo(user, t2)
	k1 := e.photo(user, t1)

	// Sent out of order: the draft orders them by capture time.
	v, dup, err := e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{ClientGroupID: "g-1", Keys: []string{k2, k1}, Caption: "обед с чаем",
		Origin: OriginCamera, Hint: "food", Timezone: "Europe/Moscow"})
	if err != nil || dup {
		t.Fatalf("submit: %v dup=%v", err, dup)
	}
	if !slices.Equal(v.ImageKeys, []string{k1, k2}) || !v.CapturedFrom.Equal(t1) || !v.CapturedTo.Equal(t2) || v.Status != postgres.DraftQueued {
		t.Fatalf("submitted draft: keys=%v from=%v to=%v status=%s", v.ImageKeys, v.CapturedFrom, v.CapturedTo, v.Status)
	}
	if len(v.Photos) != 2 || v.Photos[0].Width != 32 || !v.Photos[0].TakenAt.Equal(t1) {
		t.Errorf("photos of the view: %+v", v.Photos)
	}
	again, dup, err := e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{ClientGroupID: "g-1", Keys: []string{k1}})
	if err != nil || !dup || again.ID != v.ID {
		t.Fatalf("repeated group: %v dup=%v id=%d", err, dup, again.ID)
	}

	ready := e.waitStatus(user, v.ID, postgres.DraftReady)
	if ready.Entry == nil || len(ready.Entry.Items) != 2 || !near(ready.Entry.TotalKcal, 700) || !ready.Confident {
		t.Fatalf("proposal: %+v confident=%v", ready.Entry, ready.Confident)
	}
	if !ready.Entry.EatenAt.Equal(t1) {
		t.Errorf("eaten_at = %v, want the first photo's %v", ready.Entry.EatenAt, t1)
	}
	if !slices.Equal(ready.Entry.ImageKeys, []string{k1, k2}) || ready.Entry.WaterML != 250 {
		t.Errorf("proposal keys/water: %v %d", ready.Entry.ImageKeys, ready.Entry.WaterML)
	}
	if !strings.Contains(ready.VisionNotes, "Фото 0 (тест)") || !ready.Inputs[0].Done || !ready.Inputs[0].Described {
		t.Errorf("vision notes / inputs after the run: %q %+v", ready.VisionNotes, ready.Inputs)
	}
	if ready.ReadyAt.IsZero() || len(ready.Refinements) != 2 {
		t.Errorf("ready_at %v refinements %v", ready.ReadyAt, ready.Refinements)
	}

	c, err := e.svc.ConfirmDraft(ctx, user, v.ID, ready.Version, time.Time{})
	if err != nil {
		t.Fatalf("confirm: %v", err)
	}
	if c.Draft.Status != postgres.DraftConfirmed || len(c.Meals) != 1 || !slices.Equal(c.Draft.MealIDs, []int64{c.Meals[0].ID}) {
		t.Fatalf("confirmed: %+v meals=%d", c.Draft.Draft.MealIDs, len(c.Meals))
	}
	m := c.Meals[0]
	if !m.EatenAt.Equal(t1) || !near(m.TotalKcal, 700) || !near(m.TotalFiberG, 8) || m.WaterML != 250 ||
		!slices.Equal(m.ImageKeys, []string{k1, k2}) || m.Source != domain.SourcePhoto || m.ChangeSeq == 0 {
		t.Fatalf("saved meal: %+v", m)
	}
	var ml int
	var drunk time.Time
	if err := e.conn.QueryRow(ctx, `SELECT ml, drunk_at FROM water_entries WHERE meal_id = $1`, m.ID).Scan(&ml, &drunk); err != nil || ml != 250 || !drunk.Equal(t1) {
		t.Fatalf("water row: %d at %v, %v", ml, drunk, err)
	}
	var turns int
	if err := e.conn.QueryRow(ctx, `SELECT COUNT(*) FROM meal_threads WHERE meal_id = $1`, m.ID).Scan(&turns); err != nil || turns < 2 {
		t.Errorf("thread turns: %d %v", turns, err)
	}
	// A repeated confirmation (the answer got lost) returns the same meal.
	re, err := e.svc.ConfirmDraft(ctx, user, v.ID, ready.Version, time.Time{})
	if err != nil || len(re.Meals) != 1 || re.Meals[0].ID != m.ID {
		t.Fatalf("repeated confirm: %v %+v", err, re.Draft.MealIDs)
	}
	var meals int
	_ = e.conn.QueryRow(ctx, `SELECT COUNT(*) FROM meal_entries WHERE tg_user_id = $1`, user).Scan(&meals)
	if meals != 1 {
		t.Errorf("meals saved: %d", meals)
	}
}

func TestSplitAndVersionConflict(t *testing.T) {
	e := newEnv(t, nil)
	ctx := context.Background()
	user := e.user("Europe/Berlin")
	berlin, _ := time.LoadLocation("Europe/Berlin")
	// The night before the DST change of 2027-03-28: the portions keep 19:30.
	eaten := time.Date(2027, 3, 27, 19, 30, 0, 0, berlin)
	e.svc.now = func() time.Time { return eaten.Add(time.Hour) }
	e.run()

	v, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: "кастрюля супа на 3 дня", EatenAt: eaten, Timezone: "Europe/Berlin"})
	if err != nil {
		t.Fatal(err)
	}
	ready := e.waitStatus(user, v.ID, postgres.DraftReady)
	if ready.SplitDays != 3 || ready.Entry == nil || !ready.Entry.EatenAt.Equal(eaten) {
		t.Fatalf("split proposal: split=%d entry=%+v", ready.SplitDays, ready.Entry)
	}

	// Changing the split bumps the version: confirming the old one is stale.
	split, err := e.svc.SetSplit(ctx, user, v.ID, ready.Version, 4)
	if err != nil || split.SplitDays != 4 || split.Version != ready.Version+1 {
		t.Fatalf("set split: %v %d v%d", err, split.SplitDays, split.Version)
	}
	if _, err := e.svc.ConfirmDraft(ctx, user, v.ID, ready.Version, time.Time{}); KindOf(err) != KindStale {
		t.Fatalf("stale confirm: %v", err)
	}
	if _, err := e.svc.AmendDraft(ctx, user, v.ID, ready.Version, "и хлеб"); KindOf(err) != KindStale {
		t.Fatalf("stale amend: %v", err)
	}
	if _, err := e.svc.SetSplit(ctx, user, v.ID, split.Version, 15); KindOf(err) != KindInvalid {
		t.Fatalf("15 days: %v", err)
	}
	if split, err = e.svc.SetSplit(ctx, user, v.ID, split.Version, 3); err != nil {
		t.Fatal(err)
	}

	c, err := e.svc.ConfirmDraft(ctx, user, v.ID, split.Version, time.Time{})
	if err != nil {
		t.Fatalf("confirm: %v", err)
	}
	if len(c.Meals) != 3 {
		t.Fatalf("split into %d meals", len(c.Meals))
	}
	for k, m := range c.Meals {
		local := m.EatenAt.In(berlin)
		if local.Day() != 27+k || local.Hour() != 19 || local.Minute() != 30 {
			t.Errorf("portion %d at %v", k, local)
		}
		// meal_entries keeps totals with one decimal: 350/3 is stored as 116.7.
		if !near(m.TotalKcal, 116.7) || !near(m.TotalFiberG, 1.0) || m.WaterML != 83 ||
			!strings.HasSuffix(m.Description, fmt.Sprintf("(%d/3)", k+1)) {
			t.Errorf("portion %d: kcal %.2f fibre %.2f water %d %q", k, m.TotalKcal, m.TotalFiberG, m.WaterML, m.Description)
		}
	}
	var water int
	_ = e.conn.QueryRow(ctx, `SELECT COALESCE(SUM(ml), 0) FROM water_entries WHERE tg_user_id = $1`, user).Scan(&water)
	if water != 249 {
		t.Errorf("water of the portions: %d", water)
	}
}

func TestSplitMealScalesFibre(t *testing.T) {
	m := domain.MealEntry{Description: "Торт", EatenAt: time.Date(2026, 12, 26, 20, 0, 0, 0, time.UTC), WaterML: 100,
		Items: []domain.MealItem{{Name: "Торт", Grams: 800, Kcal: 3200, ProteinG: 40, FatG: 160, CarbsG: 400, FiberG: 16}}}
	m.SumTotals()
	parts := SplitMeal(m, 4, time.UTC)
	if len(parts) != 4 {
		t.Fatalf("%d parts", len(parts))
	}
	for k, p := range parts {
		if p.Items[0].FiberG != 4 || p.TotalFiberG != 4 || p.TotalKcal != 800 || p.Items[0].Grams != 200 || p.WaterML != 25 {
			t.Errorf("part %d: %+v", k, p)
		}
		if !p.EatenAt.Equal(m.EatenAt.AddDate(0, 0, k)) || p.Description != fmt.Sprintf("Торт (%d/4)", k+1) {
			t.Errorf("part %d: %v %q", k, p.EatenAt, p.Description)
		}
	}
	if m.Items[0].FiberG != 16 {
		t.Error("the original was modified")
	}
	if got := SplitMeal(m, 1, nil); len(got) != 1 || got[0].TotalKcal != 3200 {
		t.Errorf("no split: %+v", got)
	}
}

// Two workers, two people: a person's drafts run one at a time and in
// order, different people's run at the same time.
func TestWorkersOnePerPersonInOrder(t *testing.T) {
	e := newEnv(t, nil)
	ctx := context.Background()
	alice, bob := e.user(""), e.user("")

	type span struct {
		user       int64
		caption    string
		start, end time.Time
	}
	var mu sync.Mutex
	var spans []span
	running := map[int64]int{}
	overlapSame := false
	e.svc.testRunner = &hookRunner{hook: func(ctx context.Context, in agent.ProcessInput) (agent.ProcessResult, bool, error) {
		mu.Lock()
		running[in.UserID]++
		if running[in.UserID] > 1 {
			overlapSame = true
		}
		mu.Unlock()
		start := time.Now()
		time.Sleep(150 * time.Millisecond)
		res, err := fakeAgent{}.Process(ctx, in)
		mu.Lock()
		running[in.UserID]--
		spans = append(spans, span{in.UserID, in.Caption, start, time.Now()})
		mu.Unlock()
		return res, true, err
	}}

	var ids []int64
	for i, u := range []int64{alice, alice, bob, alice, bob} {
		v, _, err := e.svc.SubmitText(ctx, u, TextInput{Text: fmt.Sprintf("блюдо %d", i)})
		if err != nil {
			t.Fatal(err)
		}
		ids = append(ids, v.ID)
	}
	e.run()
	users := []int64{alice, alice, bob, alice, bob}
	for i, id := range ids {
		e.waitStatus(users[i], id, postgres.DraftReady)
	}
	mu.Lock()
	defer mu.Unlock()
	if overlapSame {
		t.Error("two drafts of one person ran at the same time")
	}
	var aliceOrder []string
	parallel := false
	sort.Slice(spans, func(i, j int) bool { return spans[i].start.Before(spans[j].start) })
	for i, s := range spans {
		if s.user == alice {
			aliceOrder = append(aliceOrder, s.caption)
		}
		for _, o := range spans[i+1:] {
			if o.user != s.user && o.start.Before(s.end) {
				parallel = true
			}
		}
	}
	if !slices.Equal(aliceOrder, []string{"блюдо 0", "блюдо 1", "блюдо 3"}) {
		t.Errorf("alice's drafts ran in the order %v", aliceOrder)
	}
	if !parallel {
		t.Error("two people's drafts never ran at the same time with two workers")
	}
}

// What the person did goes before the photos the app found by itself.
func TestClaimPutsThePersonFirst(t *testing.T) {
	e := newEnv(t, nil)
	ctx := context.Background()
	user := e.user("")
	auto, _, err := e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{Keys: []string{e.photo(user, time.Time{})}, Origin: OriginAuto})
	if err != nil {
		t.Fatal(err)
	}
	typed, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: "борщ"})
	if err != nil {
		t.Fatal(err)
	}
	d, ok, err := e.store.DraftClaim(ctx, "test-claim", "")
	if err != nil || !ok || d.ID != typed.ID {
		t.Fatalf("claimed %d (ok=%v, %v), want the typed draft %d before the auto one %d", d.ID, ok, err, typed.ID, auto.ID)
	}
	// While it is processing nothing else of this person is claimable.
	if d2, ok, err := e.store.DraftClaim(ctx, "test-claim-2", ""); err != nil || ok {
		t.Fatalf("a second draft of the same person was claimed: %d %v", d2.ID, err)
	}
}

func TestRetryAndStaleReclaim(t *testing.T) {
	e := newEnv(t, func(o *Options) { o.StaleAfter = time.Minute })
	ctx := context.Background()
	user := e.user("")

	// A flaky AI: the first call fails.
	var fails atomic.Int64
	fails.Store(1)
	e.svc.testRunner = &hookRunner{hook: func(ctx context.Context, in agent.ProcessInput) (agent.ProcessResult, bool, error) {
		if fails.Add(-1) >= 0 {
			return agent.ProcessResult{}, true, errors.New("upstream 529")
		}
		return agent.ProcessResult{}, false, nil
	}}
	e.run()
	v, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: "омлет"})
	if err != nil {
		t.Fatal(err)
	}
	failed := e.waitStatus(user, v.ID, postgres.DraftFailed)
	if failed.Error != msgAgentFailed.RU || failed.Inputs[0].Done {
		t.Fatalf("failed draft: %q %+v", failed.Error, failed.Inputs)
	}
	if _, err := e.svc.ConfirmDraft(ctx, user, v.ID, failed.Version, time.Time{}); KindOf(err) != KindState {
		t.Fatalf("confirming a failed draft: %v", err)
	}
	if _, err := e.svc.RetryDraft(ctx, user, v.ID); err != nil {
		t.Fatalf("retry: %v", err)
	}
	ready := e.waitStatus(user, v.ID, postgres.DraftReady)
	if ready.Entry == nil || ready.Entry.Items[0].Name != "омлет" || ready.Attempts != 0 {
		t.Fatalf("after retry: %+v attempts=%d", ready.Entry, ready.Attempts)
	}
	if _, err := e.svc.RetryDraft(ctx, user, v.ID); KindOf(err) != KindState {
		t.Errorf("retrying a ready draft: %v", err)
	}
	e.stop()

	// A worker that died mid-run: its claim goes stale and the draft is
	// queued again; after three lost runs it fails for good.
	w, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: "каша"})
	if err != nil {
		t.Fatal(err)
	}
	if d, ok, err := e.store.DraftClaim(ctx, "dead-worker", "думаю"); err != nil || !ok || d.ID != w.ID {
		t.Fatalf("claim: %v %v", ok, err)
	}
	e.exec(`UPDATE meal_drafts SET claimed_at = NOW() - INTERVAL '20 minutes' WHERE id = $1`, w.ID)
	e.svc.maintainOnce(ctx)
	back, _ := e.svc.GetDraft(ctx, user, w.ID)
	if back.Status != postgres.DraftQueued || back.Worker != "" || back.StatusLine != lineRetrying.RU || back.Attempts != 1 {
		t.Fatalf("reclaimed: %s worker=%q line=%q attempts=%d", back.Status, back.Worker, back.StatusLine, back.Attempts)
	}
	e.exec(`UPDATE meal_drafts SET status = 'processing', worker = 'dead', attempts = 3, claimed_at = NOW() - INTERVAL '20 minutes' WHERE id = $1`, w.ID)
	e.svc.maintainOnce(ctx)
	gaveUp, _ := e.svc.GetDraft(ctx, user, w.ID)
	if gaveUp.Status != postgres.DraftFailed || gaveUp.Error != msgGaveUp.RU {
		t.Fatalf("after three attempts: %s %q", gaveUp.Status, gaveUp.Error)
	}
	// A fresh claim is left alone.
	x, _, _ := e.svc.SubmitText(ctx, user, TextInput{Text: "суп"})
	if _, ok, _ := e.store.DraftClaim(ctx, "live-worker", ""); !ok {
		t.Fatal("claim")
	}
	e.svc.maintainOnce(ctx)
	if live, _ := e.svc.GetDraft(ctx, user, x.ID); live.Status != postgres.DraftProcessing || live.Worker != "live-worker" {
		t.Errorf("a live claim was reclaimed: %s %q", live.Status, live.Worker)
	}
	// A late result of the dead worker is dropped.
	plan := turnPlan{pending: []int{0}, sent: map[string]bool{}}
	if _, _, err := e.svc.finish(ctx, back.Draft, "dead-worker", plan, turnOutcome{status: postgres.DraftNotFood, agentText: "x"}); !errors.Is(err, errClaimLost) {
		t.Errorf("a stale worker's result was accepted: %v", err)
	}
}

func TestAutoConfirm(t *testing.T) {
	e := newEnv(t, nil)
	e.run()
	ctx := context.Background()
	user, manual := e.user(""), e.user("")
	e.exec(`UPDATE users SET auto_confirm_hours = 2 WHERE tg_user_id = $1`, user)

	confident, _, _ := e.svc.SubmitText(ctx, user, TextInput{Text: "овсянка"})
	asks, _, _ := e.svc.SubmitText(ctx, user, TextInput{Text: "что-то вкусное?"})
	young, _, _ := e.svc.SubmitText(ctx, user, TextInput{Text: "кефир"})
	other, _, _ := e.svc.SubmitText(ctx, manual, TextInput{Text: "яблоко"})
	e.waitStatus(user, confident.ID, postgres.DraftReady)
	e.waitStatus(user, asks.ID, postgres.DraftNeedsAnswer)
	e.waitStatus(user, young.ID, postgres.DraftReady)
	e.waitStatus(manual, other.ID, postgres.DraftReady)
	e.exec(`UPDATE meal_drafts SET ready_at = NOW() - INTERVAL '3 hours' WHERE id = ANY($1)`, []int64{confident.ID, asks.ID, other.ID})
	e.exec(`UPDATE meal_drafts SET ready_at = NOW() - INTERVAL '1 hour' WHERE id = $1`, young.ID)

	e.svc.autoConfirm(ctx)
	got, _ := e.svc.GetDraft(ctx, user, confident.ID)
	if got.Status != postgres.DraftConfirmed || len(got.MealIDs) != 1 {
		t.Fatalf("confident draft: %s %v", got.Status, got.MealIDs)
	}
	var note string
	_ = e.conn.QueryRow(ctx, `SELECT text FROM meal_threads WHERE meal_id = $1 ORDER BY seq DESC LIMIT 1`, got.MealIDs[0]).Scan(&note)
	if note != threadAutoConfirm {
		t.Errorf("thread note: %q", note)
	}
	for _, c := range []struct {
		user int64
		id   int64
		why  string
	}{{user, asks.ID, "with a question"}, {user, young.ID, "ready for less than the setting"}, {manual, other.ID, "of a person without the setting"}} {
		if d, _ := e.svc.GetDraft(ctx, c.user, c.id); d.Status == postgres.DraftConfirmed {
			t.Errorf("a draft %s was auto-confirmed", c.why)
		}
	}
}

// Security regression: the automatic confirmation kept writing a blocked person's drafts into the diary.
// It stops with the block, also when the block comes between the candidates' query and the confirmation.
func TestAutoConfirmSkipsBlockedOwners(t *testing.T) {
	e := newEnv(t, nil)
	e.run()
	ctx := context.Background()
	user := e.user("")
	e.exec(`UPDATE users SET auto_confirm_hours = 1 WHERE tg_user_id = $1`, user)
	v, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: "овсянка"})
	if err != nil {
		t.Fatal(err)
	}
	e.waitStatus(user, v.ID, postgres.DraftReady)
	e.exec(`UPDATE meal_drafts SET ready_at = NOW() - INTERVAL '2 hours' WHERE id = $1`, v.ID)
	if err := e.store.SetAccess(ctx, user, domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}
	e.svc.autoConfirm(ctx)
	if d, _ := e.svc.GetDraft(ctx, user, v.ID); d.Status != postgres.DraftReady || len(d.MealIDs) != 0 {
		t.Fatalf("a blocked owner's draft was confirmed by the server: %s %v", d.Status, d.MealIDs)
	}
	// Unblocked, the same draft goes as before.
	if err := e.store.SetAccess(ctx, user, domain.AccessApproved); err != nil {
		t.Fatal(err)
	}
	e.svc.autoConfirm(ctx)
	if d, _ := e.svc.GetDraft(ctx, user, v.ID); d.Status != postgres.DraftConfirmed {
		t.Fatalf("after the block was lifted: %s", d.Status)
	}
}

func TestQuestionThenAnswer(t *testing.T) {
	e := newEnv(t, nil)
	e.run()
	ctx := context.Background()
	user := e.user("")
	v, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: "что-то вкусное?"})
	if err != nil {
		t.Fatal(err)
	}
	q := e.waitStatus(user, v.ID, postgres.DraftNeedsAnswer)
	if q.Question == nil || q.Question.Text != "Сколько съели?" || q.Entry != nil || q.Confident {
		t.Fatalf("question: %+v", q.Question)
	}
	if _, err := e.svc.ConfirmDraft(ctx, user, v.ID, q.Version, time.Time{}); KindOf(err) != KindState {
		t.Fatalf("confirming without a proposal: %v", err)
	}
	if _, _, err := e.svc.AnswerQuestion(ctx, user, v.ID, q.Version, 7, "", nil); KindOf(err) != KindInvalid {
		t.Fatalf("an answer that is neither an option nor text: %v", err)
	}
	a, ai, err := e.svc.AnswerQuestion(ctx, user, v.ID, q.Version, 0, "", nil)
	if err != nil || a.Question != nil || !ai {
		t.Fatalf("answer: %v %+v", err, a.Question)
	}
	ready := e.waitStatus(user, v.ID, postgres.DraftReady)
	if ready.Entry == nil || !strings.Contains(ready.Entry.Items[0].Name, "что-то вкусное?") || !strings.Contains(ready.Entry.Items[0].Name, "Ответ на вопрос") {
		t.Fatalf("the answer run did not carry the first words: %+v", ready.Entry)
	}
	roles := []string{}
	for _, turn := range ready.Thread {
		roles = append(roles, turn.Role+":"+turn.Text)
	}
	if !slices.Contains(roles, "assistant:Сколько съели?") || !slices.Contains(roles, "user:Всё") {
		t.Errorf("thread: %v", roles)
	}

	// A refinement with its correction applies at once (ADR-0004): no AI run, the chip is used up.
	r, ai, err := e.svc.ApplyRefinement(ctx, user, v.ID, ready.Version, 0, func() error { t.Error("the AI gate ran for an instant chip"); return nil })
	if err != nil || ai || r.Status != postgres.DraftReady || r.Version != ready.Version+1 || !r.CanUndo() {
		t.Fatalf("instant refinement: %v ai=%v %s v%d", err, ai, r.Status, r.Version)
	}
	if r.Entry.TotalKcal != ready.Entry.TotalKcal*1.5 || len(r.Refinements) != 1 || r.Refinements[0] != "Без соуса" || len(r.RefinementPatches) != 1 {
		t.Fatalf("instant refinement result: %.1f→%.1f %v", ready.Entry.TotalKcal, r.Entry.TotalKcal, r.Refinements)
	}
	// A chip without one (a single item: «Без соуса» has nothing to remove) goes to the AI, through the gate.
	gateErr := errors.New("quota")
	if _, _, err := e.svc.ApplyRefinement(ctx, user, v.ID, r.Version, 0, func() error { return gateErr }); !errors.Is(err, gateErr) {
		t.Fatalf("the gate must stop the AI path: %v", err)
	}
	r2, ai, err := e.svc.ApplyRefinement(ctx, user, v.ID, r.Version, 0, nil)
	if err != nil || !ai || r2.Status != postgres.DraftQueued {
		t.Fatalf("refinement in words: %v ai=%v %s", err, ai, r2.Status)
	}
	refined := e.wait(user, v.ID, "refined", func(v View) bool { return v.Status == postgres.DraftReady && v.Version > r2.Version })
	if last := refined.Entry.Items[len(refined.Entry.Items)-1].Name; !strings.Contains(last, "Без соуса") {
		t.Errorf("refinement not applied: %q", last)
	}
}

func TestLatePhotosJoinAProcessingDraft(t *testing.T) {
	e := newEnv(t, nil)
	ctx := context.Background()
	user := e.user("")
	release := make(chan struct{})
	var images []int
	var notes []string
	var mu sync.Mutex
	first := true
	e.svc.testRunner = &hookRunner{hook: func(ctx context.Context, in agent.ProcessInput) (agent.ProcessResult, bool, error) {
		mu.Lock()
		images = append(images, len(in.Images))
		notes = append(notes, in.VisionNotes)
		wait := first
		first = false
		mu.Unlock()
		if wait {
			<-release
		}
		return agent.ProcessResult{}, false, nil
	}}
	e.run()
	taken := time.Now().Add(-2 * time.Hour).Truncate(time.Second)
	v, _, err := e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{Keys: []string{e.photo(user, taken)}, Origin: OriginAuto})
	if err != nil {
		t.Fatal(err)
	}
	e.waitStatus(user, v.ID, postgres.DraftProcessing)
	late := e.photo(user, taken.Add(10*time.Minute))
	added, err := e.svc.AddPhotos(ctx, user, v.ID, []string{late})
	if err != nil || added.Status != postgres.DraftProcessing || len(added.ImageKeys) != 2 {
		t.Fatalf("add photos: %v %s %v", err, added.Status, added.ImageKeys)
	}
	if same, err := e.svc.AddPhotos(ctx, user, v.ID, []string{late}); err != nil || same.Version != added.Version {
		t.Fatalf("adding the same photo again must change nothing: %v v%d/%d", err, same.Version, added.Version)
	}
	close(release)
	ready := e.wait(user, v.ID, "ready with both photos", func(v View) bool {
		return v.Status == postgres.DraftReady && v.Entry != nil && len(v.Entry.Items) == 2
	})
	mu.Lock()
	defer mu.Unlock()
	if !slices.Equal(images, []int{1, 1}) {
		t.Errorf("photos per run: %v (the second run must send only the new one)", images)
	}
	if len(notes) != 2 || notes[0] != "" || !strings.Contains(notes[1], "Фото 0 (тест)") {
		t.Errorf("vision notes per run: %q", notes)
	}
	if !ready.Entry.EatenAt.Equal(taken) || !slices.Equal(ready.Entry.ImageKeys, ready.ImageKeys) || len(ready.ImageKeys) != 2 {
		t.Errorf("proposal: %v %v", ready.Entry.EatenAt, ready.Entry.ImageKeys)
	}
	for _, in := range ready.Inputs {
		if !in.Done || !in.Described {
			t.Errorf("input left behind: %+v", in)
		}
	}
}

func TestEditDraftUpdatesTheMeal(t *testing.T) {
	e := newEnv(t, nil)
	e.run()
	ctx := context.Background()
	user := e.user("")
	eaten := time.Now().AddDate(0, 0, -3).Truncate(time.Second)
	key := e.photo(user, eaten)
	meal := domain.MealEntry{TGUserID: user, EatenAt: eaten, Description: "Сельдь", Confidence: domain.ConfidenceMedium, Source: domain.SourcePhoto,
		Items: []domain.MealItem{{Name: "Сельдь", Grams: 190, Kcal: 456}}, ImageKeys: []string{key}}
	meal.SumTotals()
	id, err := e.store.InsertMeal(ctx, meal)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := e.svc.EditMealWithText(ctx, user, id+1000000, "x", ""); KindOf(err) != KindNotFound {
		t.Fatalf("someone else's meal: %v", err)
	}
	v, err := e.svc.EditMealWithText(ctx, user, id, "это была индейка", "")
	if err != nil {
		t.Fatal(err)
	}
	ready := e.waitStatus(user, v.ID, postgres.DraftReady)
	if ready.EditMealID != id || ready.EditBefore == nil || ready.EditBefore.TotalKcal != 456 || ready.Entry == nil || ready.Entry.ID != id {
		t.Fatalf("edit draft: edit=%d before=%+v entry=%+v", ready.EditMealID, ready.EditBefore, ready.Entry)
	}
	if _, err := e.svc.SetSplit(ctx, user, v.ID, ready.Version, 3); KindOf(err) != KindState {
		t.Errorf("splitting an edit: %v", err)
	}
	c, err := e.svc.ConfirmDraft(ctx, user, v.ID, ready.Version, time.Time{})
	if err != nil || len(c.Meals) != 1 || c.Meals[0].ID != id {
		t.Fatalf("confirm edit: %v %+v", err, c.Draft.MealIDs)
	}
	got := c.Meals[0]
	if !near(got.TotalKcal, 506) || !got.EatenAt.Equal(eaten) || !slices.Equal(got.ImageKeys, []string{key}) {
		t.Fatalf("edited meal: kcal %.1f at %v keys %v", got.TotalKcal, got.EatenAt, got.ImageKeys)
	}
	var n int
	_ = e.conn.QueryRow(ctx, `SELECT COUNT(*) FROM meal_entries WHERE tg_user_id = $1`, user).Scan(&n)
	if n != 1 {
		t.Errorf("an edit created a meal: %d", n)
	}
}

func TestReceiptDraftAndReject(t *testing.T) {
	e := newEnv(t, nil)
	ctx := context.Background()
	user := e.user("")
	enriched := make(chan int64, 1)
	e.svc.enricher = enricherFunc(func(ctx context.Context, receiptID, userID int64) (agent.EnrichResult, error) {
		enriched <- receiptID
		return agent.EnrichResult{Edible: 1}, nil
	})
	e.svc.testRunner = &hookRunner{hook: func(ctx context.Context, in agent.ProcessInput) (agent.ProcessResult, bool, error) {
		r := domain.Receipt{TGUserID: in.UserID, PurchasedAt: time.Now(), Store: "REWE", Total: 12.34, Currency: "€",
			Source: domain.ReceiptSourcePhoto, ImageKeys: in.ImageKeys,
			Items: []domain.ReceiptItem{{RawName: "VOLLKORNTOAST", Name: "Тост цельнозерновой", Category: "хлеб", Quantity: 1, Price: 1.29}}}
		id, _, err := e.store.InsertReceipt(ctx, r)
		r.ID = id
		return agent.ProcessResult{Receipt: &r, VisionNotes: "ТИП: ЧЕК"}, true, err
	}}
	e.run()
	v, _, err := e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{Keys: []string{e.photo(user, time.Now())}, Hint: "receipt", Origin: OriginAuto})
	if err != nil {
		t.Fatal(err)
	}
	got := e.waitStatus(user, v.ID, postgres.DraftReceipt)
	if got.Receipt == nil || got.Receipt.Store != "REWE" || len(got.Receipt.Items) != 1 {
		t.Fatalf("receipt draft: %+v", got.Receipt)
	}
	select {
	case id := <-enriched:
		if id != got.ReceiptID {
			t.Errorf("enriched receipt %d, want %d", id, got.ReceiptID)
		}
	case <-time.After(5 * time.Second):
		t.Error("the receipt was not enriched")
	}
	rej, open, err := e.svc.RejectDraft(ctx, user, v.ID, "not_food", true)
	if err != nil || rej.Status != postgres.DraftRejected || rej.ReceiptID != 0 || rej.Receipt != nil || open != 0 {
		t.Fatalf("reject: %v %s receipt=%d open=%d", err, rej.Status, rej.ReceiptID, open)
	}
	var n int
	_ = e.conn.QueryRow(ctx, `SELECT COUNT(*) FROM receipts WHERE tg_user_id = $1`, user).Scan(&n)
	if n != 0 {
		t.Errorf("the receipt survived delete_receipt: %d", n)
	}
	if again, _, err := e.svc.RejectDraft(ctx, user, v.ID, "", false); err != nil || again.Version != rej.Version {
		t.Errorf("rejecting twice: %v", err)
	}
	if _, err := e.svc.AmendDraft(ctx, user, v.ID, rej.Version, "x"); KindOf(err) != KindState {
		t.Errorf("amending a rejected draft: %v", err)
	}
}

type enricherFunc func(ctx context.Context, receiptID, userID int64) (agent.EnrichResult, error)

func (f enricherFunc) EnrichReceipt(ctx context.Context, receiptID, userID int64) (agent.EnrichResult, error) {
	return f(ctx, receiptID, userID)
}

func TestNotFoodLimitsAndValidation(t *testing.T) {
	e := newEnv(t, func(o *Options) { o.AutoDraftsPerDay = 2 })
	e.run()
	ctx := context.Background()
	user, stranger := e.user(""), e.user("")

	// The fake agent's receipt hint is NOT_FOOD with a note.
	v, _, err := e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{Keys: []string{e.photo(user, time.Time{})}, Hint: "receipt", Origin: OriginAuto})
	if err != nil {
		t.Fatal(err)
	}
	nf := e.waitStatus(user, v.ID, postgres.DraftNotFood)
	if !strings.Contains(nf.AgentText, "чек") {
		t.Errorf("not-food note: %q", nf.AgentText)
	}
	if _, _, err := e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{Keys: []string{e.photo(user, time.Time{})}, Origin: OriginAuto}); err != nil {
		t.Fatal(err)
	}
	if _, _, err := e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{Keys: []string{e.photo(user, time.Time{})}, Origin: OriginAuto}); KindOf(err) != KindLimit {
		t.Fatalf("third auto group of the day: %v", err)
	}
	if _, _, err := e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{Keys: []string{e.photo(user, time.Time{})}, Origin: OriginCamera}); err != nil {
		t.Fatalf("a camera photo is not limited: %v", err)
	}

	mine := e.photo(user, time.Time{})
	cases := []struct {
		name string
		err  error
		want Kind
	}{
		{"someone else's photo", errOf(e.svc.SubmitPhotoGroup(ctx, stranger, PhotoGroup{Keys: []string{mine}})), KindNotFound},
		{"no photos", errOf(e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{Keys: []string{" "}})), KindInvalid},
		{"eleven photos", errOf(e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{Keys: strings.Split("a b c d e f g h i j k", " ")})), KindInvalid},
		{"a photo group of origin text", errOf(e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{Keys: []string{mine}, Origin: OriginText})), KindInvalid},
		{"empty text", errOf(e.svc.SubmitText(ctx, user, TextInput{Text: "  "})), KindInvalid},
		{"tomorrow", errOf(e.svc.SubmitText(ctx, user, TextInput{Text: "суп", EatenAt: time.Now().Add(26 * time.Hour)})), KindInvalid},
		{"voice off", errOf(e.svc.SubmitVoice(ctx, user, VoiceInput{Audio: []byte{1}})), KindUnavailable},
		{"someone else's draft", errOf(e.svc.RejectDraft(ctx, stranger, v.ID, "", false)), KindNotFound},
	}
	for _, c := range cases {
		if KindOf(c.err) != c.want {
			t.Errorf("%s: got %v, want kind %d", c.name, c.err, c.want)
		}
	}
	if _, err := e.svc.GetDraft(ctx, stranger, v.ID); KindOf(err) != KindNotFound {
		t.Errorf("reading someone else's draft: %v", err)
	}

	// A not-food verdict can be retried: the photos are looked at again.
	if _, err := e.svc.RetryDraft(ctx, user, v.ID); err != nil {
		t.Fatalf("retry not-food: %v", err)
	}
	again := e.wait(user, v.ID, "processed again", func(d View) bool { return d.Status == postgres.DraftNotFood && d.Version > nf.Version })
	if strings.Count(again.VisionNotes, "Фото 0 (тест)") != 1 {
		t.Errorf("vision notes after the retry: %q", again.VisionNotes)
	}

	list, open, err := e.svc.ListDrafts(ctx, user, false, 0)
	if err != nil || len(list) < 3 {
		t.Fatalf("list: %v %d", err, len(list))
	}
	if open < 1 {
		t.Errorf("open count %d", open)
	}
}

// errOf keeps the error of a three-value call.
func errOf[A, B any](_ A, _ B, err error) error { return err }

func TestVoiceSubmit(t *testing.T) {
	e := newEnv(t, nil)
	e.svc.transcriber = transcriberFunc(func(ctx context.Context, data []byte, filename string) (string, error) {
		switch string(data) {
		case "silence":
			return "", errors.New("в записи не распознана речь")
		case "down":
			return "", errors.New("whisper 503: busy")
		}
		if filename != "voice.ogg" {
			return "", fmt.Errorf("filename %q", filename)
		}
		return " гречка с котлетой ", nil
	})
	ctx := context.Background()
	user := e.user("")
	v, transcript, err := e.svc.SubmitVoice(ctx, user, VoiceInput{Audio: []byte("speech"), Mime: "audio/ogg; codecs=opus", ClientGroupID: "voice-1"})
	if err != nil || transcript != "гречка с котлетой" || v.Origin != OriginVoice || v.Caption != transcript {
		t.Fatalf("voice: %v %q %+v", err, transcript, v.Caption)
	}
	again, tr2, err := e.svc.SubmitVoice(ctx, user, VoiceInput{Audio: []byte("down"), ClientGroupID: "voice-1"})
	if err != nil || again.ID != v.ID || tr2 != transcript {
		t.Fatalf("a repeated voice submit must not transcribe again: %v %d %q", err, again.ID, tr2)
	}
	if _, err := e.svc.Transcribe(ctx, user, []byte("silence"), "audio/mp4"); KindOf(err) != KindInvalid {
		t.Errorf("silence: %v", err)
	}
	if _, err := e.svc.Transcribe(ctx, user, []byte("down"), "audio/mp4"); KindOf(err) != KindUnavailable {
		t.Errorf("whisper down: %v", err)
	}
	if _, err := e.svc.Transcribe(ctx, user, nil, ""); KindOf(err) != KindInvalid {
		t.Errorf("empty: %v", err)
	}
}

// Security regression (medium): 20 parallel Transcribe calls of one person each held 40 MiB for up to
// three minutes and all reached the shared whisper GPU at once (the pod was OOM-killed at 20). Now at most
// VoiceAtOnce run in all and one per person; the rest wait for a turn while their caller does.
func TestTranscribeTurns(t *testing.T) {
	e := newEnv(t, nil)
	var mu sync.Mutex
	inside, most := map[string]int{}, 0
	total := 0
	release := make(chan struct{})
	e.svc.transcriber = transcriberFunc(func(ctx context.Context, data []byte, _ string) (string, error) {
		who := string(data)
		mu.Lock()
		inside[who]++
		total++
		if inside[who] > 1 {
			t.Errorf("two recordings of %s at once", who)
		}
		most = max(most, total)
		mu.Unlock()
		select {
		case <-release:
		case <-ctx.Done():
		}
		mu.Lock()
		inside[who]--
		total--
		mu.Unlock()
		return "суп", nil
	})
	ctx := context.Background()
	users := map[string]int64{"anna": e.user(""), "boris": e.user(""), "cyril": e.user("")}
	var wg sync.WaitGroup
	for who, id := range users {
		for range 3 {
			wg.Add(1)
			go func() {
				defer wg.Done()
				if _, err := e.svc.Transcribe(ctx, id, []byte(who), "audio/ogg"); err != nil {
					t.Errorf("%s: %v", who, err)
				}
			}()
		}
	}
	time.Sleep(200 * time.Millisecond)
	mu.Lock()
	running := total
	mu.Unlock()
	if running != 2 {
		t.Errorf("%d transcriptions at once, want VoiceAtOnce = 2", running)
	}
	// A caller that gives up while waiting leaves its turn to the others.
	gone, cancel := context.WithTimeout(ctx, 50*time.Millisecond)
	defer cancel()
	if _, err := e.svc.Transcribe(gone, users["anna"], []byte("anna"), "audio/ogg"); !errors.Is(err, context.DeadlineExceeded) {
		t.Errorf("a caller past its deadline: %v", err)
	}
	close(release)
	wg.Wait()
	if most > 2 {
		t.Errorf("at most %d at once, want 2", most)
	}
	if len(e.svc.voiceUsers) != 0 {
		t.Errorf("turns of people without calls are kept: %d", len(e.svc.voiceUsers))
	}
}

// Security regression (medium): only the app's own finds (origin auto) had a daily limit, so 3000 texts in
// six seconds were all queued (and the claim slowed with the queue). Every origin now counts against the
// person's queue and day.
func TestSubmitLimitsEveryOrigin(t *testing.T) {
	e := newEnv(t, func(o *Options) { o.QueuedPerUser, o.DraftsPerDay = 3, 5 })
	ctx := context.Background()
	user := e.user("")
	for i := range 3 {
		if _, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: fmt.Sprintf("суп %d", i)}); err != nil {
			t.Fatal(err)
		}
	}
	if _, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: "ещё"}); KindOf(err) != KindLimit {
		t.Fatalf("a fourth queued text: %v", err)
	}
	// The queue drains (the drafts are answered), the day still counts them.
	e.exec(`UPDATE meal_drafts SET status = 'ready' WHERE tg_user_id = $1`, user)
	for i := range 2 {
		if _, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: fmt.Sprintf("каша %d", i)}); err != nil {
			t.Fatal(err)
		}
	}
	e.exec(`UPDATE meal_drafts SET status = 'ready' WHERE tg_user_id = $1`, user)
	if _, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: "шестой"}); KindOf(err) != KindLimit {
		t.Fatalf("a sixth draft of the day: %v", err)
	}
}

type transcriberFunc func(ctx context.Context, data []byte, filename string) (string, error)

func (f transcriberFunc) Transcribe(ctx context.Context, data []byte, filename string) (string, error) {
	return f(ctx, data, filename)
}

func TestConfirmDraftsIndependently(t *testing.T) {
	e := newEnv(t, nil)
	e.run()
	ctx := context.Background()
	user := e.user("")
	a, _, _ := e.svc.SubmitText(ctx, user, TextInput{Text: "яблоко"})
	b, _, _ := e.svc.SubmitText(ctx, user, TextInput{Text: "груша"})
	ra := e.waitStatus(user, a.ID, postgres.DraftReady)
	rb := e.waitStatus(user, b.ID, postgres.DraftReady)
	res, open, err := e.svc.ConfirmDrafts(ctx, user, []DraftRef{{ID: a.ID, Version: ra.Version}, {ID: b.ID, Version: rb.Version - 1}, {ID: 1, Version: 1}})
	if err != nil {
		t.Fatal(err)
	}
	if len(res) != 3 || res[0].Err != nil || len(res[0].MealIDs) != 1 || KindOf(res[1].Err) != KindStale || KindOf(res[2].Err) != KindNotFound {
		t.Fatalf("results: %+v", res)
	}
	if open != 1 {
		t.Errorf("open count %d, want 1 (the pear)", open)
	}
}

// Changes reach Watch through LISTEN/NOTIFY — including ones this process
// did not make.
func TestWatchHearsNotify(t *testing.T) {
	e := newEnv(t, nil)
	e.svc.opts.DatabaseURL = e.url
	e.run()
	select {
	case <-e.svc.listenReady:
	case <-time.After(10 * time.Second):
		t.Fatal("LISTEN never connected")
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	user, other := e.user(""), e.user("")
	events := e.svc.Watch(ctx, user)

	// Another process (here: a plain connection) changes a draft.
	e.exec(`SELECT pg_notify('hz_drafts', $1)`, fmt.Sprintf("%d:%d", user, 4242))
	e.exec(`SELECT pg_notify('hz_drafts', $1)`, fmt.Sprintf("%d:%d", other, 1))
	select {
	case ev := <-events:
		if ev.UserID != user || ev.DraftID != 4242 || ev.Resync {
			t.Fatalf("event %+v", ev)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("NOTIFY of another process did not reach Watch")
	}

	v, _, err := e.svc.SubmitText(context.Background(), user, TextInput{Text: "суп"})
	if err != nil {
		t.Fatal(err)
	}
	seen := 0
	deadline := time.After(10 * time.Second)
	for {
		select {
		case ev := <-events:
			if ev.UserID != user {
				t.Fatalf("an event of another user: %+v", ev)
			}
			if ev.DraftID == v.ID {
				seen++
			}
			if d, _ := e.svc.GetDraft(context.Background(), user, v.ID); d.Status == postgres.DraftReady && seen >= 3 {
				cancel()
				for range events { // closed when the subscription ends
				}
				return
			}
		case <-deadline:
			t.Fatalf("only %d events for the draft", seen)
		}
	}
}

// A lost LISTEN connection is re-established, and subscribers are told to
// re-read everything: what happened in between was not heard.
func TestListenReconnects(t *testing.T) {
	e := newEnv(t, nil)
	e.svc.opts.DatabaseURL = e.url
	e.run()
	select {
	case <-e.svc.listenReady:
	case <-time.After(10 * time.Second):
		t.Fatal("LISTEN never connected")
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	user := e.user("")
	events := e.svc.Watch(ctx, user)

	var killed int
	if err := e.conn.QueryRow(context.Background(), `SELECT COUNT(pg_terminate_backend(pid)) FROM pg_stat_activity
		WHERE datname = current_database() AND query = 'LISTEN hz_drafts' AND pid <> pg_backend_pid()`).Scan(&killed); err != nil || killed == 0 {
		t.Fatalf("terminate the listener: %d %v", killed, err)
	}
	select {
	case ev := <-events:
		if !ev.Resync {
			t.Fatalf("first event after the loss: %+v", ev)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("no resync after the connection was lost")
	}
	// Back up within the backoff: a notification of another process arrives again.
	deadline := time.Now().Add(15 * time.Second)
	for time.Now().Before(deadline) {
		e.exec(`SELECT pg_notify('hz_drafts', $1)`, fmt.Sprintf("%d:%d", user, 77))
		select {
		case ev := <-events:
			if ev.DraftID == 77 {
				if !e.svc.listening.Load() {
					t.Error("delivered, but the service does not think it is listening")
				}
				return
			}
		case <-time.After(300 * time.Millisecond):
		}
	}
	t.Fatal("notifications never came back after the reconnect")
}

func TestHubResyncWhenBehind(t *testing.T) {
	h := newHub()
	s := h.subscribe(1)
	for i := 0; i < subBuffer+5; i++ {
		h.publish(DraftEvent{UserID: 1, DraftID: int64(i)})
	}
	h.publish(DraftEvent{UserID: 2, DraftID: 99}) // another user: not ours
	for i := 0; i < subBuffer; i++ {
		<-s.ch
	}
	h.publish(DraftEvent{UserID: 1, DraftID: 500})
	if ev := <-s.ch; !ev.Resync {
		t.Fatalf("after falling behind the first event must be a resync, got %+v", ev)
	}
	if ev := <-s.ch; ev.DraftID != 500 {
		t.Fatalf("then the event itself, got %+v", ev)
	}
	h.unsubscribe(1, s)
	if _, open := <-s.ch; open {
		t.Error("unsubscribe must close the channel")
	}
	h.unsubscribe(1, s) // twice is fine
}

func TestProgressThrottle(t *testing.T) {
	var mu sync.Mutex
	var writes []string
	var at []time.Time
	p := newProgress(100*time.Millisecond, func(line string) {
		mu.Lock()
		writes = append(writes, line)
		at = append(at, time.Now())
		mu.Unlock()
	})
	p.set("a")
	p.set("b")
	p.set("c")
	time.Sleep(250 * time.Millisecond)
	p.set("c") // already shown
	p.set("d")
	p.stop()
	p.set("e") // after stop: nothing
	time.Sleep(150 * time.Millisecond)
	mu.Lock()
	defer mu.Unlock()
	if !slices.Equal(writes, []string{"a", "c", "d"}) && !slices.Equal(writes, []string{"a", "c"}) {
		t.Fatalf("writes %v", writes)
	}
	for i := 1; i < len(at); i++ {
		if at[i].Sub(at[i-1]) < 90*time.Millisecond {
			t.Errorf("writes %d and %d only %v apart", i-1, i, at[i].Sub(at[i-1]))
		}
	}
}

func TestComposeCaptionAndPlainText(t *testing.T) {
	d := postgres.Draft{Inputs: []postgres.DraftInput{
		{Kind: inputPhotos, Text: "ужин", Done: true},
		{Kind: inputAnswer, Text: "Ответ на вопрос «Сколько?»: всё"},
	}}
	if got := composeCaption(d, []int{1}); got != "ужин\nОтвет на вопрос «Сколько?»: всё" {
		t.Errorf("without a proposal the earlier words go along: %q", got)
	}
	d.Entry = &domain.MealEntry{Description: "Ужин"}
	d.Inputs = append(d.Inputs, postgres.DraftInput{Kind: inputRefine, Text: "Без соуса"})
	if got := composeCaption(d, []int{2}); !containsAll(got, "«Без соуса»", "propose_meal_entry") || strings.Contains(got, "ужин") {
		t.Errorf("refinement caption: %q", got)
	}
	d.EditMealID = 5
	if got := composeCaption(d, []int{2}); !strings.Contains(got, "update_meal_entry") {
		t.Errorf("refinement of an edit: %q", got)
	}
	if got := plainText("<b>Борщ</b> &amp; хлеб<br>~480 ккал"); got != "Борщ & хлеб\n~480 ккал" {
		t.Errorf("plain text: %q", got)
	}
}

// The ADR's mapping of one run's result to the draft's status. A draft keeps
// what it already has (a proposal, an open question, a receipt) unless the
// run brings a new proposal, as the bot keeps its pending draft.
func TestOutcomeMapping(t *testing.T) {
	s := &Service{}
	photo := time.Date(2026, 12, 26, 13, 5, 0, 0, time.UTC)
	prev := &domain.MealEntry{Description: "Борщ", EatenAt: photo}
	withProposal := postgres.Draft{UserID: 7, ImageKeys: []string{"k1", "k2"}, Entry: prev, SplitDays: 3, Refinements: []string{"r"}}
	fresh := postgres.Draft{UserID: 7, ImageKeys: []string{"k1"}}
	asking := postgres.Draft{UserID: 7, Question: &postgres.DraftQuestion{Text: "Сколько съели?", Options: []string{"Всё", "Половину"}}}
	receiptDraft := postgres.Draft{UserID: 7, ReceiptID: 5}
	plan := turnPlan{in: agent.ProcessInput{DefaultEatenAt: photo}}
	receipt := &domain.Receipt{ID: 11}
	proposal := func() *domain.MealEntry {
		return &domain.MealEntry{Description: "Суп", EatenAt: photo.Add(3 * time.Hour), Confidence: domain.ConfidenceHigh, ImageKeys: []string{"k2"}}
	}
	question := func() *agent.Question {
		return &agent.Question{Text: " Сколько? ", Options: []string{"Всё", " ", "Половину"}}
	}
	keptProposal := func(o turnOutcome) string {
		if !o.keep || o.entry != prev || o.split != 3 || len(o.refinements) != 1 {
			return fmt.Sprintf("the proposal was not kept: %+v", o)
		}
		return ""
	}

	cases := []struct {
		name   string
		d      postgres.Draft
		res    agent.ProcessResult
		err    error
		status string
		line   string // the thread line of this run
		check  func(turnOutcome) string
	}{
		{"a proposal is ready, with the receipt of the same run", withProposal,
			agent.ProcessResult{Proposed: proposal(), Receipt: receipt, SplitDays: 2}, nil, postgres.DraftReady, "",
			func(o turnOutcome) string {
				switch {
				case o.keep:
					return "a new proposal replaces the old one"
				case o.receiptID != 11 || !o.newReceipt:
					return "receipt lost"
				case !slices.Equal(o.entry.ImageKeys, []string{"k1", "k2"}):
					return "the proposal must carry every photo of the draft"
				case !o.entry.EatenAt.Equal(photo):
					return "nobody named a time: the photo time wins"
				case o.entry.TGUserID != 7 || o.split != 2:
					return "user or split"
				}
				return ""
			}},

		// A draft with a proposal keeps it: it can still be confirmed.
		{"a question keeps the proposal", withProposal, agent.ProcessResult{Question: question()}, nil, postgres.DraftReady, "Сколько?",
			func(o turnOutcome) string {
				if msg := keptProposal(o); msg != "" {
					return msg
				}
				if o.question == nil || o.question.Text != "Сколько?" || len(o.question.Options) != 2 {
					return fmt.Sprintf("question: %+v", o.question)
				}
				return ""
			}},
		{"a receipt joins the proposal", withProposal, agent.ProcessResult{Receipt: receipt}, nil, postgres.DraftReady, "",
			func(o turnOutcome) string {
				if msg := keptProposal(o); msg != "" {
					return msg
				}
				if o.receiptID != 11 || !o.newReceipt {
					return "receipt lost"
				}
				return ""
			}},
		{"report_not_food about late photos keeps the proposal", withProposal,
			agent.ProcessResult{NotFood: " на новом фото кот ", Response: "мяу"}, nil, postgres.DraftReady, "на новом фото кот", keptProposal},
		{"words alone keep the proposal", withProposal, agent.ProcessResult{Response: "Белка тут <b>около 40 г</b>."}, nil,
			postgres.DraftReady, "Белка тут около 40 г.", keptProposal},
		{"silence keeps the proposal", withProposal, agent.ProcessResult{}, nil, postgres.DraftReady, "", keptProposal},

		// An open question stays open; a receipt draft stays one.
		{"words keep an open question", asking, agent.ProcessResult{Response: "Спрашиваю, всю ли порцию вы съели"}, nil,
			postgres.DraftNeedsAnswer, "Спрашиваю, всю ли порцию вы съели",
			func(o turnOutcome) string {
				if o.question == nil || o.question.Text != "Сколько съели?" || o.asked != nil || o.entry != nil {
					return fmt.Sprintf("%+v", o)
				}
				return ""
			}},
		{"words keep a receipt draft", receiptDraft, agent.ProcessResult{Response: "Это чек из REWE"}, nil, postgres.DraftReceipt, "Это чек из REWE", nil},

		// A draft with nothing yet takes the run's verdict.
		{"a question alone", fresh, agent.ProcessResult{Question: question()}, nil, postgres.DraftNeedsAnswer, "Сколько?",
			func(o turnOutcome) string {
				if o.entry != nil || o.question == nil || o.question.Text != "Сколько?" {
					return fmt.Sprintf("%+v", o)
				}
				return ""
			}},
		{"a receipt alone", fresh, agent.ProcessResult{Receipt: receipt}, nil, postgres.DraftReceipt, "", nil},
		{"report_not_food", fresh, agent.ProcessResult{NotFood: " на фото кот ", Response: "мяу"}, nil, postgres.DraftNotFood, "на фото кот", nil},
		{"only words", fresh, agent.ProcessResult{Response: "<b>Воду</b> запишите на экране «Вода»"}, nil, postgres.DraftNotFood,
			"Воду запишите на экране «Вода»", nil},
		{"nothing at all is not food, as the ADR says", fresh, agent.ProcessResult{}, nil, postgres.DraftNotFood, msgNotFoodDefault.RU, nil},

		// Errors.
		{"an error", withProposal, agent.ProcessResult{}, errors.New("boom"), postgres.DraftFailed, "",
			func(o turnOutcome) string { return unless(o.errMsg == msgAgentFailed.RU, o.errMsg) }},
		{"a timeout", withProposal, agent.ProcessResult{}, errTurnTimeout, postgres.DraftFailed, "",
			func(o turnOutcome) string { return unless(o.errMsg == msgTimeout.RU, o.errMsg) }},
		{"consent withdrawn", fresh, agent.ProcessResult{}, fail(KindState, msgNoConsent), postgres.DraftFailed, "",
			func(o turnOutcome) string { return unless(o.errMsg == msgNoConsent.RU, o.errMsg) }},
	}
	for _, c := range cases {
		o := s.outcome(c.d, plan, c.res, c.err)
		if o.status != c.status {
			t.Errorf("%s: status %s, want %s", c.name, o.status, c.status)
			continue
		}
		if c.status != postgres.DraftFailed {
			if line := assistantTurn(o); line != c.line {
				t.Errorf("%s: thread line %q, want %q", c.name, line, c.line)
			}
		}
		if c.check != nil {
			if msg := c.check(o); msg != "" {
				t.Errorf("%s: %s", c.name, msg)
			}
		}
	}

	// When the person said something, the time the model chose stands.
	plan.humanText = true
	if o := s.outcome(withProposal, plan, agent.ProcessResult{Proposed: proposal()}, nil); !o.entry.EatenAt.Equal(photo.Add(3 * time.Hour)) {
		t.Errorf("a named time was overridden: %v", o.entry.EatenAt)
	}
	// An edit keeps the meal's id, water and version, and never splits.
	plan.edit = &domain.MealEntry{ID: 42, WaterML: 300, EatenAt: photo, ChangeSeq: 77}
	o := s.outcome(withProposal, plan, agent.ProcessResult{Proposed: proposal(), SplitDays: 3}, nil)
	if o.entry.ID != 42 || o.entry.WaterML != 300 || o.entry.ChangeSeq != 77 || o.split != 0 {
		t.Errorf("edit: %+v split=%d", o.entry, o.split)
	}
}

func unless(ok bool, msg string) string {
	if ok {
		return ""
	}
	return msg
}

// A correction the AI answers with words only («а сколько тут белка?») keeps
// the draft's proposal, which can still be confirmed; a receipt photo added
// to a ready draft joins it without dropping the proposal.
func TestWordsOrReceiptKeepTheProposal(t *testing.T) {
	e := newEnv(t, nil)
	ctx := context.Background()
	user := e.user("")
	e.svc.testRunner = &hookRunner{hook: func(ctx context.Context, in agent.ProcessInput) (agent.ProcessResult, bool, error) {
		switch {
		case strings.Contains(in.Caption, "белка"):
			return agent.ProcessResult{Response: "Белка тут около <b>40 г</b>."}, true, nil
		case in.Draft != nil && len(in.Images) == 1 && len(in.ImageKeys) == 2:
			r := domain.Receipt{TGUserID: in.UserID, PurchasedAt: time.Now(), Store: "REWE", Total: 3.49, Currency: "€",
				Source: domain.ReceiptSourcePhoto, ImageKeys: in.ImageKeys[1:],
				Items: []domain.ReceiptItem{{RawName: "BORSCHT", Name: "Борщ", Category: "супы", Quantity: 1, Price: 3.49}}}
			id, _, err := e.store.InsertReceipt(ctx, r)
			r.ID = id
			return agent.ProcessResult{Receipt: &r, VisionNotes: "ТИП: ЧЕК"}, true, err
		}
		return agent.ProcessResult{}, false, nil
	}}
	e.run()
	taken := time.Now().Add(-time.Hour).Truncate(time.Second)
	v, _, err := e.svc.SubmitPhotoGroup(ctx, user, PhotoGroup{Keys: []string{e.photo(user, taken)}, Origin: OriginCamera})
	if err != nil {
		t.Fatal(err)
	}
	ready := e.waitStatus(user, v.ID, postgres.DraftReady)

	asked, err := e.svc.AmendDraft(ctx, user, v.ID, ready.Version, "а сколько тут белка?")
	if err != nil {
		t.Fatal(err)
	}
	answered := e.wait(user, v.ID, "answered", func(d View) bool { return d.Status == postgres.DraftReady && d.Version > asked.Version })
	if answered.Entry == nil || len(answered.Entry.Items) != len(ready.Entry.Items) || !near(answered.Entry.TotalKcal, ready.Entry.TotalKcal) ||
		answered.AgentText != "Белка тут около 40 г." || !answered.Confident {
		t.Fatalf("after words only: entry=%+v text=%q confident=%v", answered.Entry, answered.AgentText, answered.Confident)
	}
	last := answered.Thread[len(answered.Thread)-1]
	if last.Role != "assistant" || last.Text != "Белка тут около 40 г." {
		t.Errorf("thread: %+v", answered.Thread)
	}

	// A receipt photo of the same meal: READY with the receipt, the proposal
	// kept and carrying both photos.
	receiptKey := e.photo(user, taken.Add(5*time.Minute))
	if _, err := e.svc.AddPhotos(ctx, user, v.ID, []string{receiptKey}); err != nil {
		t.Fatal(err)
	}
	withReceipt := e.wait(user, v.ID, "with the receipt", func(d View) bool { return d.Status == postgres.DraftReady && d.ReceiptID > 0 })
	if withReceipt.Receipt == nil || withReceipt.Receipt.Store != "REWE" || withReceipt.Entry == nil ||
		!slices.Equal(withReceipt.Entry.ImageKeys, withReceipt.ImageKeys) || len(withReceipt.ImageKeys) != 2 {
		t.Fatalf("receipt draft: receipt=%+v entry=%+v keys=%v", withReceipt.Receipt, withReceipt.Entry, withReceipt.ImageKeys)
	}

	c, err := e.svc.ConfirmDraft(ctx, user, v.ID, withReceipt.Version, time.Time{})
	if err != nil {
		t.Fatalf("confirming the kept proposal: %v", err)
	}
	if len(c.Meals) != 1 || !near(c.Meals[0].TotalKcal, ready.Entry.TotalKcal) || len(c.Meals[0].ImageKeys) != 2 || !c.Meals[0].EatenAt.Equal(taken) {
		t.Fatalf("saved: %+v", c.Meals)
	}
}

// Consent and access are checked when a worker takes the draft, not only when
// it was queued: nothing goes to the AI after either is withdrawn.
func TestNothingGoesToTheAIWithoutConsentOrAccess(t *testing.T) {
	e := newEnv(t, nil)
	ctx := context.Background()
	user, blocked := e.user(""), e.user("")
	runner := &hookRunner{}
	e.svc.testRunner = runner
	v, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: "борщ"})
	if err != nil {
		t.Fatal(err)
	}
	b, _, err := e.svc.SubmitText(ctx, blocked, TextInput{Text: "плов"})
	if err != nil {
		t.Fatal(err)
	}
	if err := e.store.SetConsent(ctx, user, false, time.Time{}, "test-ai"); err != nil {
		t.Fatal(err)
	}
	if err := e.store.SetAccess(ctx, blocked, domain.AccessBlocked); err != nil {
		t.Fatal(err)
	}
	e.run()
	if got := e.waitStatus(user, v.ID, postgres.DraftFailed); got.Error != msgNoConsent.RU || got.Inputs[0].Done {
		t.Fatalf("without consent: %q %+v", got.Error, got.Inputs)
	}
	if got := e.waitStatus(blocked, b.ID, postgres.DraftFailed); got.Error != msgNoAccess.RU {
		t.Fatalf("blocked: %q", got.Error)
	}
	if n := runner.calls.Load(); n != 0 {
		t.Fatalf("the AI was called %d times", n)
	}
	// Consent given again: the retry goes through.
	if err := e.store.SetConsent(ctx, user, true, time.Now(), "test-ai"); err != nil {
		t.Fatal(err)
	}
	if _, err := e.svc.RetryDraft(ctx, user, v.ID); err != nil {
		t.Fatal(err)
	}
	if got := e.waitStatus(user, v.ID, postgres.DraftReady); got.Entry == nil || runner.calls.Load() != 1 {
		t.Fatalf("after consent: %+v calls=%d", got.Entry, runner.calls.Load())
	}
}

// A consent given for another AI provider is no consent: a server that runs on another one now sends nothing
// until the person agrees to that one (ADR-0002 O5), whether or not it has restarted since.
func TestNothingGoesToAnotherAIProvider(t *testing.T) {
	e := newEnv(t, func(o *Options) { o.AIProvider = "test-ai" })
	ctx := context.Background()
	user := e.user("")
	runner := &hookRunner{}
	e.svc.testRunner = runner
	if err := e.store.SetConsent(ctx, user, true, time.Now(), "another-ai"); err != nil {
		t.Fatal(err)
	}
	v, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: "борщ"})
	if err != nil {
		t.Fatal(err)
	}
	e.run()
	if got := e.waitStatus(user, v.ID, postgres.DraftFailed); got.Error != msgNoConsent.RU || got.Inputs[0].Done {
		t.Fatalf("a consent for another provider: %q %+v", got.Error, got.Inputs)
	}
	if n := runner.calls.Load(); n != 0 {
		t.Fatalf("the AI was called %d times", n)
	}
	if err := e.store.SetConsent(ctx, user, true, time.Now(), "test-ai"); err != nil {
		t.Fatal(err)
	}
	if _, err := e.svc.RetryDraft(ctx, user, v.ID); err != nil {
		t.Fatal(err)
	}
	if got := e.waitStatus(user, v.ID, postgres.DraftReady); got.Entry == nil || runner.calls.Load() != 1 {
		t.Fatalf("after consenting to this one: %+v calls=%d", got.Entry, runner.calls.Load())
	}
}

// An edit prepared from one state of a meal is not saved over a later one: the
// change made meanwhile (the diary screen, the bot, another device) survives,
// and the edit is prepared again on top of it.
func TestEditOfAChangedMealIsPreparedAgain(t *testing.T) {
	e := newEnv(t, nil)
	var anchors []time.Time
	var mu sync.Mutex
	e.svc.testRunner = &hookRunner{hook: func(ctx context.Context, in agent.ProcessInput) (agent.ProcessResult, bool, error) {
		mu.Lock()
		anchors = append(anchors, in.DefaultEatenAt)
		mu.Unlock()
		res, err := fakeAgent{}.Process(ctx, in)
		if res.Proposed != nil {
			// The real update_meal_entry builds its proposal from the model's
			// arguments: it knows nothing of the meal's version.
			res.Proposed.ChangeSeq = 0
		}
		return res, true, err
	}}
	e.run()
	ctx := context.Background()
	user := e.user("")
	eaten := time.Now().AddDate(0, 0, -3).Truncate(time.Second)
	meal := domain.MealEntry{TGUserID: user, EatenAt: eaten, Description: "Сельдь", Confidence: domain.ConfidenceMedium, Source: domain.SourceText,
		Items: []domain.MealItem{{Name: "Сельдь", Grams: 190, Kcal: 456}}}
	meal.SumTotals()
	id, err := e.store.InsertMeal(ctx, meal)
	if err != nil {
		t.Fatal(err)
	}
	v, err := e.svc.EditMealWithText(ctx, user, id, "это была индейка", "")
	if err != nil {
		t.Fatal(err)
	}
	ready := e.waitStatus(user, v.ID, postgres.DraftReady)
	if ready.EditBefore == nil || ready.Entry == nil || ready.Entry.ChangeSeq == 0 || ready.Entry.ChangeSeq != ready.EditBefore.ChangeSeq {
		t.Fatalf("the edit must remember the meal's version: entry=%+v before=%+v", ready.Entry, ready.EditBefore)
	}

	// The meal changes elsewhere after the edit was prepared.
	m, err := e.store.GetMeal(ctx, id, user)
	if err != nil {
		t.Fatal(err)
	}
	m.Items = append(m.Items, domain.MealItem{Name: "Картошка", Grams: 150, Kcal: 120})
	m.SumTotals()
	if err := e.store.UpdateMeal(ctx, m); err != nil {
		t.Fatal(err)
	}
	_, err = e.svc.ConfirmDraft(ctx, user, v.ID, ready.Version, time.Time{})
	var de *Error
	if !errors.As(err, &de) || de.Kind != KindStale || de.Msg != msgMealChanged {
		t.Fatalf("confirming over a changed meal: %v", err)
	}
	if got, _ := e.store.GetMeal(ctx, id, user); len(got.Items) != 2 || got.Items[1].Name != "Картошка" {
		t.Fatalf("the change made meanwhile was undone: %+v", got.Items)
	}

	again := e.wait(user, v.ID, "prepared again", func(d View) bool { return d.Status == postgres.DraftReady && d.Version > ready.Version })
	var names []string
	for _, it := range again.Entry.Items {
		names = append(names, it.Name)
	}
	if !slices.Equal(names, []string{"Сельдь", "Картошка", "Правка: это была индейка"}) {
		t.Fatalf("the new edit is not on top of the meal as it is now: %v", names)
	}
	c, err := e.svc.ConfirmDraft(ctx, user, v.ID, again.Version, time.Time{})
	if err != nil || len(c.Meals) != 1 || len(c.Meals[0].Items) != 3 || !c.Meals[0].EatenAt.Equal(eaten) {
		t.Fatalf("confirm the new edit: %v %+v", err, c.Meals)
	}
	mu.Lock()
	defer mu.Unlock()
	for _, a := range anchors {
		if !a.Equal(eaten) {
			t.Errorf("an edit run was anchored at %v, not at the meal's time %v", a, eaten)
		}
	}
	if len(anchors) != 2 {
		t.Errorf("edit runs: %d, want 2", len(anchors))
	}
}
