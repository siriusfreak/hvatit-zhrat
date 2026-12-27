// Package progress turns the diary into a progress report: what was eaten
// day by day against the norm, and how much weight that energy balance
// implies. render.go draws it.
//
// The weight figure is an ESTIMATE from energy balance, not a weighing:
// every complete day contributes (eaten − maintenance − logged activity),
// and 7 700 kcal make a kilogram. Two things keep it honest:
//   - a period is made of finished days only: a week is the seven days up to
//     yesterday, never six and a half. Within it, a day with no records and
//     a day logged far below the norm do not count — the latter most likely
//     means the rest of the food was never written down, and counting it
//     would invent a deficit;
//   - maintenance comes from a formula that is good to about ±10 % for a
//     given person. That error is systematic, so it grows with every day
//     counted; the caption says in words how far it could move the result.
//     It is not drawn as a band: over months the band swallows the estimate
//     and reads as "maybe nothing was lost", which explains nothing.
package progress

import (
	"strings"
	"time"
)

const (
	// KcalPerKg is the energy in a kilogram of body fat — the textbook
	// figure every calorie counter uses.
	KcalPerKg = 7700.0
	// partialShare: a past day logged below this share of the norm is
	// treated as incomplete rather than as a fast.
	partialShare = 0.5
	// maintenanceError is the typical error of Mifflin–St Jeor × activity.
	maintenanceError = 0.10
)

// Period is the span a report covers; its value is the id the buttons and
// the command use.
type Period string

const (
	Week        Period = "1w"
	TwoWeeks    Period = "2w"
	ThreeWeeks  Period = "3w"
	Month       Period = "1m"
	TwoMonths   Period = "2m"
	ThreeMonths Period = "3m"
	HalfYear    Period = "6m"
	Year        Period = "1y"
)

// Periods lists the choices in the order the buttons show them.
var Periods = []Period{Week, TwoWeeks, ThreeWeeks, Month, TwoMonths, ThreeMonths, HalfYear, Year}

type periodSpec struct {
	title string
	days  int
	// weekly: a bar per week. From three months on, daily bars get thinner
	// than a line and the chart turns into a barcode.
	weekly bool
}

var specs = map[Period]periodSpec{
	Week:        {"Неделя", 7, false},
	TwoWeeks:    {"2 недели", 14, false},
	ThreeWeeks:  {"3 недели", 21, false},
	Month:       {"Месяц", 30, false},
	TwoMonths:   {"2 месяца", 61, false},
	ThreeMonths: {"3 месяца", 91, true},
	HalfYear:    {"Полгода", 182, true},
	Year:        {"Год", 365, true},
}

func (p Period) spec() periodSpec {
	if s, ok := specs[p]; ok {
		return s
	}
	return specs[Week]
}

// Days is how many finished calendar days the period covers, up to
// yesterday.
func (p Period) Days() int { return p.spec().days }

// Weekly reports whether a bar stands for a week rather than a day.
func (p Period) Weekly() bool { return p.spec().weekly }

// Title is the period's name as the user sees it.
func (p Period) Title() string { return p.spec().title }

// periodAliases are the ways to name a period in a command or a message.
var periodAliases = map[string]Period{
	"неделя": Week, "неделю": Week, "1 неделя": Week, "1 неделю": Week, "7": Week, "7 дней": Week, "week": Week,
	"2 недели": TwoWeeks, "две недели": TwoWeeks, "2 нед": TwoWeeks, "14": TwoWeeks, "14 дней": TwoWeeks,
	"3 недели": ThreeWeeks, "три недели": ThreeWeeks, "3 нед": ThreeWeeks, "21": ThreeWeeks, "21 день": ThreeWeeks,
	"месяц": Month, "1 месяц": Month, "30": Month, "30 дней": Month, "month": Month,
	"2 месяца": TwoMonths, "два месяца": TwoMonths, "2 мес": TwoMonths, "60": TwoMonths, "60 дней": TwoMonths,
	"3 месяца": ThreeMonths, "три месяца": ThreeMonths, "3 мес": ThreeMonths, "квартал": ThreeMonths, "90": ThreeMonths, "90 дней": ThreeMonths,
	"полгода": HalfYear, "пол года": HalfYear, "6": HalfYear, "6 месяцев": HalfYear, "шесть месяцев": HalfYear, "6 мес": HalfYear, "half": HalfYear,
	"год": Year, "1 год": Year, "12": Year, "12 месяцев": Year, "365": Year, "year": Year,
}

// ParsePeriod accepts a button id or how a person would name the span.
func ParsePeriod(s string) (Period, bool) {
	s = strings.Join(strings.Fields(strings.ToLower(s)), " ")
	s = strings.TrimSuffix(strings.TrimPrefix(s, "за "), ".")
	for _, w := range []string{"последние ", "последний ", "последнюю ", "последних "} {
		s = strings.TrimPrefix(s, w)
	}
	if _, ok := specs[Period(s)]; ok {
		return Period(s), true
	}
	p, ok := periodAliases[s]
	return p, ok
}

// State says what a day — or a week — contributes.
type State int

const (
	Empty   State = iota // nothing logged
	Partial              // logged, but too little to be the whole day
	Counted              // a fully logged day: it enters the estimate
)

// Day is one calendar day of input, as the store returns it.
type Day struct {
	Date     time.Time
	Entries  int
	Kcal     float64
	BurnKcal float64
}

