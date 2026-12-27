package bot

import (
	"testing"

	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
)

// "/burn 45 вело" has to work in whatever order it is typed, and must not
// guess when it cannot tell what was meant.
func TestParseBurnArgs(t *testing.T) {
	ok := []struct {
		in      string
		kind    string
		minutes int
	}{
		{"45 вело", "bike", 45},
		{"вело 45", "bike", 45},
		{"45мин велосипед", "bike", 45},
		{"60 ходьба", "walk", 60},
		{"30 лестничный тренажёр", "stairs", 30},
		{"  90   бег  ", "run", 90},
		{"20 быстрая ходьба", "walk_fast", 20},
	}
	for _, c := range ok {
		kind, minutes, found := parseBurnArgs(c.in)
		if !found || kind != c.kind || minutes != c.minutes {
			t.Errorf("parseBurnArgs(%q) = (%q, %d, %v), want (%q, %d, true)",
				c.in, kind, minutes, found, c.kind, c.minutes)
		}
	}
	for _, in := range []string{"", "вело", "45", "45 телевизор", "0 вело", "9999 вело", "-30 бег"} {
		if kind, m, found := parseBurnArgs(in); found {
			t.Errorf("parseBurnArgs(%q) invented (%q, %d)", in, kind, m)
		}
	}
}

func TestFmtMinutes(t *testing.T) {
	cases := map[int]string{15: "15 мин", 59: "59 мин", 60: "1 ч", 90: "1.5 ч", 120: "2 ч", 135: "2.2 ч"}
	for in, want := range cases {
		if got := fmtMinutes(in); got != want {
			t.Errorf("fmtMinutes(%d) = %q, want %q", in, got, want)
		}
	}
}

// Kilometres are what the bank now quotes for anything that covers ground,
// so they have to be accepted back as input.
func TestParseBurnArgsDistance(t *testing.T) {
	run, _ := profile.ActivityByKind("run")
	cases := []struct {
		in     string
		kind   string
		wantKm float64
	}{
		{"12 км ходьба", "walk", 12},
		{"12км ходьба", "walk", 12},
		{"ходьба 12 км", "walk", 12},
		{"7.5 км бег", "run", 7.5},
		{"7,5 км бег", "run", 7.5},
		{"58 километров велосипед", "bike", 58},
	}
	for _, c := range cases {
		kind, minutes, ok := parseBurnArgs(c.in)
		if !ok || kind != c.kind {
			t.Errorf("parseBurnArgs(%q) = (%q, %d, %v), want %q", c.in, kind, minutes, ok, c.kind)
			continue
		}
		a, _ := profile.ActivityByKind(kind)
		if km := profile.DistanceKm(a, minutes); km < c.wantKm*0.97 || km > c.wantKm*1.03 {
			t.Errorf("parseBurnArgs(%q) → %d мин ≈ %.1f км, want %.1f", c.in, minutes, km, c.wantKm)
		}
	}
	// Distance is meaningless for an activity that covers none, and an
	// absurd one is refused rather than silently believed.
	for _, in := range []string{"10 км силовая", "10 км эллипс", "9999 км бег"} {
		if kind, m, ok := parseBurnArgs(in); ok {
			t.Errorf("parseBurnArgs(%q) invented (%q, %d)", in, kind, m)
		}
	}
	// And minutes still mean minutes for the same activity.
	if _, m, ok := parseBurnArgs("30 бег"); !ok || m != 30 {
		t.Errorf(`parseBurnArgs("30 бег") = (%d, %v), want 30`, m, ok)
	}
	_ = run
}

// The stair machine's own unit has to work as input too — people read the
// number off the display rather than timing themselves.
func TestParseBurnArgsFloors(t *testing.T) {
	stairs, _ := profile.ActivityByKind("stairs")
	for _, in := range []string{"150 этажей", "150 эт", "150 эт. лестница", "150 пролётов", "150 floors"} {
		kind, minutes, ok := parseBurnArgs(in)
		if !ok || kind != "stairs" {
			t.Errorf("parseBurnArgs(%q) = (%q, %d, %v), want stairs", in, kind, minutes, ok)
			continue
		}
		if f := profile.FloorsForMinutes(stairs, minutes); f < 147 || f > 153 {
			t.Errorf("parseBurnArgs(%q) → %d min ≈ %d floors, want ~150", in, minutes, f)
		}
	}
	// Minutes still mean minutes.
	if kind, m, ok := parseBurnArgs("30 лестница"); !ok || kind != "stairs" || m != 30 {
		t.Errorf(`parseBurnArgs("30 лестница") = (%q, %d, %v), want (stairs, 30, true)`, kind, m, ok)
	}
	// Floors don't apply to a bicycle, and an absurd count is refused.
	if _, _, ok := parseBurnArgs("99999 этажей"); ok {
		t.Error("an impossible flight count should be refused")
	}
}
