package views

import (
	"testing"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

var herring = domain.ReceiptItem{
	ReceiptID: 7, LineNo: 3, RawName: "СЕЛЬДЬ Ф/ПРЕСЕРВ 250Г", Name: "Сельдь в масле",
	Kcal100g: 250, Protein100g: 17, Fat100g: 20, Carbs100g: 0, EnrichSource: "model",
}

// The rules of the text fix (agent.applyReceiptFix) hold for the structured edit too.
func TestApplyItemFix(t *testing.T) {
	after, err := ApplyItemFix(herring, ItemFix{Name: "Индейка копчёная", Per100g: &Per100g{Kcal: 120.4, ProteinG: 22.04, FatG: 3.36, CarbsG: 0.5, FiberG: 0}})
	if err != nil {
		t.Fatal(err)
	}
	if after.Name != "Индейка копчёная" || after.Kcal100g != 120 || after.Protein100g != 22 || after.Fat100g != 3.4 ||
		after.Carbs100g != 0.5 || after.EnrichSource != domain.SourceUser || after.RawName != herring.RawName || after.NotFood {
		t.Errorf("after %+v", after)
	}

	// "Not food" zeroes the figures and needs none.
	bag, err := ApplyItemFix(herring, ItemFix{NotFood: true})
	if err != nil || !bag.NotFood || bag.Kcal100g != 0 || bag.Protein100g != 0 || bag.Name != herring.Name {
		t.Errorf("not food: %+v %v", bag, err)
	}

	// A rename alone keeps the line's figures — now as the user's own.
	renamed, err := ApplyItemFix(herring, ItemFix{Name: "Сельдь атлантическая"})
	if err != nil || renamed.Kcal100g != 250 || renamed.EnrichSource != domain.SourceUser {
		t.Errorf("rename: %+v %v", renamed, err)
	}

	refused := []ItemFix{
		{Name: "Smoked turkey"}, // no Cyrillic
		{Name: "火鸡"},
		{Per100g: &Per100g{Kcal: 0}},
		{Per100g: &Per100g{Kcal: 950}},
		{Per100g: &Per100g{Kcal: 300, ProteinG: -1}},
		{Per100g: &Per100g{Kcal: 400, ProteinG: 50, FatG: 40, CarbsG: 20}}, // 110 g of macros in 100 g
	}
	for _, f := range refused {
		if got, err := ApplyItemFix(herring, f); err == nil {
			t.Errorf("%+v accepted: %+v", f, got)
		} else if got != herring {
			t.Errorf("a refused fix must return the line untouched")
		}
	}
	// Without figures to keep, a food line needs them.
	unknown := herring
	unknown.Kcal100g, unknown.EnrichSource = 0, ""
	if _, err := ApplyItemFix(unknown, ItemFix{Name: "Сельдь"}); err == nil {
		t.Error("a line without figures cannot be confirmed by a rename")
	}
	if !ValidNameRU("Молоко 3,2% Простоквашино") || ValidNameRU("Milch") || ValidNameRU("Молоко 牛奶") {
		t.Error("ValidNameRU")
	}
}

func TestRecentPurchaseNames(t *testing.T) {
	got := RecentPurchaseNames([]Purchase{
		{Name: "Хлеб"}, {Name: "Пакет", NotFood: true}, {Name: "хлеб"}, {Name: " "}, {Name: "Молоко"}, {Name: "Сыр"},
	}, 2)
	if len(got) != 2 || got[0] != "Хлеб" || got[1] != "Молоко" {
		t.Errorf("names %v", got)
	}
}
