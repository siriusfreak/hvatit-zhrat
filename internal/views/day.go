// Package views holds the diary computations the Telegram bot does inline (internal/bot) as
// transport-neutral functions: the day view with its traffic lights, the carry-over plan, the bank,
// the activity maths, the progress report and the receipt checks. The gRPC API (internal/rpc) builds
// its answers from them, so the app and the bot show the same numbers for the same diary.
//
// Calendar days are civil dates: a time.Time at UTC midnight (see Date). Instants stay in the user's
// zone where the time of day matters (the eating day of the lights).
package views

import (
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
)

// Light is a traffic light of the day view.
type Light int

const (
	LightNone   Light = iota // no target, or nothing logged to compare with it
	LightGreen               // on budget / on pace
	LightYellow              // a little over the budget / a little behind the pace
	LightRed                 // well over / well behind
)

// The eating day used for pacing goals (internal/bot/traffic.go): 07:00–22:00 local, and before
// 07:00 a goal still expects a little.
const (
	EatingDayStartHour = 7
	EatingDayEndHour   = 22
	MinDayProgress     = 0.15
)

// Budget tolerances: up to +10 % kcal and +15 % fat or carbs is yellow, more is red.
const (
	KcalTolerance  = 0.10
	MacroTolerance = 0.15
)

// Date is the civil date of t in t's own location, as UTC midnight: the canonical form of a calendar
// day in this package and in the store (pgx scans DATE columns the same way).
func Date(t time.Time) time.Time {
	y, m, d := t.Date()
	return time.Date(y, m, d, 0, 0, 0, 0, time.UTC)
}

// DaysBetween is the number of calendar days from a to b (both civil dates).
func DaysBetween(a, b time.Time) int {
	return int(Date(b).Sub(Date(a)).Hours() / 24)
}

// DayStart is local midnight of the civil date day in loc.
func DayStart(day time.Time, loc *time.Location) time.Time {
	y, m, d := day.Date()
	return time.Date(y, m, d, 0, 0, 0, 0, loc)
}

// DayProgress is how much of the eating day has passed at nowLocal, clamped to [MinDayProgress, 1]:
// the expectation the goal lights compare with (the bot's dayProgress).
func DayProgress(nowLocal time.Time) float64 {
	p := eatingDayShare(nowLocal)
	if p < MinDayProgress {
		return MinDayProgress
	}
	if p > 1 {
		return 1
	}
	return p
}

// DayShare is the unclamped share of the eating day gone at nowLocal, in [0, 1], for "on track"
// displays: 0 before 07:00, 1 after 22:00.
func DayShare(nowLocal time.Time) float64 {
	p := eatingDayShare(nowLocal)
	if p < 0 {
		return 0
	}
	if p > 1 {
		return 1
	}
	return p
}

func eatingDayShare(nowLocal time.Time) float64 {
	start := time.Date(nowLocal.Year(), nowLocal.Month(), nowLocal.Day(), EatingDayStartHour, 0, 0, 0, nowLocal.Location())
	end := time.Date(nowLocal.Year(), nowLocal.Month(), nowLocal.Day(), EatingDayEndHour, 0, 0, 0, nowLocal.Location())
	return nowLocal.Sub(start).Hours() / end.Sub(start).Hours()
}

// LightCap rates consumption against a budget (kcal, fat, carbs): within the target is green, up to
// tol above it yellow, more red; LightNone without a target.
func LightCap(consumed, target, tol float64) Light {
	if target <= 0 {
		return LightNone
	}
	r := consumed / target
	switch {
	case r <= 1.0:
		return LightGreen
	case r <= 1.0+tol:
		return LightYellow
	default:
		return LightRed
	}
}

// LightFloor rates progress towards a goal (protein, fibre, water) against target×progress expected by
// now: ≥ 90 % of it is green, ≥ 60 % yellow, less red; LightNone without a target or an expectation.
func LightFloor(consumed, target, progress float64) Light {
	if target <= 0 {
		return LightNone
	}
	expected := target * progress
	if expected <= 0 {
		return LightNone
	}
	r := consumed / expected
	switch {
	case r >= 0.9:
		return LightGreen
	case r >= 0.6:
		return LightYellow
	default:
		return LightRed
	}
}

// Totals are the eaten energy and macronutrients of a day.
type Totals struct {
	Kcal, ProteinG, FatG, CarbsG, FiberG float64
}

// DayInput is what the day view is computed from.
type DayInput struct {
	Day            time.Time // the civil date shown
	Now            time.Time // the current instant in the user's zone
	Targets        domain.DailyTargets
	AdjustmentKcal int     // Σ day_adjustments of Day (the bank)
	WeightKG       float64 // profile weight, for the water goal
	Totals         Totals
	Entries        int // meals logged on Day
	WaterML        int // water of Day, meals' water included
}

