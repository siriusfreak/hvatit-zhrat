package views

import (
	"errors"
	"fmt"
	"math"
	"strings"
	"unicode"

	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
)

// Activity maths (internal/profile/burn.go): the credit of a workout is net of resting metabolism and
// trimmed for what the profile's activity multiplier already contains. The checks below are the ones
// of the agent's log_activity tool (internal/agent/tools.go), so the app and the bot accept the same
// workouts and credit them the same.
const (
	MaxActivityMinutes = 600
	MaxActivityKm      = 500
	MaxActivityFloors  = 2000
	// HealthActiveEnergyFactor trims the active energy a watch measured the same way BurnedKcal trims
	// the MET maths: the activity multiplier of the norm already contains everyday movement. Active
	// energy is already net of rest, so only this factor applies.
	HealthActiveEnergyFactor = 0.85
	// MaxWorkoutMinutes bounds one imported workout (a health store may report a whole-day session).
	MaxWorkoutMinutes = 24 * 60
)

// Amount is one of minutes, kilometres or flights of stairs.
type Amount struct {
	Minutes int
	Km      float64
	Floors  int
}

// ActivityInput is a workout as the person states it.
type ActivityInput struct {
	Kind           string
	Amount         Amount
	SpeedKmh       float64 // treadmill or hill: walking and running only
	InclinePercent float64
}

// ErrUnknownActivity is returned for a kind that is not in profile.Activities().
var ErrUnknownActivity = errors.New("не знаю такую активность — выберите из списка")

// ActivityError is a user-presentable reason the input was refused: Msg in Russian (the bot's), En for the
// app's English (ADR-0003).
type ActivityError struct{ Msg, En string }

func (e *ActivityError) Error() string { return e.Msg }

func refuse(ru, en string, args ...any) error {
	return &ActivityError{Msg: fmt.Sprintf(ru, args...), En: fmt.Sprintf(en, args...)}
}

// refuseNamed is refuse for a text that names the activity: its Russian name in ru, its English one in en.
func refuseNamed(ru, en, nameRU, nameEN string) error {
	return &ActivityError{Msg: fmt.Sprintf(ru, nameRU), En: fmt.Sprintf(en, nameEN)}
}

// ResolveActivity turns the input into the activity (re-rated by speed and incline on foot) and the
// minutes everything downstream works in. Minutes win when several amounts are given, then kilometres,
// then flights — as in the agent's tool. allowEmpty accepts no amount at all (a quote of "what clears
// the debt" before the person picked how much).
func ResolveActivity(in ActivityInput, allowEmpty bool) (profile.Activity, int, error) {
	act, ok := profile.ActivityByKind(strings.TrimSpace(in.Kind))
	if !ok {
		return profile.Activity{}, 0, ErrUnknownActivity
	}
	if in.SpeedKmh < 0 || in.InclinePercent < 0 || math.IsNaN(in.SpeedKmh) || math.IsNaN(in.InclinePercent) {
		return act, 0, refuse("Скорость и уклон не бывают отрицательными.", "Speed and incline can't be negative.")
	}
	if in.SpeedKmh > 0 || in.InclinePercent > 0 {
		onFoot, ok := profile.OnFoot(act, in.SpeedKmh, in.InclinePercent)
		if !ok {
			return act, 0, refuse("Скорость и уклон считаются только для ходьбы, быстрой ходьбы и бега: скорость 1–25 км/ч, уклон 0–40 %%.",
				"Speed and incline count only for walking, brisk walking and running: speed 1–25 km/h, incline 0–40%%.")
		}
		act = onFoot
	}
	a := in.Amount
	if a.Minutes < 0 || a.Km < 0 || a.Floors < 0 || math.IsNaN(a.Km) {
		return act, 0, refuse("Объём тренировки не бывает отрицательным.", "A workout's amount can't be negative.")
	}
	minutes := a.Minutes
	if minutes == 0 && a.Km > 0 {
		if act.SpeedKmh <= 0 {
			return act, 0, refuseNamed("Километры не считаются для «%s» — укажите минуты.", "Kilometers don't count for %s — give minutes.", act.Name, act.NameEN())
		}
		if a.Km > MaxActivityKm {
			return act, 0, &ActivityError{Msg: fmt.Sprintf("Расстояние — от 0,1 до %s.", UnitString(MaxActivityKm, "км")),
				En: fmt.Sprintf("Distance is 0.1 to %v\u00a0km.", MaxActivityKm)}
		}
		minutes = profile.MinutesForDistance(act, a.Km)
	}
	if minutes == 0 && a.Floors > 0 {
		if !act.Floors {
			return act, 0, refuseNamed("Этажи считаются только для лестничного тренажёра, а не для «%s» — укажите минуты.", "Floors count only for the stair climber, not for %s — give minutes.", act.Name, act.NameEN())
		}
		if a.Floors > MaxActivityFloors {
			return act, 0, &ActivityError{Msg: fmt.Sprintf("Этажей — от 1 до %s.", IntString(MaxActivityFloors)),
				En: fmt.Sprintf("Floors are 1 to %d.", MaxActivityFloors)}
		}
		minutes = profile.MinutesForFloors(act, a.Floors)
	}
	if minutes == 0 && allowEmpty && a.Minutes == 0 && a.Km == 0 && a.Floors == 0 {
		return act, 0, nil
	}
	if minutes <= 0 || minutes > MaxActivityMinutes {
		return act, 0, refuse("Нужен объём: от 1 до %s минут, километры для ходьбы, бега, велосипеда и плавания или этажи для лестничного тренажёра.",
			"It needs an amount: 1 to %s minutes, kilometers for walking, running, cycling and swimming, or floors for the stair climber.", IntString(MaxActivityMinutes))
	}
	return act, minutes, nil
}

