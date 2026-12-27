package agent

import (
	"strings"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// The yes/no probe decides whether the bot closes the user's photo window on
// its own, so anything that isn't a clear yes must read as no.
func TestParseYesNo(t *testing.T) {
	yes := []string{"ДА", "да", " Да. ", "ДА, это кассовый чек", "Yes", "yes, a receipt"}
	no := []string{
		"НЕТ", "Нет.", "Нет, это тарелка с едой", "нет — это упаковка",
		"На фото еда", "", "Это этикетка продукта",
		"Нет, хотя выглядит как чек", // an explicit no wins over the word "чек"
	}
	for _, s := range yes {
		if !parseYesNo(s) {
			t.Errorf("parseYesNo(%q) = false, want true", s)
		}
	}
	for _, s := range no {
		if parseYesNo(s) {
			t.Errorf("parseYesNo(%q) = true, want false", s)
		}
	}
}

// A receipt carries its own printed date, in local wall-clock time with no
// zone. Old dates are legitimate (the user files last week's receipt);
// nonsense from the model's training prior is not.
func TestParseReceiptTime(t *testing.T) {
	msk := time.FixedZone("MSK", 3*60*60)
	now := time.Date(2026, 9, 19, 12, 0, 0, 0, msk)

	tests := []struct {
		name string
		in   string
		want time.Time
	}{
		{"russian day-first with time", "18.09.2026 19:42", time.Date(2026, 9, 18, 19, 42, 0, 0, msk)},
		{"iso date and time", "2026-09-18 19:42", time.Date(2026, 9, 18, 19, 42, 0, 0, msk)},
		{"iso date only", "2026-09-01", time.Date(2026, 9, 1, 0, 0, 0, 0, msk)},
		{"rfc3339 keeps its own offset", "2026-09-18T19:42:00+03:00", time.Date(2026, 9, 18, 19, 42, 0, 0, msk)},
		{"a month old is fine", "20.08.2026", time.Date(2026, 8, 20, 0, 0, 0, 0, msk)},
		{"empty falls back to now", "", now},
		{"junk falls back to now", "позавчера вечером", now},
		{"far future is the model dreaming", "18.09.2031 19:42", now},
		{"ancient is the model dreaming", "18.09.2019 19:42", now},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			got := parseReceiptTime(tc.in, msk, now)
			if !got.Equal(tc.want) {
				t.Fatalf("parseReceiptTime(%q) = %s, want %s", tc.in, got, tc.want)
			}
		})
	}
}

// The card header has to stay a header: models hand over the whole
// letterhead, address and legal entity included.
func TestShortStore(t *testing.T) {
	cases := map[string]string{
		"Rewe Markt, Erika Mustermann oHG, Musterstraße 1, 12345 Musterstadt": "Rewe Markt",
		"  Пятёрочка  ":         "Пятёрочка",
		"REWE":                  "REWE",
		"Магазин\nул. Ленина 5": "Магазин",
		"":                      "",
	}
	for in, want := range cases {
		if got := shortStore(in); got != want {
			t.Errorf("shortStore(%q) = %q, want %q", in, got, want)
		}
	}
	if got := shortStore(strings.Repeat("длинное", 20)); len([]rune(got)) > 48 {
		t.Errorf("shortStore did not cap a very long name: %d runes", len([]rune(got)))
	}
}

// The unsaved draft has to reach the model explicitly: left to session
// memory, "от медальонов тоже половину" was read as an edit of a saved meal
// that did not exist, and the draft was lost.
func TestBuildUserContentCarriesTheDraft(t *testing.T) {
	now := time.Date(2026, 9, 29, 19, 43, 0, 0, time.UTC)
	draft := &domain.MealEntry{
		Description: "Суп и шницель",
		Items: []domain.MealItem{
			{Name: "Грибной крем-суп", Grams: 150, Kcal: 105},
			{Name: "Шницель", Grams: 120, Kcal: 300},
		},
		WaterML: 500,
	}
	draft.SumTotals()

	text := buildUserContent(ProcessInput{Caption: "от медальонов тоже половину", Now: now, Timezone: "Europe/Berlin", Draft: draft, DraftSplitDays: 3}, "").Parts[0].Text
	for _, want := range []string{
		"НЕСОХРАНЁННЫЙ ЧЕРНОВИК",
		"Грибной крем-суп", "Шницель",
		"propose_meal_entry",
		"split_days: 3",
		"water_ml: 500",
		"от медальонов тоже половину",
	} {
		if !strings.Contains(text, want) {
			t.Errorf("missing %q in the user turn:\n%s", want, text)
		}
	}

	// In edit mode the draft is irrelevant — the user is changing a saved meal.
	editing := []*domain.MealEntry{{ID: 5, Description: "Завтрак"}}
	edit := buildUserContent(ProcessInput{Caption: "убери сыр", Editing: editing, Now: now, Timezone: "Europe/Berlin", Draft: draft}, "").Parts[0].Text
	if strings.Contains(edit, "ЧЕРНОВИК") {
		t.Errorf("the draft leaked into an edit turn:\n%s", edit)
	}

	// No draft, no block.
	plain := buildUserContent(ProcessInput{Caption: "съел яблоко", Now: now, Timezone: "Europe/Berlin"}, "").Parts[0].Text
	if strings.Contains(plain, "ЧЕРНОВИК") {
		t.Errorf("a draft block appeared without a draft:\n%s", plain)
	}

	// What the user replied to is passed along.
	reply := buildUserContent(ProcessInput{Caption: "а если 5 км?", Now: now, Timezone: "Europe/Berlin", ReplyContext: "Банк: сегодня −440"}, "").Parts[0].Text
	if !strings.Contains(reply, "Банк: сегодня −440") || !strings.Contains(reply, "ответил (reply)") {
		t.Errorf("reply context missing:\n%s", reply)
	}
}
