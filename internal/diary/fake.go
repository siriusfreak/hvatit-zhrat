package diary

import (
	"context"
	"errors"
	"fmt"
	"regexp"
	"strconv"
	"strings"

	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// fakeAgent (HZ_FAKE_AGENT=1) answers deterministically without any model,
// for end-to-end runs of the app and for tests:
//   - every new photo adds «Тестовое блюдо N», 250 г, 350 ккал; the draft is
//     confident and offers two refinements that carry their corrections
//     (ADR-0004): «Порция больше» ×1.5, «Без соуса» removes the last item
//     (with a single item it has no correction and asks the AI again);
//   - "#question" in the text gets a proposal with a question inside it:
//     «Сколько съели?» — «Всё (~N ккал)» (the default), «Половину (~N/2 ккал)»
//     (×0.5) and «Другое количество» (no correction);
//   - a photo group hinted as a receipt becomes NOT_FOOD with a note;
//   - a text without photos becomes one item named after the text, 350 ккал;
//   - a correction of a draft adds «Поправка: …», 50 ккал;
//   - an edit of a saved meal adds «Правка: …», 50 ккал, keeping its time;
//   - a first text with "?" gets a question («Сколько съели?») instead;
//   - tea, coffee, soup, juice, compote or water in the text («с чаем», «воды») bring 250 мл,
//     «на N дня/дней» splits the proposal over N days;
//   - a text without photos naming a bottle or a glass («выпил бутылку», «стакан») while the person has a
//     container of that kind (the default one if it is, else the only one) is a water-only draft of it, full;
//     «пол» in it makes it half, and the draft offers «Половина» as a chip (ADR-0005). A glass when the person
//     has only a bottle is no container: the usual text draft;
//   - "#fail" in the text is an error (to exercise failures and retries).
type fakeAgent struct {
	hint string
}

var (
	fakeSplitRE = regexp.MustCompile(`на (\d{1,2}) дн`)
	fakeWaterRE = regexp.MustCompile(`(?i)ча[йяюе]|кофе|суп|сок|компот|вод[аыуое]`)
	fakePourRE  = regexp.MustCompile(`(?i)бутылк|стакан|bottle|glass`)
	fakeGlassRE = regexp.MustCompile(`(?i)стакан|glass`)
)

const fakeAnswerPrefix = "Ответ на вопрос"

// fakeContainer is the container a text names by its kind (a glass, else a bottle): the default one when it is of
// that kind, else the only live one of that kind; none when the kind has no container or several.
func fakeContainer(list []postgres.Container, caption string) (postgres.Container, bool) {
	kind := "bottle"
	if fakeGlassRE.MatchString(caption) {
		kind = "glass"
	}
	var of []postgres.Container
	for _, c := range list {
		if c.Deleted() || c.Kind != kind {
			continue
		}
		if c.IsDefault {
			return c, true
		}
		of = append(of, c)
	}
	if len(of) == 1 {
		return of[0], true
	}
	return postgres.Container{}, false
}

func (f fakeAgent) Process(ctx context.Context, in agent.ProcessInput) (agent.ProcessResult, error) {
	if err := ctx.Err(); err != nil {
		return agent.ProcessResult{}, err
	}
	caption := strings.TrimSpace(in.Caption)
	if strings.Contains(caption, "#fail") {
		return agent.ProcessResult{}, errors.New("fake agent: failure requested")
	}
	var notes []string
	for i := range in.Images {
		if in.Progress != nil {
			in.Progress(fmt.Sprintf("🔍 Распознаю фото (%d/%d)…", i+1, len(in.Images)))
		}
		notes = append(notes, fmt.Sprintf("Фото %d (тест): тарелка с едой", i))
	}
	res := agent.ProcessResult{VisionNotes: strings.Join(notes, "\n")}

	if len(in.Editing) == 1 && in.Editing[0] != nil {
		base := *in.Editing[0]
		if in.Draft != nil {
			base = *in.Draft
			base.ID = in.Editing[0].ID
			base.EatenAt = in.Editing[0].EatenAt
		}
		base.Items = append(append([]domain.MealItem(nil), base.Items...),
			domain.MealItem{Name: "Правка: " + clipRunes(caption, 60), Grams: 50, Kcal: 50, ProteinG: 2, FatG: 2, CarbsG: 6, Source: domain.ItemSourceModel})
		base.ImageKeys = append([]string(nil), in.ImageKeys...)
		base.Confidence = domain.ConfidenceHigh
		base.SumTotals()
		res.Proposed = &base
		return res, nil
	}
	if f.hint == "receipt" && len(in.Images) > 0 && in.Draft == nil {
		res.NotFood = "Тестовый режим: похоже на чек, а чеки здесь не разбираю"
		return res, nil
	}
	if in.Draft == nil && strings.Contains(caption, "?") && !strings.Contains(caption, fakeAnswerPrefix) {
		res.Question = &agent.Question{Text: "Сколько съели?", Options: []string{"Всё", "Половину"}}
		return res, nil
	}

	if in.Draft == nil && len(in.Images) == 0 && fakePourRE.MatchString(caption) {
		if c, ok := fakeContainer(in.Containers, caption); ok {
			f := 1.0
			if strings.Contains(strings.ToLower(caption), "пол") {
				f = 0.5
			}
			ml := domain.PourML(c.VolumeML, f)
			at := in.DefaultEatenAt
			if at.IsZero() {
				at = in.Now
			}
			e := domain.MealEntry{TGUserID: in.UserID, EatenAt: at, Confidence: domain.ConfidenceHigh, Source: domain.SourceText,
				Description: "Вода · " + c.Name, WaterML: ml,
				Items: []domain.MealItem{{Name: "Вода · " + c.Name, Grams: float64(ml), Source: domain.ItemSourceModel}},
				Water: &domain.MealWater{ContainerID: c.ID, Name: c.Name, Fraction: f, WaterOnly: true}}
			domain.EnsureItemKeys(&e)
			res.Proposed = &e
			half := domain.PourML(c.VolumeML, 0.5)
			res.Refinements = []string{fmt.Sprintf("Половина · %d мл", half)}
			res.RefinementPatches = []domain.Patch{{Label: res.Refinements[0],
				Ops: []domain.PatchOp{{Op: domain.OpPour, ContainerID: c.ID, Fraction: 0.5, WaterML: half, Text: c.Name}}}}
			return res, nil
		}
	}

	var e domain.MealEntry
	if in.Draft != nil {
		e = *in.Draft
		e.Items = append([]domain.MealItem(nil), in.Draft.Items...)
	}
	dishes := 0
	for _, it := range e.Items {
		if strings.HasPrefix(it.Name, "Тестовое блюдо") {
			dishes++
		}
	}
	for range in.Images {
		dishes++
		e.Items = append(e.Items, domain.MealItem{Name: fmt.Sprintf("Тестовое блюдо %d", dishes), Grams: 250, Kcal: 350,
			ProteinG: 20, FatG: 12, CarbsG: 40, FiberG: 4, Source: domain.ItemSourceModel})
	}
	switch {
	case caption == "":
	case in.Draft != nil:
		e.Items = append(e.Items, domain.MealItem{Name: "Поправка: " + clipRunes(caption, 60), Grams: 50, Kcal: 50,
			ProteinG: 2, FatG: 2, CarbsG: 6, FiberG: 1, Source: domain.ItemSourceModel})
	case len(in.Images) == 0:
		e.Items = append(e.Items, domain.MealItem{Name: clipRunes(caption, 60), Grams: 300, Kcal: 350,
			ProteinG: 15, FatG: 10, CarbsG: 45, FiberG: 3, Source: domain.ItemSourceModel})
	}
	if len(e.Items) == 0 {
		res.NotFood = "Тестовый режим: здесь нечего записать"
		return res, nil
	}
	if in.Draft == nil {
		if len(in.Images) > 0 {
			e.Description = fmt.Sprintf("Тестовый приём: %d фото", len(in.Images))
		} else {
			e.Description = clipRunes(caption, 60)
		}
	}
	e.TGUserID = in.UserID
	e.EatenAt = in.DefaultEatenAt
	if e.EatenAt.IsZero() {
		e.EatenAt = in.Now
	}
	e.Confidence = domain.ConfidenceHigh
	e.Source = domain.SourceText
	if len(in.ImageKeys) > 0 {
		e.Source = domain.SourcePhoto
	}
	e.ImageKeys = append([]string(nil), in.ImageKeys...)
	if fakeWaterRE.MatchString(caption) {
		e.WaterML = 250
	}
	e.SumTotals()
	domain.EnsureItemKeys(&e)
	res.Proposed = &e
	res.Refinements = []string{"Порция больше", "Без соуса"}
	res.RefinementPatches = []domain.Patch{{Label: "Порция больше", Ops: []domain.PatchOp{{Op: domain.OpScale, Factor: 1.5}}}, {Label: "Без соуса"}}
	if len(e.Items) > 1 {
		res.RefinementPatches[1].Ops = []domain.PatchOp{{Op: domain.OpRemove, Key: e.Items[len(e.Items)-1].Key}}
	}
	if strings.Contains(caption, "#question") && in.Draft == nil {
		high := domain.PatchOp{Op: domain.OpConfidence, Confidence: domain.ConfidenceHigh}
		res.Question = &agent.Question{
			Text:    "Сколько съели?",
			Options: []string{fmt.Sprintf("Всё (~%.0f ккал)", e.TotalKcal), fmt.Sprintf("Половину (~%.0f ккал)", e.TotalKcal/2), "Другое количество"},
			OptionPatches: []domain.Patch{
				{Ops: []domain.PatchOp{high}},
				{Ops: []domain.PatchOp{{Op: domain.OpScale, Factor: 0.5}, high}},
				{},
			},
		}
		e.Confidence = domain.ConfidenceMedium
	}
	res.SplitDays = in.DraftSplitDays
	if m := fakeSplitRE.FindStringSubmatch(caption); m != nil {
		if n, err := strconv.Atoi(m[1]); err == nil {
			res.SplitDays = n
		}
	}
	return res, nil
}

func (fakeAgent) EndSession(context.Context, int64, string) error { return nil }
