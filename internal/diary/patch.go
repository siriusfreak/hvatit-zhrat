package diary

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"math"
	"strconv"
	"strings"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// Instant edits of a draft (docs/app/ADR-0004-instant-edits.md): the corrections the AI computed with its
// proposal (a refinement chip "r<i>", an answer option "q<i>") and the person's edits by hand, applied
// deterministically by domain.ApplyPatch without an AI run, with one level of undo.

const (
	inputPatch  = "patch"  // an instant edit (done: the AI reads it as history, the numbers from the proposal)
	inputDetach = "detach" // photos split off into a draft of their own
)

// AIGate is called right before a call puts a draft into the AI's queue (the RPC layer takes a unit of the
// person's AI quota there); an error stops the call and nothing changes. nil = no gate.
type AIGate func() error

// PatchRef names the patch of ApplyPatch: a stored one by id ("r<i>", "q<i>") or one the app made.
type PatchRef struct {
	ID     string
	Custom *domain.Patch
}

// ApplyPatch applies a patch to the proposal of a draft, no AI. opID (the app's UUID of the action) makes a
// repeat after a lost answer return the draft as it is (duplicate = true).
func (s *Service) ApplyPatch(ctx context.Context, userID, draftID int64, version int, opID string, ref PatchRef) (View, bool, error) {
	opID = clipRunes(strings.TrimSpace(opID), maxGroupIDLen)
	if (ref.ID == "") == (ref.Custom == nil) {
		return View{}, false, fail(KindInvalid, msgPatchInvalid)
	}
	now := s.now()
	dup := false
	lang := s.langOf(ctx, userID)
	if ref.Custom != nil {
		// The app's pours name a container and its share: the amount and the name come from the database.
		p, err := s.resolvePours(ctx, userID, *ref.Custom)
		if err != nil {
			return View{}, false, err
		}
		ref.Custom = &p
	}
	d, err := s.mutate(ctx, userID, draftID, func(_ *postgres.DraftTx, d *postgres.Draft) error {
		dup = false
		if opID != "" && d.LastOpID == opID {
			dup = true
			return postgres.ErrDraftUnchanged
		}
		if d.Version != version {
			return fail(KindStale, msgStale)
		}
		if ref.Custom != nil {
			p := *ref.Custom
			p.ID, p.Label = "", ""
			return s.applyInstant(d, p, "", -1, opID, now, lang)
		}
		kind, idx, ok := parsePatchID(ref.ID)
		if !ok {
			return fail(KindInvalid, msgPatchGone)
		}
		p, ok := storedPatch(d, kind, idx)
		if !ok {
			return fail(KindInvalid, msgPatchGone)
		}
		return s.applyInstant(d, p, kind, idx, opID, now, lang)
	})
	if err != nil {
		return View{}, false, err
	}
	v, err := s.view(ctx, d)
	return v, dup, err
}

// langOf is the person's language for what the server writes into a draft: the call's, else the stored one.
func (s *Service) langOf(ctx context.Context, userID int64) i18n.Lang {
	if i18n.Has(ctx) {
		return i18n.From(ctx)
	}
	return s.userLang(ctx, userID)
}

// resolvePours fills the pours of a patch from the person's containers (ADR-0005 §4.2): the ml of a share
// (round(volume × fraction), when ml is not given) and the container's name. A container that is not the
// person's live one makes the patch invalid.
func (s *Service) resolvePours(ctx context.Context, userID int64, p domain.Patch) (domain.Patch, error) {
	ops := append([]domain.PatchOp(nil), p.Ops...)
	for i := range ops {
		op := &ops[i]
		if op.Op != domain.OpPour {
			continue
		}
		op.Text = ""
		if op.ContainerID == 0 {
			op.Fraction = 0
			continue
		}
		c, err := s.store.LiveContainer(ctx, userID, op.ContainerID)
		if errors.Is(err, postgres.ErrContainerNotFound) {
			return p, fail(KindInvalid, msgContainerGone)
		}
		if err != nil {
			return p, err
		}
		op.Text = c.Name
		if op.WaterML == 0 {
			f := op.Fraction
			if f == 0 {
				f = 1
			}
			if op.WaterML = domain.PourML(c.VolumeML, f); op.WaterML == 0 {
				return p, fail(KindInvalid, msgPatchInvalid)
			}
			op.Fraction = f
		}
	}
	p.Ops = ops
	return p, nil
}

