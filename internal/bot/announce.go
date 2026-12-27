package bot

import (
	"context"
	"fmt"
	"log/slog"
	"strings"
	"sync"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
)

// Announcements: one message from an admin to everyone who uses the bot.
//
// Nothing is sent without a preview first — and the preview doubles as
// validation, because it goes out through the very same call the broadcast
// will use. If the admin's markup is broken, it breaks here, on their own
// screen, instead of half-way through the user list.

const (
	// announceTTL bounds how long a half-written announcement stays armed.
	announceTTL = 30 * time.Minute
	// announceGap paces the send. Telegram tolerates ~30 messages a second;
	// staying well under that keeps us out of 429s entirely.
	announceGap = 50 * time.Millisecond
	// announceMaxRecipients is a sanity bound, not a policy.
	announceMaxRecipients = 1000
)

// announceRegistry holds an admin's in-progress announcement: first the
// "waiting for the text" flag, then the drafted text awaiting confirmation.
type announceRegistry struct {
	mu    sync.Mutex
	state map[int64]*announceDraft
}

type announceDraft struct {
	awaiting bool // armed, text not typed yet
	text     string
	at       time.Time
}

func newAnnounceRegistry() *announceRegistry {
	return &announceRegistry{state: make(map[int64]*announceDraft)}
}

func (r *announceRegistry) Arm(userID int64) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.state[userID] = &announceDraft{awaiting: true, at: time.Now()}
}

// Awaiting reports whether this user's next message is the announcement text.
func (r *announceRegistry) Awaiting(userID int64) bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	d, ok := r.state[userID]
	if !ok || !d.awaiting {
		return false
	}
	if time.Since(d.at) > announceTTL {
		delete(r.state, userID)
		return false
	}
	return true
}

func (r *announceRegistry) SetText(userID int64, text string) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.state[userID] = &announceDraft{text: text, at: time.Now()}
}

// Take removes and returns the drafted text.
func (r *announceRegistry) Take(userID int64) (string, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	d, ok := r.state[userID]
	delete(r.state, userID)
	if !ok || d.text == "" || time.Since(d.at) > announceTTL {
		return "", false
	}
	return d.text, true
}

func (r *announceRegistry) Clear(userID int64) {
	r.mu.Lock()
	defer r.mu.Unlock()
	delete(r.state, userID)
}

func announceKeyboard(n int) *telegram.InlineKeyboardMarkup {
	return &telegram.InlineKeyboardMarkup{
		InlineKeyboard: [][]telegram.InlineKeyboardButton{{
			{Text: fmt.Sprintf("📣 Отправить всем (%d)", n), CallbackData: "announce:send"},
			{Text: "❌ Отмена", CallbackData: "announce:cancel"},
		}},
	}
}

// cmdAnnounce starts the flow. With arguments the text is taken straight
// from the command; without, the admin's next message becomes the text.
func (s *Service) cmdAnnounce(ctx context.Context, chatID, replyTo, userID int64, args string) {
	if !s.isAdmin(userID) {
		s.replyHTML(ctx, chatID, replyTo, "Команда только для администратора.")
		return
	}
	if text := strings.TrimSpace(args); text != "" {
		s.previewAnnouncement(ctx, chatID, replyTo, userID, text)
		return
	}
	s.announces.Arm(userID)
	s.replyHTML(ctx, chatID, replyTo,
		"📣 Что объявить? Пришли текст следующим сообщением — покажу, как он будет выглядеть, и спрошу подтверждение.\n\n"+
			"<i>Можно с разметкой: <code>&lt;b&gt;жирный&lt;/b&gt;</code>, <code>&lt;i&gt;курсив&lt;/i&gt;</code>, ссылки. "+
			"Отменить — /cancel.</i>")
}

// handleAnnounceInput takes the admin's typed text and previews it.
func (s *Service) handleAnnounceInput(ctx context.Context, msg *Message, text string) {
	s.previewAnnouncement(ctx, msg.Chat.ID, msg.MessageID, msg.From.ID, text)
}

// previewAnnouncement renders the announcement exactly as recipients will
// see it. A send failure here means the markup is broken — better found now.
func (s *Service) previewAnnouncement(ctx context.Context, chatID, replyTo, userID int64, text string) {
	recipients, err := s.announcementRecipients(ctx)
	if err != nil {
		s.logger.Error("ANNOUNCE: cannot list recipients", "err", err)
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Не смог получить список пользователей: "+err.Error()))
		s.announces.Clear(userID)
		return
	}
	if len(recipients) == 0 {
		s.replyHTML(ctx, chatID, replyTo, "Некому отправлять — одобренных пользователей нет.")
		s.announces.Clear(userID)
		return
	}

	if _, err := s.tg.SendRichHTML(ctx, chatID, announcementHTML(text), telegram.SendMessageOptions{
		ReplyToMessageID: replyTo,
		ReplyMarkup:      announceKeyboard(len(recipients)),
	}); err != nil {
		s.logger.Warn("announce preview failed", "err", err)
		s.announces.Clear(userID)
		s.replyPlain(ctx, chatID, replyTo,
			"⚠ Телеграм не принял этот текст — скорее всего сломана разметка: "+err.Error()+
				"\nПришли заново, например без HTML-тегов.")
		return
	}
	s.announces.SetText(userID, text)
}

