package bot

import (
	"strings"
	"testing"

	"github.com/siriusfreak/hvatit-zhrat/internal/progress"
)

// A chart is asked for by button, by a bare word, or in a phrase that names
// the period — and nothing else that merely starts with the same letters.
func TestProgressRouting(t *testing.T) {
	for _, text := range []string{"📈 Графики", "графики", "Прогресс", "статистика"} {
		if cmd, ok := buttonToCommand(text); !ok || cmd != "/progress" {
			t.Errorf("buttonToCommand(%q) = %q, %v; want /progress", text, cmd, ok)
		}
	}
	for text, want := range map[string]string{
		"график за месяц":                  "/progress 1m",
		"Графики за 2 недели":              "/progress 2w",
		"прогресс за последние 3 месяца":   "/progress 3m",
		"статистика за год!":               "/progress 1y",
		"график полгода":                   "/progress 6m",
		"сколько я сбросил за месяц?":      "/progress 1m",
		"Сколько кг я скинула за 2 недели": "/progress 2w",
		"насколько я похудел за полгода":   "/progress 6m",
		"сколько сбросил":                  "/progress 1y",
	} {
		if got, ok := progressCommand(text); !ok || got != want {
			t.Errorf("progressCommand(%q) = %q, %v; want %q", text, got, ok, want)
		}
	}
	for _, text := range []string{"график", "графики работы", "прогрессивный налог за год", "съел график", "график за вчера",
		"сколько я сбросил бы, если не есть хлеб", "сколько калорий в яблоке"} {
		if got, ok := progressCommand(text); ok {
			t.Errorf("progressCommand(%q) = %q, want no match", text, got)
		}
	}
}

// Every period is one tap away, exactly one is marked as shown, and each
// button's data leads back to its period.
func TestProgressKeyboard(t *testing.T) {
	kb := progressKeyboard(progress.TwoMonths)
	n, marked := 0, 0
	for _, row := range kb.InlineKeyboard {
		if len(row) > 3 {
			t.Errorf("row of %d buttons: labels get cut on a phone", len(row))
		}
		for _, b := range row {
			n++
			p, ok := progress.ParsePeriod(strings.TrimPrefix(b.CallbackData, "progress:"))
			if !ok || !strings.HasPrefix(b.CallbackData, "progress:") {
				t.Errorf("button %q: callback %q does not name a period", b.Text, b.CallbackData)
			}
			if strings.HasPrefix(b.Text, "✓") {
				marked++
				if p != progress.TwoMonths {
					t.Errorf("marked %q, want the two-month button", b.Text)
				}
			}
		}
	}
	if n != len(progress.Periods) || marked != 1 {
		t.Errorf("%d buttons with %d marked; want %d and 1", n, marked, len(progress.Periods))
	}
}
