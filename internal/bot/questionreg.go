package bot

import (
	"context"
	"fmt"
	"strconv"
	"strings"
	"sync"

	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
)

// questionRegistry remembers the answer options of the agent's last
// clarifying question per user, so a button tap can be turned back into the
// option's text and fed into the same agent session.
type questionRegistry struct {
	mu sync.Mutex
	m  map[int64][]string
}

func newQuestionRegistry() *questionRegistry { return &questionRegistry{m: make(map[int64][]string)} }

func (r *questionRegistry) Set(userID int64, options []string) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.m[userID] = append([]string(nil), options...)
}

func (r *questionRegistry) Get(userID int64, i int) (string, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	opts, ok := r.m[userID]
	if !ok || i < 0 || i >= len(opts) {
		return "", false
	}
	return opts[i], true
}

func (r *questionRegistry) Clear(userID int64) {
	r.mu.Lock()
	defer r.mu.Unlock()
	delete(r.m, userID)
}

// questionKeyboard — one button per answer option (labels can be long, so
// one per row).
func questionKeyboard(options []string) *telegram.InlineKeyboardMarkup {
	rows := make([][]telegram.InlineKeyboardButton, 0, len(options))
	for i, o := range options {
		rows = append(rows, []telegram.InlineKeyboardButton{{Text: o, CallbackData: fmt.Sprintf("ans:%d", i)}})
	}
	return &telegram.InlineKeyboardMarkup{InlineKeyboard: rows}
}

// handleAnswer — the user tapped an option under a clarifying question. Detach
// the buttons and continue the SAME agent session with the option text as the
// user's reply (mirrors handleRefine).
func (s *Service) handleAnswer(ctx context.Context, cb *CallbackQuery) {
	if cb.Message == nil {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		return
	}
	idx, err := strconv.Atoi(strings.TrimPrefix(cb.Data, "ans:"))
	if err != nil {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		return
	}
	answer, ok := s.questions.Get(cb.From.ID, idx)
	if !ok {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Вопрос устарел")
		s.replyHTML(ctx, cb.Message.Chat.ID, cb.Message.MessageID, "Этот вопрос уже не актуален — опиши заново.")
		return
	}
	s.questions.Clear(cb.From.ID)
	_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, answer)
	_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, nil)
	select {
	case s.jobs <- mealRequest{
		UserID:    cb.From.ID,
		ChatID:    cb.Message.Chat.ID,
		Caption:   answer,
		LastMsgID: cb.Message.MessageID,
		Reason:    "answer",
	}:
	default:
		s.logger.Warn("answer queue full", "user", cb.From.ID)
		s.replyHTML(ctx, cb.Message.Chat.ID, cb.Message.MessageID, "⚠ Очередь занята, попробуй ещё раз.")
	}
}