// UndoPatch reverts the draft's last instant edit, if nothing has changed it since.
func (s *Service) UndoPatch(ctx context.Context, userID, draftID int64, version int, opID string) (View, error) {
	opID = clipRunes(strings.TrimSpace(opID), maxGroupIDLen)
	d, err := s.mutate(ctx, userID, draftID, func(_ *postgres.DraftTx, d *postgres.Draft) error {
		if opID != "" && d.LastOpID == opID {
			return postgres.ErrDraftUnchanged
		}
		if !d.CanUndo() {
			return fail(KindNothingToUndo, msgNothingToUndo)
		}
		if d.Version != version {
			return fail(KindStale, msgStale)
		}
		u := d.Undo
		d.Entry, d.Refinements, d.RefinementPatches, d.Question = u.Entry, u.Refinements, u.RefinementPatches, u.Question
		d.Confident, d.Status, d.Error, d.ReadyAt = u.Confident, u.Status, u.Error, u.ReadyAt
		d.AgentText, d.StatusLine = u.AgentText, u.StatusLine
		if u.ThreadLen <= len(d.Thread) {
			d.Thread = d.Thread[:u.ThreadLen]
		}
		if u.InputsLen <= len(d.Inputs) {
			d.Inputs = d.Inputs[:u.InputsLen]
		}
		d.Undo, d.LastOpID = nil, opID
		return nil
	})
	if err != nil {
		return View{}, err
	}
	return s.view(ctx, d)
}

// parsePatchID reads "r<i>" / "q<i>".
func parsePatchID(id string) (kind string, idx int, ok bool) {
	if len(id) < 2 || (id[0] != 'r' && id[0] != 'q') {
		return "", 0, false
	}
	n, err := strconv.Atoi(id[1:])
	if err != nil || n < 0 || strconv.Itoa(n) != id[1:] {
		return "", 0, false
	}
	return id[:1], n, true
}

// storedPatch is the usable stored patch of chip idx of a kind ("r" refinement, "q" answer option).
func storedPatch(d *postgres.Draft, kind string, idx int) (domain.Patch, bool) {
	var list []domain.Patch
	switch kind {
	case "r":
		if idx >= len(d.Refinements) {
			return domain.Patch{}, false
		}
		list = d.RefinementPatches
	case "q":
		if d.Question == nil || idx >= len(d.Question.Options) {
			return domain.Patch{}, false
		}
		list = d.Question.OptionPatches
	}
	// The id must name this very place (applyInstant renumbers the chips after an applied one).
	if idx >= len(list) || !list[idx].Usable() || list[idx].ID != kind+strconv.Itoa(idx) {
		return domain.Patch{}, false
	}
	return list[idx], true
}

// instantFits reports whether a stored patch applies to the proposal as it is now (an item it names may
// have been removed by hand since): the chip is instant only then.
func instantFits(d *postgres.Draft, p domain.Patch) bool {
	if d.Entry == nil || d.Status != postgres.DraftReady {
		return false
	}
	if len(p.Ops) == 0 {
		return true
	}
	_, err := domain.ApplyPatch(*d.Entry, p)
	return err == nil
}