// DayTargets are the targets of one day.
type DayTargets struct {
	BaseKcal       int // users.daily_kcal
	AdjustmentKcal int // the bank's correction of this day
	EffectiveKcal  int // base + adjustment; 0 without targets
	ProteinG       int
	FatG           int
	CarbsG         int
	FiberG         int // profile.FiberGoalG of the base target
	WaterML        int // profile.WaterGoalML of the weight
}

// DayLights are the six lights of the day view.
type DayLights struct {
	Kcal, Protein, Fat, Carbs, Fiber, Water Light
}

// DayView is the computed side of a day: targets, what is left and the lights.
type DayView struct {
	TargetsSet    bool
	Targets       DayTargets
	RemainingKcal float64 // effective − eaten; negative = over; 0 without targets
	Lights        DayLights
	// Progress is the share of the eating day gone (DayShare): 1 for a past day, 0 for a future one.
	Progress float64
	IsToday  bool
}

// Day computes the day view the way the bot's /today does (internal/bot/commands.go formatTodayHTML):
//   - kcal, fat and carbs are budgets (LightCap with 10 % / 15 % / 15 % tolerance), kcal against the
//     effective target of the day;
//   - protein, fibre and water are goals paced through the eating day (LightFloor): today against the
//     share of 07:00–22:00 gone (at least 15 %), a past day against the whole target;
//   - nothing logged at all shows no lights; without meals only water is rated; without targets the
//     food lights stay off (the fibre goal belongs to the targets, as in the bot).
//
// A future day has no expectation yet: its goal lights stay off.
func Day(in DayInput) DayView {
	today := Date(in.Now)
	day := Date(in.Day)
	v := DayView{
		TargetsSet: in.Targets.IsSet(),
		IsToday:    day.Equal(today),
		Targets: DayTargets{
			BaseKcal:       in.Targets.Kcal,
			AdjustmentKcal: in.AdjustmentKcal,
			ProteinG:       in.Targets.ProteinG,
			FatG:           in.Targets.FatG,
			CarbsG:         in.Targets.CarbsG,
			FiberG:         profile.FiberGoalG(in.Targets.Kcal),
			WaterML:        profile.WaterGoalML(in.WeightKG),
		},
	}
	if v.TargetsSet {
		v.Targets.EffectiveKcal = in.Targets.Kcal + in.AdjustmentKcal
		v.RemainingKcal = float64(v.Targets.EffectiveKcal) - in.Totals.Kcal
	}

	// The pace the goals are judged against.
	var pace float64
	switch {
	case v.IsToday:
		pace = DayProgress(in.Now)
		v.Progress = DayShare(in.Now)
	case day.Before(today):
		pace = 1
		v.Progress = 1
	default: // a future day: nothing is expected yet
		pace = 0
		v.Progress = 0
	}

	if in.Entries == 0 && in.WaterML == 0 {
		return v // nothing logged: nothing to rate
	}
	v.Lights.Water = LightFloor(float64(in.WaterML), float64(v.Targets.WaterML), pace)
	if in.Entries == 0 || !v.TargetsSet {
		return v
	}
	v.Lights.Kcal = LightCap(in.Totals.Kcal, float64(v.Targets.EffectiveKcal), KcalTolerance)
	v.Lights.Protein = LightFloor(in.Totals.ProteinG, float64(in.Targets.ProteinG), pace)
	v.Lights.Fat = LightCap(in.Totals.FatG, float64(in.Targets.FatG), MacroTolerance)
	v.Lights.Carbs = LightCap(in.Totals.CarbsG, float64(in.Targets.CarbsG), MacroTolerance)
	v.Lights.Fiber = LightFloor(in.Totals.FiberG, float64(v.Targets.FiberG), pace)
	return v
}

// SummaryKcalLight is the one light of a day in a list of days: the kcal budget against the
// effective target, off when nothing was eaten or there is no target.
func SummaryKcalLight(eatenKcal float64, entries, effectiveKcal int, targetsSet bool) Light {
	if entries == 0 || !targetsSet {
		return LightNone
	}
	return LightCap(eatenKcal, float64(effectiveKcal), KcalTolerance)
}

// Remaining is what is left of today's norm for the recipe: whole numbers as the bot's /recipe
// computes them (target − round(eaten)), fibre against its goal.
type Remaining struct {
	Kcal, ProteinG, FatG, CarbsG, FiberG int
}

// RemainingOf computes Remaining from the base targets, today's adjustment and today's totals.
func RemainingOf(t domain.DailyTargets, adjustmentKcal int, eaten Totals) Remaining {
	return Remaining{
		Kcal:     t.Kcal + adjustmentKcal - roundHalfUp(eaten.Kcal),
		ProteinG: t.ProteinG - roundHalfUp(eaten.ProteinG),
		FatG:     t.FatG - roundHalfUp(eaten.FatG),
		CarbsG:   t.CarbsG - roundHalfUp(eaten.CarbsG),
		FiberG:   profile.FiberGoalG(t.Kcal) - roundHalfUp(eaten.FiberG),
	}
}

// roundHalfUp is the bot's int(x+0.5) for non-negative amounts.
func roundHalfUp(x float64) int { return int(x + 0.5) }
