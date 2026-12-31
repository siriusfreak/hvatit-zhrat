package views

import (
	"fmt"
	"math"
	"strings"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
)

// Ranges of the bot's profile wizard (internal/bot/profilewiz.go).
const (
	MinHeightCM, MaxHeightCM = 100, 250
	MinWeightKG, MaxWeightKG = 30.0, 300.0
	MinAge, MaxAge           = 10, 100
	MinActivity, MaxActivity = 1.0, 2.5
	// Manual targets (the bot's `/profile 2200 150 70 250` takes any whole numbers ≥ 0): kcal must be set.
	MaxManualKcal  = 10000
	MaxManualMacro = 1000
)

// Goals are the wizard's goals in its order.
var Goals = []string{"lose_mild", "lose", "lose_hard", "maintain", "gain"}

// ProfileError is a user-presentable reason a profile was refused: Msg in Russian (the bot's), En for the app's
// English (ADR-0003).
type ProfileError struct{ Msg, En string }

func (e *ProfileError) Error() string { return e.Msg }

// NormalizeProfile rounds what the database keeps (weight NUMERIC(5,1), activity NUMERIC(4,3)) before the
// targets are computed from it, so the stored profile and its targets always agree.
func NormalizeProfile(p domain.Profile) domain.Profile {
	p.WeightKG = math.Round(p.WeightKG*10) / 10
	p.Activity = math.Round(p.Activity*1000) / 1000
	p.Gender = strings.TrimSpace(p.Gender)
	p.Goal = strings.TrimSpace(p.Goal)
	return p
}

// ValidateProfile checks every field against the wizard's ranges.
func ValidateProfile(p domain.Profile) error {
	switch {
	case p.HeightCM < MinHeightCM || p.HeightCM > MaxHeightCM:
		return &ProfileError{fmt.Sprintf("Рост — от %d до %s.", MinHeightCM, UnitString(MaxHeightCM, "см")),
			fmt.Sprintf("Height is %d to %d\u00a0cm.", MinHeightCM, MaxHeightCM)}
	case math.IsNaN(p.WeightKG) || p.WeightKG < MinWeightKG || p.WeightKG > MaxWeightKG:
		return &ProfileError{fmt.Sprintf("Вес — от %d до %s.", int(MinWeightKG), UnitString(int(MaxWeightKG), "кг")),
			fmt.Sprintf("Weight is %d to %d\u00a0kg.", int(MinWeightKG), int(MaxWeightKG))}
	case p.Age < MinAge || p.Age > MaxAge:
		return &ProfileError{fmt.Sprintf("Возраст — от %d до %s.", MinAge, UnitString(MaxAge, "лет")),
			fmt.Sprintf("Age is %d to %d.", MinAge, MaxAge)}
	case p.Gender != "m" && p.Gender != "f":
		return &ProfileError{"Укажите пол — от него зависит формула расхода.", "Choose your sex — the burn formula depends on it."}
	case !validGoal(p.Goal):
		return &ProfileError{"Выберите цель: похудеть, держать вес или набрать.", "Choose a goal: lose, keep or gain weight."}
	case math.IsNaN(p.Activity) || p.Activity < MinActivity || p.Activity > MaxActivity:
		return &ProfileError{"Уровень активности — множитель от 1,0 до 2,5 (обычно 1,2–1,9).", "The activity level is a multiplier from 1.0 to 2.5 (usually 1.2–1.9)."}
	}
	return nil
}

func validGoal(g string) bool {
	for _, v := range Goals {
		if g == v {
			return true
		}
	}
	return false
}

// ValidateManualTargets checks targets typed by hand: kcal is required, the rest may be zero.
func ValidateManualTargets(t domain.DailyTargets) error {
	switch {
	case t.Kcal <= 0 || t.Kcal > MaxManualKcal:
		return &ProfileError{fmt.Sprintf("Калории — от 1 до %s в день.", IntString(MaxManualKcal)),
			fmt.Sprintf("Calories are 1 to %d a day.", MaxManualKcal)}
	case t.ProteinG < 0 || t.FatG < 0 || t.CarbsG < 0 ||
		t.ProteinG > MaxManualMacro || t.FatG > MaxManualMacro || t.CarbsG > MaxManualMacro:
		return &ProfileError{fmt.Sprintf("Белки, жиры и углеводы — от 0 до %s г.", IntString(MaxManualMacro)),
			fmt.Sprintf("Protein, fat and carbs are 0 to %d\u00a0g.", MaxManualMacro)}
	}
	return nil
}

// Derived is what a profile gives: the targets (profile.Compute) and the numbers behind them.
type Derived struct {
	Targets     domain.DailyTargets
	BMR         int // Mifflin–St Jeor, kcal/day
	TDEE        int // BMR × activity: maintenance
	FiberGoalG  int
	WaterGoalML int
	Explanation string
}

// DeriveTargets computes the targets exactly as the bot's wizard (profile.Compute) and explains them.
func DeriveTargets(p domain.Profile) Derived {
	t := profile.Compute(p)
	bmr := BMR(p)
	act := ActivityOrDefault(p.Activity)
	tdee := bmr * act
	return Derived{
		Targets:     t,
		BMR:         int(math.Round(bmr)),
		TDEE:        int(math.Round(tdee)),
		FiberGoalG:  profile.FiberGoalG(t.Kcal),
		WaterGoalML: profile.WaterGoalML(p.WeightKG),
		Explanation: fmt.Sprintf("BMR (Миффлин — Сан-Жеор) = %s, активность ×%s (%s) ⇒ TDEE = %s, цель «%s» ⇒ норма %s.",
			KcalString(int(math.Round(bmr))), DecimalString(act, 3), profile.ActivityRu(act),
			KcalString(int(math.Round(tdee))), GoalTitle(p.Goal), KcalString(t.Kcal)),
	}
}

// BMR is the Mifflin–St Jeor basal metabolic rate the profile package uses, kcal/day.
func BMR(p domain.Profile) float64 {
	b := 10*p.WeightKG + 6.25*float64(p.HeightCM) - 5*float64(p.Age)
	if p.Gender == "f" {
		return b - 161
	}
	return b + 5
}

// ActivityOrDefault is the multiplier the profile package applies: ×1.4 until one is set.
func ActivityOrDefault(a float64) float64 {
	if a <= 0 {
		return 1.4
	}
	return a
}

// GoalTitle names a goal for people.
func GoalTitle(g string) string {
	switch g {
	case "lose_mild":
		return "похудеть мягко (−10 %)"
	case "lose":
		return "похудеть (−15 %)"
	case "lose_hard":
		return "похудеть быстро (−25 %)"
	case "gain":
		return "набрать (+10 %)"
	}
	return "держать вес"
}