// applyInstant is an instant edit inside the draft's transaction (ADR-0004 §3.1): kind "r"/"q" with the
// chip's index for a stored patch, "" for the app's own.
func (s *Service) applyInstant(d *postgres.Draft, p domain.Patch, kind string, idx int, opID string, now time.Time, lang i18n.Lang) error {
	if kind == "" && len(p.Ops) == 0 {
		return fail(KindInvalid, msgPatchInvalid)
	}
	fill := false
	switch d.Status {
	case postgres.DraftReady:
		if d.Entry == nil {
			return fail(KindState, msgNothingToSave)
		}
	case postgres.DraftNeedsAnswer, postgres.DraftNotFood, postgres.DraftFailed:
		if d.Entry != nil {
			break
		}
		// An empty proposal filled by hand: only added items, a title, a time, a confidence.
		if kind != "" || d.EditMealID > 0 || d.Origin == OriginEdit {
			return stateError(d.Status)
		}
		adds := 0
		for _, op := range p.Ops {
			if op.Op == domain.OpAdd {
				adds++
			}
		}
		if adds == 0 || !p.OnlyOps(domain.OpAdd, domain.OpDescription, domain.OpEatenAt, domain.OpConfidence) {
			return fail(KindInvalid, msgPatchEmptyDraft)
		}
		fill = true
	case postgres.DraftQueued, postgres.DraftProcessing:
		return fail(KindState, msgBusy)
	default:
		return stateError(d.Status)
	}
	for _, op := range p.Ops {
		if op.Op == domain.OpEatenAt {
			if err := s.checkEatenAt(op.EatenAt); err != nil {
				return err
			}
		}
	}

	var base domain.MealEntry
	if fill {
		base = domain.MealEntry{
			TGUserID:   d.UserID,
			EatenAt:    defaultEatenAt(*d),
			Confidence: domain.ConfidenceMedium,
			Source:     domain.SourceText,
			ImageKeys:  append([]string(nil), d.ImageKeys...),
		}
		if len(d.ImageKeys) > 0 {
			base.Source = domain.SourcePhoto
		}
	} else {
		base = *d.Entry
	}
	after := base
	if len(p.Ops) > 0 {
		var err error
		after, err = domain.ApplyPatch(base, p)
		if err != nil {
			return patchFailure(err, kind != "")
		}
	}
	if after.Water != nil && after.Water.WaterOnly {
		normalizeWater(&after, lang) // the water's name and amount in its item and title
	}
	if fill && strings.TrimSpace(after.Description) == "" {
		names := make([]string, 0, len(after.Items))
		for _, it := range after.Items {
			names = append(names, it.Name)
		}
		after.Description = clipRunes(strings.Join(names, ", "), domain.MaxDescRunes)
	}

	d.Undo = &postgres.DraftUndo{
		Entry: d.Entry, Refinements: d.Refinements, RefinementPatches: d.RefinementPatches, Question: d.Question,
		Confident: d.Confident, Status: d.Status, Error: d.Error, AgentText: d.AgentText, StatusLine: d.StatusLine, ReadyAt: d.ReadyAt,
		ThreadLen: len(d.Thread), InputsLen: len(d.Inputs), ToVersion: d.Version + 1,
	}
	note := describeOps(base, p)
	switch kind {
	case "r":
		label := d.Refinements[idx]
		d.Refinements = append(append([]string(nil), d.Refinements[:idx]...), d.Refinements[idx+1:]...)
		if idx < len(d.RefinementPatches) {
			d.RefinementPatches = append(append([]domain.Patch(nil), d.RefinementPatches[:idx]...), d.RefinementPatches[idx+1:]...)
			// The chips after it move up one place: their ids follow ("r2" becomes "r1"), since the app names a
			// chip by the id the view gives at its place and storedPatch reads the patch at that place.
			for i := range d.RefinementPatches {
				if d.RefinementPatches[i].Usable() {
					d.RefinementPatches[i].ID = "r" + strconv.Itoa(i)
				}
			}
		}
		d.Thread = append(d.Thread, postgres.DraftTurn{Role: "user", Text: label, At: now})
		note = "Уточнение без ИИ: «" + label + "»"
	case "q":
		label := d.Question.Options[idx]
		note = fmt.Sprintf("Ответ на вопрос «%s»: %s (применён без ИИ)", d.Question.Text, label)
		d.Thread = append(d.Thread, postgres.DraftTurn{Role: "user", Text: label, At: now})
		d.Question = nil
	}
	d.Inputs = append(d.Inputs, postgres.DraftInput{Kind: inputPatch, Text: note, At: now, Done: true})
	d.Entry = &after
	if fill {
		// Filled by hand: the AI's words and its question were about the empty draft (the app drops both
		// the same way; undo brings them back).
		d.AgentText, d.Question = "", nil
	}
	d.Status, d.Error, d.StatusLine = postgres.DraftReady, "", ""
	d.Confident = confidentProposal(d)
	d.ReadyAt = now
	d.LastOpID = opID
	return nil
}

// patchFailure is what the person reads when a patch does not fit.
func patchFailure(err error, stored bool) error {
	var pe *domain.PatchError
	if errors.As(err, &pe) {
		switch {
		case pe.Code == domain.PatchLastItem:
			return failCause(KindInvalid, err, msgPatchLastItem)
		case stored, pe.Code == domain.PatchUnknownKey:
			return failCause(KindInvalid, err, msgPatchGone)
		}
	}
	return failCause(KindInvalid, err, msgPatchInvalid)
}

