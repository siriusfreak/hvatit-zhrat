package profile

import (
	"fmt"
	"strings"
	"testing"
)

// The credit has to be net of resting metabolism and trimmed for what the
// activity multiplier already covers — otherwise the debt gets paid twice
// and the deficit the user is aiming for quietly disappears.
func TestBurnedKcal(t *testing.T) {
	walkFast, _ := ActivityByKind("walk_fast") // MET 5.0

	// (5 − 1) × 3.5 × 80 / 200 = 5.6 kcal/min, × 60 min, × 0.85.
	if got, want := BurnedKcal(walkFast, 60, 80), 286; got != want {
		t.Errorf("an hour of brisk walking at 80 kg = %d kcal, want %d", got, want)
	}
	// Gross would be 5.0/4.0 higher again; make sure we are clearly under it.
	if gross := int(5.0 * 3.5 * 80 / 200 * 60); BurnedKcal(walkFast, 60, 80) >= gross {
		t.Errorf("credit %d is not below the gross cost %d — resting energy is being paid twice",
			BurnedKcal(walkFast, 60, 80), gross)
	}

	// Scales with mass and with time, and zero time is zero.
	if BurnedKcal(walkFast, 60, 100) <= BurnedKcal(walkFast, 60, 70) {
		t.Error("a heavier body must burn more for the same walk")
	}
	if BurnedKcal(walkFast, 30, 80)*2 != BurnedKcal(walkFast, 60, 80)+1 &&
		BurnedKcal(walkFast, 30, 80)*2 != BurnedKcal(walkFast, 60, 80) {
		t.Errorf("twice the time should be about twice the credit: %d vs %d",
			BurnedKcal(walkFast, 30, 80), BurnedKcal(walkFast, 60, 80))
	}
	if BurnedKcal(walkFast, 0, 80) != 0 || BurnedKcal(walkFast, -10, 80) != 0 {
		t.Error("no time, no credit")
	}

	// Harder work pays faster.
	stairs, _ := ActivityByKind("stairs")
	walk, _ := ActivityByKind("walk")
	if !(BurnedKcal(stairs, 30, 80) > BurnedKcal(walkFast, 30, 80) &&
		BurnedKcal(walkFast, 30, 80) > BurnedKcal(walk, 30, 80)) {
		t.Error("stairs > brisk walk > stroll should hold for the same duration")
	}
}

// The bank quotes durations; they must agree with what logging that duration
// actually credits, or the "🎯 ровно на долг" button would lie.
func TestMinutesForRoundTrips(t *testing.T) {
	for _, a := range Activities() {
		for _, kcal := range []int{120, 440, 880} {
			m := MinutesFor(a, kcal, 80)
			if m <= 0 {
				t.Errorf("%s: no duration offered for %d kcal", a.Kind, kcal)
				continue
			}
			got := BurnedKcal(a, m, 80)
			if got < kcal {
				t.Errorf("%s: %d min credits %d kcal, short of the %d it was quoted for",
					a.Kind, m, got, kcal)
			}
			// Rounded up, but not wastefully: one minute less must undershoot.
			if m > 1 && BurnedKcal(a, m-1, 80) >= kcal {
				t.Errorf("%s: %d min would have been enough for %d kcal, quoted %d",
					a.Kind, m-1, kcal, m)
			}
		}
	}
	if MinutesFor(Activities()[0], 0, 80) != 0 {
		t.Error("no debt, no duration")
	}
}

