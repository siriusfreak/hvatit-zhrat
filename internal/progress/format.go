package progress

import (
	"fmt"
	"math"
	"strconv"
	"strings"
	"time"
)

// Number and date spelling shared by the picture and the caption.

// Two minus signs: the caption goes through Telegram's own fonts, which
// have the real one; the embedded Noto Sans lacks U+2212, so the picture
// uses an en dash, which typesets as a minus there.
const (
	minusText  = "−"
	minusImage = "–"
)

// groupInt spells an integer with thin-space thousands: 16 409.
func groupInt(n int, minus string) string {
	sign := ""
	if n < 0 {
		sign, n = minus, -n
	}
	s := strconv.Itoa(n)
	var b strings.Builder
	for i, r := range s {
		if i > 0 && (len(s)-i)%3 == 0 {
			b.WriteRune(' ')
		}
		b.WriteRune(r)
	}
	return sign + b.String()
}

// signedInt is groupInt with an explicit plus for positives.
func signedInt(n int, minus string) string {
	if n > 0 {
		return "+" + groupInt(n, minus)
	}
	return groupInt(n, minus)
}

// kgString spells kilograms the Russian way, one decimal with a comma:
// 0,6 · 12,4. Whole numbers keep their decimal so the precision reads the
// same everywhere.
func kgString(x float64, minus string) string {
	x = math.Round(x*10) / 10
	sign := ""
	switch {
	case x < 0:
		sign, x = minus, -x
	case x == 0:
		x = 0 // no "-0,0"
	}
	return sign + strings.Replace(strconv.FormatFloat(x, 'f', 1, 64), ".", ",", 1)
}

// signedKg is kgString with an explicit plus.
func signedKg(x float64, minus string) string {
	if math.Round(x*10) > 0 {
		return "+" + kgString(x, minus)
	}
	return kgString(x, minus)
}

// tickKg spells an axis value without a pointless ",0": 0 · –0,5 · –1.
func tickKg(x float64) string {
	if math.Abs(x-math.Round(x)) < 1e-9 {
		return groupInt(int(math.Round(x)), minusImage)
	}
	s := strings.TrimRight(strings.Replace(strconv.FormatFloat(math.Abs(x), 'f', 2, 64), ".", ",", 1), "0")
	if x < 0 {
		return minusImage + s
	}
	return s
}

var monthsGenitive = [...]string{"января", "февраля", "марта", "апреля", "мая", "июня",
	"июля", "августа", "сентября", "октября", "ноября", "декабря"}

var monthsShort = [...]string{"янв", "фев", "мар", "апр", "май", "июн",
	"июл", "авг", "сен", "окт", "ноя", "дек"}

var weekdaysShort = [...]string{"вс", "пн", "вт", "ср", "чт", "пт", "сб"}

// dateRange spells a span: «2 – 8 октября», «9 сентября – 8 октября»,
// with years only when it crosses one.
func dateRange(from, to time.Time) string {
	day := func(t time.Time) string { return fmt.Sprintf("%d %s", t.Day(), monthsGenitive[t.Month()-1]) }
	switch {
	case from.Year() != to.Year():
		return fmt.Sprintf("%s %d – %s %d", day(from), from.Year(), day(to), to.Year())
	case from.Month() == to.Month():
		if from.Day() == to.Day() {
			return day(to)
		}
		return fmt.Sprintf("%d – %s", from.Day(), day(to))
	default:
		return day(from) + " – " + day(to)
	}
}

// shortDate is the axis label for a day: «8 окт».
func shortDate(t time.Time) string {
	return fmt.Sprintf("%d %s", t.Day(), monthsShort[t.Month()-1])
}

// ruDays declines «день» after a number.
func ruDays(n int) string {
	switch {
	case n%10 == 1 && n%100 != 11:
		return fmt.Sprintf("%d день", n)
	case n%10 >= 2 && n%10 <= 4 && (n%100 < 10 || n%100 >= 20):
		return fmt.Sprintf("%d дня", n)
	}
	return fmt.Sprintf("%d дней", n)
}

// multiplier spells the activity factor: ×1,4 · ×1,55.
func multiplier(a float64) string {
	s := strconv.FormatFloat(math.Round(a*100)/100, 'f', -1, 64)
	return "×" + strings.Replace(s, ".", ",", 1)
}
