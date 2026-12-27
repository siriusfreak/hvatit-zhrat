package views

import (
	"strings"
	"testing"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
)

var exampleProfile = domain.Profile{HeightCM: 180, WeightKG: 80, Age: 35, Gender: "m", Goal: "lose", Activity: 1.4}

// The notes' example: BMR 1755, TDEE 2457, 2088 kcal, P 144 / F 63 / C 237, fibre 29 g, water 2600 ml.
func TestDeriveTargets(t *testing.T) {
	d := DeriveTargets(exampleProfile)
	if d.Targets != (domain.DailyTargets{Kcal: 2088, ProteinG: 144, FatG: 63, CarbsG: 237}) {
		t.Errorf("targets %+v", d.Targets)
	}
	if d.BMR != 1755 || d.TDEE != 2457 || d.FiberGoalG != 29 || d.WaterGoalML != 2600 {
		t.Errorf("derived %+v", d)
	}
	ex := strings.ReplaceAll(strings.ReplaceAll(d.Explanation, "\u202f", " "), "\u00a0", " ")
	for _, want := range []string{"1 755 ккал", "×1,4", "лёгкий", "2 457 ккал", "похудеть (−15 %)", "2 088 ккал"} {
		if !strings.Contains(ex, want) {
			t.Errorf("explanation %q lacks %q", ex, want)
		}
	}
}

// BMR × activity is bit for bit the maintenance the progress estimate uses.
func TestBMRMatchesProfilePackage(t *testing.T) {
	for _, p := range []domain.Profile{
		exampleProfile,
		{HeightCM: 165, WeightKG: 61.5, Age: 42, Gender: "f", Goal: "maintain", Activity: 1.55},
		{HeightCM: 193, WeightKG: 112.3, Age: 28, Gender: "m", Goal: "lose_hard", Activity: 1.725},
		{HeightCM: 158, WeightKG: 48.9, Age: 67, Gender: "f", Goal: "gain"}, // activity unset → ×1.4
	} {
		if got, want := BMR(p)*ActivityOrDefault(p.Activity), profile.Maintenance(p); got != want {
			t.Errorf("%+v: %v, want %v", p, got, want)
		}
		if DeriveTargets(p).Targets != profile.Compute(p) {
			t.Errorf("%+v: targets differ from profile.Compute", p)
		}
	}
}

func TestValidateProfile(t *testing.T) {
	if err := ValidateProfile(exampleProfile); err != nil {
		t.Fatalf("valid profile refused: %v", err)
	}
	bad := []func(*domain.Profile){
		func(p *domain.Profile) { p.HeightCM = 99 },
		func(p *domain.Profile) { p.HeightCM = 251 },
		func(p *domain.Profile) { p.WeightKG = 29.9 },
		func(p *domain.Profile) { p.WeightKG = 300.1 },
		func(p *domain.Profile) { p.Age = 9 },
		func(p *domain.Profile) { p.Age = 101 },
		func(p *domain.Profile) { p.Gender = "x" },
		func(p *domain.Profile) { p.Goal = "bulk" },
		func(p *domain.Profile) { p.Activity = 0.9 },
		func(p *domain.Profile) { p.Activity = 2.6 },
	}
	for i, mutate := range bad {
		p := exampleProfile
		mutate(&p)
		if err := ValidateProfile(p); err == nil {
			t.Errorf("case %d: %+v accepted", i, p)
		}
	}
	for _, edge := range []domain.Profile{
		{HeightCM: 100, WeightKG: 30, Age: 10, Gender: "f", Goal: "gain", Activity: 1.0},
		{HeightCM: 250, WeightKG: 300, Age: 100, Gender: "m", Goal: "lose_mild", Activity: 2.5},
	} {
		if err := ValidateProfile(edge); err != nil {
			t.Errorf("%+v refused: %v", edge, err)
		}
	}
	n := NormalizeProfile(domain.Profile{WeightKG: 78.55, Activity: 1.72549, Gender: " m ", Goal: " lose "})
	if n.WeightKG != 78.6 || n.Activity != 1.725 || n.Gender != "m" || n.Goal != "lose" {
		t.Errorf("normalized %+v", n)
	}
}

func TestValidateManualTargets(t *testing.T) {
	if err := ValidateManualTargets(domain.DailyTargets{Kcal: 2200, ProteinG: 150, FatG: 70, CarbsG: 250}); err != nil {
		t.Errorf("the bot's example refused: %v", err)
	}
	if err := ValidateManualTargets(domain.DailyTargets{Kcal: 1800}); err != nil {
		t.Errorf("macros may be zero: %v", err)
	}
	for _, bad := range []domain.DailyTargets{{}, {Kcal: -1}, {Kcal: 10001}, {Kcal: 2000, ProteinG: -1}, {Kcal: 2000, CarbsG: 1001}} {
		if ValidateManualTargets(bad) == nil {
			t.Errorf("%+v accepted", bad)
		}
	}
}

func TestFormat(t *testing.T) {
	cases := map[string]string{
		IntString(1840):         "1\u202f840",
		IntString(-12300):       "−12\u202f300",
		IntString(999):          "999",
		IntString(1000000):      "1\u202f000\u202f000",
		SignedString(440):       "+440",
		SignedString(-440):      "−440",
		SignedString(0):         "0",
		KcalString(1840):        "1\u202f840\u00a0ккал",
		UnitString(5000, "мл"):  "5\u202f000\u00a0мл",
		DecimalString(5.83, 1):  "5,8",
		DecimalString(12, 1):    "12",
		DecimalString(1.725, 3): "1,725",
		KmString(5.83):          "5,8\u00a0км",
		KmString(24.67):         "25\u00a0км",
		DurationString(45):      "45\u00a0мин",
		DurationString(60):      "1\u00a0ч",
		DurationString(70):      "1\u00a0ч 10\u00a0мин",
		FloorsString(1):         "1\u00a0этаж",
		FloorsString(3):         "3\u00a0этажа",
		FloorsString(115):       "115\u00a0этажей",
		DaysString(21):          "21\u00a0день",
		DaysString(14):          "14\u00a0дней",
		LinesString(2):          "2\u00a0строки",
	}
	for got, want := range cases {
		if got != want {
			t.Errorf("got %q, want %q", got, want)
		}
	}
}
