package agent

import (
	"testing"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/web/tavily"
)

// Open Food Facts answers every query with something, so the guard is what
// stands between a receipt line and confidently wrong nutrition data.
func TestSharesWord(t *testing.T) {
	yes := [][2]string{
		{"VOLLKORNTOAST", "Vollkorntoast Weizen"},
		{"Молоко ПРОСТОКВАШИНО 3,2%", "Простоквашино молоко 3,2%"},
		{"RISPENTOMATE", "Rispentomaten 500g"},
		{"Хлеб ЦЕЛЬНОЗЕРНОВОЙ Хар.400г", "Хлеб цельнозерновой"},
	}
	for _, c := range yes {
		if !sharesWord(c[0], c[1]) {
			t.Errorf("sharesWord(%q, %q) = false, want true", c[0], c[1])
		}
	}
	no := [][2]string{
		{"DRESD.CHRISTST.", "Coca-Cola Zero"},      // abbreviation vs unrelated hit
		{"EDELMARZP.O.ROS.", "Orangensaft"},        // ditto
		{"PFAND 0,25 EURO", "Apfelsaft naturtrüb"}, // deposit line
		{"Сыр", "Сырок глазированный"},             // too short a word to trust
		{"OBSTSALAT EXOTIC", ""},                   // nothing found
	}
	for _, c := range no {
		if sharesWord(c[0], c[1]) {
			t.Errorf("sharesWord(%q, %q) = true, want false", c[0], c[1])
		}
	}
}

// Models wrap JSON in prose and markdown fences however firmly they are told
// not to; the parser has to cope rather than drop the whole enrichment.
func TestJSONArray(t *testing.T) {
	cases := map[string]string{
		`[{"kcal":1}]`:                 `[{"kcal":1}]`,
		"```json\n[{\"kcal\":2}]\n```": `[{"kcal":2}]`,
		"Вот значения:\n[{\"kcal\":3}]\nГотово.": `[{"kcal":3}]`,
		"no array here": "",
		"](":            "",
	}
	for in, want := range cases {
		if got := jsonArray(in); got != want {
			t.Errorf("jsonArray(%q) = %q, want %q", in, got, want)
		}
	}
}

// Half-filled Open Food Facts records are common — a bread with calories but
// no protein or fat. Taking those would put confident nonsense in the diary,
// so they must lose to a textbook estimate.
func TestMacrosConsistent(t *testing.T) {
	ok := []struct{ kcal, p, f, c float64 }{
		{265, 9, 3.5, 45},   // a properly filled bread record
		{40, 0.7, 0.2, 8.4}, // orange juice
		{18, 0.9, 0.2, 3.9}, // tomatoes
		{890, 0, 99, 0},     // oil: no protein or carbs, and that is correct
	}
	for _, c := range ok {
		if !macrosConsistent(c.kcal, c.p, c.f, c.c) {
			t.Errorf("macrosConsistent(%v) = false, want true", c)
		}
	}
	bad := []struct{ kcal, p, f, c float64 }{
		{268, 0, 0, 45}, // the real Vollkorntoast record: no protein, no fat
		{300, 0, 0, 0},  // energy only
		{0, 5, 5, 5},    // no energy
		{500, 1, 1, 1},  // macros nowhere near the stated energy
	}
	for _, c := range bad {
		if macrosConsistent(c.kcal, c.p, c.f, c.c) {
			t.Errorf("macrosConsistent(%v) = true, want false", c)
		}
	}
}

// A branded line must not be filled from another maker's product: a
// Philadelphia cream cheese "matched" to a store-brand one is the "close
// enough" this pipeline exists to stop doing.
func TestBrandCompatible(t *testing.T) {
	cases := []struct {
		want, store, gotBrand, gotName string
		ok                             bool
	}{
		{"Philadelphia", "Kaufland", "Philadelphia", "Philadelphia Balance", true},
		{"Ehrmann", "Kaufland", "", "Ehrmann mousse stracciatella", true}, // brand only in the name
		{"Ehrmann", "Kaufland", "Ehrmann", "Almighurt Mousse - Zitrone", true},
		{"K-Classic", "Kaufland", "Kaufland", "Vollkorntoast", true}, // the chain's own label
		{"K-Classic", "Kaufland", "K-Classic", "Emmentaler", true},
		{"", "Kaufland", "Gut & Günstig", "Möhren", true}, // unbranded line: any carrot
		{"Philadelphia", "Kaufland", "Milbona", "Frischkäse", false},
		{"Bergader", "Kaufland", "Gut Bio", "Bergbauern Käse (Nussig)", false},
		{"Ehrmann", "REWE", "", "Joghurt Vanille", false},
	}
	for _, c := range cases {
		if got := brandCompatible(c.want, c.store, c.gotBrand, c.gotName); got != c.ok {
			t.Errorf("brandCompatible(%q, %q, %q, %q) = %v, want %v",
				c.want, c.store, c.gotBrand, c.gotName, got, c.ok)
		}
	}
}

