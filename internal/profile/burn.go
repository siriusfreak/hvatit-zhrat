package profile

import (
	"fmt"
	"math"
	"sort"
	"strconv"
	"strings"
)

// Paying off a calorie debt by moving instead of by eating less.
//
// Two honesty rules decide the numbers here, and both make the credit
// SMALLER than the figure a treadmill display would show:
//
//  1. Only energy ABOVE resting counts. The daily target already contains
//     the calories burned while simply existing during that hour, so
//     crediting an activity's gross cost would pay part of the debt twice.
//     Hence (MET − 1), not MET.
//  2. The target also already assumes habitual activity through the profile's
//     activity multiplier — someone on ×1.4 has a walk built into their norm.
//     There is no principled way to split that per workout, so the result is
//     trimmed by a flat factor and the user is told why.
//
// Under-crediting is the safe direction: it costs a slightly smaller dinner,
// while over-crediting quietly cancels the deficit the user is aiming for.

// alreadyInTargetFactor is rule 2 above.
const alreadyInTargetFactor = 0.85

// Activity is one way to work a debt off.
//
// Name and Pace are separate because every number here depends on the pace,
// so it has to be stated — but a button has no room for it. Pace is empty
// for activities whose tempo is derived rather than assumed (the stair
// machine's rate falls out of its MET), and Title composes the two.
type Activity struct {
	Kind  string  // stable id, stored in the adjustment reason
	Name  string  // short, for buttons
	Emoji string  //
	MET   float64 // Compendium of Physical Activities (Ainsworth et al., 2011)
	// SpeedKmh is the pace the MET assumes, for activities that cover
	// ground. Non-zero means the amount is quoted in kilometres — "пройти
	// 37 км" is a thing a person can picture, "ходить 7.5 ч" less so.
	SpeedKmh float64
	// Floors marks a climb: quoted in flights, at a speed derived from MET.
	Floors bool
	// Pace describes the tempo in words for the rest — activities with no
	// natural quantity, which stay measured in time.
	Pace string
}

// Unit is how an activity's amount is expressed.
type Unit int

const (
	UnitTime     Unit = iota // no natural quantity: hours
	UnitDistance             // kilometres
	UnitFloors               // flights climbed
)

// Unit reports which quantity this activity is naturally measured in.
func (a Activity) Unit() Unit {
	switch {
	case a.Floors:
		return UnitFloors
	case a.SpeedKmh > 0:
		return UnitDistance
	}
	return UnitTime
}

// Title is the name with the pace it assumes: "Ходьба (5 км/ч)".
func (a Activity) Title() string {
	var pace string
	switch a.Unit() {
	case UnitDistance:
		pace = trimZero(a.SpeedKmh) + " км/ч"
	case UnitFloors:
		// Derived, never written down twice: if the model changes, so does
		// the label. A climb's speed is vertical, so it is metres of height
		// per minute.
		pace = fmt.Sprintf("%.0f м/мин по высоте", ClimbMetresPerMinute(a))
	default:
		pace = a.Pace
	}
	if pace == "" {
		return a.Name
	}
	return a.Name + " (" + pace + ")"
}

// activities is deliberately short: the point is a couple of taps, not a
// catalogue. METs are mid-range values for a moderate effort.
// Speeds and METs are paired from the same source, so a row's distance and
// its calories always describe the same effort.
var activities = []Activity{
	{Kind: "walk", Name: "Ходьба", Emoji: "🚶", MET: 3.5, SpeedKmh: 5},
	{Kind: "walk_fast", Name: "Быстрая ходьба", Emoji: "🏃‍♂️", MET: 5.0, SpeedKmh: 6.5},
	{Kind: "run", Name: "Бег", Emoji: "🏃", MET: 9.0, SpeedKmh: 9},
	{Kind: "bike", Name: "Велосипед", Emoji: "🚲", MET: 6.8, SpeedKmh: 18},
	{Kind: "swim", Name: "Плавание", Emoji: "🏊", MET: 7.0, SpeedKmh: 2},
	{Kind: "stairs", Name: "Лестничный тренажёр", Emoji: "🪜", MET: 9.0, Floors: true},
	// No natural quantity to count: an elliptical's "distance" is whatever
	// the machine decides, and a strength session's tonnage has almost no
	// relation to its energy cost. These stay in minutes.
	{Kind: "elliptical", Name: "Эллипс", Emoji: "🎿", MET: 5.0, Pace: "средний темп"},
	{Kind: "strength", Name: "Силовая", Emoji: "🏋️", MET: 5.0, Pace: "с паузами"},
}

// Activities returns the supported list, in display order.
func Activities() []Activity { return activities }

