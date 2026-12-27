package views

import (
	"strings"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
)

func day(t *testing.T, s string) time.Time {
	t.Helper()
	d, err := time.Parse("2006-01-02", s)
	if err != nil {
		t.Fatalf("bad date %q: %v", s, err)
	}
	return d
}

// The fixtures of the bot's TestFormatBankHTML, as numbers instead of HTML.
func TestBank(t *testing.T) {
	today := day(t, "2026-09-22")

	t.Run("a surplus spread over three days", func(t *testing.T) {
		adj := []Adjustment{
			{Day: day(t, "2026-09-22"), DeltaKcal: -440, Entries: 1},
			{Day: day(t, "2026-09-23"), DeltaKcal: -440, Entries: 1},
			{Day: day(t, "2026-09-24"), DeltaKcal: -440, Entries: 1},
		}
		v := Bank(today, 2020, adj, 1240, 80)
		if len(v.Days) != 3 || v.Days[0].EffectiveKcal != 1580 || v.Days[0].DeltaKcal != -440 {
			t.Fatalf("days %+v", v.Days)
		}
		if v.TotalKcal != -1320 || v.DebtKcal != 1320 || v.TodayEffectiveKcal != 1580 || v.TodayLeftKcal != 340 || v.TodayEatenKcal != 1240 {
			t.Errorf("bank %+v", v)
		}
		if len(v.BurnEquivalents) == 0 {
			t.Error("a debt with a known weight should list what clears it")
		}
	})

	t.Run("a banked deficit raises the targets", func(t *testing.T) {
		adj := []Adjustment{
			{Day: day(t, "2026-09-22"), DeltaKcal: 250, Entries: 1},
			{Day: day(t, "2026-09-23"), DeltaKcal: 250, Entries: 1},
		}
		v := Bank(today, 2020, adj, 0, 80)
		if v.TotalKcal != 500 || v.DebtKcal != 0 || v.Days[0].EffectiveKcal != 2270 || len(v.BurnEquivalents) != 0 {
			t.Errorf("bank %+v", v)
		}
	})

	t.Run("today is listed even when only later days are adjusted", func(t *testing.T) {
		adj := []Adjustment{{Day: day(t, "2026-09-24"), DeltaKcal: -300, Entries: 1}}
		v := Bank(today, 2000, adj, 500, 80)
		if len(v.Days) != 2 || !v.Days[0].Day.Equal(today) || v.Days[0].DeltaKcal != 0 || v.Days[0].EffectiveKcal != 2000 {
			t.Fatalf("days %+v", v.Days)
		}
		if v.TodayLeftKcal != 1500 {
			t.Errorf("today should be unadjusted (2000 − 500): %d", v.TodayLeftKcal)
		}
	})

	t.Run("empty bank", func(t *testing.T) {
		v := Bank(today, 2020, nil, 300, 80)
		if len(v.Days) != 1 || v.TotalKcal != 0 || v.DebtKcal != 0 || v.TodayLeftKcal != 1720 {
			t.Errorf("bank %+v", v)
		}
	})

	t.Run("over the adjusted target", func(t *testing.T) {
		adj := []Adjustment{{Day: day(t, "2026-09-22"), DeltaKcal: -500, Entries: 1}}
		if v := Bank(today, 2000, adj, 1800, 80); v.TodayLeftKcal != -300 {
			t.Errorf("want the overshoot against the ADJUSTED target, got %d", v.TodayLeftKcal)
		}
	})

	t.Run("no weight, no equivalents", func(t *testing.T) {
		adj := []Adjustment{{Day: day(t, "2026-09-22"), DeltaKcal: -440}}
		if v := Bank(today, 2020, adj, 0, 0); len(v.BurnEquivalents) != 0 {
			t.Errorf("without a weight the estimate must be withheld: %+v", v.BurnEquivalents)
		}
	})
}

// The bot's TestDebtOf.
func TestDebt(t *testing.T) {
	cases := []struct {
		name string
		adj  []Adjustment
		want int
	}{
		{"nothing", nil, 0},
		{"two cuts", []Adjustment{{DeltaKcal: -440}, {DeltaKcal: -440}}, 880},
		{"only credit", []Adjustment{{DeltaKcal: 250}}, 0},
		{"a credit does not offset another day's cut", []Adjustment{{DeltaKcal: 250}, {DeltaKcal: -440}}, 440},
	}
	for _, c := range cases {
		if got := Debt(c.adj); got != c.want {
			t.Errorf("%s: Debt = %d, want %d", c.name, got, c.want)
		}
	}
}

// What clears 880 kcal at 80 kg: the same durations the bot's table shows, in the activity's own unit.
func TestBurnEquivalents(t *testing.T) {
	eq := BurnEquivalents(880, 80)
	if len(eq) != len(profile.Activities()) {
		t.Fatalf("%d equivalents, want one per activity", len(eq))
	}
	byKind := map[string]BurnEquivalent{}
	for _, e := range eq {
		byKind[e.Kind] = e
		a, _ := profile.ActivityByKind(e.Kind)
		if e.Minutes != profile.MinutesFor(a, 880, 80) {
			t.Errorf("%s: %d min, want profile.MinutesFor", e.Kind, e.Minutes)
		}
		if e.Title != a.Title() || !strings.HasPrefix(e.Display, a.Name+": ") {
			t.Errorf("%s: title %q display %q", e.Kind, e.Title, e.Display)
		}
	}
	walk := byKind["walk"]
	// (3.5 − 1) × 3.5 × 80 / 200 × 0.85 = 2.975 kcal/min → ⌈880 / 2.975⌉ = 296 min ≈ 24.7 km at 5 km/h.
	if walk.Minutes != 296 || walk.Km != 24.7 || walk.Display != "Ходьба: 4\u00a0ч 56\u00a0мин или 25\u00a0км" {
		t.Errorf("walk %+v", walk)
	}
	if st := byKind["stairs"]; st.Floors == 0 || !strings.Contains(st.Display, "этаж") {
		t.Errorf("stairs %+v", st)
	}
	if str := byKind["strength"]; str.Km != 0 || str.Floors != 0 || strings.Contains(str.Display, "или") {
		t.Errorf("strength is measured in time only: %+v", str)
	}
}

// The bot's spread picker: total −640 over 7 days is −91 a day.
func TestSpreadOptions(t *testing.T) {
	opts := SpreadOptions(-640)
	if len(opts) != len(SpreadChoices) || opts[2] != (SpreadOption{Days: 7, PerDayKcal: -91}) {
		t.Errorf("options %+v", opts)
	}
	if EvenSharePreview(-350, 3) != -117 || EvenSharePreview(0, 3) != 0 || EvenSharePreview(10, 0) != 0 {
		t.Error("even share preview")
	}
}

func TestBankHorizonFor(t *testing.T) {
	today := day(t, "2026-12-26")
	if BankHorizonFor(today, time.Time{}) != 14 || BankHorizonFor(today, day(t, "2027-01-05")) != 14 {
		t.Error("default horizon is 14 days")
	}
	if got := BankHorizonFor(today, day(t, "2027-01-24")); got != 30 {
		t.Errorf("a 30-day spread must stay visible: %d", got)
	}
	if got := BankHorizonFor(today, day(t, "2028-01-01")); got != BankMaxHorizon {
		t.Errorf("horizon capped: %d", got)
	}
}

func TestRepayWindowStart(t *testing.T) {
	now := at(moscow, 2026, 12, 1, 9, 30)
	if got := RepayWindowStart(now); !got.Equal(at(moscow, 2026, 11, 30, 0, 0)) {
		t.Errorf("window starts %v", got)
	}
}
