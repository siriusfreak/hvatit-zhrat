package views

import (
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
)

var yesterday = time.Date(2026, 12, 25, 0, 0, 0, 0, time.UTC)

// The checks and numbers of the bot's yesterdayCarry, in its order.
func TestPlanCarry(t *testing.T) {
	cases := []struct {
		name string
		in   CarryInput
		want CarryPlan
	}{
		{"no targets", CarryInput{Yesterday: yesterday, Entries: 3, EatenKcal: 2500},
			CarryPlan{Skip: CarrySkipNoTargets}},
		{"already carried wins over everything else", CarryInput{Yesterday: yesterday, BaseKcal: 2000, AlreadyCarried: true, Entries: 3, EatenKcal: 2600},
			CarryPlan{Skip: CarrySkipAlreadyCarried}},
		{"nothing logged", CarryInput{Yesterday: yesterday, BaseKcal: 2000},
			CarryPlan{Skip: CarrySkipNoEntries}},
		{"a surplus is carried whole", CarryInput{Yesterday: yesterday, BaseKcal: 2000, Entries: 3, EatenKcal: 2599.5},
			CarryPlan{Amount: 600, EatenKcal: 2600, TargetKcal: 2000, Balance: 600}},
		{"against yesterday's effective target", CarryInput{Yesterday: yesterday, BaseKcal: 2000, AdjustmentKcal: -300, Entries: 2, EatenKcal: 2000},
			CarryPlan{Amount: 300, EatenKcal: 2000, TargetKcal: 1700, Balance: 300}},
		{"exactly 50 over is carried", CarryInput{Yesterday: yesterday, BaseKcal: 2000, Entries: 1, EatenKcal: 2050},
			CarryPlan{Amount: 50, EatenKcal: 2050, TargetKcal: 2000, Balance: 50}},
		{"49 over is within tolerance", CarryInput{Yesterday: yesterday, BaseKcal: 2000, Entries: 3, EatenKcal: 2049},
			CarryPlan{Skip: CarrySkipWithinTolerance, EatenKcal: 2049, TargetKcal: 2000, Balance: 49}},
		{"49 under is within tolerance", CarryInput{Yesterday: yesterday, BaseKcal: 2000, Entries: 3, EatenKcal: 1951},
			CarryPlan{Skip: CarrySkipWithinTolerance, EatenKcal: 1951, TargetKcal: 2000, Balance: -49}},
		{"a deficit of one entry is a half-logged day", CarryInput{Yesterday: yesterday, BaseKcal: 2000, Entries: 1, EatenKcal: 600},
			CarryPlan{Skip: CarrySkipIncompleteDay, EatenKcal: 600, TargetKcal: 2000, Balance: -1400}},
		{"a small deficit is banked whole", CarryInput{Yesterday: yesterday, BaseKcal: 2000, Entries: 2, EatenKcal: 1700},
			CarryPlan{Amount: 300, Deficit: true, EatenKcal: 1700, TargetKcal: 2000, Balance: -300}},
		{"a big deficit is capped at a quarter of the base", CarryInput{Yesterday: yesterday, BaseKcal: 2090, Entries: 3, EatenKcal: 1200},
			CarryPlan{Amount: 523, Deficit: true, CappedFrom: 890, EatenKcal: 1200, TargetKcal: 2090, Balance: -890}},
		{"the cap is of the BASE target, not the adjusted one", CarryInput{Yesterday: yesterday, BaseKcal: 2000, AdjustmentKcal: 400, Entries: 3, EatenKcal: 1600},
			CarryPlan{Amount: 500, Deficit: true, CappedFrom: 800, EatenKcal: 1600, TargetKcal: 2400, Balance: -800}},
	}
	for _, c := range cases {
		c.want.SourceDate = yesterday
		c.want.Reason = "carry:2026-12-25"
		if got := PlanCarry(c.in); !reflect.DeepEqual(got, c.want) {
			t.Errorf("%s:\n got %+v\nwant %+v", c.name, got, c.want)
		}
	}
}

