package views

import (
	"math"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

var moscow = mustZone("Europe/Moscow")

func mustZone(name string) *time.Location {
	loc, err := time.LoadLocation(name)
	if err != nil {
		panic(err)
	}
	return loc
}

func at(loc *time.Location, y int, m time.Month, d, hh, mm int) time.Time {
	return time.Date(y, m, d, hh, mm, 0, 0, loc)
}

// The pace of the goal lights is the bot's dayProgress: 07:00–22:00, never below 15 %.
func TestDayProgress(t *testing.T) {
	for _, c := range []struct {
		hh, mm      int
		pace, share float64
	}{
		{3, 0, 0.15, 0},
		{7, 0, 0.15, 0},
		{8, 0, 0.15, 1.0 / 15},
		{9, 15, 0.15, 0.15},
		{14, 30, 0.5, 0.5},
		{22, 0, 1, 1},
		{23, 59, 1, 1},
	} {
		now := at(moscow, 2026, 12, 26, c.hh, c.mm)
		if got := DayProgress(now); math.Abs(got-c.pace) > 1e-9 {
			t.Errorf("%02d:%02d pace %.4f, want %.4f", c.hh, c.mm, got, c.pace)
		}
		if got := DayShare(now); math.Abs(got-c.share) > 1e-9 {
			t.Errorf("%02d:%02d share %.4f, want %.4f", c.hh, c.mm, got, c.share)
		}
	}
}

// The thresholds of internal/bot/traffic.go.
func TestLights(t *testing.T) {
	cap := []struct {
		consumed, target, tol float64
		want                  Light
	}{
		{0, 2000, 0.10, LightGreen},
		{2000, 2000, 0.10, LightGreen},
		{2200, 2000, 0.10, LightYellow},
		{2201, 2000, 0.10, LightRed},
		{69, 60, 0.15, LightYellow},
		{70, 60, 0.15, LightRed},
		{500, 0, 0.10, LightNone},
	}
	for _, c := range cap {
		if got := LightCap(c.consumed, c.target, c.tol); got != c.want {
			t.Errorf("LightCap(%v, %v, %v) = %v, want %v", c.consumed, c.target, c.tol, got, c.want)
		}
	}
	floor := []struct {
		consumed, target, progress float64
		want                       Light
	}{
		{90, 100, 1, LightGreen},
		{89, 100, 1, LightYellow},
		{60, 100, 1, LightYellow},
		{59, 100, 1, LightRed},
		{45, 100, 0.5, LightGreen},
		{10, 100, 0.15, LightYellow},
		{10, 0, 0.5, LightNone},
		{10, 100, 0, LightNone},
	}
	for _, c := range floor {
		if got := LightFloor(c.consumed, c.target, c.progress); got != c.want {
			t.Errorf("LightFloor(%v, %v, %v) = %v, want %v", c.consumed, c.target, c.progress, got, c.want)
		}
	}
}

// The profile of the notes' example: 2088 kcal, P 144 / F 63 / C 237, fibre 29 g, water 2600 ml at 80 kg.
var exampleTargets = domain.DailyTargets{Kcal: 2088, ProteinG: 144, FatG: 63, CarbsG: 237}

func TestDayToday(t *testing.T) {
	now := at(moscow, 2026, 12, 26, 14, 30) // half of the eating day
	v := Day(DayInput{
		Day: Date(now), Now: now, Targets: exampleTargets, AdjustmentKcal: -200, WeightKG: 80,
		Totals:  Totals{Kcal: 1950, ProteinG: 60, FatG: 70, CarbsG: 150, FiberG: 10},
		Entries: 3, WaterML: 900,
	})
	if !v.IsToday || !v.TargetsSet {
		t.Fatalf("view %+v", v)
	}
	want := DayTargets{BaseKcal: 2088, AdjustmentKcal: -200, EffectiveKcal: 1888, ProteinG: 144, FatG: 63, CarbsG: 237, FiberG: 29, WaterML: 2600}
	if v.Targets != want {
		t.Errorf("targets %+v, want %+v", v.Targets, want)
	}
	if v.RemainingKcal != 1888-1950 {
		t.Errorf("remaining %v, want −62", v.RemainingKcal)
	}
	if v.Progress != 0.5 {
		t.Errorf("progress %v, want 0.5", v.Progress)
	}
	wantLights := DayLights{
		Kcal:    LightYellow, // 1950 / 1888 = 1.033: within the 10 % band of the ADJUSTED target
		Protein: LightYellow, // 60 / (144 × 0.5) = 0.83 of what is expected by 14:30
		Fat:     LightYellow, // 70 / 63 = 1.11, within the 15 % band
		Carbs:   LightGreen,  // 150 / 237
		Fiber:   LightYellow, // 10 / (29 × 0.5) = 0.69
		Water:   LightYellow, // 900 / (2600 × 0.5) = 0.69
	}
	if v.Lights != wantLights {
		t.Errorf("lights %+v, want %+v", v.Lights, wantLights)
	}
}

func TestDayPastFutureAndEmpty(t *testing.T) {
	now := at(moscow, 2026, 12, 26, 8, 0)
	yesterday := Date(now).AddDate(0, 0, -1)

	// A past day is judged against the whole target.
	past := Day(DayInput{Day: yesterday, Now: now, Targets: exampleTargets, WeightKG: 80,
		Totals: Totals{Kcal: 2000, ProteinG: 130, FatG: 60, CarbsG: 200, FiberG: 20}, Entries: 4, WaterML: 2400})
	if past.IsToday || past.Progress != 1 {
		t.Fatalf("past day: %+v", past)
	}
	if past.Lights != (DayLights{Kcal: LightGreen, Protein: LightGreen, Fat: LightGreen, Carbs: LightGreen, Fiber: LightYellow, Water: LightGreen}) {
		t.Errorf("past lights %+v", past.Lights)
	}

	// Nothing logged: no lights at all (the bot's «Сегодня записей пока нет»).
	empty := Day(DayInput{Day: Date(now), Now: now, Targets: exampleTargets, WeightKG: 80})
	if empty.Lights != (DayLights{}) || empty.RemainingKcal != 2088 {
		t.Errorf("empty day: %+v", empty)
	}

	// Water only: the water light, the food lights stay off.
	waterOnly := Day(DayInput{Day: Date(now), Now: now, Targets: exampleTargets, WeightKG: 80, WaterML: 500})
	if waterOnly.Lights != (DayLights{Water: LightGreen}) { // 500 / (2600 × 0.15) = 1.28
		t.Errorf("water-only lights %+v", waterOnly.Lights)
	}

	// No targets: water only, no effective target, nothing remaining.
	noTargets := Day(DayInput{Day: Date(now), Now: now, WeightKG: 0, Totals: Totals{Kcal: 500}, Entries: 1, WaterML: 300})
	if noTargets.TargetsSet || noTargets.Targets.EffectiveKcal != 0 || noTargets.RemainingKcal != 0 ||
		noTargets.Targets.WaterML != 2000 || noTargets.Targets.FiberG != 25 {
		t.Errorf("no targets: %+v", noTargets)
	}
	if noTargets.Lights != (DayLights{Water: LightGreen}) { // 300 / (2000 × 0.15) = 1.0
		t.Errorf("no-target lights %+v", noTargets.Lights)
	}

	// A future day expects nothing yet.
	future := Day(DayInput{Day: Date(now).AddDate(0, 0, 1), Now: now, Targets: exampleTargets, WeightKG: 80,
		Totals: Totals{Kcal: 300, ProteinG: 10}, Entries: 1})
	if future.Progress != 0 || future.Lights != (DayLights{Kcal: LightGreen, Fat: LightGreen, Carbs: LightGreen}) {
		t.Errorf("future day: %+v", future)
	}
}

// A day is the user's calendar day, also across a DST change.
func TestDateHelpers(t *testing.T) {
	berlin := mustZone("Europe/Berlin")
	// 2026-03-29 is 23 hours long in Berlin.
	a := at(berlin, 2026, 3, 28, 23, 30)
	b := at(berlin, 2026, 3, 30, 0, 30)
	if n := DaysBetween(Date(a), Date(b)); n != 2 {
		t.Errorf("DaysBetween across DST = %d, want 2", n)
	}
	start := DayStart(time.Date(2026, 3, 29, 0, 0, 0, 0, time.UTC), berlin)
	if next := DayStart(time.Date(2026, 3, 30, 0, 0, 0, 0, time.UTC), berlin); next.Sub(start) != 23*time.Hour {
		t.Errorf("the DST day is %v long", next.Sub(start))
	}
	if Date(at(moscow, 2026, 12, 26, 0, 5)) != time.Date(2026, 12, 26, 0, 0, 0, 0, time.UTC) {
		t.Error("Date must keep the local calendar day")
	}
}

func TestSummaryLightAndRemaining(t *testing.T) {
	if SummaryKcalLight(2100, 3, 2000, true) != LightYellow || SummaryKcalLight(0, 0, 2000, true) != LightNone ||
		SummaryKcalLight(500, 1, 0, false) != LightNone {
		t.Error("summary light")
	}
	// The bot's /recipe: target + adjustment − round(eaten), fibre against its goal.
	r := RemainingOf(exampleTargets, -100, Totals{Kcal: 1200.5, ProteinG: 80.4, FatG: 30, CarbsG: 120.6, FiberG: 9.5})
	if r != (Remaining{Kcal: 2088 - 100 - 1201, ProteinG: 144 - 80, FatG: 63 - 30, CarbsG: 237 - 121, FiberG: 29 - 10}) {
		t.Errorf("remaining %+v", r)
	}
}