// announcementHTML is the wrapper recipients see, so a broadcast never looks
// like the bot malfunctioning.
func announcementHTML(text string) string {
	// Plain text: header and body go through as one flow, so the blank line
	// after the header is a real blank line like every other one.
	if !telegram.HasBlockMarkup(text) {
		return telegram.PlainToRichHTML("📣 <b>Объявление</b>\n\n" + text)
	}
	// The admin authored block markup — it lays itself out, and the header
	// only needs a block of its own.
	return "<p>📣 <b>Объявление</b></p>" + text
}

// announcementRecipients is everyone who can use the bot: approved users
// plus the seed admins, who may never have needed approving.
func (s *Service) announcementRecipients(ctx context.Context) ([]int64, error) {
	return listAnnouncementRecipients(ctx, s.store, s.adminIDs)
}

// listAnnouncementRecipients is announcementRecipients for the bot and for the app's announcements
// (AppHooks.Announce).
func listAnnouncementRecipients(ctx context.Context, store *postgres.Store, adminIDs []int64) ([]int64, error) {
	users, err := store.ListUsersByAccess(ctx, domain.AccessApproved, announceMaxRecipients)
	if err != nil {
		return nil, err
	}
	return mergeRecipients(users, adminIDs), nil
}

// mergeRecipients unions the approved users with the seed admins, in order
// and without repeats. An admin who was never formally approved still has to
// receive the announcement — and an admin who WAS approved must not get it
// twice. Only Telegram users: an account made in the app has a negative id,
// which is no chat (negative chat ids are Telegram groups).
func mergeRecipients(users []postgres.PendingUser, admins []int64) []int64 {
	seen := make(map[int64]struct{}, len(users)+len(admins))
	out := make([]int64, 0, len(users)+len(admins))
	add := func(id int64) {
		if id <= 0 {
			return
		}
		if _, dup := seen[id]; dup {
			return
		}
		seen[id] = struct{}{}
		out = append(out, id)
	}
	for _, u := range users {
		add(u.TGUserID)
	}
	for _, id := range admins {
		add(id)
	}
	return out
}

// handleAnnounceSend delivers the confirmed announcement and reports the
// tally — including who it could not reach, which is how an admin learns
// someone has blocked the bot.
func (s *Service) handleAnnounceSend(ctx context.Context, cb *CallbackQuery) {
	if cb.Message == nil {
		return
	}
	chatID, replyTo, userID := cb.Message.Chat.ID, cb.Message.MessageID, cb.From.ID
	if !s.isAdmin(userID) {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Только для админа")
		return
	}
	text, ok := s.announces.Take(userID)
	if !ok {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Черновик устарел")
		s.replyHTML(ctx, chatID, replyTo, "Черновик объявления уже не активен — начни заново кнопкой 📣 Анонс.")
		return
	}
	_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Рассылаю…")
	// Detach the buttons so a second tap can't send it twice.
	_ = s.tg.EditMessageReplyMarkup(ctx, chatID, cb.Message.MessageID, nil)

	recipients, err := s.announcementRecipients(ctx)
	if err != nil {
		s.logger.Error("ANNOUNCE: cannot list recipients", "err", err)
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Не смог получить список пользователей: "+err.Error()))
		return
	}

	start := time.Now()
	sent, failed := broadcastAnnouncement(ctx, s.tg, s.logger, recipients, announcementHTML(text), announceGap)
	s.logger.Info("announcement sent", "by", userID, "recipients", len(recipients),
		"sent", sent, "failed", len(failed), "latency_ms", time.Since(start).Milliseconds())

	report := fmt.Sprintf("📣 Разослано: <b>%d</b> из %d.", sent, len(recipients))
	if len(failed) > 0 {
		ids := make([]string, 0, len(failed))
		for _, id := range failed {
			ids = append(ids, fmt.Sprintf("<code>%d</code>", id))
		}
		report += fmt.Sprintf("\nНе доставлено <b>%d</b> (скорее всего заблокировали бота): %s",
			len(failed), strings.Join(ids, ", "))
	}
	s.replyHTML(ctx, chatID, replyTo, report)
}

func (s *Service) handleAnnounceCancel(ctx context.Context, cb *CallbackQuery) {
	if cb.Message == nil {
		return
	}
	s.announces.Clear(cb.From.ID)
	_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Отменил")
	_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, nil)
	s.replyHTML(ctx, cb.Message.Chat.ID, cb.Message.MessageID, "❌ Объявление отменено, никому не ушло.")
}

// broadcastAnnouncement sends the rich HTML to every recipient, gap apart, and returns how many got it and
// who did not (most likely they blocked the bot).
func broadcastAnnouncement(ctx context.Context, tg *telegram.Client, logger *slog.Logger, recipients []int64, html string, gap time.Duration) (sent int, failed []int64) {
	failed = make([]int64, 0)
	for i, id := range recipients {
		if i > 0 {
			select {
			case <-ctx.Done():
			case <-time.After(gap):
			}
		}
		if _, err := tg.SendRichHTML(ctx, id, html, telegram.SendMessageOptions{}); err != nil {
			logger.Warn("announce: delivery failed", "to", id, "err", err)
			failed = append(failed, id)
			continue
		}
		sent++
	}
	return sent, failed
}
