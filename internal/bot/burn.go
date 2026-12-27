package bot

import (
	"context"
	"fmt"
	"strconv"
	"strings"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
)

// Working a calorie debt off by moving instead of by eating less.
//
// The credit is written as a POSITIVE day_adjustment, the same mechanism the
// carryover uses in the other direction, so the bank view and every target
// calculation pick it up without knowing this feature exists.
//
// One rule shapes the whole flow: a credit can only CANCEL debt, never
// create surplus. Earning an extra dinner by walking is a different feature
// with different failure modes — and the request here was to clear the debt.

// burnDurations are the offered lengths, in minutes.
var burnDurations = []int{15, 30, 45, 60, 90}

func burnPickKeyboard() *telegram.InlineKeyboardMarkup {
	var rows [][]telegram.InlineKeyboardButton
	acts := profile.Activities()
	for i := 0; i < len(acts); i += 2 {
		row := []telegram.InlineKeyboardButton{{
			Text:         acts[i].Emoji + " " + acts[i].Name,
			CallbackData: "burn:a:" + acts[i].Kind,
		}}
		if i+1 < len(acts) {
			row = append(row, telegram.InlineKeyboardButton{
				Text:         acts[i+1].Emoji + " " + acts[i+1].Name,
				CallbackData: "burn:a:" + acts[i+1].Kind,
			})
		}
		rows = append(rows, row)
	}
	return &telegram.InlineKeyboardMarkup{InlineKeyboard: rows}
}

// burnDurationKeyboard offers the amounts to log — minutes for everything,
// with the calories each one is worth for THIS user's body mass.
func burnDurationKeyboard(kind string, weightKg float64, debt int) *telegram.InlineKeyboardMarkup {
	a, ok := profile.ActivityByKind(kind)
	if !ok {
		return nil
	}
	var row []telegram.InlineKeyboardButton
	for _, m := range burnDurations {
		row = append(row, telegram.InlineKeyboardButton{
			Text:         fmt.Sprintf("%s · %d ккал", burnAmount(a, m), profile.BurnedKcal(a, m, weightKg)),
			CallbackData: fmt.Sprintf("burn:go:%s:%d", kind, m),
		})
	}
	rows := [][]telegram.InlineKeyboardButton{}
	for i := 0; i < len(row); i += 2 {
		end := i + 2
		if end > len(row) {
			end = len(row)
		}
		rows = append(rows, row[i:end])
	}
	// "Exactly enough" — the amount that clears what is still owed.
	if need := profile.MinutesFor(a, debt, weightKg); need > 0 && need <= 240 {
		rows = append(rows, []telegram.InlineKeyboardButton{{
			Text:         fmt.Sprintf("🎯 Ровно на долг — %s", burnAmount(a, need)),
			CallbackData: fmt.Sprintf("burn:go:%s:%d", kind, need),
		}})
	}
	return &telegram.InlineKeyboardMarkup{InlineKeyboard: rows}
}

// cmdBurn handles «/burn», with or without arguments: "/burn 45 вело" logs
// straight away, a bare "/burn" opens the picker.
func (s *Service) cmdBurn(ctx context.Context, chatID, replyTo, userID int64, args string) {
	debt, weight, ok := s.debtAndWeight(ctx, chatID, replyTo, userID)
	if !ok {
		return
	}
	// A stated workout is always recorded — it counts in the weight
	// estimate even when there is no debt to pay off.
	if kind, minutes, ok := parseBurnArgs(args); ok {
		s.applyBurn(ctx, chatID, replyTo, userID, kind, minutes)
		return
	}
	if debt <= 0 {
		s.replyHTML(ctx, chatID, replyTo,
			"Долга нет — гасить нечего 🙂\n\n<i>Норму движение не поднимает: обычная активность уже заложена в неё через множитель в профиле. "+
				"Но записать тренировку стоит — она войдёт в расчёт веса на графиках: <code>/burn 30 ходьба</code> или словами, «полчаса на дорожке 5 км/ч в горку 15%».</i>")
		return
	}

	html := fmt.Sprintf("<h4>🏃 Отработать долг</h4>\n<p>Сейчас в банке висит <b>%d ккал</b>. Вот сколько это в движении:</p>\n", debt)
	html += burnEquivalentsHTML(debt, weight)
	html += "<p>Выбери, чем гасишь:</p>"
	if _, err := s.tg.SendRichHTML(ctx, chatID, html, telegram.SendMessageOptions{
		ReplyToMessageID: replyTo,
		ReplyMarkup:      burnPickKeyboard(),
	}); err != nil {
		s.logger.Error("SEND /burn FAILED", "user", userID, "err", err)
	}
}

