package agent

import (
	"bytes"
	"encoding/json"
	"fmt"
	"strconv"
	"strings"

	"github.com/google/jsonschema-go/jsonschema"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// Refinement chips and answer options that carry their correction (docs/app/ADR-0004-instant-edits.md §2):
// in the app's propose_meal_entry every entry of refinements and question_options is an object, a label plus
// what it changes, with items named by their index in the same call. The server turns that into a
// domain.Patch over the proposal's item keys and applies it without the AI when the chip is tapped. The bot
// reads only the labels (its schema keeps plain strings), and a plain string is accepted here too.

// PatchInput is one chip as the model writes it.
type PatchInput struct {
	Label        string         `json:"label" jsonschema:"текст кнопки на языке человека, итог с цифрами: «Со сметаной +50 г», «Порция 300 г», «Все 8 (~790 ккал)»"`
	ScaleAll     float64        `json:"scale_all,omitempty" jsonschema:"множитель массы и КБЖУ всего приёма (0.1–5): «Двойная порция» = 2, «Половина» = 0.5"`
	ReplaceItems []PatchItemIn  `json:"replace_items,omitempty" jsonschema:"заменить позицию другим продуктом: item — индекс в items этого вызова, остальное — новая позиция с КБЖУ на её массу"`
	SetGrams     []PatchGramsIn `json:"set_grams,omitempty" jsonschema:"новая масса позиции (г); КБЖУ пересчитаются пропорционально"`
	ScaleItems   []PatchScaleIn `json:"scale_items,omitempty" jsonschema:"множитель массы и КБЖУ отдельных позиций (0.1–5)"`
	RemoveItems  []int          `json:"remove_items,omitempty" jsonschema:"индексы позиций, которых не было («Без соуса»)"`
	AddItems     []SaveMealItem `json:"add_items,omitempty" jsonschema:"добавить позиции (как items, КБЖУ на указанную массу), не больше 3"`
	WaterML      *int           `json:"water_ml,omitempty" jsonschema:"вклад приёма в воду после поправки, мл"`
	SetWater     *PourIn        `json:"set_water,omitempty" jsonschema:"вода из ёмкости человека после поправки: container_id и fraction (мл посчитает сервер) или ml; «Половина · 375 мл» = {container_id, fraction: 0.5}"`
	Confidence   string         `json:"confidence,omitempty" jsonschema:"уверенность ПОСЛЕ этой поправки: high, medium или low"`
}

// PatchItemIn replaces item Item with another product.
type PatchItemIn struct {
	Item     int     `json:"item"`
	Name     string  `json:"name"`
	Grams    float64 `json:"grams"`
	Kcal     float64 `json:"kcal"`
	ProteinG float64 `json:"protein_g"`
	FatG     float64 `json:"fat_g"`
	CarbsG   float64 `json:"carbs_g"`
	FiberG   float64 `json:"fiber_g,omitempty"`
}

// PourIn is water from one of the person's containers (ADR-0005): container_id 0 = none (ml required).
type PourIn struct {
	ContainerID int64   `json:"container_id,omitempty" jsonschema:"id ёмкости из списка «Ёмкости человека» (#12 → 12); 0 — без ёмкости"`
	Fraction    float64 `json:"fraction,omitempty" jsonschema:"доля ёмкости: 1 — целая, 0.5 — половина, 2 — две (0.05–5)"`
	ML          int     `json:"ml,omitempty" jsonschema:"мл, если ёмкости нет или объём назван явно (10–5000)"`
}

// PatchGramsIn sets the mass of item Item.
type PatchGramsIn struct {
	Item  int     `json:"item"`
	Grams float64 `json:"grams"`
}

// PatchScaleIn multiplies item Item.
type PatchScaleIn struct {
	Item   int     `json:"item"`
	Factor float64 `json:"factor"`
}

// UnmarshalJSON takes a plain string as a chip without a correction (older answers, the bot's schema).
func (p *PatchInput) UnmarshalJSON(b []byte) error {
	b = bytes.TrimSpace(b)
	if len(b) > 0 && b[0] == '"' {
		var s string
		if err := json.Unmarshal(b, &s); err != nil {
			return err
		}
		*p = PatchInput{Label: s}
		return nil
	}
	type plain PatchInput
	var v plain
	if err := json.Unmarshal(b, &v); err != nil {
		return err
	}
	*p = PatchInput(v)
	return nil
}

// labels are the chips' texts.
func labels(in []PatchInput) []string {
	out := make([]string, len(in))
	for i, p := range in {
		out[i] = p.Label
	}
	return out
}

// itemKey is the key the server gives the n-th item (from 0) of a fresh proposal (domain.EnsureItemKeys).
func itemKey(n int) string { return "i" + strconv.Itoa(n+1) }

// toPatch turns a chip into a patch over a proposal of n items, in the fixed order of ADR-0004 §2.1. A chip
// without a correction is a patch without ops; problem says why one with a correction cannot be used.
func (p PatchInput) toPatch(n int) (patch domain.Patch, problem string) {
	patch = domain.Patch{Label: p.Label}
	used := map[int]bool{}
	idx := func(i int) bool {
		if i < 0 || i >= n {
			problem = fmt.Sprintf("item %d is out of range (items has %d)", i, n)
			return false
		}
		if used[i] {
			problem = fmt.Sprintf("item %d is named twice", i)
			return false
		}
		used[i] = true
		return true
	}
	var ops []domain.PatchOp
	if p.ScaleAll != 0 {
		ops = append(ops, domain.PatchOp{Op: domain.OpScale, Factor: p.ScaleAll})
	}
	for _, r := range p.ReplaceItems {
		if !idx(r.Item) {
			return patch, problem
		}
		it := domain.MealItem{Name: strings.TrimSpace(r.Name), Grams: r.Grams, Kcal: r.Kcal, ProteinG: r.ProteinG, FatG: r.FatG,
			CarbsG: r.CarbsG, FiberG: r.FiberG, Source: domain.ItemSourceModel}
		ops = append(ops, domain.PatchOp{Op: domain.OpSetItem, Key: itemKey(r.Item), Item: &it})
	}
	for _, g := range p.SetGrams {
		if !idx(g.Item) {
			return patch, problem
		}
		ops = append(ops, domain.PatchOp{Op: domain.OpSetGrams, Key: itemKey(g.Item), Grams: g.Grams})
	}
	for _, s := range p.ScaleItems {
		if !idx(s.Item) {
			return patch, problem
		}
		ops = append(ops, domain.PatchOp{Op: domain.OpScale, Keys: []string{itemKey(s.Item)}, Factor: s.Factor})
	}
	for _, r := range p.RemoveItems {
		if !idx(r) {
			return patch, problem
		}
		ops = append(ops, domain.PatchOp{Op: domain.OpRemove, Key: itemKey(r)})
	}
	for _, a := range p.AddItems {
		src := domain.ItemSource(a.Source)
		if src == "" {
			src = domain.ItemSourceModel
		}
		it := domain.MealItem{Name: strings.TrimSpace(a.Name), Grams: a.Grams, Kcal: a.Kcal, ProteinG: a.ProteinG, FatG: a.FatG,
			CarbsG: a.CarbsG, FiberG: a.FiberG, Source: src}
		ops = append(ops, domain.PatchOp{Op: domain.OpAdd, Item: &it})
	}
	if p.WaterML != nil {
		ops = append(ops, domain.PatchOp{Op: domain.OpWater, WaterML: *p.WaterML})
	}
	if w := p.SetWater; w != nil {
		ops = append(ops, domain.PatchOp{Op: domain.OpPour, ContainerID: w.ContainerID, Fraction: w.Fraction, WaterML: w.ML})
	}
	if c := strings.TrimSpace(p.Confidence); c != "" {
		conf := domain.ParseConfidence(c)
		if conf == "" {
			return patch, fmt.Sprintf("confidence %q is not high, medium or low", c)
		}
		ops = append(ops, domain.PatchOp{Op: domain.OpConfidence, Confidence: conf})
	}
	patch.Ops = ops
	return patch, ""
}

// chipPatches turns the chips of a proposal into patches parallel to them, checked against the proposal
// (domain.CheckModelPatch): a chip whose correction does not fit keeps only its label, and a warning for
// the model says why. what names the list in the warnings («refinement», «question option»); def is the
// index of the question's default option (-1: none).
func chipPatches(entry domain.MealEntry, chips []PatchInput, what string, def int, containers []postgres.Container) ([]domain.Patch, []string) {
	e := entry
	e.Items = append([]domain.MealItem(nil), entry.Items...)
	domain.EnsureItemKeys(&e)
	out := make([]domain.Patch, len(chips))
	var warnings []string
	for i, c := range chips {
		p, problem := c.toPatch(len(entry.Items))
		if problem == "" {
			problem = resolvePours(p.Ops, containers)
		}
		if problem == "" && (len(p.Ops) > 0 || i == def) {
			var err error
			if p, err = domain.CheckModelPatch(e, p, i == def); err != nil {
				problem = "the correction does not apply to these items (" + err.Error() + ")"
			}
		}
		if problem != "" {
			warnings = append(warnings, fmt.Sprintf("%s %d «%s»: %s — this chip will ask you again instead of applying at once", what, i, c.Label, problem))
			p = domain.Patch{Label: c.Label}
		}
		if len(p.Ops) == 0 && i != def {
			p.Ops = nil
		}
		out[i] = p
	}
	return out, warnings
}

// resolvePours fills the ml of the pours given by a container's share (the stored patch then applies without
// the containers' volumes, in the app as on the server) and checks the container; "" or why not.
func resolvePours(ops []domain.PatchOp, containers []postgres.Container) string {
	for i := range ops {
		op := &ops[i]
		if op.Op != domain.OpPour {
			continue
		}
		if op.ContainerID == 0 {
			if op.WaterML == 0 {
				return "set_water needs container_id or ml"
			}
			continue
		}
		c, ok := findContainer(containers, op.ContainerID)
		if !ok {
			return fmt.Sprintf("container %d is not one of the person's containers (%s)", op.ContainerID, containerIDs(containers))
		}
		op.Text = c.Name
		if op.WaterML == 0 {
			f := op.Fraction
			if f == 0 {
				f = 1
			}
			if op.WaterML = domain.PourML(c.VolumeML, f); op.WaterML == 0 {
				return fmt.Sprintf("fraction %v is outside 0.05..5", op.Fraction)
			}
			op.Fraction = f
		}
	}
	return ""
}

// findContainer is the container of that id in the turn's list.
func findContainer(cs []postgres.Container, id int64) (postgres.Container, bool) {
	for _, c := range cs {
		if c.ID == id && id > 0 {
			return c, true
		}
	}
	return postgres.Container{}, false
}

// containerIDs lists the containers for an error the model reads: «#12 «Зелёная бутылка», #13 …».
func containerIDs(cs []postgres.Container) string {
	if len(cs) == 0 {
		return "the person has no containers"
	}
	parts := make([]string, 0, len(cs))
	for _, c := range cs {
		parts = append(parts, fmt.Sprintf("#%d «%s»", c.ID, c.Name))
	}
	return "the person's containers: " + strings.Join(parts, ", ")
}

// sanitizeChips trims the chips' labels, drops empty ones and duplicates, cuts each to maxRunes (the cut
// marked with "…" when ellipsis) and keeps at most limit.
func sanitizeChips(in []PatchInput, maxRunes, limit int, ellipsis bool) []PatchInput {
	seen := map[string]bool{}
	out := make([]PatchInput, 0, limit)
	for _, c := range in {
		c.Label = strings.TrimSpace(c.Label)
		if c.Label == "" {
			continue
		}
		if r := []rune(c.Label); len(r) > maxRunes {
			if ellipsis {
				c.Label = string(r[:maxRunes-1]) + "…"
			} else {
				c.Label = string(r[:maxRunes])
			}
		}
		if ellipsis {
			if seen[c.Label] {
				continue
			}
			seen[c.Label] = true
		}
		out = append(out, c)
		if len(out) == limit {
			break
		}
	}
	return out
}

// proposeSchema is propose_meal_entry's input schema for a channel. The bot keeps lists of strings in
// refinements and question_options, exactly as before; the app gets the chip objects (a string still passes).
func proposeSchema(c Channel) (*jsonschema.Schema, error) {
	s, err := mealSchema[SaveMealInput]()
	if err != nil {
		return nil, err
	}
	for _, name := range []string{"refinements", "question_options"} {
		p := s.Properties[name]
		if p == nil || p.Items == nil {
			return nil, fmt.Errorf("no %s property", name)
		}
		if c != ChannelApp {
			p.Items = &jsonschema.Schema{Type: "string"}
			continue
		}
		obj := p.Items
		if w := obj.Properties["water_ml"]; w != nil {
			obj.Properties["water_ml"] = &jsonschema.Schema{Type: "integer", Description: w.Description}
		}
		if w := obj.Properties["set_water"]; w != nil {
			w.Types, w.Type = nil, "object"
		}
		if cf := obj.Properties["confidence"]; cf != nil {
			cf.Enum = make([]any, 0, len(domain.Confidences))
			for _, v := range domain.Confidences {
				cf.Enum = append(cf.Enum, string(v))
			}
		}
		obj.Required = []string{"label"}
		p.Items = &jsonschema.Schema{AnyOf: []*jsonschema.Schema{obj, {Type: "string"}}}
	}
	if c != ChannelApp {
		s.Properties["refinements"].Description = ""
		s.Properties["question_options"].Description = "необязательно: 2–4 коротких варианта ответа на question, конкретные альтернативы с цифрами; ПЕРВЫМ ставь тот вариант, из которого посчитан этот черновик (приложение покажет его выбранным)"
	}
	return s, nil
}
