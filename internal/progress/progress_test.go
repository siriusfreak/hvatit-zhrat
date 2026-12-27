package progress

import (
	"bytes"
	"image/png"
	"math"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

const (
	testNorm  = 1925.0
	testMaint = 2567.0
)

// series builds consecutive days ending on `today`, one kcal value each;
// a negative value means "nothing logged".
func series(today time.Time, kcal ...float64) []Day {
	out := make([]Day, len(kcal))
	for i, k := range kcal {
		out[i] = Day{Date: today.AddDate(0, 0, i-len(kcal)+1)}
		if k >= 0 {
			out[i].Entries, out[i].Kcal = 3, k
		}
	}
	return out
}

func near(a, b float64) bool { return math.Abs(a-b) < 1e-6 }

var thursday = time.Date(2026, 10, 8, 0, 0, 0, 0, time.UTC)

// Each day earns its place in the estimate: a gap is not a fast and a
// half-logged day is not a deficit. A week is seven finished days, and the
// report says so — seven bars, «N из 7».
func TestBuildCountsOnlyCompleteDays(t *testing.T) {
	days := series(thursday, -1, 500, 1800, 2600, 1700, 1900, 2000)
	days[2].BurnKcal = 300
	r := Build(Week, days, testNorm, testMaint, 1.4)

	if r.Days != 7 || len(r.Bars) != 7 || r.Counted != 5 || r.Partial != 1 || r.Missing != 1 || r.Logged != 6 {
		t.Fatalf("days=%d bars=%d counted=%d partial=%d missing=%d logged=%d, want 7/7/5/1/1/6",
			r.Days, len(r.Bars), r.Counted, r.Partial, r.Missing, r.Logged)
	}
	wantBalance := (1800 - testMaint - 300) + (2600 - testMaint) + (1700 - testMaint) + (1900 - testMaint) + (2000 - testMaint)
	if !near(r.Balance, wantBalance) {
		t.Errorf("balance %.1f, want %.1f", r.Balance, wantBalance)
	}
	if !near(r.KgChange, wantBalance/KcalPerKg) {
		t.Errorf("kg %.4f, want %.4f", r.KgChange, wantBalance/KcalPerKg)
	}
	// A 10 % maintenance error over five counted days.
	if want := 0.1 * testMaint * 5 / KcalPerKg; !near(r.KgSpread, want) {
		t.Errorf("spread %.4f, want %.4f", r.KgSpread, want)
	}
	if !near(r.AvgKcal, (1800+2600+1700+1900+2000)/5.0) || !near(r.Burn, 300) {
		t.Errorf("avg %.1f burn %.1f", r.AvgKcal, r.Burn)
	}

	states := []State{Empty, Partial, Counted, Counted, Counted, Counted, Counted}
	for i, b := range r.Bars {
		if b.State != states[i] {
			t.Errorf("bar %d state %v, want %v", i, b.State, states[i])
		}
	}
	// The running total stands still over days that do not count and ends
	// on the estimate.
	if last := r.Bars[len(r.Bars)-1]; !near(r.Bars[1].CumKg, 0) || !near(last.CumKg, r.KgChange) {
		t.Errorf("cumulative: %.3f … %.3f", r.Bars[1].CumKg, last.CumKg)
	}
}

// Without a profile there is nothing to measure against: the bars still
// show, the estimate does not pretend.
func TestBuildWithoutMaintenance(t *testing.T) {
	r := Build(Week, series(thursday, 1800, 2000, 2100, 1900, 2400, 1700, 300), testNorm, 0, 0)
	if r.HasEstimate() || r.Balance != 0 || r.KgChange != 0 {
		t.Fatalf("estimate without maintenance: %+v", r)
	}
	if r.Counted != 6 || len(r.Bars) != 7 { // the 300 is a half-logged day
		t.Errorf("counted %d bars %d", r.Counted, len(r.Bars))
	}
	if !strings.Contains(r.Caption(), "/profile") {
		t.Errorf("caption should send the user to the profile:\n%s", r.Caption())
	}
}

// Half a year is drawn in weeks, Monday to Sunday, each the average of its
// counted days; leading empty months are cut back to the first record's
// Monday.
func TestBuildHalfYearWeeks(t *testing.T) {
	n := HalfYear.Days()
	kcal := make([]float64, n)
	for i := range kcal {
		kcal[i] = -1
	}
	// Records start on Sunday 2026-09-20 (a lone 3 000), then a full
	// Monday-to-Sunday week, then this week's Mon–Wed and today.
	start := n - 1 - 18 // 2026-09-20
	kcal[start] = 3000
	for i := start + 1; i <= start+7; i++ {
		kcal[i] = 2000
	}
	kcal[n-4], kcal[n-3], kcal[n-2] = 1600, 1800, 2000 // Mon 5 – Wed 7 Oct
	kcal[n-1] = 500                                    // half-logged: not counted
	days := series(thursday, kcal...)
	if got := days[start].Date; got.Weekday() != time.Sunday || got.Day() != 20 {
		t.Fatalf("fixture drifted: start is %s", got)
	}
	r := Build(HalfYear, days, testNorm, testMaint, 1.4)

	if r.From.Weekday() != time.Monday || r.From.Day() != 14 {
		t.Fatalf("report should start on Monday 14 Sep, starts %s", r.From.Format("Mon 2 Jan"))
	}
	if len(r.Bars) != 4 {
		t.Fatalf("want 4 weekly bars (14–20, 21–27, 28–4, 5–8 Sep/Oct), got %d", len(r.Bars))
	}
	// 21–27 Sep: seven days of 2 000.
	if b := r.Bars[1]; b.State != Counted || b.Counted != 7 || !near(b.Kcal, 2000) {
		t.Errorf("full week: %+v", b)
	}
	// 5–8 Oct: Mon–Wed counted (avg 1 800); Thursday's 500 is half-logged.
	if b := r.Bars[3]; b.State != Counted || b.Counted != 3 || !near(b.Kcal, 1800) {
		t.Errorf("current week: %+v", b)
	}
	// 28 Sep – 4 Oct: nothing logged.
	if b := r.Bars[2]; b.State != Empty {
		t.Errorf("empty week: %+v", b)
	}
	if r.Counted != 11 {
		t.Errorf("counted %d, want 11", r.Counted)
	}
}

// A brand-new diary still gets a week on screen, not one fat bar.
func TestBuildMonthKeepsAWeek(t *testing.T) {
	kcal := make([]float64, 30)
	for i := range kcal {
		kcal[i] = -1
	}
	kcal[28], kcal[29] = 1800, 400
	r := Build(Month, series(thursday, kcal...), testNorm, testMaint, 1.4)
	if r.Days != 7 || len(r.Bars) != 7 {
		t.Fatalf("days %d bars %d, want 7", r.Days, len(r.Bars))
	}
}

func TestCaptionSpellsTheArithmetic(t *testing.T) {
	days := series(thursday, 1800, 1700, -1, 1900, 2100, 2000, 1500)
	days[0].BurnKcal = 250
	r := Build(Week, days, testNorm, testMaint, 1.4)
	c := r.Caption()
	for _, want := range []string{
		"📉 <b>Неделя: −" + kgString(-r.KgChange, minusText),
		"при поддержании 2\u202f567",
		"движение +250",
		"дефицит " + groupInt(int(math.Round(-r.Balance)), minusText) + " ккал за 6 дней",
		"Не в счёте: 1 день без записей.",
	} {
		if !strings.Contains(c, want) {
			t.Errorf("caption lacks %q:\n%s", want, c)
		}
	}
}

func TestFormatting(t *testing.T) {
	cases := map[string]string{
		groupInt(16409, minusImage):                      "16\u202f409",
		groupInt(-1925, minusImage):                      "–1\u202f925",
		groupInt(950, minusImage):                        "950",
		signedInt(1113, minusImage):                      "+1\u202f113",
		kgString(-0.64, minusText):                       "−0,6",
		kgString(-0.04, minusText):                       "0,0",
		signedKg(2.13, minusImage):                       "+2,1",
		tickKg(-0.5):                                     "–0,5",
		tickKg(-2):                                       "–2",
		tickKg(0.25):                                     "0,25",
		multiplier(1.4):                                  "×1,4",
		multiplier(1.55):                                 "×1,55",
		dateRange(thursday.AddDate(0, 0, -6), thursday):  "2 – 8 октября",
		dateRange(thursday.AddDate(0, 0, -29), thursday): "9 сентября – 8 октября",
		ruDays(1) + ruDays(3) + ruDays(11) + ruDays(22):  "1 день3 дня11 дней22 дня",
	}
	for got, want := range cases {
		if got != want {
			t.Errorf("got %q, want %q", got, want)
		}
	}
}

// Every period renders to a 1080-wide PNG, with and without an estimate.
func TestRender(t *testing.T) {
	week := series(thursday, 1774, 2889, 2390, 1630, 1670, 1615, 900)
	week[3].BurnKcal = 573
	month := series(thursday, monthKcal()...)
	half := series(thursday, halfKcal()...)
	long := series(thursday, yearKcal()...)
	reports := map[string]Report{
		"week":         Build(Week, week, testNorm, testMaint, 1.4),
		"2weeks":       Build(TwoWeeks, long[len(long)-14:], testNorm, testMaint, 1.4),
		"3weeks":       Build(ThreeWeeks, long[len(long)-21:], testNorm, testMaint, 1.4),
		"month":        Build(Month, month, testNorm, testMaint, 1.4),
		"2months":      Build(TwoMonths, long[len(long)-61:], testNorm, testMaint, 1.4),
		"3months":      Build(ThreeMonths, long[len(long)-91:], testNorm, testMaint, 1.4),
		"half":         Build(HalfYear, half, testNorm, testMaint, 1.4),
		"year":         Build(Year, long, testNorm, testMaint, 1.4),
		"week-noprof":  Build(Week, week, testNorm, 0, 0),
		"week-gained":  Build(Week, series(thursday, 3100, 2900, 3300, 2800, 3000, 3200, 1000), testNorm, testMaint, 1.4),
		"week-nothing": Build(Week, series(thursday, -1, -1, -1, -1, -1, -1, -1), testNorm, testMaint, 1.4),
	}
	dir := os.Getenv("PROGRESS_PREVIEW_DIR")
	for name, r := range reports {
		data, err := Render(r)
		if err != nil {
			t.Fatalf("%s: %v", name, err)
		}
		img, err := png.Decode(bytes.NewReader(data))
		if err != nil {
			t.Fatalf("%s: not a PNG: %v", name, err)
		}
		if w := img.Bounds().Dx(); w != canvasW {
			t.Errorf("%s: width %d", name, w)
		}
		if dir != "" {
			if err := os.WriteFile(filepath.Join(dir, name+".png"), data, 0o644); err != nil {
				t.Fatal(err)
			}
		}
	}
}

func monthKcal() []float64 {
	k := []float64{1783, 2177, 2270, 1529, 1822, 2302, 2369, 2424, 1730, 1835, 1217, 2267, 1639, 2172, 1685,
		3000, 2440, 1923, 1809, 1975, 1988, 4077, 1632, 2082, 2100, 1734, 2403, 2889, 2390, 900}
	k[10] = 700 // a half-logged day
	k[4] = -1   // and a forgotten one
	return k
}

// yearKcal is a full year of records with a holiday gap and a few
// half-logged days.
func yearKcal() []float64 {
	k := make([]float64, Year.Days())
	for i := range k {
		k[i] = 1650 + float64((i*389)%1300)
		if i%23 == 5 {
			k[i] = 600
		}
	}
	for i := 200; i < 214; i++ {
		k[i] = -1
	}
	k[len(k)-1] = 1100
	return k
}

func halfKcal() []float64 {
	k := make([]float64, HalfYear.Days())
	for i := range k {
		k[i] = -1
	}
	// Two stretches of records with a long summer gap between them.
	for i := 40; i < 60; i++ {
		k[i] = 1900 + float64((i*137)%600)
	}
	for i := 145; i < len(k); i++ {
		k[i] = 1700 + float64((i*211)%900)
	}
	k[len(k)-1] = 800
	return k
}

// People name a span the way they say it; the buttons use short ids.
func TestParsePeriod(t *testing.T) {
	cases := map[string]Period{
		"1w": Week, "неделя": Week, "за неделю": Week, "за последнюю неделю": Week,
		"2 недели": TwoWeeks, "две недели": TwoWeeks, "за 2 недели": TwoWeeks,
		"3 недели": ThreeWeeks, "Месяц": Month, "за последний месяц": Month,
		"2 месяца": TwoMonths, "три месяца": ThreeMonths, "квартал": ThreeMonths,
		"за последние 3 месяца": ThreeMonths, "6": HalfYear, "полгода": HalfYear,
		"за полгода.": HalfYear, "6 месяцев": HalfYear, "год": Year, "за год": Year, "1y": Year,
		"week": Week, "month": Month, "half": HalfYear,
	}
	for in, want := range cases {
		if got, ok := ParsePeriod(in); !ok || got != want {
			t.Errorf("ParsePeriod(%q) = %q, %v; want %q", in, got, ok, want)
		}
	}
	for _, bad := range []string{"", "вчера", "5 лет", "неделька", "за"} {
		if got, ok := ParsePeriod(bad); ok {
			t.Errorf("ParsePeriod(%q) = %q, want no match", bad, got)
		}
	}
	// Each button: its own title, a span at least a week long and growing,
	// and an id that parses back to itself.
	seen, prev := map[string]bool{}, 0
	for _, p := range Periods {
		if seen[p.Title()] || p.Days() <= prev {
			t.Errorf("period %q: title %q days %d (previous %d)", p, p.Title(), p.Days(), prev)
		}
		seen[p.Title()], prev = true, p.Days()
		if got, ok := ParsePeriod(string(p)); !ok || got != p {
			t.Errorf("id %q does not parse back: %q %v", p, got, ok)
		}
	}
}