// burnEquivalentsHTML renders "this debt costs N hours of X" for a handful
// of activities — the answer to "и сколько мне за это ходить?".
func burnEquivalentsHTML(kcal int, weightKg float64) string {
	var b strings.Builder
	b.WriteString(`<table compact><tr><th>Чем</th><th align="right">Сколько</th></tr>`)
	for _, a := range profile.Activities() {
		m := profile.MinutesFor(a, kcal, weightKg)
		if m <= 0 {
			continue
		}
		fmt.Fprintf(&b, `<tr><td>%s %s</td><td align="right">%s</td></tr>`,
			a.Emoji, telegram.EscapeHTML(a.Title()), burnAmount(a, m))
	}
	b.WriteString("</table>\n")
	return b.String()
}

// burnAmount states the work in the unit the activity is actually measured
// in — kilometres for anything that covers ground, flights for a climb, and
// plain time for the two that have no natural quantity to count.
func burnAmount(a profile.Activity, minutes int) string {
	switch a.Unit() {
	case profile.UnitDistance:
		km := profile.DistanceKm(a, minutes)
		if km < 10 {
			return fmt.Sprintf("%.1f км", km)
		}
		return fmt.Sprintf("%.0f км", km)
	case profile.UnitFloors:
		return fmt.Sprintf("%d эт.", profile.FloorsForMinutes(a, minutes))
	}
	return fmtMinutes(minutes)
}

func fmtMinutes(m int) string {
	if m < 60 {
		return fmt.Sprintf("%d мин", m)
	}
	h := float64(m) / 60
	if m%60 == 0 {
		return fmt.Sprintf("%d ч", m/60)
	}
	return fmt.Sprintf("%.1f ч", h)
}

// parseBurnArgs reads what the user typed after /burn. The amount may be in
// any of the units the bot quotes — minutes, kilometres or flights — because
// those are the numbers it just showed them: "45 вело", "12 км ходьба",
// "150 этажей", "вело 45".
//
// Everything is converted to minutes here, once. Reading "150 этажей" as 150
// minutes would credit four times the work actually done, so an unrecognised
// combination is refused rather than guessed at.
func parseBurnArgs(args string) (kind string, minutes int, ok bool) {
	fields := strings.Fields(strings.ToLower(strings.TrimSpace(args)))
	if len(fields) == 0 {
		return "", 0, false
	}

	var value float64
	var found bool
	var unit string
	var rest []string
	for _, f := range fields {
		if found {
			rest = append(rest, f)
			continue
		}
		num, tail := splitNumber(f)
		if num == "" {
			rest = append(rest, f)
			continue
		}
		v, err := strconv.ParseFloat(strings.Replace(num, ",", ".", 1), 64)
		if err != nil || v <= 0 {
			return "", 0, false
		}
		value, found = v, true
		if tail != "" {
			unit = tail
		}
	}
	if !found {
		return "", 0, false
	}
	// The unit may be a word of its own, and not necessarily right after the
	// number — "12 км ходьба" and "ходьба 12 км" are both natural.
	if unit == "" {
		for i, w := range rest {
			if unitOf(w) == unitNone {
				continue
			}
			unit = w
			rest = append(append([]string{}, rest[:i]...), rest[i+1:]...)
			break
		}
	}

	tail := strings.Join(rest, " ")
	act, matched := profile.MatchActivity(tail)

	switch unitOf(unit) {
	case unitFloors:
		if !matched || !act.Floors {
			act, matched = profile.ActivityByKind("stairs")
		}
		if !matched || value > 2000 {
			return "", 0, false
		}
		m := profile.MinutesForFloors(act, int(value))
		return act.Kind, m, m > 0
	case unitDistance:
		if !matched || act.SpeedKmh <= 0 || value > 500 {
			return "", 0, false
		}
		m := profile.MinutesForDistance(act, value)
		return act.Kind, m, m > 0
	default: // minutes
		if !matched || value < 1 || value > 600 {
			return "", 0, false
		}
		return act.Kind, int(value), true
	}
}

