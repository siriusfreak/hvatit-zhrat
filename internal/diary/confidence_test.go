package diary

import (
	"context"
	"strings"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// The agent's confidence is the draft's and, once confirmed, the meal's: a
// worker run stores it as given, only a missing one becomes medium, and a
// draft is "confident" (auto-confirm, «Подтвердится само») only for high.
func TestConfidenceGoesFromTheAgentToTheDiary(t *testing.T) {
	e := newEnv(t, nil)
	ctx := context.Background()
	user := e.user("")
	e.svc.testRunner = &hookRunner{hook: func(_ context.Context, in agent.ProcessInput) (agent.ProcessResult, bool, error) {
		word := strings.Fields(in.Caption)
		conf := domain.Confidence(word[len(word)-1])
		if conf == "none" {
			conf = ""
		}
		m := &domain.MealEntry{TGUserID: in.UserID, EatenAt: in.Now, Description: "Творог", Confidence: conf, Source: domain.SourceText,
			Items: []domain.MealItem{{Name: "Творог 5%", Grams: 200, Kcal: 242, ProteinG: 34, FatG: 10, CarbsG: 6, Source: domain.ItemSourceModel}}}
		m.SumTotals()
		return agent.ProcessResult{Proposed: m}, true, nil
	}}
	e.run()

	cases := []struct {
		said      string
		want      domain.Confidence
		confident bool
	}{
		{"творог 200 г high", domain.ConfidenceHigh, true},
		{"творог low", domain.ConfidenceLow, false},
		{"творог medium", domain.ConfidenceMedium, false},
		{"творог none", domain.ConfidenceMedium, false},
	}
	for i, c := range cases {
		v, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: c.said, ClientGroupID: "conf-" + string(rune('a'+i))})
		if err != nil {
			t.Fatal(err)
		}
		ready := e.waitStatus(user, v.ID, postgres.DraftReady)
		if ready.Entry == nil || ready.Entry.Confidence != c.want || ready.Confident != c.confident {
			t.Fatalf("%q: draft entry %+v confident=%v, want %s/%v", c.said, ready.Entry, ready.Confident, c.want, c.confident)
		}
		// Read back from the row, not from the worker's memory.
		var stored string
		var confident bool
		if err := e.conn.QueryRow(ctx, `SELECT entry->>'Confidence', confident FROM meal_drafts WHERE id = $1`, v.ID).Scan(&stored, &confident); err != nil {
			t.Fatal(err)
		}
		if domain.Confidence(stored) != c.want || confident != c.confident {
			t.Errorf("%q: stored %q confident=%v", c.said, stored, confident)
		}
		got, err := e.svc.ConfirmDraft(ctx, user, v.ID, ready.Version, time.Time{})
		if err != nil || len(got.Meals) != 1 {
			t.Fatalf("%q: confirm: %v", c.said, err)
		}
		var saved string
		if err := e.conn.QueryRow(ctx, `SELECT confidence FROM meal_entries WHERE id = $1`, got.Meals[0].ID).Scan(&saved); err != nil {
			t.Fatal(err)
		}
		if domain.Confidence(saved) != c.want || got.Meals[0].Confidence != c.want {
			t.Errorf("%q: saved meal confidence %q / %q, want %s", c.said, saved, got.Meals[0].Confidence, c.want)
		}
	}
}

// normalize keeps the agent's value and only fills a gap.
func TestNormalizeKeepsTheAgentsConfidence(t *testing.T) {
	s := &Service{}
	d := postgres.Draft{UserID: 7}
	for in, want := range map[domain.Confidence]domain.Confidence{
		domain.ConfidenceHigh: domain.ConfidenceHigh, domain.ConfidenceLow: domain.ConfidenceLow,
		"High": domain.ConfidenceHigh, "": domain.ConfidenceMedium, "sure": domain.ConfidenceMedium,
	} {
		if got := s.normalize(d, turnPlan{}, domain.MealEntry{Confidence: in}).Confidence; got != want {
			t.Errorf("%q: %q, want %q", in, got, want)
		}
	}
}