// Bar is one column of the chart: a day, or a week in the half-year view.
type Bar struct {
	From, To time.Time // calendar days covered, inclusive
	// Kcal is what the bar shows: the day's total, or for a week the average
	// over its counted days (its partial days when none counted).
	Kcal    float64
	State   State
	Counted int     // counted days inside
	Burn    float64 // logged activity per counted day
	// CumKg is the estimated weight change from the start of the report
	// through this bar; negative means lost.
	CumKg float64
}

// Report is everything the chart and its caption need.
type Report struct {
	Period      Period
	From, To    time.Time // first and last calendar day shown
	Bars        []Bar
	Norm        float64 // base daily target, kcal
	Maintenance float64 // kcal/day; 0 when the profile cannot give one
	Activity    float64 // the profile's activity multiplier, for the footnote

	Days    int // calendar days shown
	Logged  int // days with at least one entry
	Counted int // days that entered the estimate
	Partial int // days logged too thinly to count
	Missing int // days with nothing logged

	AvgKcal float64 // average over counted days
	Burn    float64 // activity over counted days
	// Balance is Σ(eaten − maintenance − activity) over counted days;
	// negative is a deficit.
	Balance  float64
	KgChange float64 // Balance / KcalPerKg; negative means lost
	KgSpread float64 // how far a 10 % error in maintenance moves KgChange
}

// HasEstimate reports whether there is a weight figure to show at all.
func (r Report) HasEstimate() bool { return r.Maintenance > 0 && r.Counted > 0 }

// Build lays the days out into bars and works out the estimate. days must
// run oldest to newest without gaps, finished days only — DailyTotals
// returns exactly that. activity is the profile multiplier, display only.
func Build(period Period, days []Day, norm, maintenance, activity float64) Report {
	r := Report{Period: period, Norm: norm, Maintenance: maintenance, Activity: activity}
	if len(days) == 0 {
		return r
	}
	days = trimLeading(period, days)
	r.From, r.To = days[0].Date, days[len(days)-1].Date
	r.Days = len(days)

	states := make([]State, len(days))
	for i, d := range days {
		states[i] = classify(d, norm)
		if d.Entries > 0 {
			r.Logged++
		}
		switch states[i] {
		case Counted:
			r.Counted++
			r.AvgKcal += d.Kcal
			r.Burn += d.BurnKcal
		case Partial:
			r.Partial++
		case Empty:
			r.Missing++
		}
	}
	if r.Counted > 0 {
		r.AvgKcal /= float64(r.Counted)
	}

	// The running balance, day by day; bars sample it at their last day.
	cum := make([]float64, len(days))
	var c float64
	for i, d := range days {
		if states[i] == Counted && maintenance > 0 {
			c += d.Kcal - maintenance - d.BurnKcal
		}
		cum[i] = c
	}
	if maintenance > 0 {
		r.Balance = c
		r.KgChange = c / KcalPerKg
		r.KgSpread = maintenance * maintenanceError * float64(r.Counted) / KcalPerKg
	}

	for _, span := range spans(period, days) {
		b := Bar{From: days[span[0]].Date, To: days[span[1]].Date}
		var counted, partial, partialN float64
		for i := span[0]; i <= span[1]; i++ {
			switch states[i] {
			case Counted:
				counted += days[i].Kcal
				b.Burn += days[i].BurnKcal
				b.Counted++
			case Partial:
				partial += days[i].Kcal
				partialN++
			}
		}
		switch {
		case b.Counted > 0:
			b.State = Counted
			b.Kcal = counted / float64(b.Counted)
			b.Burn /= float64(b.Counted)
		case partialN > 0:
			b.State = Partial
			b.Kcal = partial / partialN
		default:
			b.State = Empty
		}
		b.CumKg = cum[span[1]] / KcalPerKg
		r.Bars = append(r.Bars, b)
	}
	return r
}

// classify decides what one day contributes.
func classify(d Day, norm float64) State {
	switch {
	case d.Entries == 0:
		return Empty
	case d.Kcal < partialFloor(norm):
		return Partial
	default:
		return Counted
	}
}

// partialFloor is the intake below which a logged day reads as unfinished
// bookkeeping: half the norm, or a fixed floor for someone without one.
func partialFloor(norm float64) float64 {
	if norm > 0 {
		return norm * partialShare
	}
	return 800
}

// trimLeading drops the stretch before the first record in the longer
// views: half a year of empty columns before someone's first week says
// nothing. A week is always shown whole.
func trimLeading(period Period, days []Day) []Day {
	if period == Week {
		return days
	}
	first := -1
	for i, d := range days {
		if d.Entries > 0 {
			first = i
			break
		}
	}
	if first <= 0 {
		return days
	}
	if period.Weekly() {
		// Back up to that week's Monday so the first bar is a whole week.
		for first > 0 && days[first].Date.Weekday() != time.Monday {
			first--
		}
	}
	// Keep at least a week on screen, so a fresh diary is not one fat bar.
	if minDays := 7; len(days)-first < minDays {
		first = max(0, len(days)-minDays)
	}
	return days[first:]
}

// spans groups day indexes into bars: one per day, or Monday-to-Sunday
// weeks (the first and the current one may be shorter).
func spans(period Period, days []Day) [][2]int {
	var out [][2]int
	if !period.Weekly() {
		for i := range days {
			out = append(out, [2]int{i, i})
		}
		return out
	}
	start := 0
	for i := 1; i < len(days); i++ {
		if days[i].Date.Weekday() == time.Monday {
			out = append(out, [2]int{start, i - 1})
			start = i
		}
	}
	return append(out, [2]int{start, len(days) - 1})
}
