package views

import (
	"errors"
	"strings"
	"testing"

	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
)

// The amounts the agent's log_activity accepts, converted to minutes the same way.
func TestResolveActivity(t *testing.T) {
	ok := []struct {
		name    string
		in      ActivityInput
		kind    string
		minutes int
	}{
		{"minutes", ActivityInput{Kind: "bike", Amount: Amount{Minutes: 45}}, "bike", 45},
		{"kilometres at the kind's pace", ActivityInput{Kind: "walk", Amount: Amount{Km: 12}}, "walk", 144},
		{"minutes win over kilometres", ActivityInput{Kind: "run", Amount: Amount{Minutes: 30, Km: 10}}, "run", 30},
		{"flights of stairs", ActivityInput{Kind: "stairs", Amount: Amount{Floors: 150}}, "stairs", profile.MinutesForFloors(mustActivity("stairs"), 150)},
		{"treadmill kilometres at the stated speed", ActivityInput{Kind: "walk", Amount: Amount{Km: 3}, SpeedKmh: 6}, "walk", 30},
	}
	for _, c := range ok {
		act, m, err := ResolveActivity(c.in, false)
		if err != nil || act.Kind != c.kind || m != c.minutes {
			t.Errorf("%s: (%s, %d, %v), want (%s, %d)", c.name, act.Kind, m, err, c.kind, c.minutes)
		}
	}

	act, _, err := ResolveActivity(ActivityInput{Kind: "walk", Amount: Amount{Minutes: 30}, SpeedKmh: 5, InclinePercent: 15}, false)
	if err != nil || act.MET < 9.5 || act.MET > 10.1 || !strings.Contains(act.Title(), "уклон 15 %") {
		t.Errorf("treadmill uphill: %+v %v", act, err)
	}

	bad := []ActivityInput{
		{Kind: "yoga", Amount: Amount{Minutes: 30}},
		{Kind: "strength", Amount: Amount{Km: 10}},
		{Kind: "walk", Amount: Amount{Floors: 100}},
		{Kind: "bike", Amount: Amount{Minutes: 30}, InclinePercent: 5},
		{Kind: "walk", Amount: Amount{Minutes: 30}, InclinePercent: 60},
		{Kind: "walk", Amount: Amount{Minutes: 30}, SpeedKmh: -3},
		{Kind: "walk", Amount: Amount{Minutes: 601}},
		{Kind: "walk", Amount: Amount{Minutes: -5}},
		{Kind: "run", Amount: Amount{Km: 9999}},
		{Kind: "stairs", Amount: Amount{Floors: 99999}},
		{Kind: "walk"},
	}
	for _, in := range bad {
		if _, m, err := ResolveActivity(in, false); err == nil {
			t.Errorf("%+v accepted as %d min", in, m)
		}
	}
	if _, _, err := ResolveActivity(ActivityInput{Kind: "yoga"}, true); !errors.Is(err, ErrUnknownActivity) {
		t.Errorf("unknown kind: %v", err)
	}
	if _, m, err := ResolveActivity(ActivityInput{Kind: "walk"}, true); err != nil || m != 0 {
		t.Errorf("an empty quote is allowed: %d %v", m, err)
	}
	// The limits are spelled as everywhere: grouped digits, the unit on the same line.
	_, _, err = ResolveActivity(ActivityInput{Kind: "stairs", Amount: Amount{Floors: 99999}}, false)
	if err == nil || err.Error() != "Этажей — от 1 до 2\u202f000." {
		t.Errorf("floors refusal %v", err)
	}
	_, _, err = ResolveActivity(ActivityInput{Kind: "run", Amount: Amount{Km: 9999}}, false)
	if err == nil || err.Error() != "Расстояние — от 0,1 до 500\u00a0км." {
		t.Errorf("distance refusal %v", err)
	}
}

func mustActivity(kind string) profile.Activity {
	a, ok := profile.ActivityByKind(kind)
	if !ok {
		panic(kind)
	}
	return a
}

