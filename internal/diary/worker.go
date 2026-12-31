package diary

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"fmt"
	"html"
	"regexp"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/photos"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

var (
	errTurnTimeout = errors.New("draft turn timed out")
	errNoAI        = errors.New("no agent configured")
	errStorageDown = errors.New("photo storage unavailable")
	errClaimLost   = errors.New("draft claim lost")
)

var lineStorageWait = i18n.T("Хранилище фото недоступно — подожду и попробую снова…",
	"Photo storage is unavailable — I'll wait and try again…")

const (
	storagePause = 30 * time.Second
	writeTimeout = 10 * time.Second
)

// worker claims queued drafts and runs them one at a time until ctx ends.
func (s *Service) worker(ctx context.Context, n int) {
	backoff := time.Second
	for ctx.Err() == nil {
		token := fmt.Sprintf("%s/%d/%s", s.host, n, randToken())
		d, ok, err := s.store.DraftClaim(ctx, token, lineStarting.RU)
		if err != nil {
			if ctx.Err() != nil {
				return
			}
			s.log.Warn("drafts: claim failed", "worker", n, "err", err)
			if !sleepCtx(ctx, backoff) {
				return
			}
			backoff = min(2*backoff, 30*time.Second)
			continue
		}
		backoff = time.Second
		if !ok {
			s.idle(ctx)
			continue
		}
		s.changed(d.UserID, d.ID)
		if pause := s.runTurn(ctx, d, token); pause > 0 {
			sleepCtx(ctx, pause)
		}
	}
}

func (s *Service) idle(ctx context.Context) {
	t := time.NewTimer(s.opts.PollEvery)
	defer t.Stop()
	select {
	case <-ctx.Done():
	case <-s.wake:
	case <-t.C:
	}
}

func randToken() string {
	var b [4]byte
	_, _ = rand.Read(b[:])
	return hex.EncodeToString(b[:])
}

// turnPlan is one AI run of a draft.
type turnPlan struct {
	in        agent.ProcessInput
	pending   []int           // the inputs this run covers
	sent      map[string]bool // photo keys attached to this run
	edit      *domain.MealEntry
	humanText bool      // the person said something (so they may have named a time)
	lang      i18n.Lang // the person's language (the names of a water-only proposal)
}

// userLang is the app's language of a person as stored (Russian when unknown or unreadable).
func (s *Service) userLang(ctx context.Context, userID int64) i18n.Lang {
	l, err := s.store.UserLocale(ctx, userID)
	if err != nil {
		s.log.WarnContext(ctx, "diary: user locale", "user", userID, "err", err)
	}
	return i18n.Of(l)
}

