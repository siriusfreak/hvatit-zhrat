package bot

import (
	"context"
	"fmt"
	"math"
	"regexp"
	"strings"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
)

// The "bank" is the forward view of carryovers: yesterday's surplus lowers
// the next days' targets and a banked deficit raises them, but until now the
// only way to see that was to wait for each day to arrive. This shows the
// whole schedule — what today's target really is, and what the following
// days will look like while the carried amount is still being worked off.

// bankHorizon is how far ahead to look. Carryovers spread over at most 14
// days, so nothing can hide beyond that.
const bankHorizon = 14

func bankKeyboard() *telegram.InlineKeyboardMarkup {
	return &telegram.InlineKeyboardMarkup{
		InlineKeyboard: [][]telegram.InlineKeyboardButton{
			{{Text: "🏦 Банк", CallbackData: "bank"}},
		},
	}
}

// debtOf is what the coming days still owe — the sum of the days whose
// target was LOWERED. Days already raised (a banked deficit, or activity
// already worked off) are not debt and do not offset it: clearing Tuesday
// does nothing for Wednesday's cut.
func debtOf(adj []postgres.DayAdjustment) int {
	debt := 0
	for _, a := range adj {
		if a.DeltaKcal < 0 {
			debt -= a.DeltaKcal
		}
	}
	return debt
}

func (s *Service) cmdBank(ctx context.Context, chatID, replyTo, userID int64) {
	if err := s.ensureUser(ctx, userID); err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	user, err := s.store.GetUser(ctx, userID)
	if err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	if !user.Targets.IsSet() {
		s.replyHTML(ctx, chatID, replyTo, "Сначала задай дневную норму: /profile.")
		return
	}

	// Catch up first: a workout that came before the debt pays into it.
	credited := s.creditPendingActivity(ctx, userID)

	adjustments, err := s.store.UpcomingAdjustments(ctx, userID, bankHorizon)
	if err != nil {
		s.logger.Warn("bank: load adjustments failed", "user", userID, "err", err)
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}

	var eatenToday float64
	if sum, err := s.store.TodaySummary(ctx, userID); err == nil {
		eatenToday = sum.TotalKcal
	}
	nowLocal, _ := s.userLocalNow(ctx, userID)

	// A carryover that hasn't been applied yet belongs on this screen too —
	// it is the money not yet in the bank. A non-empty skip means there is
	// nothing to offer (already carried, no records, within tolerance).
	pending, skip := s.yesterdayCarry(ctx, userID)
	if skip != "" {
		pending = carryPlan{}
	}

	html := formatBankHTML(adjustments, user.Targets.Kcal, eatenToday, nowLocal, pending, user.Profile.WeightKG)
	if credited != "" {
		html = "<p>" + credited + "</p>\n" + html
	}
	// Only set when there IS a keyboard: a nil *InlineKeyboardMarkup stored
	// in the `any` field is not a nil interface, and would be serialised as
	// "reply_markup": null.
	opt := telegram.SendMessageOptions{ReplyToMessageID: replyTo}
	var rows [][]telegram.InlineKeyboardButton
	switch {
	case pending.amount > 0:
		rows = append(rows, carryoverKeyboard().InlineKeyboard...)
	case debtOf(adjustments) > 0 && user.Profile.WeightKG > 0:
		rows = append(rows, []telegram.InlineKeyboardButton{{Text: "🏃 Отработать движением", CallbackData: "burn:pick"}})
	}
	if len(adjustments) > 0 {
		rows = append(rows, []telegram.InlineKeyboardButton{{Text: "🔁 Пересчитать банк", CallbackData: "bank:spread"}})
	}
	if len(rows) > 0 {
		opt.ReplyMarkup = &telegram.InlineKeyboardMarkup{InlineKeyboard: rows}
	}
	if _, err := s.tg.SendRichHTML(ctx, chatID, html, opt); err != nil {
		s.logger.Error("SEND /bank FAILED — user pressed the button and got nothing", "user", userID, "err", err)
	}
}

