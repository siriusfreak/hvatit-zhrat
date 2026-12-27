package views

import (
	"fmt"
	"math"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
)

// The bank (internal/bot/bank.go): the forward view of the corrections standing on today and the next
// days — carry-overs, repaid debt and re-spreads, all of them day_adjustments rows.
const (
	// BankHorizon is how far ahead the bank looks by default: carry-overs spread over at most 14 days.
	BankHorizon = 14
	// SpreadMaxDays bounds a re-spread from the app (the bot allowed 30, which hid days 15–30 from the
	// debt and from repayment).
	SpreadMaxDays = 14
	// BankMaxHorizon bounds an explicit GetBank horizon.
	BankMaxHorizon = 60
)

// SpreadChoices are the spans the re-spread picker offers.
var SpreadChoices = []int{3, 5, 7, 10, 14}

// Adjustment is one calendar day's net correction (postgres.DayAdjustment without the store).
type Adjustment struct {
	Day       time.Time // civil date
	DeltaKcal int       // negative lowers the target, positive raises it
	Entries   int       // rows that make it up
	Reasons   []string  // their reason tags: carry:2026-12-24, burn:walk:30, spread:…
}

// Debt is what the coming days still owe: the sum of the days whose target was LOWERED. A raised day
// (a banked deficit, a repayment) does not offset another day's cut.
func Debt(adj []Adjustment) int {
	debt := 0
	for _, a := range adj {
		if a.DeltaKcal < 0 {
			debt -= a.DeltaKcal
		}
	}
	return debt
}

// Total is the net of every correction listed.
func Total(adj []Adjustment) int {
	t := 0
	for _, a := range adj {
		t += a.DeltaKcal
	}
	return t
}

// BankHorizonFor is the default horizon of the bank view: 14 days, or up to the furthest corrected day
// when a longer spread reaches beyond them (furthest is zero when nothing is corrected).
func BankHorizonFor(today, furthest time.Time) int {
	if furthest.IsZero() {
		return BankHorizon
	}
	if n := DaysBetween(today, furthest) + 1; n > BankHorizon {
		return min(n, BankMaxHorizon)
	}
	return BankHorizon
}

// EvenSharePreview is the per-day figure a re-spread over n days lands near: round(total / n).
func EvenSharePreview(total, n int) int {
	if n < 1 {
		return 0
	}
	return int(math.Round(float64(total) / float64(n)))
}

// SpreadOption is one choice of the re-spread picker.
type SpreadOption struct {
	Days       int
	PerDayKcal int
}

// SpreadOptions labels every span of the picker with what it does per day.
func SpreadOptions(total int) []SpreadOption {
	out := make([]SpreadOption, 0, len(SpreadChoices))
	for _, n := range SpreadChoices {
		out = append(out, SpreadOption{Days: n, PerDayKcal: EvenSharePreview(total, n)})
	}
	return out
}

// BankDay is one row of the schedule.
type BankDay struct {
	Day           time.Time
	BaseKcal      int
	DeltaKcal     int
	EffectiveKcal int
	Entries       int
	Reasons       []string
}

// BankView is the computed bank.
type BankView struct {
	Days               []BankDay // today first, then the days with a non-zero correction
	TodayEatenKcal     int
	TodayEffectiveKcal int
	TodayLeftKcal      int // negative = over today's target
	TotalKcal          int // Σ corrections from today on (negative = debt to work off by eating less)
	DebtKcal           int // Σ of the cuts only
	BurnEquivalents    []BurnEquivalent
}

// Bank lays out the schedule the bot's /bank shows: today always (even unadjusted), then every
// corrected day, today's eaten/effective/left in whole kcal, the total, the debt and — with a known
// body weight — what clears the debt by moving instead of eating less. adj must start at today and
// be ordered by day (UpcomingAdjustments returns exactly that).
func Bank(today time.Time, baseKcal int, adj []Adjustment, eatenToday float64, weightKG float64) BankView {
	today = Date(today)
	v := BankView{TotalKcal: Total(adj), DebtKcal: Debt(adj)}
	todayDelta := 0
	hasToday := false
	for _, a := range adj {
		if Date(a.Day).Equal(today) {
			todayDelta, hasToday = a.DeltaKcal, true
		}
	}
	if !hasToday {
		v.Days = append(v.Days, BankDay{Day: today, BaseKcal: baseKcal, EffectiveKcal: baseKcal})
	}
	for _, a := range adj {
		v.Days = append(v.Days, BankDay{
			Day:           Date(a.Day),
			BaseKcal:      baseKcal,
			DeltaKcal:     a.DeltaKcal,
			EffectiveKcal: baseKcal + a.DeltaKcal,
			Entries:       a.Entries,
			Reasons:       a.Reasons,
		})
	}
	v.TodayEatenKcal = roundHalfUp(eatenToday)
	v.TodayEffectiveKcal = baseKcal + todayDelta
	v.TodayLeftKcal = v.TodayEffectiveKcal - v.TodayEatenKcal
	if v.DebtKcal > 0 && weightKG > 0 {
		v.BurnEquivalents = BurnEquivalents(v.DebtKcal, weightKG)
	}
	return v
}

// BurnEquivalent is "this debt costs N of that activity".
type BurnEquivalent struct {
	Kind    string
	Title   string // «Ходьба (5 км/ч)»: the name with the pace the numbers assume
	Minutes int
	Km      float64 // distance activities
	Floors  int     // the stair machine
	Display string  // «Ходьба: 1 ч 10 мин или 5,8 км»
}

// BurnEquivalents lists, for every activity, how much of it covers kcal at weightKG (the bot's
// burnEquivalentsHTML): the duration from profile.MinutesFor, and the distance or flights it means.
func BurnEquivalents(kcal int, weightKG float64) []BurnEquivalent {
	var out []BurnEquivalent
	for _, a := range profile.Activities() {
		m := profile.MinutesFor(a, kcal, weightKG)
		if m <= 0 {
			continue
		}
		e := BurnEquivalent{Kind: a.Kind, Title: a.Title(), Minutes: m}
		switch a.Unit() {
		case profile.UnitDistance:
			e.Km = math.Round(profile.DistanceKm(a, m)*10) / 10
			e.Display = fmt.Sprintf("%s: %s или %s", a.Name, DurationString(m), KmString(profile.DistanceKm(a, m)))
		case profile.UnitFloors:
			e.Floors = profile.FloorsForMinutes(a, m)
			e.Display = fmt.Sprintf("%s: %s или %s", a.Name, DurationString(m), FloorsString(e.Floors))
		default:
			e.Display = fmt.Sprintf("%s: %s", a.Name, DurationString(m))
		}
		out = append(out, e)
	}
	return out
}

// RepayWindowStart is where workouts start to count against a debt that appears later: yesterday 00:00
// in the user's zone (the bot's creditPendingActivity). A workout logged in the morning still pays for
// yesterday's surplus carried a minute later; a month-old one imported from a health store does not.
func RepayWindowStart(nowLocal time.Time) time.Time {
	return time.Date(nowLocal.Year(), nowLocal.Month(), nowLocal.Day()-1, 0, 0, 0, 0, nowLocal.Location())
}