// ActivityEN are the English names and paces of Activities() (theirs are Russian, as the bot shows them).
var ActivityEN = map[string]struct{ Name, Pace string }{
	"walk":       {"Walking", ""},
	"walk_fast":  {"Brisk walking", ""},
	"run":        {"Running", ""},
	"bike":       {"Cycling", ""},
	"swim":       {"Swimming", ""},
	"stairs":     {"Stair climber", ""},
	"elliptical": {"Elliptical", "moderate pace"},
	"strength":   {"Strength training", "with rests"},
}

// NameEN is the English name of a (its Russian Name when it has none).
func (a Activity) NameEN() string {
	if en, ok := ActivityEN[a.Kind]; ok {
		return en.Name
	}
	return a.Name
}

// ActivityByKind looks one up by its stable id.
func ActivityByKind(kind string) (Activity, bool) {
	for _, a := range activities {
		if a.Kind == kind {
			return a, true
		}
	}
	return Activity{}, false
}

// MatchActivity resolves free text ("на велике", "лестница", "bike") to an
// activity. Used by the agent tool, where the user speaks rather than taps.
func MatchActivity(s string) (Activity, bool) {
	s = strings.ToLower(strings.TrimSpace(s))
	if s == "" {
		return Activity{}, false
	}
	if a, ok := ActivityByKind(s); ok {
		return a, true
	}
	aliases := map[string]string{
		"walk": "walk", "ходьба": "walk", "пешком": "walk", "прогулка": "walk", "шаги": "walk",
		"быстрая ходьба": "walk_fast", "быстрый шаг": "walk_fast", "brisk": "walk_fast",
		"бег": "run", "пробежка": "run", "run": "run", "jog": "run",
		"велосипед": "bike", "велик": "bike", "вело": "bike", "велотренажёр": "bike",
		"велотренажер": "bike", "bike": "bike", "cycling": "bike",
		"лестница": "stairs", "лестничный": "stairs", "ступеньки": "stairs",
		"степпер": "stairs", "stairs": "stairs", "stepper": "stairs",
		"эллипс": "elliptical", "элипс": "elliptical", "elliptical": "elliptical",
		"плавание": "swim", "бассейн": "swim", "swim": "swim",
		"силовая": "strength", "зал": "strength", "штанга": "strength", "gym": "strength",
	}
	if kind, ok := aliases[s]; ok {
		return ActivityByKind(kind)
	}
	// Substring pass, longest alias first so "быстрая ходьба" wins over "ходьба".
	keys := make([]string, 0, len(aliases))
	for k := range aliases {
		keys = append(keys, k)
	}
	sort.Slice(keys, func(i, j int) bool { return len(keys[i]) > len(keys[j]) })
	for _, k := range keys {
		if strings.Contains(s, k) {
			return ActivityByKind(aliases[k])
		}
	}
	return Activity{}, false
}

// --- floors ---
//
// A stair machine counts flights, so "сколько этажей" is the question people
// actually have. The rate is derived from the SAME energy model as
// everything else rather than from a separate table, so the floors quoted
// and the calories credited can never drift apart.
//
// Climbing speed follows from the activity's metabolic power, the efficiency
// of turning it into height, and the height of a floor:
//
//	power above rest (W/kg) → mechanical (W/kg) → v (m/s) → floors/min
//
// Body mass cancels out — a MET already is energy per kilogram — so the RATE
// is the same for everyone while the calories per floor are not.
const (
	// floorHeightM is the flight height Apple Health and Fitbit both count
	// as one floor (10 ft), and close to a real 16-step flight.
	floorHeightM = 3.0
	// climbEfficiency is the share of metabolic energy that becomes height
	// when climbing stairs; the literature puts it near a quarter.
	climbEfficiency = 0.23
	kcalToJoule     = 4184.0
	gravity         = 9.81
)

// ClimbMetresPerMinute is the vertical speed the activity's intensity
// implies — what the pace label states.
func ClimbMetresPerMinute(a Activity) float64 {
	return FloorsPerMinute(a) * floorHeightM
}

// FloorsPerMinute is the climbing rate implied by the activity's intensity,
// or 0 for activities that aren't measured in floors. Floors are no longer
// shown anywhere — they remain only so that a user who types the number off
// a stair machine's display ("150 этажей") gets credited correctly instead
// of having it read as 150 minutes.
func FloorsPerMinute(a Activity) float64 {
	if !a.Floors {
		return 0
	}
	net := a.MET - 1
	if net <= 0 {
		return 0
	}
	kcalPerMinPerKg := net * 3.5 / 200
	wattsPerKg := kcalPerMinPerKg * kcalToJoule / 60
	metresPerSec := wattsPerKg * climbEfficiency / gravity
	return metresPerSec * 60 / floorHeightM
}

