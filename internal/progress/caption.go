package progress

import (
	"fmt"
	"math"
	"strings"
)

// Caption is the HTML under the picture: the verdict in words and the
// arithmetic behind it, plus what was left out — the number never travels
// without its terms.
func (r Report) Caption() string {
	var b strings.Builder
	title := r.Period.Title()
	switch {
	case r.Maintenance <= 0:
		fmt.Fprintf(&b, "📊 <b>%s</b>\nЧтобы оценить, сколько ушло веса, заполни профиль — /profile: без роста, веса и возраста не из чего посчитать расход.", title)
	case r.Counted == 0:
		fmt.Fprintf(&b, "📊 <b>%s</b>\nПока нет ни одного законченного дня с записями — оценивать нечего.", title)
	default:
		switch kg := math.Round(r.KgChange*10) / 10; {
		case kg < 0:
			fmt.Fprintf(&b, "📉 <b>%s: %s кг</b> по расчёту", title, kgString(kg, minusText))
		case kg > 0:
			fmt.Fprintf(&b, "📈 <b>%s: +%s кг</b> по расчёту", title, kgString(kg, minusText))
		default:
			fmt.Fprintf(&b, "⚖️ <b>%s: вес на месте</b> по расчёту", title)
		}
		fmt.Fprintf(&b, "\nВ среднем %s ккал в день при поддержании %s",
			groupInt(int(math.Round(r.AvgKcal)), minusText), groupInt(int(math.Round(r.Maintenance)), minusText))
		if burn := int(math.Round(r.Burn)); burn > 0 {
			fmt.Fprintf(&b, ", движение +%s", groupInt(burn, minusText))
		}
		word := "дефицит"
		if r.Balance > 0 {
			word = "профицит"
		}
		fmt.Fprintf(&b, " → %s %s ккал за %s.", word,
			groupInt(int(math.Round(math.Abs(r.Balance))), minusText), ruDays(r.Counted))
	}

	if r.Maintenance > 0 && r.Counted > 0 {
		var skipped []string
		if r.Missing > 0 {
			skipped = append(skipped, ruDays(r.Missing)+" без записей")
		}
		if r.Partial > 0 {
			skipped = append(skipped, ruDays(r.Partial)+" с записями меньше половины нормы — похоже, записано не всё")
		}
		if len(skipped) > 0 {
			fmt.Fprintf(&b, "\n<i>Не в счёте: %s.</i>", strings.Join(skipped, "; "))
		}
	}
	if r.HasEstimate() {
		fmt.Fprintf(&b, "\n<i>Это расчёт, а не весы: расход по формуле у живого человека бывает на 10 %% выше или ниже, и тогда итог сдвинется на %s кг. Сверяйся с весами.</i>",
			kgString(r.KgSpread, minusText))
	}
	return b.String()
}
