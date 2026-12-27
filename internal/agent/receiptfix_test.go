package agent

import (
	"cmp"
	"context"
	"fmt"
	"log/slog"
	"os"
	"strings"
	"testing"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/llm/claude"
	"github.com/siriusfreak/hvatit-zhrat/internal/llm/nebiusvision"
)

func herring() domain.ReceiptItem {
	return domain.ReceiptItem{LineNo: 1, RawName: "RAEUCHERHERING", Name: "Копчёные сельди",
		Kcal100g: 250, Protein100g: 20, Fat100g: 15, EnrichSource: "model"}
}

// What the model proposes becomes the user's word only if it is sane.
func TestApplyReceiptFix(t *testing.T) {
	after, ok := applyReceiptFix(herring(), receiptFixLine{Line: 1, Name: "Индейка копчёная", Kcal: 120, Protein: 22.04, Fat: 3.5, Carbs: 0.5})
	if !ok || after.Name != "Индейка копчёная" || after.Kcal100g != 120 || after.Protein100g != 22 ||
		after.EnrichSource != domain.SourceUser || after.NotFood {
		t.Errorf("turkey fix: %+v %v", after, ok)
	}
	if after, ok := applyReceiptFix(herring(), receiptFixLine{Line: 1, NotFood: true}); !ok || !after.NotFood || after.Kcal100g != 0 {
		t.Errorf("not food: %+v %v", after, ok)
	}
	// Keeping the name is allowed; the figures still have to be there.
	if after, ok := applyReceiptFix(herring(), receiptFixLine{Line: 1, Kcal: 200, Protein: 20, Fat: 13}); !ok || after.Name != "Копчёные сельди" {
		t.Errorf("figures only: %+v %v", after, ok)
	}
	for name, f := range map[string]receiptFixLine{
		"no kcal":         {Line: 1, Name: "Индейка"},
		"absurd kcal":     {Line: 1, Kcal: 1200, Fat: 100},
		"macros over 100": {Line: 1, Kcal: 400, Protein: 60, Fat: 30, Carbs: 40},
		"negative":        {Line: 1, Kcal: 100, Protein: -1},
		"chinese name":    {Line: 1, Name: "火鸡", Kcal: 120, Protein: 22},
	} {
		if after, ok := applyReceiptFix(herring(), f); ok {
			t.Errorf("%s accepted: %+v", name, after)
		}
	}
}

// Live: the user's own sentence against the real fast model, read-only.
// FOODBOT_LIVE=1 with ANTHROPIC_API_KEY (+ CLAUDE_FAST_MODEL / CLAUDE_EFFORT)
// for Claude, or NEBIUS_API_KEY / NEBIUS_BASE_URL / NEBIUS_FAST_MODEL for
// Token Factory — the same rule the bot uses.
func TestReceiptFixPromptLive(t *testing.T) {
	if os.Getenv("FOODBOT_LIVE") == "" {
		t.Skip("FOODBOT_LIVE is not set")
	}
	logger := slog.New(slog.NewTextHandler(os.Stderr, &slog.HandlerOptions{Level: slog.LevelWarn}))
	n := &Nutritionist{}
	if key := strings.TrimSpace(os.Getenv("ANTHROPIC_API_KEY")); key != "" {
		n.SetFastModel(claude.New(key, cmp.Or(os.Getenv("CLAUDE_FAST_MODEL"), "claude-haiku-5-5"),
			cmp.Or(os.Getenv("CLAUDE_EFFORT"), "low"), logger))
	} else {
		n.SetFastModel(nebiusvision.New(os.Getenv("NEBIUS_API_KEY"), os.Getenv("NEBIUS_FAST_MODEL"),
			os.Getenv("NEBIUS_BASE_URL"), logger))
	}
	lines := `Чек 41 — 09.10.2026, REWE:
1 | RAEUCHERHERING | Копчёные сельди | 250 ккал, Б 20.0, Ж 15.0, У 0.0 на 100 г
2 | RAEUCHERHERING | Копчёные сельди | 250 ккал, Б 20.0, Ж 15.0, У 0.0 на 100 г
3 | KART.GRATIN | Картофельная запеканка | 121 ккал, Б 4.0, Ж 6.4, У 11.0 на 100 г
4 | BLAUBEER PUDD | Черничный пудинг | 96 ккал, Б 0.2, Ж 0.2, У 22.7 на 100 г
5 | TRAGETASCHE | Пакет | не еда

Чек 40 — 09.10.2026, REWE:
1 | SERRANO | Хамон | 250 ккал, Б 30.0, Ж 14.0, У 0.0 на 100 г
2 | BROT | Хлеб | 250 ккал, Б 8.0, Ж 1.5, У 48.0 на 100 г

Чек 37 — 05.10.2026, REWE:
1 | RAEUCHERHERING | Копчёные сельди | 250 ккал, Б 20.0, Ж 15.0, У 0.0 на 100 г

Сообщение пользователя:
`
	for msg, check := range map[string]func([]receiptFixAnswer) error{
		"09.10 были не копчёные сельди, а копчёная индейка 120 ккал на 100 грамм": func(a []receiptFixAnswer) error {
			if len(a) == 0 || a[0].Intent != "fix" || len(a[0].Fixes) != 2 {
				return fmt.Errorf("want both 09.10 herring lines fixed and the 05.10 one left alone: %+v", a)
			}
			for _, f := range a[0].Fixes {
				if f.Receipt != 41 || (f.Line != 1 && f.Line != 2) || f.Kcal != 120 || !strings.Contains(strings.ToLower(f.Name), "индейк") {
					return fmt.Errorf("bad fix %+v", f)
				}
				if _, ok := applyReceiptFix(herring(), f); !ok {
					return fmt.Errorf("fix rejected by the checks: %+v", f)
				}
			}
			return nil
		},
		"съел половину пудинга": func(a []receiptFixAnswer) error {
			if len(a) == 0 || a[0].Intent != "other" {
				return fmt.Errorf("a meal is not a correction: %+v", a)
			}
			return nil
		},
	} {
		var answer []receiptFixAnswer
		if err := n.completeJSON(context.Background(), receiptFixInstruction, lines+msg, &answer); err != nil {
			t.Fatalf("%q: %v", msg, err)
		}
		t.Logf("%q → %+v", msg, answer)
		if err := check(answer); err != nil {
			t.Errorf("%q: %v", msg, err)
		}
	}
}