// FloorsForMinutes converts a duration on the machine into flights.
func FloorsForMinutes(a Activity, minutes int) int {
	rate := FloorsPerMinute(a)
	if rate <= 0 || minutes <= 0 {
		return 0
	}
	return int(math.Round(rate * float64(minutes)))
}

// MinutesForFloors is the inverse — what the user reads off the display
// turned into the duration everything else is computed from.
func MinutesForFloors(a Activity, floors int) int {
	rate := FloorsPerMinute(a)
	if rate <= 0 || floors <= 0 {
		return 0
	}
	return int(math.Round(float64(floors) / rate))
}

// DistanceKm is the ground covered in `minutes` at the activity's pace,
// or 0 for activities that cover none.
func DistanceKm(a Activity, minutes int) float64 {
	if a.SpeedKmh <= 0 || minutes <= 0 {
		return 0
	}
	return a.SpeedKmh * float64(minutes) / 60
}

// MinutesForDistance turns a distance the user covered into the duration
// everything downstream works in.
func MinutesForDistance(a Activity, km float64) int {
	if a.SpeedKmh <= 0 || km <= 0 {
		return 0
	}
	return int(math.Round(km / a.SpeedKmh * 60))
}

// DistanceKmFor is how far one has to go to cover kcal of debt.
func DistanceKmFor(a Activity, kcal int, weightKg float64) float64 {
	return DistanceKm(a, MinutesFor(a, kcal, weightKg))
}

// trimZero prints 5 as "5" and 6.5 as "6.5".
func trimZero(v float64) string {
	s := strconv.FormatFloat(v, 'f', 1, 64)
	return strings.TrimSuffix(s, ".0")
}

// FloorsFor is how many flights cover kcal of debt.
func FloorsFor(a Activity, kcal int, weightKg float64) int {
	m := MinutesFor(a, kcal, weightKg)
	if m <= 0 {
		return 0
	}
	return FloorsForMinutes(a, m)
}

// defaultWeightKG stands in when the profile has no weight yet. The whole
// calculation scales with body mass, so the caller should prefer asking.
const defaultWeightKG = 75.0

// BurnedKcal is the credit for `minutes` of an activity at `weightKg`,
// net of resting metabolism and trimmed per the rules at the top.
func BurnedKcal(a Activity, minutes int, weightKg float64) int {
	if minutes <= 0 {
		return 0
	}
	if weightKg <= 0 {
		weightKg = defaultWeightKG
	}
	net := a.MET - 1
	if net <= 0 {
		return 0
	}
	// The Compendium's kcal/min = MET × 3.5 × kg / 200.
	perMin := net * 3.5 * weightKg / 200
	return int(math.Round(perMin * float64(minutes) * alreadyInTargetFactor))
}

// MinutesFor is the inverse: how long this activity has to last to cover
// kcal. Returns 0 when the activity cannot get there in a sane time.
func MinutesFor(a Activity, kcal int, weightKg float64) int {
	if kcal <= 0 {
		return 0
	}
	if weightKg <= 0 {
		weightKg = defaultWeightKG
	}
	net := a.MET - 1
	if net <= 0 {
		return 0
	}
	perMin := net * 3.5 * weightKg / 200 * alreadyInTargetFactor
	if perMin <= 0 {
		return 0
	}
	return int(math.Ceil(float64(kcal) / perMin))
}

// OnFoot re-rates walking or running for a stated speed and incline with the
// ACSM metabolic equations — the standard for treadmill work, where the
// Compendium's flat-ground rows cannot express a slope:
//
//	walking  VO2 = 0.1·v + 1.8·v·g + 3.5   (v in m/min, g the grade as a fraction)
//	running  VO2 = 0.2·v + 0.9·v·g + 3.5
//
// and MET = VO2 / 3.5. At 5 km/h a 15 % incline is ~9.8 MET against 3.5 on
// the flat. speedKmh 0 keeps the activity's own pace. ok is false for
// anything not on foot or outside sane treadmill settings.
func OnFoot(a Activity, speedKmh, gradePercent float64) (Activity, bool) {
	if a.Kind != "walk" && a.Kind != "walk_fast" && a.Kind != "run" {
		return a, false
	}
	if speedKmh == 0 {
		speedKmh = a.SpeedKmh
	}
	if speedKmh < 1 || speedKmh > 25 || gradePercent < 0 || gradePercent > 40 {
		return a, false
	}
	v := speedKmh * 1000 / 60
	g := gradePercent / 100
	vo2 := 0.1*v + 1.8*v*g + 3.5
	if a.Kind == "run" {
		vo2 = 0.2*v + 0.9*v*g + 3.5
	}
	out := a
	out.MET = vo2 / 3.5
	out.SpeedKmh = speedKmh
	if gradePercent > 0 {
		out.Name = fmt.Sprintf("%s, уклон %s %%", a.Name, trimZero(gradePercent))
	}
	return out, true
}