// formatBankHTML renders the schedule. Only days that actually carry a
// correction are listed (plus today, always) — a wall of identical rows at
// the base target would say nothing.
func formatBankHTML(adj []postgres.DayAdjustment, baseKcal int, eatenToday float64, now time.Time, pending carryPlan, weightKg float64) string {
	var b strings.Builder
	b.WriteString("<h4>🏦 Банк переносов</h4>\n")

	today := now.Format("2006-01-02")
	todayDelta, total, future := 0, 0, 0
	byDay := make(map[string]postgres.DayAdjustment, len(adj))
	for _, a := range adj {
		key := a.Day.Format("2006-01-02")
		byDay[key] = a
		total += a.DeltaKcal
		if key == today {
			todayDelta = a.DeltaKcal
		} else {
			future++
		}
	}

	if len(adj) == 0 {
		b.WriteString("<p>Пусто — на ближайшие дни ничего не перенесено, норма обычная: <b>" +
			fmt.Sprintf("%d ккал", baseKcal) + "</b>.</p>\n")
	} else {
		b.WriteString(`<table bordered compact><tr><th>День</th><th align="right">Норма</th><th align="right">Перенос</th><th align="right">Итого</th></tr>`)
		// Today is always shown, even when only future days are adjusted.
		if _, ok := byDay[today]; !ok {
			fmt.Fprintf(&b, `<tr><td>%s</td><td align="right">%d</td><td align="right">—</td><td align="right"><b>%d</b></td></tr>`,
				bankDayLabel(now, now), baseKcal, baseKcal)
		}
		for _, a := range adj {
			eff := baseKcal + a.DeltaKcal
			label := bankDayLabel(a.Day, now)
			cell := fmt.Sprintf(`<td align="right">%d</td><td align="right">%s</td><td align="right">%d</td>`,
				baseKcal, signedKcal(a.DeltaKcal), eff)
			if a.Day.Format("2006-01-02") == today {
				cell = fmt.Sprintf(`<td align="right">%d</td><td align="right">%s</td><td align="right"><b>%d</b></td>`,
					baseKcal, signedKcal(a.DeltaKcal), eff)
				label = "<b>" + label + "</b>"
			}
			fmt.Fprintf(&b, `<tr><td>%s</td>%s</tr>`, label, cell)
		}
		b.WriteString("</table>\n")
	}

	// Today in plain words — the number the user actually acts on.
	effToday := baseKcal + todayDelta
	left := effToday - int(eatenToday+0.5)
	switch {
	case left >= 0:
		fmt.Fprintf(&b, "<p>Сегодня съедено <b>%d</b> из <b>%d</b> — осталось <b>%d ккал</b>.</p>\n",
			int(eatenToday+0.5), effToday, left)
	default:
		fmt.Fprintf(&b, "<p>Сегодня съедено <b>%d</b> из <b>%d</b> — перебор <b>%d ккал</b>.</p>\n",
			int(eatenToday+0.5), effToday, -left)
	}

	if total != 0 {
		word := "снимется"
		if total > 0 {
			word = "добавится"
		}
		fmt.Fprintf(&b, "<p>Всего в банке: <b>%s ккал</b> — %s за %s.</p>\n",
			signedKcal(total), word, pluralDays(len(adj)))
	}
	if future == 0 && len(adj) > 0 {
		b.WriteString("<p><i>Это последний день с переносом — дальше норма обычная.</i></p>\n")
	}

	// What it takes to clear the cut WITHOUT eating less — the other way to
	// settle a debt, and the one people actually ask about.
	if debt := debtOf(adj); debt > 0 && weightKg > 0 {
		fmt.Fprintf(&b, "<details><summary>🏃 Чем закрыть %d ккал вместо диеты</summary>\n", debt)
		b.WriteString(burnEquivalentsHTML(debt, weightKg))
		b.WriteString("<p><i>Это чистый расход сверх покоя, уменьшенный на то, что уже заложено в множитель активности. " +
			"Записать сделанное: кнопка ниже, <code>/burn 12 км ходьба</code> или просто словами.</i></p></details>\n")
	}

	if pending.amount > 0 {
		what := "перебор"
		if pending.deficit {
			what = "недобор"
		}
		fmt.Fprintf(&b, "<p>⏳ Вчерашний %s <b>%d ккал</b> ещё не разнесён — кнопка ниже.</p>\n", what, pending.amount)
	}

	b.WriteString("<footer>Перенос делается из /today или командой <code>/carryover</code> [дней]. Перебор снижает норму следующих дней, недобор — поднимает.</footer>")
	return b.String()
}

// bankDayLabel names a day the way a person would: today and tomorrow by
// name, the rest by weekday and date.
func bankDayLabel(day, now time.Time) string {
	d := day.Format("2006-01-02")
	switch d {
	case now.Format("2006-01-02"):
		return "сегодня"
	case now.AddDate(0, 0, 1).Format("2006-01-02"):
		return "завтра"
	case now.AddDate(0, 0, 2).Format("2006-01-02"):
		return "послезавтра"
	}
	return ruWeekdayShort(day.Weekday()) + " " + day.Format("02.01")
}

func ruWeekdayShort(w time.Weekday) string {
	return [...]string{"вс", "пн", "вт", "ср", "чт", "пт", "сб"}[w]
}

// signedKcal always shows the sign — the whole point of the column is the
// direction of the correction. The minus is a real minus sign, not a hyphen.
func signedKcal(v int) string {
	switch {
	case v > 0:
		return fmt.Sprintf("+%d", v)
	case v < 0:
		return fmt.Sprintf("−%d", -v)
	}
	return "0"
}

func pluralDays(n int) string {
	switch {
	case n%10 == 1 && n%100 != 11:
		return fmt.Sprintf("%d день", n)
	case n%10 >= 2 && n%10 <= 4 && (n%100 < 10 || n%100 >= 20):
		return fmt.Sprintf("%d дня", n)
	}
	return fmt.Sprintf("%d дней", n)
}