// runTurn is one turn of a claimed draft: plan, agent, result back into the
// row. It returns how long the worker should pause (photo storage down).
func (s *Service) runTurn(ctx context.Context, d postgres.Draft, token string) time.Duration {
	start := time.Now()
	// The person's language (users.locale): the agent writes its proposal, question and status lines in it.
	ctx = i18n.WithLang(ctx, s.userLang(ctx, d.UserID))
	tctx, cancel := context.WithTimeout(ctx, s.opts.TurnTimeout)
	defer cancel()
	prog := newProgress(time.Second, func(line string) { s.setStatusLine(d, token, line) })
	defer prog.stop()

	plan, err := s.plan(tctx, d, prog.set)
	var res agent.ProcessResult
	switch {
	case errors.Is(err, errStorageDown):
		prog.stop()
		s.release(ctx, d, token, lineStorageWait.RU)
		s.log.Warn("drafts: photo storage down, draft back in the queue", "draft", d.ID, "user", d.UserID)
		return storagePause
	case err == nil:
		runner := s.runnerFor(d)
		if runner == nil {
			err = errNoAI
			break
		}
		res, err = runner.Process(tctx, plan.in)
		if res.SessionID != "" {
			if e := runner.EndSession(context.WithoutCancel(ctx), d.UserID, res.SessionID); e != nil {
				s.log.Warn("drafts: end agent session", "draft", d.ID, "err", e)
			}
		}
	}
	prog.stop()
	if ctx.Err() != nil {
		// Shutting down: not the draft's fault, the next start picks it up.
		s.release(ctx, d, token, lineQueued.RU)
		return 0
	}
	if err == nil && tctx.Err() != nil {
		err = errTurnTimeout
	}
	switch {
	case err == nil, errors.Is(err, errNoAI):
	case KindOf(err) == KindState:
		// No consent or access any more, the meal or the photos are gone.
		s.log.Info("drafts: draft not sent to the AI", "draft", d.ID, "user", d.UserID, "why", err)
	default:
		s.log.Warn("drafts: turn failed", "draft", d.ID, "user", d.UserID, "err", err)
	}
	out := s.outcome(d, plan, res, err)
	final, receiptDraft, ferr := s.finish(ctx, d, token, plan, out)
	status := out.status
	switch {
	case errors.Is(ferr, errClaimLost):
		s.log.Info("drafts: draft changed while processing (rejected or reclaimed), result dropped", "draft", d.ID, "user", d.UserID)
		status = "dropped"
	case KindOf(ferr) == KindNotFound:
		s.log.Info("drafts: draft deleted while processing (account deleted), result dropped", "draft", d.ID, "user", d.UserID)
		status = "deleted"
	case ferr != nil:
		s.log.Error("drafts: saving the turn failed", "draft", d.ID, "user", d.UserID, "err", ferr)
		status = "unsaved"
	default:
		status = final.Status
		if final.Status == postgres.DraftQueued {
			s.kick()
		}
		if out.newReceipt {
			if receiptDraft > 0 {
				s.changed(d.UserID, receiptDraft)
				s.enrichLater(d.UserID, receiptDraft, out.receiptID)
			} else {
				s.enrichLater(d.UserID, d.ID, out.receiptID)
			}
		}
	}
	s.log.Info("draft turn", "draft", d.ID, "user", d.UserID, "origin", d.Origin, "status", status,
		"attempt", d.Attempts, "photos", len(plan.in.Images), "unattended", plan.in.Unattended,
		"latency_ms", time.Since(start).Milliseconds(),
		"prompt_tokens", res.Usage.PromptTokens, "cached_tokens", res.Usage.CachedTokens,
		"output_tokens", res.Usage.OutputTokens, "model_calls", res.Usage.ModelCalls, "tool_calls", res.Usage.ToolCalls,
		"fake", s.opts.FakeAgent)
	return 0
}

