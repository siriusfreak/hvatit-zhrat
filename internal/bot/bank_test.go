package bot

import (
	"strings"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

func day(t *testing.T, s string) time.Time {
	t.Helper()
	d, err := time.Parse("2006-01-02", s)
	if err != nil {
		t.Fatalf("bad date %q: %v", s, err)
	}
	return d
}

// The bank exists to answer one question — "what is my target today and on
// the days after it, while a carryover is still being worked off".
func TestFormatBankHTML(t *testing.T) {
	now := time.Date(2026, 9, 22, 13, 0, 0, 0, time.UTC) // Tuesday

	t.Run("a surplus spread over three days", func(t *testing.T) {
		adj := []postgres.DayAdjustment{
			{Day: day(t, "2026-09-22"), DeltaKcal: -440, Entries: 1},
			{Day: day(t, "2026-09-23"), DeltaKcal: -440, Entries: 1},
			{Day: day(t, "2026-09-24"), DeltaKcal: -440, Entries: 1},
		}
		got := formatBankHTML(adj, 2020, 1240, now, carryPlan{}, 80)
		for _, want := range []string{
			"сегодня", "завтра", "послезавтра",
			"−440",  // the correction, with a real minus sign
			"1580",  // 2020 − 440, the effective target
			"−1320", // the whole bank
			"3 дня",
			"осталось <b>340 ккал</b>", // 1580 − 1240
		} {
			if !strings.Contains(got, want) {
				t.Errorf("missing %q in:\n%s", want, got)
			}
		}
	})

	t.Run("a banked deficit raises the targets", func(t *testing.T) {
		adj := []postgres.DayAdjustment{
			{Day: day(t, "2026-09-22"), DeltaKcal: 250, Entries: 1},
			{Day: day(t, "2026-09-23"), DeltaKcal: 250, Entries: 1},
		}
		got := formatBankHTML(adj, 2020, 0, now, carryPlan{}, 80)
		for _, want := range []string{"+250", "2270", "+500", "добавится", "2 дня"} {
			if !strings.Contains(got, want) {
				t.Errorf("missing %q in:\n%s", want, got)
			}
		}
	})

	t.Run("today is listed even when only later days are adjusted", func(t *testing.T) {
		adj := []postgres.DayAdjustment{{Day: day(t, "2026-09-24"), DeltaKcal: -300, Entries: 1}}
		got := formatBankHTML(adj, 2000, 500, now, carryPlan{}, 80)
		if !strings.Contains(got, "сегодня") {
			t.Errorf("today is missing from the schedule:\n%s", got)
		}
		if !strings.Contains(got, "осталось <b>1500 ккал</b>") {
			t.Errorf("today should be unadjusted (2000 − 500):\n%s", got)
		}
	})

	t.Run("empty bank", func(t *testing.T) {
		got := formatBankHTML(nil, 2020, 300, now, carryPlan{}, 80)
		if !strings.Contains(got, "Пусто") || !strings.Contains(got, "2020 ккал") {
			t.Errorf("want an explicit empty state with the plain target:\n%s", got)
		}
		if strings.Contains(got, "<table") {
			t.Errorf("no table should be drawn for an empty bank:\n%s", got)
		}
	})

	t.Run("an unapplied carryover is surfaced", func(t *testing.T) {
		got := formatBankHTML(nil, 2020, 2400, now, carryPlan{amount: 380}, 80)
		if !strings.Contains(got, "ещё не разнесён") || !strings.Contains(got, "380") {
			t.Errorf("pending carryover not shown:\n%s", got)
		}
		if !strings.Contains(got, "перебор <b>380 ккал</b>") {
			t.Errorf("a surplus must not be called a deficit:\n%s", got)
		}
	})

	t.Run("today over the adjusted target reads as overshoot", func(t *testing.T) {
		adj := []postgres.DayAdjustment{{Day: day(t, "2026-09-22"), DeltaKcal: -500, Entries: 1}}
		got := formatBankHTML(adj, 2000, 1800, now, carryPlan{}, 80)
		if !strings.Contains(got, "перебор <b>300 ккал</b>") { // 1800 − 1500
			t.Errorf("want the overshoot against the ADJUSTED target:\n%s", got)
		}
	})
}

func TestBankDayLabel(t *testing.T) {
	now := time.Date(2026, 9, 22, 9, 0, 0, 0, time.UTC) // Tuesday
	cases := map[string]string{
		"2026-09-22": "сегодня",
		"2026-09-23": "завтра",
		"2026-09-24": "послезавтра",
		"2026-09-25": "пт 25.09",
		"2026-09-27": "вс 27.09",
	}
	for in, want := range cases {
		if got := bankDayLabel(day(t, in), now); got != want {
			t.Errorf("bankDayLabel(%s) = %q, want %q", in, got, want)
		}
	}
}

func TestPluralDaysAndSign(t *testing.T) {
	days := map[int]string{1: "1 день", 2: "2 дня", 4: "4 дня", 5: "5 дней",
		11: "11 дней", 14: "14 дней", 21: "21 день", 22: "22 дня"}
	for n, want := range days {
		if got := pluralDays(n); got != want {
			t.Errorf("pluralDays(%d) = %q, want %q", n, got, want)
		}
	}
	signs := map[int]string{440: "+440", -440: "−440", 0: "0"}
	for v, want := range signs {
		if got := signedKcal(v); got != want {
			t.Errorf("signedKcal(%d) = %q, want %q", v, got, want)
		}
	}
}

// A reply-keyboard press arrives as plain text, so the label→command map is
// the only thing standing between the button and the command. A client that
// echoes the emoji with a variation selector the label was written without
// must not silently fall through to the meal agent.
func TestButtonToCommandTolerantOfEmojiSpelling(t *testing.T) {
	cases := map[string]string{
		"🏦 Банк":     "/bank",
		"🏦️ Банк":    "/bank", // same button, VS16 added by the client
		"📊 Сегодня":  "/today",
		"ℹ️ Помощь":  "/help",
		"ℹ Помощь":   "/help", // …and VS16 dropped
		"🧾 Чеки":     "/receipts",
		"  🏦 Банк  ": "/bank",
		"банк":       "/bank",
	}
	for in, want := range cases {
		got, ok := buttonToCommand(in)
		if !ok || got != want {
			t.Errorf("buttonToCommand(%q) = (%q, %v), want (%q, true)", in, got, ok, want)
		}
	}
	for _, in := range []string{"съел банку тушёнки", "банкомат", ""} {
		if cmd, ok := buttonToCommand(in); ok {
			t.Errorf("buttonToCommand(%q) hijacked the message as %q", in, cmd)
		}
	}
}

// A debt can also be paid with movement, and the bank is where people look
// for the price of that.
func TestBankShowsHowToWorkTheDebtOff(t *testing.T) {
	now := time.Date(2026, 9, 22, 13, 0, 0, 0, time.UTC)
	adj := []postgres.DayAdjustment{
		{Day: day(t, "2026-09-22"), DeltaKcal: -440, Entries: 1},
		{Day: day(t, "2026-09-23"), DeltaKcal: -440, Entries: 1},
	}
	got := formatBankHTML(adj, 2020, 0, now, carryPlan{}, 80)
	for _, want := range []string{"Чем закрыть 880 ккал", "Ходьба", "Велосипед", "Лестничный тренажёр", "/burn"} {
		if !strings.Contains(got, want) {
			t.Errorf("missing %q in:\n%s", want, got)
		}
	}

	// Nothing owed, nothing to offer.
	clear := formatBankHTML([]postgres.DayAdjustment{
		{Day: day(t, "2026-09-22"), DeltaKcal: 300, Entries: 1},
	}, 2020, 0, now, carryPlan{}, 80)
	if strings.Contains(clear, "Чем закрыть") {
		t.Errorf("a raised target is not a debt:\n%s", clear)
	}

	// No body mass, no honest numbers — so no table rather than a guess.
	noWeight := formatBankHTML(adj, 2020, 0, now, carryPlan{}, 0)
	if strings.Contains(noWeight, "Чем закрыть") {
		t.Errorf("without a weight the estimate must be withheld:\n%s", noWeight)
	}
}

// Days already in credit must not hide a later day's cut.
func TestDebtOf(t *testing.T) {
	cases := []struct {
		name string
		adj  []postgres.DayAdjustment
		want int
	}{
		{"nothing", nil, 0},
		{"two cuts", []postgres.DayAdjustment{{DeltaKcal: -440}, {DeltaKcal: -440}}, 880},
		{"only credit", []postgres.DayAdjustment{{DeltaKcal: 250}}, 0},
		{"a credit does not offset another day's cut",
			[]postgres.DayAdjustment{{DeltaKcal: 250}, {DeltaKcal: -440}}, 440},
	}
	for _, tc := range cases {
		if got := debtOf(tc.adj); got != tc.want {
			t.Errorf("%s: debtOf = %d, want %d", tc.name, got, tc.want)
		}
	}
}

func TestBankCommand(t *testing.T) {
	for text, want := range map[string]string{
		"пересчитай банк на 7 дней": "/bank 7",
		"Разложи банк на 10":        "/bank 10",
		"раскидать банк на 3 дня.":  "/bank 3",
		"распредели банк 14 дней":   "/bank 14",
	} {
		if got, ok := bankCommand(text); !ok || got != want {
			t.Errorf("bankCommand(%q) = %q, %v; want %q", text, got, ok, want)
		}
	}
	for _, text := range []string{"банк", "пересчитай банк", "пересчитай калории на 7 дней", "съел банку огурцов"} {
		if got, ok := bankCommand(text); ok {
			t.Errorf("bankCommand(%q) = %q, want no match", text, got)
		}
	}
}

// Each span on the picker shows its per-day effect and leads to its spread.
func TestSpreadKeyboard(t *testing.T) {
	kb := spreadKeyboard(-640)
	var labels, data []string
	for _, row := range kb.InlineKeyboard {
		for _, b := range row {
			labels = append(labels, b.Text)
			data = append(data, b.CallbackData)
		}
	}
	if len(labels) != len(spreadChoices) || labels[2] != "7 дн · −91/день" || data[2] != "bank:spread:7" {
		t.Errorf("picker: %v %v", labels, data)
	}
}