// The numbers of profile's burn_test: an hour of brisk walking at 80 kg is 286 kcal.
func TestQuote(t *testing.T) {
	q := Quote(mustActivity("walk_fast"), 60, 80, 200)
	if q.Kcal != 286 || q.DebtKcal != 200 || q.WouldRepayKcal != 200 {
		t.Errorf("quote %+v", q)
	}
	if q.ToClearDebt.Minutes != profile.MinutesFor(mustActivity("walk_fast"), 200, 80) || q.ToClearDebt.Km == 0 {
		t.Errorf("to clear %+v", q.ToClearDebt)
	}
	// Logging the quoted amount really clears the debt.
	if got := profile.BurnedKcal(mustActivity("walk_fast"), q.ToClearDebt.Minutes, 80); got < 200 {
		t.Errorf("the quoted %d min credit only %d kcal", q.ToClearDebt.Minutes, got)
	}
	none := Quote(mustActivity("strength"), 30, 80, 0)
	if none.WouldRepayKcal != 0 || none.ToClearDebt != (Amount{}) || none.Kcal == 0 {
		t.Errorf("no debt: %+v", none)
	}
	stairs := Quote(mustActivity("stairs"), 0, 80, 300)
	if stairs.Kcal != 0 || stairs.ToClearDebt.Floors == 0 || stairs.ToClearDebt.Km != 0 {
		t.Errorf("stairs %+v", stairs)
	}
}

func TestActivityMessage(t *testing.T) {
	cases := []struct {
		earned, repaid, debt int
		want                 []string
	}{
		{286, 0, 0, []string{"Записал 286", "Долга нет"}},
		{286, 200, 200, []string{"−200", "Насчитал 286", "✅ Долг закрыт"}},
		{100, 100, 300, []string{"−100", "Осталось долга 200"}},
		{300, 300, 300, []string{"−300", "✅ Долг закрыт"}},
	}
	for _, c := range cases {
		msg := strings.ReplaceAll(ActivityMessage(c.earned, c.repaid, c.debt), "\u00a0", " ")
		for _, w := range c.want {
			if !strings.Contains(msg, w) {
				t.Errorf("ActivityMessage(%d, %d, %d) = %q, missing %q", c.earned, c.repaid, c.debt, msg, w)
			}
		}
	}
	if strings.Contains(ActivityMessage(300, 300, 300), "Насчитал") {
		t.Error("an exact repayment needs no remark about the rest")
	}
}

// Health stores name their workout types in their own ways; only honest matches get MET maths.
func TestWorkoutKind(t *testing.T) {
	cases := map[string]string{
		"running":                         "run",
		"HKWorkoutActivityTypeRunning":    "run",
		"EXERCISE_TYPE_RUNNING_TREADMILL": "run",
		"walking":                         "walk",
		"hiking":                          "walk_fast",
		"cycling":                         "bike",
		"EXERCISE_TYPE_BIKING_STATIONARY": "bike",
		"swimming":                        "swim",
		"EXERCISE_TYPE_SWIMMING_POOL":     "swim",
		"stairClimbing":                   "stairs",
		"EXERCISE_TYPE_STAIR_CLIMBING":    "stairs",
		"elliptical":                      "elliptical",
		"traditionalStrengthTraining":     "strength",
		"EXERCISE_TYPE_WEIGHTLIFTING":     "strength",
		"yoga":                            "",
		"dance":                           "",
		"":                                "",
	}
	for in, want := range cases {
		if got := WorkoutKind(in); got != want {
			t.Errorf("WorkoutKind(%q) = %q, want %q", in, got, want)
		}
	}
}

func TestWorkoutCredit(t *testing.T) {
	if got := WorkoutCredit(312.5, "run", 30, 80); got != 266 { // 312.5 × 0.85 = 265.6
		t.Errorf("measured energy: %d, want 266", got)
	}
	if got, want := WorkoutCredit(0, "run", 30, 80), profile.BurnedKcal(mustActivity("run"), 30, 80); got != want {
		t.Errorf("MET maths: %d, want %d", got, want)
	}
	if WorkoutCredit(0, "", 60, 80) != 0 || WorkoutCredit(0, "run", 30, 0) != 0 || WorkoutCredit(0, "run", 0, 80) != 0 {
		t.Error("no measured energy and no honest maths: no credit")
	}
	if WorkoutTitle("  Вечерний бег ", "run") != "Вечерний бег" || WorkoutTitle("", "bike") != "Велосипед" || WorkoutTitle("", "") != "Тренировка" {
		t.Error("titles")
	}
}