// The agent passes whatever the user said, so the mapping has to cope with
// real phrasing — including the pair where one name contains the other.
func TestMatchActivity(t *testing.T) {
	cases := map[string]string{
		"вело":                "bike",
		"на велике":           "bike",
		"велосипед":           "bike",
		"ходьба":              "walk",
		"быстрая ходьба":      "walk_fast", // must not fall back to "walk"
		"погулял пешком":      "walk",
		"лестничный тренажёр": "stairs",
		"степпер":             "stairs",
		"бассейн":             "swim",
		"зал":                 "strength",
		"bike":                "bike",
		"WALK":                "walk",
	}
	for in, want := range cases {
		a, ok := MatchActivity(in)
		if !ok || a.Kind != want {
			t.Errorf("MatchActivity(%q) = (%q, %v), want %q", in, a.Kind, ok, want)
		}
	}
	for _, in := range []string{"", "съел борщ", "телевизор"} {
		if a, ok := MatchActivity(in); ok {
			t.Errorf("MatchActivity(%q) invented %q", in, a.Kind)
		}
	}
}

// Floors are no longer displayed, but a user can still TYPE the number off
// the machine ("150 этажей"), so the conversion has to stay honest — read as
// minutes it would credit four times too much.
func TestFloors(t *testing.T) {
	stairs, _ := ActivityByKind("stairs")

	rate := FloorsPerMinute(stairs)
	if rate < 3.5 || rate > 6 {
		t.Fatalf("climbing rate %.2f floors/min is outside what a stair machine does", rate)
	}
	// A MET is energy per kilogram, so the RATE must not depend on mass —
	// only the calories do.
	if FloorsForMinutes(stairs, 30) != FloorsForMinutes(stairs, 30) {
		t.Error("floors for a duration must be deterministic")
	}
	if BurnedKcal(stairs, 30, 95) <= BurnedKcal(stairs, 30, 70) {
		t.Error("the same climb should cost a heavier person more calories")
	}

	// Floors ⇄ minutes round-trip.
	for _, f := range []int{50, 100, 150, 215} {
		m := MinutesForFloors(stairs, f)
		if back := FloorsForMinutes(stairs, m); back < f-3 || back > f+3 {
			t.Errorf("%d floors → %d min → %d floors, drifted too far", f, m, back)
		}
	}

	// Physics check: the credit for a climb must be in the right ballpark of
	// the mechanical work it takes, once efficiency and our haircut are
	// applied. 200 floors × 3 m at 80 kg ≈ 471 kJ ≈ 113 kcal of lifting.
	m := MinutesForFloors(stairs, 200)
	got := float64(BurnedKcal(stairs, m, 80))
	lifting := 200 * floorHeightM * 80 * gravity / kcalToJoule
	want := lifting / climbEfficiency * alreadyInTargetFactor
	if got < want*0.9 || got > want*1.1 {
		t.Errorf("200 floors at 80 kg credited %.0f kcal, expected about %.0f", got, want)
	}

	// Activities that aren't climbs report no floors at all.
	for _, a := range Activities() {
		if a.Floors {
			continue
		}
		if FloorsPerMinute(a) != 0 || FloorsForMinutes(a, 30) != 0 || MinutesForFloors(a, 100) != 0 {
			t.Errorf("%s is not measured in floors but reported some", a.Kind)
		}
	}
}

// Every activity states the pace its numbers assume — otherwise "2 hours of
// swimming" means nothing. The stair machine's rate is derived, so it must
// track the model rather than a hand-written string.
func TestActivityTitlesCarryAPace(t *testing.T) {
	for _, a := range Activities() {
		title := a.Title()
		if !strings.Contains(title, "(") || !strings.HasSuffix(title, ")") {
			t.Errorf("%s: title %q states no pace", a.Kind, title)
		}
		if !strings.HasPrefix(title, a.Name) {
			t.Errorf("%s: title %q does not start with the button name %q", a.Kind, title, a.Name)
		}
	}
	stairs, _ := ActivityByKind("stairs")
	want := fmt.Sprintf("%.0f м/мин", ClimbMetresPerMinute(stairs))
	if !strings.Contains(stairs.Title(), want) {
		t.Errorf("the climb speed in %q should be the computed %q", stairs.Title(), want)
	}
	// Floors are an input unit only now — they must not leak into any label.
	for _, a := range Activities() {
		if strings.Contains(a.Title(), "эт") {
			t.Errorf("%s: floors are no longer shown, but the title says %q", a.Kind, a.Title())
		}
	}
}

