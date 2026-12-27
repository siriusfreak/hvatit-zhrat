package bot

import "time"

// Traffic-light glyphs for the daily summary. Two semantics:
//   - lightCap:   the target is a BUDGET (kcal, fat, carbs) — being under is
//     always fine, over is yellow, well over is red;
//   - lightFloor: the target is a GOAL to reach (protein, water) — judged
//     against the share of the eating day that has already passed, so a
//     morning check-in isn't a wall of red.
const (
	lightGreen  = "🟢 "
	lightYellow = "🟡 "
	lightRed    = "🔴 "
)

// Eating day used for pacing goals: 07:00–22:00 local.
const (
	eatingDayStartHour = 7
	eatingDayEndHour   = 22
	minDayProgress     = 0.15 // before 07:00 expect at least a bit
)

// dayProgress returns how much of the eating day has elapsed at nowLocal,
// clamped to [minDayProgress, 1].
func dayProgress(nowLocal time.Time) float64 {
	start := time.Date(nowLocal.Year(), nowLocal.Month(), nowLocal.Day(), eatingDayStartHour, 0, 0, 0, nowLocal.Location())
	end := time.Date(nowLocal.Year(), nowLocal.Month(), nowLocal.Day(), eatingDayEndHour, 0, 0, 0, nowLocal.Location())
	p := nowLocal.Sub(start).Hours() / end.Sub(start).Hours()
	if p < minDayProgress {
		return minDayProgress
	}
	if p > 1 {
		return 1
	}
	return p
}

// lightCap rates consumption against a budget; tol is the yellow band above
// 100% (0.10 = up to +10% is yellow). Empty when there is no target.
func lightCap(consumed, target, tol float64) string {
	if target <= 0 {
		return ""
	}
	r := consumed / target
	switch {
	case r <= 1.0:
		return lightGreen
	case r <= 1.0+tol:
		return lightYellow
	default:
		return lightRed
	}
}

// lightFloor rates progress towards a goal, expecting target×progress by now:
// ≥90% of expected is green, ≥60% yellow, less is red.
func lightFloor(consumed, target, progress float64) string {
	if target <= 0 {
		return ""
	}
	expected := target * progress
	if expected <= 0 {
		return ""
	}
	r := consumed / expected
	switch {
	case r >= 0.9:
		return lightGreen
	case r >= 0.6:
		return lightYellow
	default:
		return lightRed
	}
}
