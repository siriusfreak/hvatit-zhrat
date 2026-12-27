package bot

import (
	"strings"
	"testing"

	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// Two identical lines fixed the same way read as one change, and the whole
// receipt follows with the user's mark.
func TestFormatReceiptFixHTML(t *testing.T) {
	before := domain.ReceiptItem{Name: "Копчёные сельди"}
	after := domain.ReceiptItem{Name: "Индейка", Kcal100g: 120, Protein100g: 20, Fat100g: 4, Carbs100g: 1, EnrichSource: domain.SourceUser}
	html := formatReceiptFixHTML(agent.ReceiptFixResult{
		Changes: []agent.ReceiptFixChange{{Before: before, After: after}, {Before: before, After: after}},
		Items:   []domain.ReceiptItem{after, after},
	})
	for _, want := range []string{"Копчёные сельди (2 строки) → <b>Индейка</b>: 120 ккал", "✍️", "ответь на это сообщение"} {
		if !strings.Contains(html, want) {
			t.Errorf("lacks %q:\n%s", want, html)
		}
	}
	if !strings.Contains(formatReceiptFixHTML(agent.ReceiptFixResult{}), "Не понял") {
		t.Error("an empty fix must ask for a clearer correction")
	}
}

func TestEnrichedOfRe(t *testing.T) {
	m := enrichedOfRe.FindStringSubmatch("🔎 КБЖУ по реальным товарам: 4 из 6 🗂 база продуктов 2")
	if m == nil || m[1] != "6" {
		t.Errorf("got %v", m)
	}
}
