package views

import (
	"fmt"
	"math"
	"strconv"
	"strings"
)

// Russian spelling of the numbers in user-facing texts: thousands grouped with a narrow no-break space
// (U+202F, as internal/progress does), a no-break space before the unit, a decimal comma, and a real
// minus sign (U+2212).
const (
	groupSep = "\u202f"
	unitSep  = "\u00a0"
	minus    = "−"
)

// IntString spells n with grouped thousands: 1 840, −12 300.
func IntString(n int) string {
	sign := ""
	if n < 0 {
		sign, n = minus, -n
	}
	s := strconv.Itoa(n)
	var b strings.Builder
	for i, r := range s {
		if i > 0 && (len(s)-i)%3 == 0 {
			b.WriteString(groupSep)
		}
		b.WriteRune(r)
	}
	return sign + b.String()
}

// SignedString is IntString with an explicit plus for positives.
func SignedString(n int) string {
	if n > 0 {
		return "+" + IntString(n)
	}
	return IntString(n)
}

// KcalString is «1 840 ккал».
func KcalString(n int) string { return IntString(n) + unitSep + "ккал" }

// UnitString is n with its unit, kept on one line: «5 000 мл», «300 кг».
func UnitString(n int, unit string) string { return IntString(n) + unitSep + unit }

// DecimalString spells x with at most `digits` decimals and a comma, trailing zeros dropped: 5,8 · 12.
func DecimalString(x float64, digits int) string {
	s := strconv.FormatFloat(x, 'f', digits, 64)
	if strings.Contains(s, ".") {
		s = strings.TrimRight(strings.TrimRight(s, "0"), ".")
	}
	if strings.HasPrefix(s, "-") {
		s = minus + s[1:]
	}
	return strings.Replace(s, ".", ",", 1)
}

// KmString is a distance the way people read it: one decimal under 10 km, whole kilometres above
// (the bot's burnAmount): «5,8 км», «37 км».
func KmString(km float64) string {
	if km < 10 {
		return DecimalString(math.Round(km*10)/10, 1) + unitSep + "км"
	}
	return IntString(int(math.Round(km))) + unitSep + "км"
}

// DurationString is a workout length: «45 мин», «1 ч», «2 ч 15 мин».
func DurationString(minutes int) string {
	if minutes < 60 {
		return fmt.Sprintf("%d%sмин", minutes, unitSep)
	}
	h, m := minutes/60, minutes%60
	if m == 0 {
		return fmt.Sprintf("%d%sч", h, unitSep)
	}
	return fmt.Sprintf("%d%sч %d%sмин", h, unitSep, m, unitSep)
}

// FloorsString is «115 этажей» with the right plural.
func FloorsString(n int) string {
	return IntString(n) + unitSep + plural(n, "этаж", "этажа", "этажей")
}

// DaysString is «1 день», «3 дня», «14 дней».
func DaysString(n int) string {
	return IntString(n) + unitSep + plural(n, "день", "дня", "дней")
}

// LinesString is «1 строку», «2 строки», «5 строк» (accusative, after «поправил»).
func LinesString(n int) string {
	return IntString(n) + unitSep + plural(n, "строку", "строки", "строк")
}

// plural picks the Russian form for n: one (1, 21), few (2–4, 22–24), many (5–20, 0, 25…).
func plural(n int, one, few, many string) string {
	if n < 0 {
		n = -n
	}
	switch {
	case n%10 == 1 && n%100 != 11:
		return one
	case n%10 >= 2 && n%10 <= 4 && (n%100 < 10 || n%100 >= 20):
		return few
	}
	return many
}
