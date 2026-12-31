package agent

import (
	"encoding/json"
	"slices"
	"strings"
	"testing"

	"google.golang.org/genai"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// declared is a tool's parameters as the model adapter sends them.
type declared struct {
	Required   []string `json:"required"`
	Properties map[string]struct {
		Type        any    `json:"type"`
		Description string `json:"description"`
		Enum        []any  `json:"enum"`
	} `json:"properties"`
}

// The model is offered the scale: the meal tools declare confidence as a
// required enum with a description, in every mode. Before, it was a free
// optional string the model mostly left out, and the server filled in medium.
func TestMealToolsDeclareTheConfidenceScale(t *testing.T) {
	modes := map[string]*toolDeps{
		"bot":      {},
		"bot edit": {allowedMealIDs: []int64{5}},
		"app":      {channel: ChannelApp, draftOnly: true, unattended: true},
		"app edit": {channel: ChannelApp, draftOnly: true, allowedMealIDs: []int64{5}},
	}
	for mode, d := range modes {
		tools, err := buildTools(d)
		if err != nil {
			t.Fatal(err)
		}
		seen := 0
		for _, tl := range tools {
			if tl.Name() != "propose_meal_entry" && tl.Name() != "update_meal_entry" {
				continue
			}
			seen++
			decl := tl.(interface {
				Declaration() *genai.FunctionDeclaration
			}).Declaration()
			raw, err := json.Marshal(decl.ParametersJsonSchema)
			if err != nil {
				t.Fatal(err)
			}
			var s declared
			if err := json.Unmarshal(raw, &s); err != nil {
				t.Fatal(err)
			}
			c, ok := s.Properties["confidence"]
			switch {
			case !ok:
				t.Errorf("%s/%s: no confidence: %s", mode, tl.Name(), raw)
			case !slices.Equal(c.Enum, []any{"high", "medium", "low"}) || c.Type != "string":
				t.Errorf("%s/%s: confidence is not the scale: %+v", mode, tl.Name(), c)
			case !strings.Contains(c.Description, "high —") || !strings.Contains(c.Description, "low —"):
				t.Errorf("%s/%s: the model is not told what the values mean: %q", mode, tl.Name(), c.Description)
			case !slices.Contains(s.Required, "confidence"):
				t.Errorf("%s/%s: confidence is optional: %v", mode, tl.Name(), s.Required)
			}
			// The rest of the schema is what jsonschema.For made of the struct.
			if _, ok := s.Properties["items"]; !ok {
				t.Errorf("%s/%s: items lost: %s", mode, tl.Name(), raw)
			}
		}
		if seen == 0 {
			t.Errorf("%s: no meal tool", mode)
		}
	}
}

// What the model sends is what the proposal carries: the tool's JSON decoded
// as the tool does it, then the handler.
func TestProposalKeepsTheModelsConfidence(t *testing.T) {
	cases := map[string]domain.Confidence{
		`"high"`:   domain.ConfidenceHigh,
		`"low"`:    domain.ConfidenceLow,
		`"medium"`: domain.ConfidenceMedium,
		`" High "`: domain.ConfidenceHigh, // stray case and spaces
		`"наугад"`: domain.ConfidenceLow,
		`"sure"`:   domain.ConfidenceMedium, // off the scale: the middle (and a log line)
		`""`:       domain.ConfidenceMedium,
	}
	for arg, want := range cases {
		var in SaveMealInput
		raw := `{"description":"Творог","items":[{"name":"Творог 5%","grams":200,"kcal":242,"protein_g":34,"fat_g":10,"carbs_g":6}],"confidence":` + arg + `}`
		if err := json.Unmarshal([]byte(raw), &in); err != nil {
			t.Fatal(err)
		}
		d := &toolDeps{userID: 1, channel: ChannelApp, draftOnly: true}
		if _, err := makeProposeMealHandler(d)(nil, in); err != nil {
			t.Fatal(err)
		}
		if d.proposed == nil || d.proposed.Confidence != want {
			t.Errorf("confidence %s: proposal %+v, want %s", arg, d.proposed, want)
		}
	}

	// Omitted entirely (an old model's call): the middle, as before.
	var in SaveMealInput
	if err := json.Unmarshal([]byte(`{"description":"Суп","items":[{"name":"Суп","grams":300,"kcal":150}]}`), &in); err != nil {
		t.Fatal(err)
	}
	if got := buildEntryFromInput(&toolDeps{userID: 1}, in).Confidence; got != domain.ConfidenceMedium {
		t.Errorf("omitted: %s", got)
	}

	// An edit carries its own new value too.
	u := UpdateMealInput{Description: "Творог", Items: []SaveMealItem{{Name: "Творог", Grams: 180, Kcal: 218}}, Confidence: "high"}
	if got := buildEntryFromInput(&toolDeps{userID: 1}, u.asSave()).Confidence; got != domain.ConfidenceHigh {
		t.Errorf("edit: %s", got)
	}
}

// The prompt names when each value applies; "high" used to appear only in
// passing, and every typical case ended with medium.
func TestPromptExplainsTheConfidenceScale(t *testing.T) {
	for _, want := range []string{"# Уверенность (`confidence`)", "**`\"high\"`**", "**`\"medium\"`**", "**`\"low\"`**",
		"Vision увидела весы → используй массу с весов, она точная: `confidence: \"high\"`"} {
		if !strings.Contains(nutritionistInstruction, want) {
			t.Errorf("prompt lacks %q", want)
		}
	}
	if strings.Contains(nutritionistInstruction, "фиксируй с `confidence: \"medium\"`") {
		t.Error("the prompt still makes medium the default answer")
	}
}

func TestParseConfidence(t *testing.T) {
	for in, want := range map[string]domain.Confidence{"high": "high", "MEDIUM": "medium", " low\n": "low", "": "", "certain": ""} {
		if got := domain.ParseConfidence(in); got != want {
			t.Errorf("%q: %q, want %q", in, got, want)
		}
	}
}
