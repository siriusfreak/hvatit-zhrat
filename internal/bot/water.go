package bot

import (
	"context"
	"fmt"
	"strconv"
	"strings"

	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
)

// fmtWater renders millilitres human-friendly: "250 мл", "1.25 л".
func fmtWater(ml int) string {
	if ml < 1000 {
		return fmt.Sprintf("%d мл", ml)
	}
	s := strconv.FormatFloat(float64(ml)/1000, 'f', 2, 64)
	s = strings.TrimRight(strings.TrimRight(s, "0"), ".")
	return s + " л"
}

// waterKeyboard — quick-add buttons under the water status message.
func waterKeyboard() *telegram.InlineKeyboardMarkup {
	return &telegram.InlineKeyboardMarkup{
		InlineKeyboard: [][]telegram.InlineKeyboardButton{
			{
				{Text: "+250", CallbackData: "water:add:250"},
				{Text: "+330", CallbackData: "water:add:330"},
				{Text: "+500", CallbackData: "water:add:500"},
			},
			{
				{Text: "↩️ Убрать последний", CallbackData: "water:undo"},
				{Text: "🔄", CallbackData: "water:show"},
			},
		},
	}
}

// formatWaterHTML — classic-HTML status (no rich tags on purpose: this message
// is updated in place via editMessageText when buttons are tapped).
func formatWaterHTML(ml, n, goal int, note string) string {
	var b strings.Builder
	if note != "" {
		b.WriteString(note + "\n")
	}
	pct := 0
	if goal > 0 {
		pct = ml * 100 / goal
	}
	filled := pct / 10
	if filled > 10 {
		filled = 10
	}
	bar := strings.Repeat("▰", filled) + strings.Repeat("▱", 10-filled)
	fmt.Fprintf(&b, "💧 Вода сегодня: <b>%s</b> из %s (%d%%)\n%s", fmtWater(ml), fmtWater(goal), pct, bar)
	if n > 0 {
		fmt.Fprintf(&b, "\n<i>записей: %d</i>", n)
	}
	if ml >= goal && goal > 0 {
		b.WriteString("\n✅ Норма по воде выполнена!")
	}
	return b.String()
}

// waterStatusHTML loads today's water and renders it.
func (s *Service) waterStatusHTML(ctx context.Context, userID int64, note string) (string, error) {
	user, err := s.store.GetUser(ctx, userID)
	if err != nil {
		return "", err
	}
	ml, n, err := s.store.WaterForDay(ctx, userID, 0)
	if err != nil {
		return "", err
	}
	return formatWaterHTML(ml, n, profile.WaterGoalML(user.Profile.WeightKG), note), nil
}

// cmdWater handles "/water" (show today + buttons) and "/water 300" (add ml).
func (s *Service) cmdWater(ctx context.Context, chatID, replyTo, userID int64, args string) {
	if err := s.ensureUser(ctx, userID); err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	note := ""
	if f := strings.Fields(strings.TrimSpace(args)); len(f) > 0 {
		raw := strings.TrimSuffix(strings.ToLower(f[0]), "мл")
		ml, err := strconv.Atoi(raw)
		if err != nil || ml < 10 || ml > 5000 {
			s.replyHTML(ctx, chatID, replyTo, "Укажи объём в мл, например <code>/water 300</code> (10–5000).")
			return
		}
		if _, err := s.store.AddWater(ctx, userID, ml); err != nil {
			s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
			return
		}
		note = fmt.Sprintf("➕ %s записал.", fmtWater(ml))
	}
	html, err := s.waterStatusHTML(ctx, userID, note)
	if err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	if _, err := s.tg.SendHTML(ctx, chatID, html, telegram.SendMessageOptions{
		ReplyToMessageID: replyTo,
		ReplyMarkup:      waterKeyboard(),
	}); err != nil {
		s.logger.Warn("send water status failed", "err", err)
	}
}

// handleWaterCallback — water:add:N / water:undo / water:show. Updates the
// status message in place so the number ticks up under the user's thumb.
func (s *Service) handleWaterCallback(ctx context.Context, cb *CallbackQuery) {
	if cb.Message == nil {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		return
	}
	userID := cb.From.ID
	note := ""
	switch {
	case strings.HasPrefix(cb.Data, "water:add:"):
		ml, err := strconv.Atoi(strings.TrimPrefix(cb.Data, "water:add:"))
		if err != nil || ml <= 0 || ml > 5000 {
			_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
			return
		}
		if _, err := s.store.AddWater(ctx, userID, ml); err != nil {
			_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Ошибка записи")
			return
		}
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, fmt.Sprintf("+%d мл", ml))
		note = fmt.Sprintf("➕ %s записал.", fmtWater(ml))
	case cb.Data == "water:undo":
		ml, err := s.store.UndoLastWater(ctx, userID)
		if err != nil {
			_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Ошибка")
			return
		}
		if ml == 0 {
			_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Сегодня нечего убирать")
		} else {
			_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, fmt.Sprintf("−%d мл", ml))
			note = fmt.Sprintf("↩️ Убрал %s.", fmtWater(ml))
		}
	default: // water:show
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
	}
	html, err := s.waterStatusHTML(ctx, userID, note)
	if err != nil {
		s.logger.Warn("water status failed", "user", userID, "err", err)
		return
	}
	if err := s.tg.EditMessageText(ctx, cb.Message.Chat.ID, cb.Message.MessageID, html, waterKeyboard()); err != nil {
		// "message is not modified" is harmless (same text); anything else, log.
		if !strings.Contains(err.Error(), "not modified") {
			s.logger.Debug("water edit failed", "err", err)
		}
	}
}