// describeOps tells the AI, in Russian, what an edit by hand changed: «Правка вручную: Сметана 30 → 50 г;
// удалено: Хлеб». A later correction in words reads it as history; the numbers it takes from the proposal.
func describeOps(before domain.MealEntry, p domain.Patch) string {
	e := before
	e.Items = append([]domain.MealItem(nil), before.Items...)
	domain.EnsureItemKeys(&e)
	name := func(key string) string {
		for _, it := range e.Items {
			if it.Key == key {
				return it.Name
			}
		}
		return key
	}
	grams := func(key string) float64 {
		for _, it := range e.Items {
			if it.Key == key {
				return it.Grams
			}
		}
		return 0
	}
	var parts []string
	for _, op := range p.Ops {
		switch op.Op {
		case domain.OpSetGrams:
			parts = append(parts, fmt.Sprintf("%s %s → %s г", name(op.Key), num(grams(op.Key)), num(op.Grams)))
		case domain.OpScale:
			what := "весь приём"
			if len(op.Keys) > 0 {
				names := make([]string, 0, len(op.Keys))
				for _, k := range op.Keys {
					names = append(names, name(k))
				}
				what = strings.Join(names, ", ")
			}
			parts = append(parts, fmt.Sprintf("%s ×%s", what, num(op.Factor)))
		case domain.OpSetItem:
			if op.Item != nil {
				parts = append(parts, fmt.Sprintf("%s → %s, %s г, %s ккал", name(op.Key), op.Item.Name, num(op.Item.Grams), num(op.Item.Kcal)))
			}
		case domain.OpRemove:
			parts = append(parts, "удалено: "+name(op.Key))
		case domain.OpAdd:
			if op.Item != nil {
				parts = append(parts, fmt.Sprintf("добавлено: %s, %s г, %s ккал", op.Item.Name, num(op.Item.Grams), num(op.Item.Kcal)))
			}
		case domain.OpWater:
			parts = append(parts, fmt.Sprintf("вода %d мл", op.WaterML))
		case domain.OpEatenAt:
			parts = append(parts, "время "+op.EatenAt.UTC().Format("2006-01-02 15:04")+" UTC")
		case domain.OpDescription:
			parts = append(parts, "название «"+op.Text+"»")
		case domain.OpConfidence:
			parts = append(parts, "уверенность "+string(op.Confidence))
		}
	}
	if len(parts) == 0 {
		return "Правка вручную"
	}
	return "Правка вручную: " + strings.Join(parts, "; ")
}

func num(x float64) string {
	if x == math.Trunc(x) {
		return strconv.FormatFloat(x, 'f', 0, 64)
	}
	return strconv.FormatFloat(x, 'f', 1, 64)
}

// checkChipPatches checks the corrections the AI made for the chips of its new proposal e (keys set) and gives
// them their ids (ADR-0004 §2.2): a correction that does not fit becomes a chip that asks the AI (id "",
// no ops), with a line in the log. prefix is "r" or "q"; def is the question's default option (-1: none).
// No corrections at all (the bot's way, an older agent) = nil.
func checkChipPatches(log *slog.Logger, draftID int64, e domain.MealEntry, labels []string, patches []domain.Patch, prefix string, def int) []domain.Patch {
	if len(patches) == 0 || len(labels) == 0 {
		return nil
	}
	out := make([]domain.Patch, len(labels))
	for i, label := range labels {
		out[i] = domain.Patch{Label: label}
		if i >= len(patches) {
			continue
		}
		p := patches[i]
		p.Label = label
		if len(p.Ops) == 0 && i != def {
			continue // a chip in words: the AI again
		}
		checked, err := domain.CheckModelPatch(e, p, i == def)
		if err != nil {
			log.Info("drafts: a chip's correction does not fit, the chip asks the AI", "draft", draftID, "chip", prefix+strconv.Itoa(i), "err", err)
			continue
		}
		for _, op := range checked.Ops {
			if op.Item != nil {
				it := *op.Item
				if energy := 4*it.ProteinG + 4*it.CarbsG + 9*it.FatG + 2*it.FiberG; math.Abs(energy-it.Kcal) > math.Max(30, 0.25*it.Kcal) {
					log.Warn("drafts: a chip's item has kcal far from its macros", "draft", draftID, "chip", prefix+strconv.Itoa(i), "item", it.Name, "kcal", it.Kcal, "from_macros", energy)
				}
			}
		}
		checked.ID = prefix + strconv.Itoa(i)
		out[i] = checked
	}
	return out
}
