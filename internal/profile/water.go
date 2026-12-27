package profile

// WaterGoalML returns a daily water target in millilitres: roughly 33 ml per
// kg of body weight, rounded down to 100 ml and never below 1500; 2000 ml
// when the weight is unknown.
func WaterGoalML(weightKG float64) int {
	if weightKG <= 0 {
		return 2000
	}
	g := int(weightKG * 33)
	g -= g % 100
	if g < 1500 {
		g = 1500
	}
	return g
}