// Figures from the web count only if the page they are attributed to is one
// the model was actually shown — citing an unseen page means the numbers are
// invented too.
func TestCitedFrom(t *testing.T) {
	results := []tavily.Result{{URL: "https://fddb.info/a"}, {URL: "https://kaloriendb.de/b"}}
	if !citedFrom("https://fddb.info/a", results) || !citedFrom(" https://kaloriendb.de/b ", results) {
		t.Error("a URL from the results must be accepted")
	}
	for _, u := range []string{"", "https://fddb.info/other", "https://example.com"} {
		if citedFrom(u, results) {
			t.Errorf("citedFrom(%q) accepted a page the model never saw", u)
		}
	}
}

func TestNutritionWords(t *testing.T) {
	if got := nutritionWords("VOLLKORNTOAST"); got != "Nährwerte pro 100g" {
		t.Errorf("German receipt → %q", got)
	}
	if got := nutritionWords("ХЛЕБ ЦЕЛЬНОЗЕРН."); got != "КБЖУ на 100 г" {
		t.Errorf("Russian receipt → %q", got)
	}
}

// The plausibility window is the guard against "found the wrong product", and
// every case here is one that happened on a real Kaufland receipt.
func TestPlausible(t *testing.T) {
	branded := decodedItem{Brand: "Ehrmann", nutrGuess: nutrGuess{Kcal: 80}}
	generic := decodedItem{nutrGuess: nutrGuess{Kcal: 41}} // carrots

	// A protein pudding matched to a 381 kcal snack is a different product.
	if branded.plausible(381, false) {
		t.Error("381 kcal for a pudding anchored at 80 must be rejected")
	}
	// A real branded product may differ a lot from the textbook — the
	// Almighurt Mousse is 124 against a guessed 230.
	if !(decodedItem{Brand: "Ehrmann", nutrGuess: nutrGuess{Kcal: 230}}).plausible(124, false) {
		t.Error("a branded product half the textbook value is still plausible")
	}
	// An unbranded database hit is held close: carrot salad is not carrots.
	if generic.plausible(65, false) {
		t.Error("65 kcal 'Möhren' from a full-text hit should lose to the textbook 41")
	}
	if !generic.plausible(45, false) {
		t.Error("a carrot at 45 is a carrot")
	}
	// A web value was checked for meaning by the extractor, and the anchor
	// can be the one that is wrong: Butterschinken at a guessed 200 against
	// the product page's 120.
	ham := decodedItem{nutrGuess: nutrGuess{Kcal: 200}}
	if !ham.plausible(120, true) {
		t.Error("a checked web value must survive a bad textbook anchor")
	}
	if ham.plausible(120, false) {
		t.Error("the same value from an unchecked generic hit is held to the tight window")
	}
	// No anchor, nothing to judge by.
	if !(decodedItem{}).plausible(500, false) {
		t.Error("without an anchor the value cannot be judged implausible")
	}
}