// --- re-spreading the bank ---

// spreadChoices are the spans the re-spread picker offers.
var spreadChoices = []int{3, 5, 7, 10, 14}

// spreadMaxDays bounds /bank N: a correction smeared over months stops
// meaning anything.
const spreadMaxDays = 30

// spreadKeyboard offers the spans, each labelled with what it does per day,
// so the choice is made on the consequence, not on a bare number.
func spreadKeyboard(total int) *telegram.InlineKeyboardMarkup {
	var row []telegram.InlineKeyboardButton
	kb := &telegram.InlineKeyboardMarkup{}
	for _, n := range spreadChoices {
		row = append(row, telegram.InlineKeyboardButton{
			Text:         fmt.Sprintf("%d дн · %s/день", n, signedKcal(evenSharePreview(total, n))),
			CallbackData: fmt.Sprintf("bank:spread:%d", n),
		})
		if len(row) == 2 {
			kb.InlineKeyboard = append(kb.InlineKeyboard, row)
			row = nil
		}
	}
	if len(row) > 0 {
		kb.InlineKeyboard = append(kb.InlineKeyboard, row)
	}
	return kb
}

// evenSharePreview is the per-day figure a spread over n days lands near.
func evenSharePreview(total, n int) int {
	return int(math.Round(float64(total) / float64(n)))
}

// bankTotal is the net of every correction from today on.
func (s *Service) bankTotal(ctx context.Context, userID int64) (total, days int, err error) {
	adj, err := s.store.UpcomingAdjustments(ctx, userID, spreadMaxDays*2)
	if err != nil {
		return 0, 0, err
	}
	for _, a := range adj {
		total += a.DeltaKcal
	}
	return total, len(adj), nil
}

// handleBankSpreadPick asks over how many days to lay the bank out again.
func (s *Service) handleBankSpreadPick(ctx context.Context, cb *CallbackQuery) {
	_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
	if cb.Message == nil {
		return
	}
	chatID, replyTo := cb.Message.Chat.ID, cb.Message.MessageID
	total, days, err := s.bankTotal(ctx, cb.From.ID)
	if err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	if days == 0 {
		s.replyHTML(ctx, chatID, replyTo, "Банк пуст — пересчитывать нечего.")
		return
	}
	text := fmt.Sprintf("🔁 Сейчас в банке <b>%s ккал</b> на %s. На сколько дней разложить поровну, начиная с сегодня?\n"+
		"<i>Любой срок: <code>/bank 4</code></i>", signedKcal(total), pluralDays(days))
	if _, err := s.tg.SendHTML(ctx, chatID, text, telegram.SendMessageOptions{
		ReplyToMessageID: replyTo,
		ReplyMarkup:      spreadKeyboard(total),
	}); err != nil {
		s.logger.Warn("send spread picker failed", "err", err)
	}
}

// spreadBank lays the bank out over n days from today and shows the result.
func (s *Service) spreadBank(ctx context.Context, chatID, replyTo, userID int64, n int) {
	if n < 1 || n > spreadMaxDays {
		s.replyHTML(ctx, chatID, replyTo, fmt.Sprintf("Разложить можно на 1–%d дней.", spreadMaxDays))
		return
	}
	if err := s.ensureUser(ctx, userID); err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	nowLocal, _ := s.userLocalNow(ctx, userID)
	total, err := s.store.SpreadBank(ctx, userID, n, "spread:"+nowLocal.Format("2006-01-02T15:04"))
	if err != nil {
		s.logger.Error("BANK SPREAD FAILED", "user", userID, "days", n, "err", err)
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("⚠ Не смог пересчитать: "+err.Error()))
		return
	}
	s.logger.Info("bank re-spread", "user", userID, "days", n, "total", total)
	if total == 0 {
		s.replyHTML(ctx, chatID, replyTo, "🔁 В сумме банк был на нуле — убрал переносы, норма обычная.")
	} else {
		s.replyHTML(ctx, chatID, replyTo, fmt.Sprintf("🔁 Разложил <b>%s ккал</b> на %s — около <b>%s ккал</b> в день, начиная с сегодня.",
			signedKcal(total), pluralDays(n), signedKcal(evenSharePreview(total, n))))
	}
	s.cmdBank(ctx, chatID, replyTo, userID)
}

// bankSpreadRe is «пересчитай банк на 7 дней» and its kin.
var bankSpreadRe = regexp.MustCompile(`^(?:пересчита(?:й|ть)|разложи(?:ть)?|раскида(?:й|ть)|размажь|распредели(?:ть)?) банк(?: на)? (\d{1,2})(?: (?:день|дня|дней|дн))?$`)

// bankCommand turns a re-spread request in words into /bank N.
func bankCommand(text string) (string, bool) {
	t := strings.Join(strings.Fields(strings.ToLower(strings.TrimRight(strings.TrimSpace(text), ".!"))), " ")
	if m := bankSpreadRe.FindStringSubmatch(t); m != nil {
		return "/bank " + m[1], true
	}
	return "", false
}