// Distance and calories are quoted side by side, so the pace and the MET
// have to describe the same effort. Checked against the textbook rules of
// thumb: running costs about 1 kcal per kg per km, walking about half that.
func TestDistanceAgreesWithCalories(t *testing.T) {
	const kg = 80.0
	cases := map[string][2]float64{ // kind → allowed kcal per km, net of our haircut
		"run":  {55, 85},
		"walk": {25, 50},
		"bike": {15, 35},
	}
	for kind, want := range cases {
		a, ok := ActivityByKind(kind)
		if !ok {
			t.Fatalf("no activity %q", kind)
		}
		km := DistanceKm(a, 60)
		kcal := float64(BurnedKcal(a, 60, kg))
		perKm := kcal / km
		if perKm < want[0] || perKm > want[1] {
			t.Errorf("%s: %.0f kcal per km at %.0f kg is outside the plausible %v — pace and MET disagree",
				kind, perKm, kg, want)
		}
	}
}

// Each activity is measured in the unit it is actually done in, and the two
// with no honest quantity to count stay in time rather than inventing one.
func TestActivityUnits(t *testing.T) {
	want := map[string]Unit{
		"walk": UnitDistance, "walk_fast": UnitDistance, "run": UnitDistance,
		"bike": UnitDistance, "swim": UnitDistance,
		"stairs":     UnitFloors,
		"elliptical": UnitTime, "strength": UnitTime,
	}
	for kind, u := range want {
		a, ok := ActivityByKind(kind)
		if !ok {
			t.Fatalf("no activity %q", kind)
		}
		if a.Unit() != u {
			t.Errorf("%s: unit %v, want %v", kind, a.Unit(), u)
		}
	}
	for _, a := range Activities() {
		switch a.Unit() {
		case UnitDistance:
			if DistanceKm(a, 60) <= 0 {
				t.Errorf("%s claims distance but covers none", a.Kind)
			}
		case UnitTime:
			if DistanceKm(a, 60) != 0 || FloorsForMinutes(a, 60) != 0 {
				t.Errorf("%s should have no quantity but reports one", a.Kind)
			}
		}
	}
}

// The treadmill equations: a slope multiplies the cost of a walk, and the
// flat-ground figure comes back close to the Compendium's own.
func TestOnFoot(t *testing.T) {
	walk, _ := ActivityByKind("walk")
	uphill, ok := OnFoot(walk, 5, 15)
	if !ok || uphill.MET < 9.5 || uphill.MET > 10.1 || uphill.SpeedKmh != 5 || !strings.Contains(uphill.Title(), "уклон 15 %") {
		t.Errorf("5 km/h at 15%%: %+v %v", uphill, ok)
	}
	flat, _ := OnFoot(walk, 5, 0)
	if flat.MET < 3.2 || flat.MET > 3.6 {
		t.Errorf("flat walk MET %.2f, want about the Compendium's 3.5", flat.MET)
	}
	if BurnedKcal(uphill, 30, 93) <= 2*BurnedKcal(walk, 30, 93) {
		t.Errorf("a 15%% slope should cost well over twice the flat walk: %d vs %d",
			BurnedKcal(uphill, 30, 93), BurnedKcal(walk, 30, 93))
	}
	run, _ := ActivityByKind("run")
	if r, ok := OnFoot(run, 10, 5); !ok || r.MET < 12.3 || r.MET > 13 { // ACSM: 10.5 flat + the slope
		t.Errorf("run 10 km/h at 5%%: %+v", r)
	}
	bike, _ := ActivityByKind("bike")
	if _, ok := OnFoot(bike, 20, 5); ok {
		t.Error("a bike has no treadmill incline")
	}
	if _, ok := OnFoot(walk, 5, 60); ok {
		t.Error("a 60% grade is not a treadmill setting")
	}
}
