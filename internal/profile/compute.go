// Package profile turns a user's anthropometric inputs + goal into a daily
// calorie + macro target. Formula choices are conservative / well-known so
// the bot can explain the result without surprises.
package profile

import (
	"math"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// defaultActivity used when the profile doesn't have an explicit value yet
// (pre-activity-wizard rollout). Light activity, conservative middle.
const defaultActivity = 1.4

// Compute applies Mifflin–St Jeor BMR + activity multiplier + goal delta and
// derives the macro split.
//   - Protein: 1.8 g per kg of bodyweight (common sport-nutrition default).
//   - Fat: ~27 % of kcal (≈ 0.27 × kcal / 9).
//   - Carbs: whatever calories are left after protein + fat.
//
// Goal:
//
//	"lose_mild" → kcal × 0.90   (~10 % deficit, мягкий)
//	"lose"      → kcal × 0.85   (~15 % deficit, стандарт)
//	"lose_hard" → kcal × 0.75   (~25 % deficit, агрессивный — не дольше 8 нед)
//	"maintain"  → kcal × 1.00
//	"gain"      → kcal × 1.10   (~10 % surplus)
//
// Anything unknown is treated as maintain.
func Compute(p domain.Profile) domain.DailyTargets {
	tdee := bmr(p) * activityOf(p)

	kcal := tdee
	switch p.Goal {
	case "lose_mild":
		kcal = tdee * 0.90
	case "lose":
		kcal = tdee * 0.85
	case "lose_hard":
		kcal = tdee * 0.75
	case "gain":
		kcal = tdee * 1.10
	}

	protein := p.WeightKG * 1.8
	fat := kcal * 0.27 / 9
	carbs := (kcal - protein*4 - fat*9) / 4
	if carbs < 0 {
		carbs = 0
	}

	return domain.DailyTargets{
		Kcal:     int(math.Round(kcal)),
		ProteinG: int(math.Round(protein)),
		FatG:     int(math.Round(fat)),
		CarbsG:   int(math.Round(carbs)),
	}
}

// Debug returns a short human-readable explanation of how the targets were
// derived. Bot uses it in the confirmation message.
func Debug(p domain.Profile, t domain.DailyTargets) string {
	b, activity := bmr(p), activityOf(p)
	tdee := b * activity
	return "BMR (Mifflin–St Jeor) = " +
		i(b) + " ккал, активность ×" + ftoa(activity) + " (" + ActivityRu(activity) +
		") ⇒ TDEE = " + i(tdee) + " ккал, цель «" + goalRu(p.Goal) +
		"» ⇒ норма " + i(float64(t.Kcal)) + " ккал."
}

// Maintenance is the daily energy expenditure the profile implies — BMR ×
// activity, the intake at which weight holds still. The weight estimate
// measures every day against it. 0 when the profile is not filled in: there
// is nothing honest to measure against then.
func Maintenance(p domain.Profile) float64 {
	if !p.IsSet() {
		return 0
	}
	return bmr(p) * activityOf(p)
}

// bmr is the Mifflin–St Jeor basal metabolic rate, kcal/day.
func bmr(p domain.Profile) float64 {
	b := 10*p.WeightKG + 6.25*float64(p.HeightCM) - 5*float64(p.Age)
	if p.Gender == "f" {
		return b - 161
	}
	return b + 5
}

func activityOf(p domain.Profile) float64 {
	if p.Activity <= 0 {
		return defaultActivity
	}
	return p.Activity
}

// ActivityRu returns the Russian label for a PAL multiplier value.
func ActivityRu(a float64) string {
	switch {
	case a <= 1.25:
		return "сидячий"
	case a <= 1.4:
		return "лёгкий"
	case a <= 1.6:
		return "средний"
	case a <= 1.8:
		return "высокий"
	default:
		return "очень высокий"
	}
}

func ftoa(f float64) string {
	whole := int(f)
	frac := int(math.Round((f - float64(whole)) * 100))
	if frac == 0 {
		return itoa(whole)
	}
	s := itoa(whole) + "."
	if frac < 10 {
		s += "0"
	}
	return s + itoa(frac)
}

func goalRu(g string) string {
	switch g {
	case "lose_mild":
		return "похудеть мягко (-10%)"
	case "lose":
		return "похудеть (-15%)"
	case "lose_hard":
		return "похудеть быстро (-25%)"
	case "gain":
		return "набрать (+10%)"
	default:
		return "поддерживать"
	}
}

func i(x float64) string { return itoa(int(math.Round(x))) }

// itoa avoids the strconv import — keeps this file dependency-free apart
// from domain. (Trivial tradeoff.)
func itoa(n int) string {
	if n == 0 {
		return "0"
	}
	neg := n < 0
	if neg {
		n = -n
	}
	var buf [20]byte
	i := len(buf)
	for n > 0 {
		i--
		buf[i] = byte('0' + n%10)
		n /= 10
	}
	if neg {
		i--
		buf[i] = '-'
	}
	return string(buf[i:])
}