func TestCarrySignsAndMessages(t *testing.T) {
	surplus := PlanCarry(CarryInput{Yesterday: yesterday, BaseKcal: 2000, Entries: 3, EatenKcal: 2600})
	deficit := PlanCarry(CarryInput{Yesterday: yesterday, BaseKcal: 2000, Entries: 3, EatenKcal: 1700})
	if !surplus.Possible() || surplus.Signed() != 600 || !deficit.Possible() || deficit.Signed() != -300 {
		t.Errorf("signs: %+v %+v", surplus, deficit)
	}
	if surplus.SkipMessage() != "" {
		t.Error("a possible plan has no skip message")
	}
	tol := PlanCarry(CarryInput{Yesterday: yesterday, BaseKcal: 2000, Entries: 3, EatenKcal: 1990})
	if msg := tol.SkipMessage(); !strings.Contains(msg, "1\u202f990\u00a0ккал") || !strings.Contains(msg, "2\u202f000\u00a0ккал") {
		t.Errorf("tolerance message %q", msg)
	}
	for _, s := range []CarrySkip{CarrySkipNoTargets, CarrySkipAlreadyCarried, CarrySkipNoEntries, CarrySkipIncompleteDay} {
		if (CarryPlan{Skip: s}).SkipMessage() == "" {
			t.Errorf("skip %d has no message", s)
		}
	}
}

// The bot's doCarryover spread: amount/N per day, the first amount%N days one more, zero shares skipped.
func TestCarryRows(t *testing.T) {
	surplus := CarryPlan{Amount: 1000}
	if got, want := CarryRows(surplus, 3), []DayDelta{{0, -334}, {1, -333}, {2, -333}}; !reflect.DeepEqual(got, want) {
		t.Errorf("surplus rows %v, want %v", got, want)
	}
	deficit := CarryPlan{Amount: 500, Deficit: true}
	if got, want := CarryRows(deficit, 3), []DayDelta{{0, 167}, {1, 167}, {2, 166}}; !reflect.DeepEqual(got, want) {
		t.Errorf("deficit rows %v, want %v", got, want)
	}
	if got, want := CarryRows(CarryPlan{Amount: 2}, 3), []DayDelta{{0, -1}, {1, -1}}; !reflect.DeepEqual(got, want) {
		t.Errorf("tiny rows %v, want %v", got, want)
	}
	if CarryRows(CarryPlan{}, 3) != nil || CarryRows(surplus, 0) != nil {
		t.Error("nothing to spread")
	}
	sum := 0
	for _, r := range CarryRows(CarryPlan{Amount: 777}, 14) {
		sum += r.Delta
	}
	if sum != -777 {
		t.Errorf("the rows must add up to the amount: %d", sum)
	}
	if CarryPerDay(1000, 3) != 334 || CarryPerDay(600, 3) != 200 || CarryPerDay(5, 0) != 0 {
		t.Error("per day is the amount divided up, rounded up")
	}
}

func TestCarrySkipMessageInEnglish(t *testing.T) {
	tol := CarryPlan{Skip: CarrySkipWithinTolerance, EatenKcal: 1990, TargetKcal: 2000}
	if msg := tol.SkipMessageIn(i18n.EN); !strings.Contains(msg, "1,990\u00a0kcal") || !strings.Contains(msg, "2,000\u00a0kcal") {
		t.Fatalf("english tolerance message: %q", msg)
	}
	if tol.SkipMessageIn(i18n.RU) != tol.SkipMessage() {
		t.Fatal("Russian must stay the bot's words")
	}
	for _, s := range []CarrySkip{CarrySkipNoTargets, CarrySkipAlreadyCarried, CarrySkipNoEntries, CarrySkipIncompleteDay, CarrySkipWithinTolerance} {
		msg := (CarryPlan{Skip: s}).SkipMessageIn(i18n.EN)
		if msg == "" || strings.ContainsFunc(msg, func(r rune) bool { return r >= 'А' && r <= 'я' }) {
			t.Fatalf("skip %v: %q", s, msg)
		}
	}
}
