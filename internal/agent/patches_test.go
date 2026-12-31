package agent

import (
	"context"
	"encoding/json"
	"log/slog"
	"strings"
	"testing"
	"time"

	"google.golang.org/genai"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

func chips(labels ...string) []PatchInput {
	out := make([]PatchInput, len(labels))
	for i, l := range labels {
		out[i] = PatchInput{Label: l}
	}
	return out
}

func TestPatchInputTakesStringsAndObjects(t *testing.T) {
	var in SaveMealInput
	raw := `{"description":"x","items":[],"refinements":["Порция 300 г",{"label":"Без соуса","remove_items":[1],"confidence":"high"}]}`
	if err := json.Unmarshal([]byte(raw), &in); err != nil {
		t.Fatal(err)
	}
	if len(in.Refinements) != 2 || in.Refinements[0].Label != "Порция 300 г" || in.Refinements[1].Label != "Без соуса" ||
		len(in.Refinements[1].RemoveItems) != 1 || in.Refinements[1].Confidence != "high" {
		t.Fatalf("refinements: %+v", in.Refinements)
	}
}

func TestToPatchOrderAndKeys(t *testing.T) {
	water := 0
	p, problem := PatchInput{
		Label: "x", ScaleAll: 2, ReplaceItems: []PatchItemIn{{Item: 2, Name: "Молоко овсяное", Grams: 200, Kcal: 90}},
		SetGrams: []PatchGramsIn{{Item: 0, Grams: 300}}, ScaleItems: []PatchScaleIn{{Item: 1, Factor: 0.5}},
		RemoveItems: []int{3}, AddItems: []SaveMealItem{{Name: "Сметана", Grams: 50, Kcal: 103}}, WaterML: &water, Confidence: "high",
	}.toPatch(4)
	if problem != "" {
		t.Fatal(problem)
	}
	want := []string{"scale:", "set_item:i3", "set_grams:i1", "scale:i2", "remove:i4", "add:", "water:", "confidence:"}
	if len(p.Ops) != len(want) {
		t.Fatalf("ops: %+v", p.Ops)
	}
	for i, op := range p.Ops {
		got := op.Op + ":" + op.Key
		if op.Op == domain.OpScale && len(op.Keys) == 1 {
			got = op.Op + ":" + op.Keys[0]
		}
		if got != want[i] {
			t.Fatalf("op %d = %s, want %s", i, got, want[i])
		}
	}
	if p.Ops[1].Item.Source != domain.ItemSourceModel || p.Ops[5].Item.Source != domain.ItemSourceModel {
		t.Error("items the model writes are the model's")
	}
	if _, problem := (PatchInput{Label: "x", SetGrams: []PatchGramsIn{{Item: 4, Grams: 1}}}).toPatch(4); !strings.Contains(problem, "out of range") {
		t.Errorf("index 4 of 4: %q", problem)
	}
	if _, problem := (PatchInput{Label: "x", SetGrams: []PatchGramsIn{{Item: 1, Grams: 1}}, RemoveItems: []int{1}}).toPatch(4); !strings.Contains(problem, "twice") {
		t.Errorf("index named twice: %q", problem)
	}
}

func TestProposeMakesChipPatchesInTheApp(t *testing.T) {
	d := &toolDeps{userID: 1, channel: ChannelApp}
	ctx := testToolCtx{ctx: context.Background()}
	out, err := makeProposeMealHandler(d)(ctx, SaveMealInput{
		Description: "Борщ", Confidence: "medium",
		Items: []SaveMealItem{{Name: "Борщ", Grams: 300, Kcal: 150, ProteinG: 6, FatG: 7, CarbsG: 15}, {Name: "Сметана", Grams: 30, Kcal: 62, ProteinG: 1, FatG: 6, CarbsG: 1}},
		Refinements: []PatchInput{
			{Label: "Сметаны 50 г", SetGrams: []PatchGramsIn{{Item: 1, Grams: 50}}, Confidence: "high"},
			{Label: "Без сметаны", RemoveItems: []int{1}},
			{Label: "Ещё хлеб", AddItems: []SaveMealItem{{Name: "Хлеб", Grams: 40, Kcal: 2000}}}, // implausible
			{Label: "Лишняя"},
		},
		Question: "Сколько борща?",
		QuestionOptions: []PatchInput{
			{Label: "Тарелка 300 г", ScaleAll: 3, Confidence: "high"}, // the default: only its confidence stays
			{Label: "Половина", ScaleItems: []PatchScaleIn{{Item: 0, Factor: 0.5}}},
			{Label: "Миска 500 г", SetGrams: []PatchGramsIn{{Item: 7, Grams: 500}}},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	if got := d.proposedRefinements; len(got) != 3 || got[2] != "Ещё хлеб" {
		t.Fatalf("labels: %v", got)
	}
	ps := d.proposedRefinementPatches
	if len(ps) != 3 || len(ps[0].Ops) != 2 || ps[1].Ops[0].Key != "i2" || ps[2].Ops != nil || ps[2].Label != "Ещё хлеб" {
		t.Fatalf("refinement patches: %+v", ps)
	}
	q := d.proposedQuestion
	if q == nil || len(q.OptionPatches) != 3 {
		t.Fatalf("question: %+v", q)
	}
	if def := q.OptionPatches[0]; len(def.Ops) != 1 || def.Ops[0].Op != domain.OpConfidence {
		t.Errorf("default option: %+v", def)
	}
	if len(q.OptionPatches[1].Ops) != 1 || q.OptionPatches[2].Ops != nil {
		t.Errorf("options: %+v", q.OptionPatches)
	}
	if len(out.Warnings) != 2 || !strings.Contains(out.Warnings[0], "refinement 2") || !strings.Contains(out.Warnings[1], "question option 2") {
		t.Errorf("warnings: %q", out.Warnings)
	}

	// The bot: labels only, no patches, no warnings.
	bot := &toolDeps{userID: 1}
	out, err = makeProposeMealHandler(bot)(ctx, SaveMealInput{Description: "Борщ", Items: []SaveMealItem{{Name: "Борщ", Grams: 300, Kcal: 150}},
		Refinements: []PatchInput{{Label: "Половина", ScaleAll: 0.5}, {Label: "x", ScaleAll: 9}}})
	if err != nil || len(bot.proposedRefinements) != 2 || bot.proposedRefinementPatches != nil || len(out.Warnings) != 0 {
		t.Fatalf("bot: %v %+v %v", err, bot.proposedRefinements, out.Warnings)
	}
}

func TestProposeSchemaPerChannel(t *testing.T) {
	bot, err := proposeSchema(ChannelTelegram)
	if err != nil {
		t.Fatal(err)
	}
	if bot.Properties["refinements"].Items.Type != "string" || bot.Properties["question_options"].Items.Type != "string" {
		t.Fatalf("the bot keeps strings: %+v", bot.Properties["refinements"].Items)
	}
	app, err := proposeSchema(ChannelApp)
	if err != nil {
		t.Fatal(err)
	}
	res, err := app.Resolve(nil)
	if err != nil {
		t.Fatal(err)
	}
	for _, raw := range []string{
		`{"description":"x","items":[],"confidence":"high","refinements":["Порция 300 г"]}`,
		`{"description":"x","items":[],"confidence":"high","refinements":[{"label":"Без соуса","remove_items":[1],"water_ml":0,"confidence":"low"}],"question_options":["a",{"label":"b","scale_all":0.5}]}`,
	} {
		var m map[string]any
		if err := json.Unmarshal([]byte(raw), &m); err != nil {
			t.Fatal(err)
		}
		if err := res.Validate(m); err != nil {
			t.Errorf("valid input refused: %v\n%s", err, raw)
		}
	}
	var bad map[string]any
	_ = json.Unmarshal([]byte(`{"description":"x","items":[],"confidence":"high","refinements":[{"scale_all":2}]}`), &bad)
	if err := res.Validate(bad); err == nil {
		t.Error("a chip without a label must be refused")
	}
}

// Through ADK: the app's propose_meal_entry takes chip objects (and strings) past the schema check, and the
// result carries the corrections; a bad one comes back to the model as a warning.
func TestChipPatchesThroughADK(t *testing.T) {
	llm := &toolScript{responses: []*genai.Content{
		call("propose_meal_entry", map[string]any{
			"description": "Пельмени", "confidence": "medium",
			"items": []any{map[string]any{"name": "Пельмени", "grams": 400, "kcal": 1000, "protein_g": 44, "fat_g": 48, "carbs_g": 100}},
			"refinements": []any{
				map[string]any{"label": "Порция 300 г", "set_grams": []any{map[string]any{"item": 0, "grams": 300}}, "confidence": "high"},
				"Со сметаной",
				map[string]any{"label": "Без №5", "remove_items": []any{5}},
			},
			"question": "Сколько штук?",
			"question_options": []any{
				map[string]any{"label": "Все 20 (~1000 ккал)", "confidence": "high"},
				map[string]any{"label": "10 штук (~500 ккал)", "scale_all": 0.5, "confidence": "high"},
			},
		}),
		genai.NewContentFromText("", genai.RoleModel),
	}}
	n := New(llm, nil, nil, nil, nil, nil, 8, slog.Default())
	res, err := n.Process(context.Background(), ProcessInput{UserID: -6, Caption: "пельмени", Now: time.Now(), Timezone: "UTC", DraftOnly: true, Channel: ChannelApp})
	if err != nil {
		t.Fatal(err)
	}
	if res.Proposed == nil || len(res.Refinements) != 3 || len(res.RefinementPatches) != 3 {
		t.Fatalf("result: %+v", res)
	}
	if p := res.RefinementPatches[0]; len(p.Ops) != 2 || p.Ops[0].Key != "i1" || p.Ops[0].Grams != 300 {
		t.Errorf("chip 0: %+v", p)
	}
	if res.RefinementPatches[1].Ops != nil || res.RefinementPatches[2].Ops != nil {
		t.Errorf("chips without a usable correction: %+v", res.RefinementPatches)
	}
	if q := res.Question; q == nil || len(q.OptionPatches) != 2 || len(q.OptionPatches[1].Ops) != 2 {
		t.Errorf("question: %+v", res.Question)
	}
	last := llm.requests[len(llm.requests)-1]
	found := false
	for _, c := range last.Contents {
		for _, part := range c.Parts {
			if fr := part.FunctionResponse; fr != nil && fr.Name == "propose_meal_entry" {
				w, _ := fr.Response["warnings"].([]any)
				found = len(w) == 1 && strings.Contains(w[0].(string), "refinement 2")
			}
		}
	}
	if !found {
		t.Error("the model was not warned about chip 2")
	}
}