// plan builds the agent call for a draft: the inputs no run has covered yet,
// the photos the AI has not described yet (the others travel as their
// description), the previous proposal, the default time. Nothing goes to the
// AI unless the owner still has access and still consents: both can be
// withdrawn while the draft waits in the queue.
func (s *Service) plan(ctx context.Context, d postgres.Draft, progress func(string)) (turnPlan, error) {
	p := turnPlan{pending: pendingInputs(d.Inputs), sent: map[string]bool{}, lang: i18n.From(ctx)}
	owner, err := s.store.DraftOwnerOf(ctx, d.UserID)
	if err != nil {
		return p, err
	}
	if owner.Access != domain.AccessApproved {
		return p, fail(KindState, msgNoAccess)
	}
	if !s.consents(owner) {
		return p, fail(KindState, msgNoConsent)
	}
	if len(p.pending) == 0 {
		// Re-queued with everything done (a reclaimed run that had finished):
		// run the last input again.
		for i := len(d.Inputs) - 1; i >= 0; i-- {
			if rerunnable(d.Inputs[i].Kind) {
				p.pending = []int{i}
				break
			}
		}
	}
	unattended := d.Origin == OriginAuto
	for _, i := range p.pending {
		if d.Inputs[i].Kind != inputPhotos || d.Inputs[i].Join != "" {
			unattended = false
		}
	}
	for _, in := range d.Inputs {
		// The server's own notes (an instant edit, photos split off) are not the person naming a time.
		if in.Kind != inputReject && in.Kind != inputPatch && in.Kind != inputDetach && strings.TrimSpace(in.Text) != "" {
			p.humanText = true
		}
	}
	loc, tzName := zone(d.Timezone, owner.Timezone)

	var editing []*domain.MealEntry
	if d.Origin == OriginEdit || d.EditMealID > 0 {
		if d.EditMealID == 0 {
			return p, fail(KindState, msgMealGone)
		}
		meals, err := s.store.DraftMeals(ctx, d.UserID, []int64{d.EditMealID})
		if err != nil {
			return p, err
		}
		m, ok := meals[d.EditMealID]
		if !ok {
			return p, fail(KindState, msgMealGone)
		}
		p.edit = &m
		editing = []*domain.MealEntry{&m}
	}

	want := map[string]bool{}
	for _, in := range d.Inputs {
		if !in.Described {
			for _, k := range in.ImageKeys {
				want[k] = true
			}
		}
	}
	var images []domain.ImageBlob
	var times []time.Time
	for i, k := range d.ImageKeys {
		if !want[k] {
			continue
		}
		blob, err := s.photos.Load(ctx, k)
		if err != nil {
			if ctx.Err() != nil {
				return p, ctx.Err()
			}
			if photos.IsStorageDown(err) {
				return p, errStorageDown
			}
			var pe *photos.Error
			if errors.As(err, &pe) && pe.Kind == photos.KindNotFound {
				s.log.Warn("drafts: photo of a draft is missing in storage", "draft", d.ID, "key", k)
				continue
			}
			return p, err
		}
		images = append(images, blob)
		if i < len(d.PhotoTimes) {
			times = append(times, d.PhotoTimes[i])
		} else {
			times = append(times, time.Time{})
		}
		p.sent[k] = true
	}
	if len(want) > 0 && len(images) == 0 && strings.TrimSpace(d.VisionNotes) == "" && !p.humanText && p.edit == nil {
		return p, fail(KindState, msgPhotosGone)
	}

	var def time.Time
	switch {
	case p.edit != nil:
		// An edit keeps the meal's own time unless the person names another:
		// the agent is anchored there, not on «now» (update_meal_entry).
		def = p.edit.EatenAt
	case d.Entry != nil:
		def = d.Entry.EatenAt // the time agreed so far
	default:
		def = defaultEatenAt(d)
	}
	var draft *domain.MealEntry
	if d.Entry != nil {
		e := *d.Entry
		draft = &e
	}
	// The person's water containers (ADR-0005): water drafts and water beside a meal name them by id.
	containers, _, err := s.store.Containers(ctx, d.UserID, false)
	if err != nil {
		return p, err
	}
	if containers == nil {
		containers = []postgres.Container{}
	}
	userID := d.UserID
	p.in = agent.ProcessInput{
		Containers: containers,
		ContainerPhoto: func(ctx context.Context, key string, crop postgres.Rect) (domain.ImageBlob, error) {
			img, err := s.photos.GetPart(ctx, userID, key, 512, photos.Crop{X: crop.X, Y: crop.Y, W: crop.W, H: crop.H})
			if err != nil {
				return domain.ImageBlob{}, err
			}
			return domain.ImageBlob{MimeType: img.Mime, Data: img.Data}, nil
		},
		UserID:         d.UserID,
		Caption:        composeCaption(d, p.pending),
		Images:         images,
		ImageKeys:      append([]string(nil), d.ImageKeys...),
		Editing:        editing,
		Now:            s.now().In(loc),
		Timezone:       tzName,
		Draft:          draft,
		DraftSplitDays: d.SplitDays,
		Progress:       progress,
		Unattended:     unattended,
		DraftOnly:      true,
		PhotoTimes:     times,
		DefaultEatenAt: def,
		VisionNotes:    d.VisionNotes,
		Channel:        agent.ChannelApp,
	}
	return p, nil
}

// composeCaption is what the person said for this run. Without a proposal yet
// (a question came first) their earlier words go along, the way the bot's
// session would have remembered them.
func composeCaption(d postgres.Draft, pending []int) string {
	isPending := make(map[int]bool, len(pending))
	for _, i := range pending {
		isPending[i] = true
	}
	var parts []string
	if d.Entry == nil {
		for i, in := range d.Inputs {
			if !isPending[i] && in.Kind != inputReject && strings.TrimSpace(in.Text) != "" {
				parts = append(parts, turnText(in, d))
			}
		}
	}
	for _, i := range pending {
		if t := turnText(d.Inputs[i], d); t != "" {
			parts = append(parts, t)
		}
	}
	return strings.Join(parts, "\n")
}

func turnText(in postgres.DraftInput, d postgres.Draft) string {
	text := strings.TrimSpace(in.Text)
	if in.Join != "" {
		return joinText(in, d)
	}
	if in.Kind != inputRefine || text == "" {
		return text
	}
	tool := "propose_meal_entry"
	if d.EditMealID > 0 || d.Origin == OriginEdit {
		tool = "update_meal_entry"
	}
	return "Уточнение от пользователя: «" + text + "». Пересчитай этот же приём пищи с учётом поправки и снова вызови " + tool + "."
}