// splitNumber cuts "12км" into "12" and "км", and returns an empty number
// for a token that doesn't start with one.
func splitNumber(f string) (num, tail string) {
	i := 0
	for i < len(f) && (f[i] >= '0' && f[i] <= '9' || f[i] == '.' || f[i] == ',') {
		i++
	}
	return f[:i], f[i:]
}

type amountUnit int

const (
	unitNone amountUnit = iota
	unitMinutes
	unitDistance
	unitFloors
)

// unitOf classifies a unit word. An unknown word is not a unit at all — it
// is probably part of the activity's name.
func unitOf(s string) amountUnit {
	s = strings.TrimSuffix(strings.TrimSpace(s), ".")
	switch {
	case s == "":
		return unitNone
	case strings.HasPrefix(s, "мин"), strings.HasPrefix(s, "min"), s == "м":
		return unitMinutes
	case s == "км", s == "km", strings.HasPrefix(s, "километр"):
		return unitDistance
	case strings.HasPrefix(s, "этаж"), s == "эт", strings.HasPrefix(s, "пролёт"),
		strings.HasPrefix(s, "пролет"), strings.HasPrefix(s, "floor"), strings.HasPrefix(s, "flight"):
		return unitFloors
	}
	return unitNone
}

// applyBurn credits the work against the debt and reports what happened.
func (s *Service) applyBurn(ctx context.Context, chatID, replyTo, userID int64, kind string, minutes int) {
	a, found := profile.ActivityByKind(kind)
	if !found {
		s.replyHTML(ctx, chatID, replyTo, "Не знаю такую активность — жми /burn и выбери из списка.")
		return
	}
	debt, weight, ok := s.debtAndWeight(ctx, chatID, replyTo, userID)
	if !ok {
		return
	}

	earned := profile.BurnedKcal(a, minutes, weight)
	if earned <= 0 {
		s.replyHTML(ctx, chatID, replyTo, "Слишком мало, чтобы что-то записать.")
		return
	}
	applied := 0
	if debt > 0 {
		reason := fmt.Sprintf("burn:%s:%d", kind, minutes)
		var err error
		if applied, err = s.store.RepayDebt(ctx, userID, earned, bankHorizon, reason); err != nil {
			s.logger.Error("BURN NOT APPLIED", "user", userID, "kind", kind, "minutes", minutes, "err", err)
			s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("⚠ Не смог записать: "+err.Error()))
			return
		}
	}
	// Into the journal either way: the charts count it in the energy balance.
	if err := s.store.LogActivity(ctx, userID, postgres.ActivityEntry{
		Kind: kind, Title: a.Title(), Minutes: minutes, Kcal: earned, CreditedKcal: applied,
	}); err != nil {
		s.logger.Error("ACTIVITY NOT LOGGED", "user", userID, "kind", kind, "err", err)
	}
	s.logger.Info("activity logged", "user", userID, "kind", kind, "minutes", minutes,
		"earned", earned, "applied", applied, "debt_before", debt)

	if debt <= 0 {
		s.replyHTML(ctx, chatID, replyTo, fmt.Sprintf("%s <b>%s, %s</b> — записал <b>%d ккал</b> движения. Долга нет, так что норма не меняется, но в расчёт веса на графиках это войдёт.",
			a.Emoji, telegram.EscapeHTML(a.Name), burnAmount(a, minutes), earned))
		return
	}

	msg := fmt.Sprintf("%s <b>%s, %s</b> → <b>−%d ккал долга</b>.",
		a.Emoji, telegram.EscapeHTML(a.Name), burnAmount(a, minutes), applied)
	if applied < earned {
		msg += fmt.Sprintf("\n<i>Насчитал %d ккал, но долга оставалось только %d — остальное в норму не добавляю, но в расчёт веса оно войдёт.</i>", earned, applied)
	}
	left := debt - applied
	if left > 0 {
		msg += fmt.Sprintf("\n\nОсталось долга: <b>%d ккал</b>.", left)
	} else {
		msg += "\n\n✅ Долг закрыт полностью."
	}
	if _, err := s.tg.SendHTML(ctx, chatID, msg, telegram.SendMessageOptions{
		ReplyToMessageID: replyTo,
		ReplyMarkup:      bankKeyboard(),
	}); err != nil {
		s.logger.Warn("send burn ack failed", "err", err)
	}
}

