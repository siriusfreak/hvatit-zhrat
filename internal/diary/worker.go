package diary

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"fmt"
	"html"
	"regexp"
	"strings"
	"sync"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/photos"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

var (
	errTurnTimeout = errors.New("draft turn timed out")
	errNoAI        = errors.New("no agent configured")
	errStorageDown = errors.New("photo storage unavailable")
	errClaimLost   = errors.New("draft claim lost")
)

const (
	lineStorageWait = "Хранилище фото недоступно — подожду и попробую снова…"
	storagePause    = 30 * time.Second
	writeTimeout    = 10 * time.Second
)

// worker claims queued drafts and runs them one at a time until ctx ends.
func (s *Service) worker(ctx context.Context, n int) {
	backoff := time.Second
	for ctx.Err() == nil {
		token := fmt.Sprintf("%s/%d/%s", s.host, n, randToken())
		d, ok, err := s.store.DraftClaim(ctx, token, lineStarting)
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
	humanText bool // the person said something (so they may have named a time)
}

// runTurn is one turn of a claimed draft: plan, agent, result back into the
// row. It returns how long the worker should pause (photo storage down).
func (s *Service) runTurn(ctx context.Context, d postgres.Draft, token string) time.Duration {
	start := time.Now()
	tctx, cancel := context.WithTimeout(ctx, s.opts.TurnTimeout)
	defer cancel()
	prog := newProgress(time.Second, func(line string) { s.setStatusLine(d, token, line) })
	defer prog.stop()

	plan, err := s.plan(tctx, d, prog.set)
	var res agent.ProcessResult
	switch {
	case errors.Is(err, errStorageDown):
		prog.stop()
		s.release(ctx, d, token, lineStorageWait)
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
		s.release(ctx, d, token, lineQueued)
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
	final, ferr := s.finish(ctx, d, token, plan, out)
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
			s.enrichLater(d.UserID, d.ID, out.receiptID)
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
	p := turnPlan{pending: pendingInputs(d.Inputs), sent: map[string]bool{}}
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
			if d.Inputs[i].Kind != inputReject {
				p.pending = []int{i}
				break
			}
		}
	}
	unattended := d.Origin == OriginAuto
	for _, i := range p.pending {
		if d.Inputs[i].Kind != inputPhotos {
			unattended = false
		}
	}
	for _, in := range d.Inputs {
		if in.Kind != inputReject && strings.TrimSpace(in.Text) != "" {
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
	p.in = agent.ProcessInput{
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
	if in.Kind != inputRefine || text == "" {
		return text
	}
	tool := "propose_meal_entry"
	if d.EditMealID > 0 || d.Origin == OriginEdit {
		tool = "update_meal_entry"
	}
	return "Уточнение от пользователя: «" + text + "». Пересчитай этот же приём пищи с учётом поправки и снова вызови " + tool + "."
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
	question    *postgres.DraftQuestion // the draft's question after the run
	asked       *postgres.DraftQuestion // the question this run asked, if any
	receiptID   int64
	newReceipt  bool
	agentText   string
	visionNotes string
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
		return turnOutcome{status: postgres.DraftFailed, errMsg: msg}
	}
	out := turnOutcome{visionNotes: strings.TrimSpace(res.VisionNotes), asked: questionOf(res.Question)}
	if res.Receipt != nil && res.Receipt.ID > 0 {
		out.receiptID, out.newReceipt = res.Receipt.ID, true
	}
	if res.Proposed != nil {
		e := s.normalize(d, plan, *res.Proposed)
		out.status, out.entry, out.question = postgres.DraftReady, &e, out.asked
		out.refinements = append([]string(nil), res.Refinements...)
		if plan.edit == nil {
			out.split = clampSplit(res.SplitDays)
		}
		out.agentText = plainText(res.Response)
		return out
	}

	out.keep = true
	out.entry, out.split, out.refinements, out.question = d.Entry, d.SplitDays, d.Refinements, d.Question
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
			out.agentText = msgNotFoodDefault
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
	if e.Confidence == "" {
		e.Confidence = domain.ConfidenceMedium
	}
	if plan.edit != nil {
		e.ID = plan.edit.ID
		e.WaterML = plan.edit.WaterML
		e.ChangeSeq = plan.edit.ChangeSeq
		if e.EatenAt.IsZero() {
			e.EatenAt = plan.edit.EatenAt
		}
		return e
	}
	e.ID, e.ChangeSeq = 0, 0
	if def := plan.in.DefaultEatenAt; !def.IsZero() && (!plan.humanText || e.EatenAt.IsZero()) {
		e.EatenAt = def
	}
	if e.EatenAt.IsZero() {
		e.EatenAt = defaultEatenAt(d)
	}
	return e
}

// finish writes the outcome back, if this worker still holds the claim
// (a rejection or a stale reclaim may have taken the draft meanwhile).
func (s *Service) finish(ctx context.Context, d postgres.Draft, token string, plan turnPlan, out turnOutcome) (postgres.Draft, error) {
	wctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), writeTimeout)
	defer cancel()
	now := s.now()
	return s.mutate(wctx, d.UserID, d.ID, func(_ *postgres.DraftTx, cur *postgres.Draft) error {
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
		}
		cur.Question = out.question
		cur.Confident = out.status == postgres.DraftReady && cur.Entry != nil &&
			cur.Entry.Confidence == domain.ConfidenceHigh && cur.Question == nil
		if out.receiptID > 0 {
			cur.ReceiptID = out.receiptID
		}
		cur.AgentText, cur.Error, cur.Attempts = out.agentText, "", 0
		if t := assistantTurn(out); t != "" {
			cur.Thread = append(cur.Thread, postgres.DraftTurn{Role: "assistant", Text: t, At: now})
		}
		cur.Status = out.status
		if out.status == postgres.DraftReady {
			cur.ReadyAt = now
		}
		// Photos (or words) that arrived during this run: once more with them.
		if len(pendingInputs(cur.Inputs)) > 0 {
			cur.Status, cur.StatusLine = postgres.DraftQueued, lineMorePhotos
		}
		return nil
	})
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

func questionOf(q *agent.Question) *postgres.DraftQuestion {
	if q == nil || strings.TrimSpace(q.Text) == "" {
		return nil
	}
	opts := make([]string, 0, len(q.Options))
	for _, o := range q.Options {
		if o = strings.TrimSpace(o); o != "" && len(opts) < 4 {
			opts = append(opts, o)
		}
	}
	return &postgres.DraftQuestion{Text: strings.TrimSpace(q.Text), Options: opts}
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
