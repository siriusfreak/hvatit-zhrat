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
)

// fakeAgent (HZ_FAKE_AGENT=1) answers deterministically without any model,
// for end-to-end runs of the app and for tests:
//   - every new photo adds «Тестовое блюдо N», 250 г, 350 ккал; the draft is
//     confident and offers two refinements;
//   - a photo group hinted as a receipt becomes NOT_FOOD with a note;
//   - a text without photos becomes one item named after the text, 350 ккал;
//   - a correction of a draft adds «Поправка: …», 50 ккал;
//   - an edit of a saved meal adds «Правка: …», 50 ккал, keeping its time;
//   - a first text with "?" gets a question («Сколько съели?») instead;
//   - tea, coffee, soup, juice, compote or water in the text («с чаем», «воды») bring 250 мл,
//     «на N дня/дней» splits the proposal over N days;
//   - "#fail" in the text is an error (to exercise failures and retries).
type fakeAgent struct {
	hint string
}

var (
	fakeSplitRE = regexp.MustCompile(`на (\d{1,2}) дн`)
	fakeWaterRE = regexp.MustCompile(`(?i)ча[йяюе]|кофе|суп|сок|компот|вод[аыуое]`)
)

const fakeAnswerPrefix = "Ответ на вопрос"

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
	res.Proposed = &e
	res.Refinements = []string{"Порция больше", "Без соуса"}
	res.SplitDays = in.DraftSplitDays
	if m := fakeSplitRE.FindStringSubmatch(caption); m != nil {
		if n, err := strconv.Atoi(m[1]); err == nil {
			res.SplitDays = n
		}
	}
	return res, nil
}

func (fakeAgent) EndSession(context.Context, int64, string) error { return nil }
