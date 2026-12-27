package profile

import "math"

// FiberGoalG returns a daily dietary-fibre target in grams. IOM/USDA use
// 14 g per 1000 kcal of intake; EFSA's adequate intake for adults is 25 g.
// We take the kcal-scaled value but never go below 25 g (and 25 g when no
// kcal target is set).
func FiberGoalG(kcalTarget int) int {
	if kcalTarget <= 0 {
		return 25
	}
	g := int(math.Round(float64(kcalTarget) * 14 / 1000))
	if g < 25 {
		g = 25
	}
	return g
}