// Pages often print the energy and skip a macro. The energy is real and is
// what the diary sums, so it is kept and the split completed — two Rhön
// spritzer pages were thrown away whole for lack of a carbohydrate line.
func TestCompleteMacros(t *testing.T) {
	juice := nutrGuess{Kcal: 48, Protein: 0.2, Fat: 0.1, Carbs: 11.5}

	// A textbook profile is scaled to the printed energy.
	p, f, c, ok := completeMacros(19, 0, 0.5, 0, juice)
	if !ok {
		t.Fatal("a printed energy with a textbook profile must be completed")
	}
	if !macrosConsistent(19, p, f, c) {
		t.Errorf("the completed split %v/%v/%v must add up to 19 kcal", p, f, c)
	}
	if c < 4 || c > 5 {
		t.Errorf("carbs %.1f — a 19 kcal spritzer is ~4.5 g sugar", c)
	}

	// No profile: a drink (no protein, no fat) is all sugar.
	if p, f, c, ok := completeMacros(18, 0, 0, 0, nutrGuess{}); !ok || p != 0 || f != 0 || c != 4.5 {
		t.Errorf("drink without a profile → %v/%v/%v ok=%v, want 0/0/4.5", p, f, c, ok)
	}
	// "< 0,5 g" of fat printed is still "nothing but energy".
	if _, _, c, ok := completeMacros(19, 0, 0.5, 0, nutrGuess{}); !ok || c != 4.8 {
		t.Errorf("spritzer with '<0.5 g fat' → c=%v ok=%v, want 4.8", c, ok)
	}
	// No profile and not a drink: refuse rather than invent. A bread page
	// with carbs but no protein line is half-filled, not sugar water.
	if _, _, _, ok := completeMacros(268, 0, 0, 45, nutrGuess{}); ok {
		t.Error("bread with only carbs printed must not be turned into a sugar drink")
	}
	if _, _, _, ok := completeMacros(300, 12, 8, 0, nutrGuess{}); ok {
		t.Error("a food with protein and fat printed but no profile must not be guessed")
	}
}

// Values from a cited page are held only to a sanity bound: the anchor is
// a guess, and for specific products it is the one that is wrong.
func TestWebValuesSurviveABadAnchor(t *testing.T) {
	teriyaki := decodedItem{nutrGuess: nutrGuess{Kcal: 80}} // the guess
	if !teriyaki.plausible(208, true) {
		t.Error("Kikkoman Teriyaki BBQ with honey is 208 on its own page; a guess of 80 must not veto it")
	}
	spritzer := decodedItem{Brand: "Rhön", nutrGuess: nutrGuess{Kcal: 55}}
	if !spritzer.plausible(19, true) {
		t.Error("a light spritzer at 19 must survive a juice-shaped guess of 55")
	}
	// Absurd mismatches are still caught.
	pudding := decodedItem{Brand: "Ehrmann", nutrGuess: nutrGuess{Kcal: 80}}
	if pudding.plausible(381, true) {
		t.Error("381 for a pudding is a different product even from a web page")
	}
}

// How a line was sold is evidence about what it is: "TRAUBE HELL KERN —
// 1,154 кг" is loose grapes, and became grape juice when the decode never
// saw the weight.
func TestSoldAs(t *testing.T) {
	cases := []struct {
		it   domain.ReceiptItem
		want string
	}{
		{domain.ReceiptItem{Quantity: 1.154, Unit: "кг"}, "1,154 кг, на вес"},
		{domain.ReceiptItem{Quantity: 0.506, Unit: "kg"}, "0,506 кг, на вес"},
		{domain.ReceiptItem{Quantity: 2, Unit: "шт"}, "2 шт"},
		{domain.ReceiptItem{Quantity: 0, Unit: "шт"}, ""},
		{domain.ReceiptItem{Quantity: 1}, ""},
	}
	for _, c := range cases {
		if got := soldAs(c.it); got != c.want {
			t.Errorf("soldAs(%+v) = %q, want %q", c.it, got, c.want)
		}
	}
}

func TestReceiptCountry(t *testing.T) {
	de := []domain.ReceiptItem{{RawName: "VOLLKORNTOAST"}, {RawName: "Möhren"}}
	ru := []domain.ReceiptItem{{RawName: "ХЛЕБ ЦЕЛЬНОЗЕРН."}}
	if receiptCountry(de) != "en:germany" || receiptCountry(ru) != "en:russia" {
		t.Errorf("de=%q ru=%q", receiptCountry(de), receiptCountry(ru))
	}
}

func TestRecipePage(t *testing.T) {
	for _, u := range []string{
		"https://kochbar.de/rezept/404682/Erdbeermilch.html", // the one that slipped through
		"https://www.chefkoch.de/rezepte/123/x.html",
		"https://www.allrecipes.com/recipe/1/x/",
	} {
		if !recipePage(u) {
			t.Errorf("recipePage(%q) = false", u)
		}
	}
	for _, u := range []string{
		"https://fddb.mobi/de/diverse_powerade_wild_cherry.html",
		"https://world.openfoodfacts.org/product/123",
		"https://www.rhoensprudel.de/produkte/leicht-fruchtig/apfel-limette",
	} {
		if recipePage(u) {
			t.Errorf("recipePage(%q) = true — a product page", u)
		}
	}
}
