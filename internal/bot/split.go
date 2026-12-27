package bot

import (
	"context"
	"fmt"
	"strconv"
	"strings"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
)

// splitPickerKeyboard — "на сколько дней разбить?" shown in place of the
// proposal's buttons.
func splitPickerKeyboard() *telegram.InlineKeyboardMarkup {
	return &telegram.InlineKeyboardMarkup{
		InlineKeyboard: [][]telegram.InlineKeyboardButton{
			{
				{Text: "2 дня", CallbackData: "proposal:splitn:2"},
				{Text: "3 дня", CallbackData: "proposal:splitn:3"},
				{Text: "4 дня", CallbackData: "proposal:splitn:4"},
			},
			{
				{Text: "5 дней", CallbackData: "proposal:splitn:5"},
				{Text: "7 дней", CallbackData: "proposal:splitn:7"},
			},
			{
				{Text: "Не разбивать", CallbackData: "proposal:splitn:1"},
				{Text: "↩️ Назад", CallbackData: "proposal:splitn:0"},
			},
		},
	}
}

// handleProposalSplitPicker — tap on "📆 Разбить на дни": swap the proposal's
// buttons for the day picker.
func (s *Service) handleProposalSplitPicker(ctx context.Context, cb *CallbackQuery) {
	if cb.Message == nil {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		return
	}
	if _, _, _, ok := s.pending.Peek(cb.From.ID); !ok {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Черновик устарел")
		return
	}
	_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "На сколько дней?")
	_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, splitPickerKeyboard())
}

// handleProposalSplitPick — a day count was chosen (0 = back, 1 = no split).
// Rich text can't be edited, so a changed split re-sends the proposal with the
// "по ~X ккал/день" line and detaches the old buttons.
func (s *Service) handleProposalSplitPick(ctx context.Context, cb *CallbackQuery) {
	if cb.Message == nil {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		return
	}
	n, err := strconv.Atoi(strings.TrimPrefix(cb.Data, "proposal:splitn:"))
	if err != nil || n < 0 || n > 14 {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		return
	}
	meal, refs, cur, ok := s.pending.Peek(cb.From.ID)
	if !ok {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Черновик устарел")
		return
	}
	if n == 0 { // back — restore the proposal keyboard as it was
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, proposalKeyboard(refs, cur))
		return
	}
	if n == 1 {
		n = 0
	}
	s.pending.SetSplit(cb.From.ID, n)
	if n == 0 {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Без разбиения")
	} else {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, fmt.Sprintf("Разобью на %d дн.", n))
	}
	_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, nil)
	pid := s.finalize(ctx, cb.Message.Chat.ID, cb.Message.MessageID, 0, formatProposalHTML(meal, n), proposalKeyboard(refs, n))
	s.pending.SetMessageID(cb.From.ID, pid)
}

// splitMeal spreads one meal evenly over n days starting on its own date:
// every item's grams and macros are divided by n, descriptions get "(k/n)".
func splitMeal(m domain.MealEntry, n int) []domain.MealEntry {
	out := make([]domain.MealEntry, 0, n)
	f := 1 / float64(n)
	for k := 0; k < n; k++ {
		p := m
		p.ID = 0
		p.BotMessageID = 0
		p.Description = fmt.Sprintf("%s (%d/%d)", m.Description, k+1, n)
		p.EatenAt = m.EatenAt.AddDate(0, 0, k)
		p.WaterML = m.WaterML / n
		p.ImageKeys = append([]string(nil), m.ImageKeys...)
		p.Items = make([]domain.MealItem, len(m.Items))
		for i, it := range m.Items {
			it.Grams *= f
			it.Kcal *= f
			it.ProteinG *= f
			it.FatG *= f
			it.CarbsG *= f
			p.Items[i] = it
		}
		if len(p.Items) > 0 {
			p.SumTotals()
		} else {
			p.TotalKcal, p.TotalProteinG, p.TotalFatG, p.TotalCarbsG, p.TotalFiberG =
				m.TotalKcal*f, m.TotalProteinG*f, m.TotalFatG*f, m.TotalCarbsG*f, m.TotalFiberG*f
		}
		out = append(out, p)
	}
	return out
}

// saveSplitMeal persists the confirmed draft as n daily entries and acks with
// a per-day table. The ack is registered as a summary so a reply can edit any
// of the portions ("удали #192", "перенеси #193 на сегодня").
func (s *Service) saveSplitMeal(ctx context.Context, chatID, replyTo, userID int64, meal domain.MealEntry, n int) {
	parts := splitMeal(meal, n)
	ids := make([]int64, 0, n)
	for _, p := range parts {
		id, err := s.store.InsertMeal(ctx, p)
		if err != nil {
			s.logger.Warn("split save: insert failed", "user", userID, "err", err)
			s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("⚠ Не смог сохранить: "+err.Error()))
			return
		}
		ids = append(ids, id)
		if p.WaterML > 0 {
			if _, werr := s.store.AddWaterAt(ctx, userID, p.WaterML, p.EatenAt, id); werr != nil {
				s.logger.Warn("split save: add water failed", "meal", id, "err", werr)
			}
		}
	}

	nowLocal, _ := s.userLocalNow(ctx, userID)
	loc := nowLocal.Location()
	per := parts[0]
	var b strings.Builder
	fmt.Fprintf(&b, "<h4>✅ Записал на %d дн.: %s</h4>\n", n, telegram.EscapeHTML(meal.Description))
	fmt.Fprintf(&b, "<p>По <b>~%.0f ккал/день</b> (Б/Ж/У %.0f/%.0f/%.0f) · всего %.0f ккал</p>\n",
		per.TotalKcal, per.TotalProteinG, per.TotalFatG, per.TotalCarbsG, meal.TotalKcal)
	b.WriteString(`<table compact><tr><th>#</th><th>День</th><th align="right">ккал</th></tr>`)
	for k, p := range parts {
		label := p.EatenAt.In(loc).Format("02.01")
		switch k {
		case 0:
			label = "сегодня, " + label
		case 1:
			label = "завтра, " + label
		}
		fmt.Fprintf(&b, `<tr><td><code>#%d</code></td><td>%s</td><td align="right">%.0f</td></tr>`, ids[k], label, p.TotalKcal)
	}
	b.WriteString("</table>\n")
	if day, err := s.store.TodaySummary(ctx, userID); err == nil {
		if user, err := s.store.GetUser(ctx, userID); err == nil && user.Targets.IsSet() {
			adj, _ := s.store.KcalAdjustmentForDay(ctx, userID, 0)
			target := user.Targets.Kcal + adj
			fmt.Fprintf(&b, "<footer>Сегодня: <b>%.0f / %d ккал</b> (осталось %.0f) · 💬 Reply, чтобы поправить любую порцию по #N</footer>",
				day.TotalKcal, target, float64(target)-day.TotalKcal)
		}
	}
	msgID := s.finalize(ctx, chatID, replyTo, 0, b.String(), nil)
	if msgID > 0 {
		if err := s.store.RegisterSummaryMessage(ctx, chatID, msgID, userID, ids, "split"); err != nil {
			s.logger.Warn("split save: register summary failed", "err", err)
		}
		_ = s.store.AppendThreadTurn(ctx, ids[0], "user", fmt.Sprintf("(подтверждение через кнопку, разбито на %d дн.)", n), nil)
	}
}