// SupportsIncline reports whether speed and incline apply to the kind (profile.OnFoot).
func SupportsIncline(kind string) bool {
	return kind == "walk" || kind == "walk_fast" || kind == "run"
}

// ActivityQuote is what a workout would credit against the debt standing now.
type ActivityQuote struct {
	Minutes        int
	Kcal           int // profile.BurnedKcal
	DebtKcal       int
	WouldRepayKcal int    // min(kcal, debt)
	ToClearDebt    Amount // of this activity; zero without a debt
}

// Quote computes the credit of minutes of act at weightKG and what clears debt.
func Quote(act profile.Activity, minutes int, weightKG float64, debt int) ActivityQuote {
	q := ActivityQuote{Minutes: minutes, DebtKcal: max(debt, 0)}
	if minutes > 0 {
		q.Kcal = profile.BurnedKcal(act, minutes, weightKG)
	}
	q.WouldRepayKcal = min(q.Kcal, q.DebtKcal)
	q.ToClearDebt = ToClearDebt(act, q.DebtKcal, weightKG)
	return q
}

// ToClearDebt is the amount of act that covers debt: the duration, and the distance or the flights
// for activities measured in them.
func ToClearDebt(act profile.Activity, debt int, weightKG float64) Amount {
	m := profile.MinutesFor(act, debt, weightKG)
	if m <= 0 {
		return Amount{}
	}
	out := Amount{Minutes: m}
	switch act.Unit() {
	case profile.UnitDistance:
		out.Km = math.Round(profile.DistanceKm(act, m)*100) / 100
	case profile.UnitFloors:
		out.Floors = profile.FloorsForMinutes(act, m)
	}
	return out
}

// ActivityMessage is the answer to a logged workout, in the bot's words (internal/bot/burn.go
// applyBurn), for the app's toast.
func ActivityMessage(earned, repaid, debtBefore int) string {
	if debtBefore <= 0 {
		return fmt.Sprintf("Записал %s движения. Долга нет, так что норма не меняется, но в расчёт веса это войдёт.", KcalString(earned))
	}
	left := debtBefore - repaid
	msg := fmt.Sprintf("−%s долга.", KcalString(repaid))
	if repaid < earned {
		msg += fmt.Sprintf(" Насчитал %s, но долга оставалось только %s — остальное в норму не добавляю, в расчёт веса оно войдёт.",
			KcalString(earned), KcalString(repaid))
	}
	if left > 0 {
		return msg + fmt.Sprintf(" Осталось долга %s.", KcalString(left))
	}
	return msg + " ✅ Долг закрыт."
}

// WorkoutKind maps a health store's activity type ("running", "HKWorkoutActivityTypeCycling",
// "EXERCISE_TYPE_BIKING_STATIONARY", …) to one of profile.Activities(), or "" when none fits honestly
// (yoga, dance, ball games): those are kept in the journal and credited only by measured energy.
func WorkoutKind(platformType string) string {
	s := strings.ToLower(platformType)
	s = strings.TrimPrefix(s, "hkworkoutactivitytype")
	s = strings.TrimPrefix(s, "exercise_type_")
	s = strings.Map(func(r rune) rune {
		if unicode.IsLetter(r) {
			return r
		}
		return -1
	}, s)
	switch {
	case s == "":
		return ""
	case strings.Contains(s, "elliptical"):
		return "elliptical"
	case strings.Contains(s, "stair"), strings.Contains(s, "stepper"), strings.Contains(s, "steptraining"):
		return "stairs"
	case strings.Contains(s, "swim"):
		return "swim"
	case strings.Contains(s, "cycl"), strings.Contains(s, "bik"):
		return "bike"
	case strings.Contains(s, "run"), strings.Contains(s, "jog"):
		return "run"
	case strings.Contains(s, "hik"):
		return "walk_fast"
	case strings.Contains(s, "walk"):
		return "walk"
	case strings.Contains(s, "strength"), strings.Contains(s, "weightlifting"), strings.Contains(s, "crosstraining"),
		strings.Contains(s, "calisthenics"):
		return "strength"
	}
	return ""
}

// WorkoutCredit is the credit of an imported workout: measured active energy × 0.85 when the watch
// knows it, else the MET maths of the mapped kind over its minutes at weightKG, else nothing (an
// unknown kind, or no body weight: under-crediting is the safe direction).
func WorkoutCredit(activeKcal float64, kind string, minutes int, weightKG float64) int {
	if activeKcal > 0 && !math.IsInf(activeKcal, 0) {
		return int(math.Round(activeKcal * HealthActiveEnergyFactor))
	}
	if weightKG <= 0 || minutes <= 0 {
		return 0
	}
	act, ok := profile.ActivityByKind(kind)
	if !ok {
		return 0
	}
	return profile.BurnedKcal(act, minutes, weightKG)
}

// WorkoutTitle is what the journal calls an imported workout: its own title, else our name for the
// kind (without the assumed pace — the watch measured the real one), else «Тренировка».
func WorkoutTitle(title, kind string) string {
	if t := strings.TrimSpace(title); t != "" {
		if r := []rune(t); len(r) > 80 {
			t = string(r[:80])
		}
		return t
	}
	if act, ok := profile.ActivityByKind(kind); ok {
		return act.Name
	}
	return "Тренировка"
}