// joinReceiptNote is what the AI does with a receipt or a scale among photos that joined by time: the
// receipt is saved as always and then split off into a draft of its own (receiptJoin), a scale is a weight.
const joinReceiptNote = " Если присоединённое фото — кассовый чек или заказ из магазина, это не еда: сохрани чек как обычно и оставь предложение как было (чек уйдёт в отдельный черновик)." +
	" Если это экран весов — возьми вес для подходящей позиции этого приёма."

// joinText tells the AI that photos the person took, picked or shared joined this draft by their time
// (ADR-0004 §5.3), with the person's own words if they wrote any.
func joinText(in postgres.DraftInput, d postgres.Draft) string {
	var at time.Time
	for i, k := range d.ImageKeys {
		if i < len(d.PhotoTimes) && !d.PhotoTimes[i].IsZero() && slices.Contains(in.ImageKeys, k) {
			if at.IsZero() || d.PhotoTimes[i].Before(at) {
				at = d.PhotoTimes[i]
			}
		}
	}
	when := ""
	if !at.IsZero() {
		loc, _ := zone(d.Timezone, "")
		when = " (снято в " + at.In(loc).Format("15:04") + ")"
	}
	var b strings.Builder
	if (d.Origin == OriginEdit || d.EditMealID > 0) && len(d.Joins) > 0 && d.Joins[0].ClientGroupID == in.Join && d.ClientGroupID == in.Join {
		b.WriteString("Человек добавил фото к этому записанному приёму" + when + ". Уточни запись по новым фото: добавка или другой ракурс того же — правь, ничего не удаляй без причины.")
		b.WriteString(joinReceiptNote)
	} else {
		b.WriteString("Человек сам добавил к этому приёму ещё фото" + when + " — приложение присоединило их по времени. " +
			"Это может быть тот же приём с другого ракурса, добавка, напиток или вторая порция: учти в том же черновике, не считая дважды то, что уже есть. " +
			"Если это явно другая еда в другое время — оставь предложение как было и одной фразой скажи, что фото, похоже, от другого приёма." +
			joinReceiptNote)
	}
	if t := strings.TrimSpace(in.Text); t != "" {
		b.WriteString("\nПодпись человека к этим фото: «" + t + "»")
	}
	return b.String()
}

// zone is the draft's time zone: the one it was submitted in, else the
// user's, else UTC.
func zone(draftTZ, userTZ string) (*time.Location, string) {
	tz := draftTZ
	if tz == "" {
		tz = userTZ
	}
	if tz == "" {
		return time.UTC, "UTC"
	}
	loc, err := time.LoadLocation(tz)
	if err != nil {
		return time.UTC, "UTC"
	}
	return loc, tz
}

// turnOutcome is what a run decided.
type turnOutcome struct {
	status string
	errMsg string
	// keep: the run brought no new proposal, so the draft keeps the one it
	// had, with its split and refinements (entry, split and refinements are
	// that proposal's).
	keep        bool
	entry       *domain.MealEntry
	split       int
	refinements []string
	// refinementPatches are the checked corrections of the refinements (ADR-0004), parallel to them, or nil.
	refinementPatches []domain.Patch
	question          *postgres.DraftQuestion // the draft's question after the run
	asked             *postgres.DraftQuestion // the question this run asked, if any
	receiptID         int64
	newReceipt        bool
	agentText         string
	visionNotes       string
}