// debtAndWeight loads what is owed over the horizon and the body mass the
// maths needs. It answers the user itself on every failure, so callers just
// stop when ok is false.
func (s *Service) debtAndWeight(ctx context.Context, chatID, replyTo, userID int64) (debt int, weightKg float64, ok bool) {
	if err := s.ensureUser(ctx, userID); err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return 0, 0, false
	}
	user, err := s.store.GetUser(ctx, userID)
	if err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return 0, 0, false
	}
	if user.Profile.WeightKG <= 0 {
		s.replyHTML(ctx, chatID, replyTo,
			"Для расчёта нужен вес — весь расход считается от массы тела. Заполни ⚙️ Профиль.")
		return 0, 0, false
	}
	adj, err := s.store.UpcomingAdjustments(ctx, userID, bankHorizon)
	if err != nil {
		s.logger.Warn("burn: load adjustments failed", "user", userID, "err", err)
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return 0, 0, false
	}
	return debtOf(adj), user.Profile.WeightKG, true
}

// handleBurnActivityPick answers the activity choice with the durations —
// each button already showing what it is worth for THIS user's body mass,
// so the decision is made on numbers rather than guesses.
func (s *Service) handleBurnActivityPick(ctx context.Context, cb *CallbackQuery, kind string) {
	a, found := profile.ActivityByKind(kind)
	if !found {
		s.replyHTML(ctx, cb.Message.Chat.ID, cb.Message.MessageID, "Не знаю такую активность — жми /burn заново.")
		return
	}
	debt, weight, ok := s.debtAndWeight(ctx, cb.Message.Chat.ID, cb.Message.MessageID, cb.From.ID)
	if !ok {
		return
	}
	if debt <= 0 {
		s.replyHTML(ctx, cb.Message.Chat.ID, cb.Message.MessageID, "Долга уже нет — гасить нечего 🙂")
		return
	}
	question := "сколько по времени?"
	switch a.Unit() {
	case profile.UnitDistance:
		question = "сколько километров?"
	case profile.UnitFloors:
		question = "сколько этажей?"
	}
	text := fmt.Sprintf("%s <b>%s</b> — %s\n<i>Долг: %d ккал.</i>",
		a.Emoji, telegram.EscapeHTML(a.Title()), question, debt)
	if _, err := s.tg.SendHTML(ctx, cb.Message.Chat.ID, text, telegram.SendMessageOptions{
		ReplyToMessageID: cb.Message.MessageID,
		ReplyMarkup:      burnDurationKeyboard(kind, weight, debt),
	}); err != nil {
		s.logger.Warn("send burn durations failed", "err", err)
	}
}

// creditPendingActivity puts yesterday's and today's workouts that came
// before the debt did against it, and says so in one line ("" when nothing
// was credited). Without it a morning workout followed by the carryover of
// yesterday's surplus paid nothing — the debt simply wasn't there yet when
// the workout was logged.
func (s *Service) creditPendingActivity(ctx context.Context, userID int64) string {
	now, _ := s.userLocalNow(ctx, userID)
	since := time.Date(now.Year(), now.Month(), now.Day()-1, 0, 0, 0, 0, now.Location())
	paid, err := s.store.CreditPendingActivity(ctx, userID, since, bankHorizon)
	if err != nil {
		s.logger.Error("PENDING ACTIVITY NOT CREDITED", "user", userID, "err", err)
		return ""
	}
	if len(paid) == 0 {
		return ""
	}
	total := 0
	names := make([]string, 0, len(paid))
	for _, e := range paid {
		total += e.CreditedKcal
		name := e.Title
		if name == "" {
			if a, ok := profile.ActivityByKind(e.Kind); ok {
				name = a.Name
			}
		}
		names = append(names, fmt.Sprintf("%s, %d мин", telegram.EscapeHTML(name), e.Minutes))
	}
	s.logger.Info("pending activity credited to debt", "user", userID, "workouts", len(paid), "kcal", total)
	return fmt.Sprintf("🏃 Засчитал в долг уже записанное движение: %s — <b>−%d ккал</b>.", strings.Join(names, "; "), total)
}
