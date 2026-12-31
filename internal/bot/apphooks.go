package bot

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"strings"
	"sync"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
)

// AppHooks lets `foodbot api` reach people through the bot's Telegram account (rpc.TelegramHooks, plus
// NotifyAccessChanged). It only SENDS: getUpdates belongs to the bot process alone (Telegram allows one
// consumer per token), and that process also handles the ✅/❌ buttons these messages carry.
type AppHooks struct {
	tg       *telegram.Client
	adminIDs []int64
	store    *postgres.Store
	logger   *slog.Logger
	gap      time.Duration // between broadcast messages

	// fb bounds the notices of reports (feedback.go), made on first use.
	fbOnce sync.Once
	fb     *feedbackGate
}

// NewAppHooks builds the hooks over a send-only Telegram client.
func NewAppHooks(tg *telegram.Client, adminIDs []int64, store *postgres.Store, logger *slog.Logger) *AppHooks {
	if logger == nil {
		logger = slog.Default()
	}
	return &AppHooks{tg: tg, adminIDs: adminIDs, store: store, logger: logger, gap: announceGap}
}

func (h *AppHooks) isAdmin(id int64) bool {
	for _, a := range h.adminIDs {
		if a == id {
			return true
		}
	}
	return false
}

// NotifyAdminsNewAccount tells every admin that an account made in the app waits for approval, with the
// bot's own ✅ Одобрить / ❌ Отклонить buttons (access:approve:<id>, access:reject:<id>).
func (h *AppHooks) NotifyAdminsNewAccount(ctx context.Context, who accounts.Newcomer) error {
	userID := who.UserID
	if len(h.adminIDs) == 0 {
		h.logger.Warn("app account waits for approval, but no admins are configured", "user", userID)
		return nil
	}
	html := appAccountRequestHTML(who)
	kb := accessKeyboard(userID)
	var errs []error
	delivered := 0
	for _, admin := range h.adminIDs {
		if admin <= 0 {
			continue
		}
		if _, err := h.tg.SendHTML(ctx, admin, html, telegram.SendMessageOptions{ReplyMarkup: kb}); err != nil {
			errs = append(errs, fmt.Errorf("admin %d: %w", admin, err))
			continue
		}
		delivered++
	}
	if delivered == 0 && len(errs) > 0 {
		return errors.Join(errs...)
	}
	for _, err := range errs {
		h.logger.Warn("notify admin of an app account failed", "user", userID, "err", err)
	}
	return nil
}

// appAccountRequestHTML is the admins' notice of a new app account. The name and the e-mail are the
// person's own words (a Google profile name, an address the identity provider may not have checked): the
// notice says so, with the login at the provider next to them, before anyone presses ✅.
func appAccountRequestHTML(n accounts.Newcomer) string {
	who := strings.TrimSpace(n.Name)
	if who == "" {
		who = "Без имени"
	}
	var b strings.Builder
	b.WriteString("🔔 <b>Новый аккаунт в приложении</b> 📱\n")
	b.WriteString(telegram.EscapeHTML(who))
	if e := strings.TrimSpace(n.Email); e != "" {
		b.WriteString(" · " + telegram.EscapeHTML(e))
		if !n.EmailVerified {
			b.WriteString(" (e-mail не подтверждён)")
		}
	}
	if u := strings.TrimSpace(n.Username); u != "" {
		b.WriteString("\nлогин в сервисе входа: <code>" + telegram.EscapeHTML(u) + "</code>")
	}
	fmt.Fprintf(&b, "\nid: <code>%d</code>\n", n.UserID)
	b.WriteString("<i>Имя и e-mail человек указывает сам — одобряйте, только если узнали его. ")
	b.WriteString("Одобрить — откроется доступ в приложении. Человек может и сам: ключом из /app в своём Telegram.</i>")
	return b.String()
}

func accessKeyboard(userID int64) *telegram.InlineKeyboardMarkup {
	return &telegram.InlineKeyboardMarkup{InlineKeyboard: [][]telegram.InlineKeyboardButton{{
		{Text: "✅ Одобрить", CallbackData: fmt.Sprintf("access:approve:%d", userID)},
		{Text: "❌ Отклонить", CallbackData: fmt.Sprintf("access:reject:%d", userID)},
	}}}
}

// Announce sends the app's announcement (plain text) to everyone the bot's own /announce reaches:
// approved Telegram users and the seed admins, never an app-only (negative) id.
func (h *AppHooks) Announce(ctx context.Context, text string) (sent, failed int, err error) {
	recipients, err := listAnnouncementRecipients(ctx, h.store, h.adminIDs)
	if err != nil {
		return 0, 0, fmt.Errorf("announcement recipients: %w", err)
	}
	if len(recipients) == 0 {
		return 0, 0, nil
	}
	sent, failedIDs := broadcastAnnouncement(ctx, h.tg, h.logger, recipients, announcementHTML(telegram.EscapeHTML(text)), h.gap)
	h.logger.Info("app announcement sent to Telegram", "recipients", len(recipients), "sent", sent, "failed", len(failedIDs))
	return sent, len(failedIDs), nil
}

// NotifyLinked tells a Telegram user that their import key was used: the diary now opens in the app for
// that login. A key read by someone else (over a shoulder, from a log) must not take a diary unnoticed.
func (h *AppHooks) NotifyLinked(ctx context.Context, tgUserID int64, login string) error {
	if tgUserID <= 0 {
		return nil
	}
	_, err := h.tg.SendHTML(ctx, tgUserID, appLinkedHTML(login), telegram.SendMessageOptions{ReplyMarkup: mainReplyKeyboardFor(h.isAdmin(tgUserID))})
	return err
}

// appLinkedHTML is the notice of NotifyLinked.
func appLinkedHTML(login string) string {
	who := strings.TrimSpace(login)
	if who == "" {
		who = "без имени"
	}
	return "🔗 <b>Твой дневник привязан к приложению «Хватит жрать»</b>\n" +
		"Вход: " + telegram.EscapeHTML(who) + "\n\n" +
		"Теперь всё, что записано здесь и в приложении, — один дневник. " +
		"<b>Если ключ из /app вводил не ты</b> — сразу напиши администратору: этот вход видит весь твой дневник."
}

// NotifyAccessChanged tells a Telegram user that an administrator opened or closed their access from the
// app, with the same words as the bot's buttons. App-only users (negative ids) have no chat: nothing is sent.
func (h *AppHooks) NotifyAccessChanged(ctx context.Context, userID int64, access domain.Access) error {
	if userID <= 0 {
		return nil
	}
	kb := mainReplyKeyboardFor(h.isAdmin(userID))
	switch access {
	case domain.AccessApproved:
		if _, err := h.tg.SendHTML(ctx, userID, telegram.EscapeHTML("✅ Доступ открыт! Можешь пользоваться ботом — пришли фото еды или жми /start."),
			telegram.SendMessageOptions{ReplyMarkup: kb}); err != nil {
			return err
		}
		_, err := h.tg.SendHTML(ctx, userID, helpText(), telegram.SendMessageOptions{ReplyMarkup: kb})
		return err
	case domain.AccessBlocked:
		_, err := h.tg.SendHTML(ctx, userID, telegram.EscapeHTML("Администратор закрыл доступ к боту."), telegram.SendMessageOptions{ReplyMarkup: kb})
		return err
	}
	return nil
}
