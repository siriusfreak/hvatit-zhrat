package views

import (
	"math"
	"strings"
	"unicode"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// Receipt line fixes: the checks of the text correction (internal/agent/receiptfix.go applyReceiptFix),
// so a structured edit from the app is held to the same rules as «сельди — это индейка, 120 ккал».
const (
	MaxKcal100g  = 900.0
	MaxMacro100g = 105.0 // protein + fat + carbs per 100 g
)

// ReceiptFixError is a user-presentable reason a fix was refused.
type ReceiptFixError struct{ Msg, En string } // Msg in Russian (the bot's), En for the app's English

func (e *ReceiptFixError) Error() string { return e.Msg }

// Per100g are figures per 100 g of a product.
type Per100g struct {
	Kcal, ProteinG, FatG, CarbsG, FiberG float64
}

// ItemFix is a structured correction of one receipt line.
type ItemFix struct {
	Name    string   // "" keeps the name; otherwise a Russian name
	NotFood bool     // the line is not food: its figures are zeroed
	Per100g *Per100g // nil keeps the line's figures (they must be valid then)
}

// ValidNameRU accepts a product name a Russian-speaking user can read: some Cyrillic, no CJK.
func ValidNameRU(s string) bool {
	hasCyr := false
	for _, r := range s {
		switch {
		case unicode.In(r, unicode.Han, unicode.Hiragana, unicode.Katakana, unicode.Hangul):
			return false
		case unicode.Is(unicode.Cyrillic, r):
			hasCyr = true
		}
	}
	return hasCyr
}

// ApplyItemFix builds the corrected line, refusing what the text fix refuses: a name that is not
// Russian, kcal outside (0, 900], a negative figure, protein + fat + carbs above 105 g. The result is the
// user's own figures (domain.SourceUser), which outrank every later lookup.
func ApplyItemFix(before domain.ReceiptItem, fix ItemFix) (domain.ReceiptItem, error) {
	after := before
	after.EnrichSource = domain.SourceUser
	if name := strings.TrimSpace(fix.Name); name != "" {
		if !ValidNameRU(name) {
			return before, &ReceiptFixError{"Название нужно по-русски — например, «Индейка копчёная».", "The name has to be in Russian — for example, «Индейка копчёная» (smoked turkey)."}
		}
		if r := []rune(name); len(r) > 120 {
			name = string(r[:120])
		}
		after.Name = name
	}
	if fix.NotFood {
		after.NotFood = true
		after.Kcal100g, after.Protein100g, after.Fat100g, after.Carbs100g, after.Fiber100g = 0, 0, 0, 0, 0
		return after, nil
	}
	f := Per100g{Kcal: before.Kcal100g, ProteinG: before.Protein100g, FatG: before.Fat100g, CarbsG: before.Carbs100g, FiberG: before.Fiber100g}
	if fix.Per100g != nil {
		f = *fix.Per100g
	} else if before.NotFood || before.Kcal100g <= 0 {
		return before, &ReceiptFixError{"Укажите КБЖУ на 100 г — без цифр строку не поправить.", "Give calories and macros per 100 g — a line can't be fixed without numbers."}
	}
	for _, v := range []float64{f.Kcal, f.ProteinG, f.FatG, f.CarbsG, f.FiberG} {
		if math.IsNaN(v) || math.IsInf(v, 0) {
			return before, &ReceiptFixError{"Цифры КБЖУ не похожи на числа.", "The calories and macros don't look like numbers."}
		}
	}
	switch {
	case f.Kcal <= 0 || f.Kcal > MaxKcal100g:
		return before, &ReceiptFixError{"Калорийность на 100 г — больше 0 и не выше 900 ккал.", "Calories per 100 g are above 0 and at most 900 kcal."}
	case f.ProteinG < 0 || f.FatG < 0 || f.CarbsG < 0 || f.FiberG < 0:
		return before, &ReceiptFixError{"Белки, жиры, углеводы и клетчатка не бывают отрицательными.", "Protein, fat, carbs and fiber can't be negative."}
	case f.ProteinG+f.FatG+f.CarbsG > MaxMacro100g:
		return before, &ReceiptFixError{"Белков, жиров и углеводов вместе не бывает больше 100 г на 100 г продукта.", "Protein, fat and carbs together can't exceed 100 g per 100 g of product."}
	}
	round := func(x float64) float64 { return math.Round(x*10) / 10 }
	after.NotFood = false
	after.Kcal100g = math.Round(f.Kcal)
	after.Protein100g, after.Fat100g, after.Carbs100g, after.Fiber100g = round(f.ProteinG), round(f.FatG), round(f.CarbsG), round(f.FiberG)
	return after, nil
}

// Purchase is one receipt line as the recipe sees it.
type Purchase struct {
	Name    string
	NotFood bool
}

// Recipe context limits (the bot's recipePurchaseDays and recipePurchaseMax): a week of receipts is
// roughly what is in the kitchen now.
const (
	RecipePurchaseDays = 7
	RecipePurchaseMax  = 20
)

// RecentPurchaseNames lists the edible names of recent receipt lines (newest first), de-duplicated
// case-insensitively, at most max — the kitchen's likely contents (the bot's recentPurchaseNames).
func RecentPurchaseNames(lines []Purchase, max int) []string {
	seen := make(map[string]struct{}, len(lines))
	out := make([]string, 0, max)
	for _, l := range lines {
		if l.NotFood {
			continue
		}
		n := strings.TrimSpace(l.Name)
		if n == "" {
			continue
		}
		key := strings.ToLower(n)
		if _, dup := seen[key]; dup {
			continue
		}
		seen[key] = struct{}{}
		out = append(out, n)
		if len(out) == max {
			break
		}
	}
	return out
}