// outcome maps the agent's result to a draft status (ADR "Черновик: один
// ход", step 4). A new proposal is READY (with the receipt the same run
// saved, if any). Without one the draft keeps what it already had, the way
// the bot keeps its pending draft until a new proposal replaces it: a
// proposal stays READY (a new question, the run's words, a receipt or a
// not-food note ride along), an open question stays NEEDS_ANSWER, a receipt
// stays RECEIPT. Only a draft that had none of these takes the run's verdict:
// a question is NEEDS_ANSWER, a receipt is RECEIPT, report_not_food, words
// alone or no answer at all are NOT_FOOD. An error is FAILED.
func (s *Service) outcome(d postgres.Draft, plan turnPlan, res agent.ProcessResult, err error) turnOutcome {
	if err != nil {
		msg := msgAgentFailed
		var de *Error
		switch {
		case errors.As(err, &de):
			msg = de.Msg
		case errors.Is(err, errNoAI):
			msg = msgNoAI
		case errors.Is(err, errTurnTimeout), errors.Is(err, context.DeadlineExceeded):
			msg = msgTimeout
		}
		return turnOutcome{status: postgres.DraftFailed, errMsg: msg.RU}
	}
	out := turnOutcome{visionNotes: strings.TrimSpace(res.VisionNotes), asked: questionOf(res.Question, res.Proposed != nil)}
	if res.Receipt != nil && res.Receipt.ID > 0 {
		out.receiptID, out.newReceipt = res.Receipt.ID, true
	}
	if res.Proposed != nil {
		e := s.normalize(d, plan, *res.Proposed)
		out.status, out.entry, out.question = postgres.DraftReady, &e, out.asked
		out.refinements = append([]string(nil), res.Refinements...)
		if plan.edit == nil {
			out.split = clampSplit(res.SplitDays)
			// The chips' corrections, checked against this very proposal (ADR-0004 §2.2). An edit of a saved
			// meal gets none.
			out.refinementPatches = checkChipPatches(s.log, d.ID, e, out.refinements, res.RefinementPatches, "r", -1)
			if q := out.question; q != nil {
				q.OptionPatches = checkChipPatches(s.log, d.ID, e, q.Options, q.OptionPatches, "q", 0)
			}
		} else if out.question != nil {
			out.question.OptionPatches = nil
		}
		out.agentText = plainText(res.Response)
		return out
	}

	out.keep = true
	out.entry, out.split, out.refinements, out.question = d.Entry, d.SplitDays, d.Refinements, d.Question
	out.refinementPatches = d.RefinementPatches
	if out.asked != nil {
		out.question = out.asked
	}
	out.agentText = strings.TrimSpace(res.NotFood)
	if out.agentText == "" {
		out.agentText = plainText(res.Response)
	}
	switch {
	case out.entry != nil:
		// The proposal can still be confirmed; a question rides along.
		out.status = postgres.DraftReady
	case out.question != nil:
		out.status = postgres.DraftNeedsAnswer
	case out.newReceipt || d.ReceiptID > 0:
		out.status = postgres.DraftReceipt
	default:
		out.status = postgres.DraftNotFood
		if out.agentText == "" {
			out.agentText = msgNotFoodDefault.RU
		}
	}
	return out
}

// normalize makes a proposal the draft's own: its user, ALL its photos (a
// proposal made in a later run than its photos used to lose them), the
// default time unless the person could have named another one, and for an
// edit the meal's id, the water it already brought and the version of the
// meal the edit was prepared from (confirming checks it).
func (s *Service) normalize(d postgres.Draft, plan turnPlan, e domain.MealEntry) domain.MealEntry {
	e.TGUserID = d.UserID
	e.RawAgentJSON = nil
	e.TGMessageID, e.BotMessageID = 0, 0
	e.ImageKeys = append([]string(nil), d.ImageKeys...)
	if e.Source == "" {
		e.Source = domain.SourceText
		if len(e.ImageKeys) > 0 {
			e.Source = domain.SourcePhoto
		}
	}
	// The agent's own value passes as it is (the bot has always stored it so);
	// only a missing or unknown one becomes the middle of the scale.
	if e.Confidence = domain.ParseConfidence(string(e.Confidence)); e.Confidence == "" {
		e.Confidence = domain.ConfidenceMedium
	}
	if plan.edit != nil {
		e.ID = plan.edit.ID
		e.WaterML = plan.edit.WaterML
		e.Water = nil // an edit of a saved meal keeps the water it brought
		e.ChangeSeq = plan.edit.ChangeSeq
		if e.EatenAt.IsZero() {
			e.EatenAt = plan.edit.EatenAt
		}
		domain.EnsureItemKeys(&e)
		return e
	}
	e.ID, e.ChangeSeq = 0, 0
	normalizeWater(&e, plan.lang)
	domain.EnsureItemKeys(&e)
	if def := plan.in.DefaultEatenAt; !def.IsZero() && (!plan.humanText || e.EatenAt.IsZero()) {
		e.EatenAt = def
	}
	if e.EatenAt.IsZero() {
		e.EatenAt = defaultEatenAt(d)
	}
	return e
}

// confidentProposal is the rule of «Подтверждать уверенные сами»: a proposal of high confidence with no
// question open. Water from photos the app found by itself never is (ADR-0005 §3.2: a bottle in a photo is
// not yet a bottle drunk).
func confidentProposal(d *postgres.Draft) bool {
	if d.Entry == nil || d.Entry.Confidence != domain.ConfidenceHigh || d.Question != nil {
		return false
	}
	return d.Entry.Water == nil || d.Origin != OriginAuto
}

// normalizeWater keeps the water of a proposal consistent (ADR-0005 §4.1): Water.Name only with a container;
// a water-only proposal is exactly one zero-kcal item «Вода · <container>» of WaterML grams, titled
// «Вода · <container> · N мл»; without water it is not water-only.
func normalizeWater(e *domain.MealEntry, lang i18n.Lang) {
	if e.Water == nil {
		return
	}
	w := *e.Water
	if w.ContainerID == 0 {
		w.Name, w.Fraction = "", 0
	}
	e.Water = &w
	if !w.WaterOnly {
		return
	}
	e.WaterML = min(max(e.WaterML, domain.MinPourML), domain.MaxPatchWaterML)
	key := ""
	if len(e.Items) > 0 {
		key = e.Items[0].Key
	}
	e.Items = []domain.MealItem{{Name: agent.WaterItemName(lang, w.Name), Grams: float64(e.WaterML), Source: domain.ItemSourceModel, Key: key}}
	e.Description = agent.WaterDescription(lang, w.Name, e.WaterML)
	e.SumTotals()
}

// finish writes the outcome back, if this worker still holds the claim
// (a rejection or a stale reclaim may have taken the draft meanwhile).
// receiptDraft is the draft a receipt that had joined by hand was split off
// into (0: none, see receiptJoin).
func (s *Service) finish(ctx context.Context, d postgres.Draft, token string, plan turnPlan, out turnOutcome) (final postgres.Draft, receiptDraft int64, err error) {
	wctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), writeTimeout)
	defer cancel()
	now := s.now()
	final, err = s.mutate(wctx, d.UserID, d.ID, func(tx *postgres.DraftTx, cur *postgres.Draft) error {
		receiptDraft = 0
		if cur.Status != postgres.DraftProcessing || cur.Worker != token {
			return errClaimLost
		}
		cur.Worker, cur.ClaimedAt, cur.StatusLine = "", time.Time{}, ""
		if out.status == postgres.DraftFailed {
			cur.Status, cur.Error = postgres.DraftFailed, out.errMsg
			return nil
		}
		covered := make(map[int]bool, len(plan.pending))
		for _, i := range plan.pending {
			covered[i] = true
		}
		for i := range cur.Inputs {
			in := &cur.Inputs[i]
			if covered[i] {
				in.Done = true
			}
			if out.visionNotes != "" && !in.Described && len(in.ImageKeys) > 0 && allSent(in.ImageKeys, plan.sent) {
				in.Described = true
			}
		}
		if out.visionNotes != "" {
			cur.VisionNotes = strings.TrimSpace(cur.VisionNotes + "\n\n" + out.visionNotes)
		}
		if out.keep {
			// The proposal stays as it was; it carries every photo of the
			// draft, those that joined since it was made too.
			if cur.Entry != nil {
				e := *cur.Entry
				e.ImageKeys = append([]string(nil), cur.ImageKeys...)
				cur.Entry = &e
			}
		} else {
			cur.Entry, cur.SplitDays, cur.Refinements = out.entry, out.split, out.refinements
			cur.RefinementPatches = out.refinementPatches
		}
		cur.Question = out.question
		cur.Confident = out.status == postgres.DraftReady && confidentProposal(cur)
		split := false
		if joinID := receiptJoin(*cur, plan, out); joinID != "" {
			// A receipt taken or shared by hand joined this meal by its time and the run saved it: it goes
			// into a RECEIPT draft of its own, this draft stays what it was without it.
			nd, existing, reject, _, err := detachTx(tx, cur, detachSpec{joinID: joinID, receiptID: out.receiptID, agentText: out.agentText}, now)
			switch {
			case err == nil:
				split = true
				if !existing {
					receiptDraft = nd.ID
				}
				if reject {
					return nil // an edit of a saved meal made only by that receipt
				}
				cur.Inputs = append(cur.Inputs, postgres.DraftInput{Kind: inputDetach, At: now, Done: true,
					Text: "Присоединённое фото оказалось чеком: чек сохранён и вынесен в отдельный черновик, этот приём — без него."})
			case KindOf(err) != KindInvalid:
				return err
			default:
				s.log.Info("drafts: a receipt that joined stays in the draft", "draft", cur.ID, "join", joinID, "err", err)
			}
		}
		if out.receiptID > 0 && !split {
			cur.ReceiptID = out.receiptID
		}
		cur.AgentText, cur.Error, cur.Attempts = out.agentText, "", 0
		if t := assistantTurn(out); t != "" {
			cur.Thread = append(cur.Thread, postgres.DraftTurn{Role: "assistant", Text: t, At: now})
		}
		cur.Status = out.status
		if split && out.status == postgres.DraftReceipt && cur.ReceiptID == 0 {
			// It had neither a proposal nor a question before the receipt joined.
			cur.Status, cur.AgentText = postgres.DraftNotFood, msgNotFoodDefault.RU
		}
		if out.status == postgres.DraftReady {
			cur.ReadyAt = now
		}
		// Photos (or words) that arrived during this run: once more with them.
		if len(pendingInputs(cur.Inputs)) > 0 {
			cur.Status, cur.StatusLine = postgres.DraftQueued, lineMorePhotos.RU
		}
		return nil
	})
	return final, receiptDraft, err
}

// receiptJoin is the join whose photos turned out to be a receipt: the run saved a new receipt, and the only
// photos it read for the first time were those of one join (photos added by hand, ADR-0004 §5), so the
// receipt is theirs. "" otherwise (a receipt among the draft's own photos stays the draft's, as it always did).
func receiptJoin(cur postgres.Draft, plan turnPlan, out turnOutcome) string {
	if !out.newReceipt || out.status == postgres.DraftFailed {
		return ""
	}
	join := ""
	for _, i := range plan.pending {
		if i >= len(cur.Inputs) || len(cur.Inputs[i].ImageKeys) == 0 || cur.Inputs[i].Kind == inputEdit {
			continue // the photos of a saved meal (an EDIT draft) are food it already has
		}
		if cur.Inputs[i].Join == "" || (join != "" && join != cur.Inputs[i].Join) {
			return ""
		}
		join = cur.Inputs[i].Join
	}
	if join == "" || !hasJoin(cur, join) {
		return ""
	}
	return join
}

// release puts a claimed draft back in the queue without counting the run.
func (s *Service) release(ctx context.Context, d postgres.Draft, token, line string) {
	wctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), writeTimeout)
	defer cancel()
	_, err := s.mutate(wctx, d.UserID, d.ID, func(_ *postgres.DraftTx, cur *postgres.Draft) error {
		if cur.Status != postgres.DraftProcessing || cur.Worker != token {
			return postgres.ErrDraftUnchanged
		}
		cur.Status, cur.Worker, cur.ClaimedAt, cur.StatusLine = postgres.DraftQueued, "", time.Time{}, line
		if cur.Attempts > 0 {
			cur.Attempts--
		}
		return nil
	})
	if err != nil {
		s.log.Warn("drafts: release failed", "draft", d.ID, "err", err)
	}
}

func (s *Service) setStatusLine(d postgres.Draft, token, line string) {
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	if err := s.store.DraftSetStatusLine(ctx, d.UserID, d.ID, token, line); err != nil {
		s.log.Debug("drafts: status line", "draft", d.ID, "err", err)
		return
	}
	s.changed(d.UserID, d.ID)
}

// enrichLater attaches per-100 g nutrition to a receipt a run saved, off the
// turn (minutes for a long receipt), and tells the app when it is done.
func (s *Service) enrichLater(userID, draftID, receiptID int64) {
	if s.enricher == nil {
		return
	}
	base := s.base
	s.bg.Add(1)
	go func() {
		defer s.bg.Done()
		select {
		case s.enrichSem <- struct{}{}:
		case <-base.Done():
			return
		}
		defer func() { <-s.enrichSem }()
		ctx, cancel := context.WithTimeout(base, 5*time.Minute)
		defer cancel()
		start := time.Now()
		res, err := s.enricher.EnrichReceipt(ctx, receiptID, userID)
		if err != nil {
			s.log.Error("RECEIPT NOT ENRICHED — purchases saved without nutrition", "receipt", receiptID, "draft", draftID, "user", userID, "err", err)
			return
		}
		s.log.Info("receipt enriched", "receipt", receiptID, "draft", draftID, "edible", res.Edible, "off", res.FromOFF,
			"model", res.FromModel, "failed", res.Failed, "latency_ms", time.Since(start).Milliseconds())
		nctx, ncancel := context.WithTimeout(context.WithoutCancel(base), 5*time.Second)
		defer ncancel()
		if err := s.store.DraftNotify(nctx, userID, draftID); err != nil {
			s.log.Warn("drafts: notify after enrichment", "draft", draftID, "err", err)
		}
		s.changed(userID, draftID)
	}()
}

// assistantTurn is the thread line of what the AI said in this run: its
// question when it asked without proposing, else its words, else the
// question it put into its proposal. A question kept from an earlier run is
// already in the thread.
func assistantTurn(out turnOutcome) string {
	if out.asked != nil && out.entry == nil {
		return out.asked.Text
	}
	if out.agentText != "" {
		return out.agentText
	}
	if out.asked != nil {
		return out.asked.Text
	}
	return ""
}

func allSent(keys []string, sent map[string]bool) bool {
	for _, k := range keys {
		if !sent[k] {
			return false
		}
	}
	return true
}

// questionOf is the agent's question as the draft keeps it; with a proposal it keeps the options'
// corrections too (still unchecked: outcome checks them against the proposal), aligned with the options.
func questionOf(q *agent.Question, withProposal bool) *postgres.DraftQuestion {
	if q == nil || strings.TrimSpace(q.Text) == "" {
		return nil
	}
	opts := make([]string, 0, len(q.Options))
	var patches []domain.Patch
	for i, o := range q.Options {
		if o = strings.TrimSpace(o); o != "" && len(opts) < 4 {
			opts = append(opts, o)
			if withProposal && len(q.OptionPatches) > 0 {
				var p domain.Patch
				if i < len(q.OptionPatches) {
					p = q.OptionPatches[i]
				}
				patches = append(patches, p)
			}
		}
	}
	return &postgres.DraftQuestion{Text: strings.TrimSpace(q.Text), Options: opts, OptionPatches: patches}
}

func clampSplit(n int) int {
	switch {
	case n < 2:
		return 0
	case n > 14:
		return 14
	}
	return n
}

var (
	brRE  = regexp.MustCompile(`(?i)<br\s*/?>`)
	tagRE = regexp.MustCompile(`</?[a-zA-Z][^<>]{0,200}>`)
)

// plainText turns the model's answer into the plain text Draft.agent_text
// promises: tags dropped, entities decoded.
func plainText(s string) string {
	s = brRE.ReplaceAllString(s, "\n")
	s = tagRE.ReplaceAllString(s, "")
	return strings.TrimSpace(html.UnescapeString(s))
}

// progress forwards the agent's status lines at most once per interval; the
// latest line wins, and the last one is written when the interval ends.
type progress struct {
	every time.Duration
	write func(string)

	mu      sync.Mutex
	last    time.Time
	pending string
	shown   string
	seq     int
	timer   *time.Timer
	stopped bool
	wmu     sync.Mutex // one write at a time, in order
}

func newProgress(every time.Duration, write func(string)) *progress {
	return &progress{every: every, write: write}
}

func (p *progress) set(line string) {
	line = strings.TrimSpace(line)
	if line == "" {
		return
	}
	p.mu.Lock()
	if p.stopped {
		p.mu.Unlock()
		return
	}
	if line == p.shown {
		p.pending = ""
		p.mu.Unlock()
		return
	}
	p.pending = line
	wait := p.every - time.Since(p.last)
	if wait > 0 {
		if p.timer == nil {
			p.timer = time.AfterFunc(wait, p.flush)
		}
		p.mu.Unlock()
		return
	}
	line, seq := p.takeLocked()
	p.mu.Unlock()
	p.emit(line, seq)
}

func (p *progress) flush() {
	p.mu.Lock()
	p.timer = nil
	if p.stopped || p.pending == "" {
		p.mu.Unlock()
		return
	}
	line, seq := p.takeLocked()
	p.mu.Unlock()
	p.emit(line, seq)
}

func (p *progress) takeLocked() (string, int) {
	line := p.pending
	p.pending, p.shown, p.last = "", line, time.Now()
	p.seq++
	return line, p.seq
}

// emit writes the line unless a newer one has been taken or the turn ended.
func (p *progress) emit(line string, seq int) {
	p.wmu.Lock()
	defer p.wmu.Unlock()
	p.mu.Lock()
	current := seq == p.seq && !p.stopped
	p.mu.Unlock()
	if current {
		p.write(line)
	}
}

func (p *progress) stop() {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.stopped = true
	if p.timer != nil {
		p.timer.Stop()
		p.timer = nil
	}
}
