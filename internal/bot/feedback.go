package bot

import (
	"context"
	"errors"
	"fmt"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/siriusfreak/hvatit-zhrat/internal/feedback"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
)

// Reports from the app (docs/app/ADR-0006-feedback-and-tour.md §6): `foodbot api` tells every administrator of a
// new one through AppHooks.NotifyAdminsFeedback (sends only), and this process handles their 👀 / ✅ buttons
// (fb:seen:<id>, fb:done:<id>), which set the report's status as the app's admin screen does.

const (
	// feedbackNoticesPerHour bounds the notices of one server; the rest are summed up in one message at the end
	// of the hour.
	feedbackNoticesPerHour = 20
	feedbackNoticeWindow   = time.Hour
	// captionMax is Telegram's bound of a photo's caption.
	captionMax = 1024
)

// feedbackGate counts the notices of the current hour.
type feedbackGate struct {
	mu    sync.Mutex
	start time.Time
	sent  int
	held  int
	timer *time.Timer
	now   func() time.Time
	// flush sends the summary of the held notices (AppHooks.sendHeldSummary); set by the hooks.
	flush func(held int)
}

// take reports whether a notice may go now; when it may not, it is counted and the summary is scheduled for the
// end of the hour.
func (g *feedbackGate) take() bool {
	g.mu.Lock()
	defer g.mu.Unlock()
	now := time.Now()
	if g.now != nil {
		now = g.now()
	}
	if g.start.IsZero() || now.Sub(g.start) >= feedbackNoticeWindow {
		if g.held == 0 {
			g.start, g.sent = now, 0
		}
	}
	if g.held == 0 && g.sent < feedbackNoticesPerHour {
		g.sent++
		return true
	}
	g.held++
	if g.timer == nil && g.flush != nil {
		g.timer = time.AfterFunc(max(g.start.Add(feedbackNoticeWindow).Sub(now), time.Second), g.release)
	}
	return false
}

// release ends the hour: the held notices are summed up and a new hour starts with the next notice.
func (g *feedbackGate) release() {
	g.mu.Lock()
	held := g.held
	g.held, g.sent, g.start, g.timer = 0, 0, time.Time{}, nil
	flush := g.flush
	g.mu.Unlock()
	if held > 0 && flush != nil {
		flush(held)
	}
}

// NotifyAdminsFeedback sends the report to every administrator in their language: the screenshot with the notice
// as its caption, or the notice alone, with the 👀 / ✅ buttons. Without administrators nothing is sent.
func (h *AppHooks) NotifyAdminsFeedback(ctx context.Context, n feedback.Notice) error {
	admins := make([]int64, 0, len(h.adminIDs))
	for _, a := range h.adminIDs {
		if a > 0 {
			admins = append(admins, a)
		}
	}
	if len(admins) == 0 {
		h.logger.Info("feedback: no Telegram administrators configured — the report waits in the app's admin list", "feedback", n.ID)
		return nil
	}
	if !h.feedbackGate().take() {
		h.logger.Info("feedback: over the hourly notices, summed up at the end of the hour", "feedback", n.ID)
		return nil
	}
	var errs []error
	delivered := 0
	for _, admin := range admins {
		lang := h.adminLang(ctx, admin)
		kb := feedbackKeyboard(lang, n.ID, "", "")
		var err error
		if len(n.Screenshot) > 0 {
			name := "screenshot.jpg"
			if n.ScreenMime == "image/png" {
				name = "screenshot.png"
			}
			_, err = h.tg.SendPhoto(ctx, admin, n.Screenshot, name, feedbackNoticeHTML(lang, n, captionMax), telegram.SendMessageOptions{ReplyMarkup: kb})
		} else {
			_, err = h.tg.SendHTML(ctx, admin, feedbackNoticeHTML(lang, n, 0), telegram.SendMessageOptions{ReplyMarkup: kb, DisablePreview: true})
		}
		if err != nil {
			errs = append(errs, fmt.Errorf("admin %d: %w", admin, err))
			continue
		}
		delivered++
	}
	if delivered == 0 && len(errs) > 0 {
		return errors.Join(errs...)
	}
	for _, err := range errs {
		h.logger.Warn("feedback: notice to an administrator failed", "feedback", n.ID, "err", err)
	}
	return nil
}

func (h *AppHooks) feedbackGate() *feedbackGate {
	h.fbOnce.Do(func() {
		h.fb = &feedbackGate{flush: h.sendHeldSummary}
	})
	return h.fb
}

// sendHeldSummary tells the administrators how many reports came over the hourly bound.
func (h *AppHooks) sendHeldSummary(held int) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	for _, admin := range h.adminIDs {
		if admin <= 0 {
			continue
		}
		lang := h.adminLang(ctx, admin)
		if _, err := h.tg.SendHTML(ctx, admin, telegram.EscapeHTML(feedbackHeldText(lang, held)), telegram.SendMessageOptions{}); err != nil {
			h.logger.Warn("feedback: summary of the held notices failed", "admin", admin, "err", err)
		}
	}
}

func feedbackHeldText(lang i18n.Lang, held int) string {
	return lang.Pick(
		fmt.Sprintf("Ещё %s за час — в приложении: Настройки → Админ → Отзывы",
			lang.Count(held, "отзыв", "отзыва", "отзывов", "report", "reports")),
		fmt.Sprintf("%s more this hour — in the app: Settings → Admin → Reports",
			lang.Count(held, "отзыв", "отзыва", "отзывов", "report", "reports")))
}

// adminLang is the administrator's language in the app (users.locale), Russian when never set.
func (h *AppHooks) adminLang(ctx context.Context, admin int64) i18n.Lang {
	return storedLang(ctx, h.store, admin)
}

func storedLang(ctx context.Context, store *postgres.Store, userID int64) i18n.Lang {
	if store == nil {
		return i18n.RU
	}
	l, err := store.UserLocale(ctx, userID)
	if err != nil {
		return i18n.RU
	}
	return i18n.Of(l)
}

func feedbackKindLabel(lang i18n.Lang, kind string) string {
	switch kind {
	case feedback.KindBug:
		return lang.Pick("🐞 Ошибка", "🐞 Bug")
	case feedback.KindIdea:
		return lang.Pick("💡 Идея", "💡 Idea")
	}
	return lang.Pick("💬 Другое", "💬 Other")
}

// feedbackNoticeHTML is the notice of one report. limit > 0 bounds the whole message (a photo's caption): the
// person's text is cut shorter until it fits.
//
//	🐞 Ошибка · №123 · встряхнул
//	Саша (@sasha) · id 412
//	iOS 27.2 · iPhone17,1 · 1.0.0 (42) · /today
//
//	<text, ≤ 700 characters>
//
//	Целиком и журнал — в приложении: Настройки → Админ → Отзывы
func feedbackNoticeHTML(lang i18n.Lang, n feedback.Notice, limit int) string {
	textLimit := feedback.NoticeTextRunes
	for {
		html := feedbackNoticeWith(lang, n, textLimit)
		if limit <= 0 || utf8.RuneCountInString(html) <= limit || textLimit <= 20 {
			return html
		}
		textLimit -= max(utf8.RuneCountInString(html)-limit, 10)
		textLimit = max(textLimit, 20)
	}
}

func feedbackNoticeWith(lang i18n.Lang, n feedback.Notice, textLimit int) string {
	var b strings.Builder
	b.WriteString("<b>" + telegram.EscapeHTML(feedbackKindLabel(lang, n.Kind)) + "</b>")
	fmt.Fprintf(&b, " · №%d", n.ID)
	if n.Source == feedback.SourceShake {
		b.WriteString(lang.Pick(" · встряхнул", " · shaken"))
	}
	b.WriteString("\n")
	who := strings.TrimSpace(n.Name)
	if who == "" {
		who = lang.Pick("Без имени", "No name")
	}
	b.WriteString(telegram.EscapeHTML(who))
	if u := strings.TrimPrefix(strings.TrimSpace(n.Username), "@"); u != "" {
		b.WriteString(" (" + telegram.EscapeHTML("@"+u) + ")")
	}
	fmt.Fprintf(&b, " · id <code>%d</code>\n", n.UserID)
	if line := deviceLine(n); line != "" {
		b.WriteString(telegram.EscapeHTML(line) + "\n")
	}
	b.WriteString("\n")
	b.WriteString(telegram.EscapeHTML(feedback.Clip(strings.TrimSpace(n.Text), textLimit)))
	b.WriteString("\n\n<i>")
	b.WriteString(lang.Pick("Целиком и журнал — в приложении: Настройки → Админ → Отзывы",
		"The whole report and the log are in the app: Settings → Admin → Reports"))
	b.WriteString("</i>")
	return b.String()
}

// deviceLine is "iOS 27.2 · iPhone17,1 · 1.0.0 (42) · /today", leaving out what the app did not tell.
func deviceLine(n feedback.Notice) string {
	var parts []string
	osv := strings.TrimSpace(n.OSVersion)
	platform := map[string]string{"ios": "iOS", "android": "Android", "desktop": "Desktop"}[n.Platform]
	switch {
	case platform != "" && osv != "" && !strings.HasPrefix(strings.ToLower(osv), strings.ToLower(platform)):
		parts = append(parts, platform+" "+osv)
	case osv != "":
		parts = append(parts, osv)
	case platform != "":
		parts = append(parts, platform)
	}
	if m := strings.TrimSpace(n.DeviceModel); m != "" {
		parts = append(parts, m)
	}
	if v := strings.TrimSpace(n.AppVersion); v != "" {
		if b := strings.TrimSpace(n.Build); b != "" {
			v += " (" + b + ")"
		}
		parts = append(parts, v)
	}
	if s := strings.TrimSpace(n.Screen); s != "" {
		parts = append(parts, s)
	}
	return strings.Join(parts, " · ")
}

// feedbackKeyboard is the buttons of a notice: 👀 Видел and ✅ Готово while nobody pressed them; after a press, who
// did it (by = their name) in place of that button.
func feedbackKeyboard(lang i18n.Lang, id int64, status, by string) *telegram.InlineKeyboardMarkup {
	seen := telegram.InlineKeyboardButton{Text: lang.Pick("👀 Видел", "👀 Seen"), CallbackData: fmt.Sprintf("fb:seen:%d", id)}
	done := telegram.InlineKeyboardButton{Text: lang.Pick("✅ Готово", "✅ Done"), CallbackData: fmt.Sprintf("fb:done:%d", id)}
	noop := fmt.Sprintf("fb:noop:%d", id)
	switch status {
	case feedback.StatusSeen:
		seen = telegram.InlineKeyboardButton{Text: lang.Pick("👀 Видел — ", "👀 Seen — ") + by, CallbackData: noop}
	case feedback.StatusDone:
		return &telegram.InlineKeyboardMarkup{InlineKeyboard: [][]telegram.InlineKeyboardButton{{
			{Text: lang.Pick("✅ Готово — ", "✅ Done — ") + by, CallbackData: noop},
		}}}
	}
	return &telegram.InlineKeyboardMarkup{InlineKeyboard: [][]telegram.InlineKeyboardButton{{seen, done}}}
}

// handleFeedbackCallback handles fb:seen:<id>, fb:done:<id> (and fb:noop:<id>, a button that only says who
// pressed it) of an administrator: the report's status changes as in the app, the buttons say who did it.
func (s *Service) handleFeedbackCallback(ctx context.Context, cb *CallbackQuery) {
	parts := strings.SplitN(cb.Data, ":", 3) // fb : seen|done|noop : <id>
	lang := storedLang(ctx, s.store, cb.From.ID)
	if len(parts) != 3 {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		return
	}
	id, err := strconv.ParseInt(parts[2], 10, 64)
	if err != nil || id <= 0 {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, lang.Pick("Битый id", "Bad id"))
		return
	}
	var st, toast string
	switch parts[1] {
	case "seen":
		st, toast = feedback.StatusSeen, lang.Pick("Отмечено: видел", "Marked as seen")
	case "done":
		st, toast = feedback.StatusDone, lang.Pick("Отмечено: готово", "Marked as done")
	default:
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		return
	}
	f, err := s.store.FeedbackByID(ctx, id)
	if err == nil && !(st == feedback.StatusSeen && f.Status == feedback.StatusDone) {
		// «Видел» on a report already done keeps it done (the app may have closed it meanwhile).
		f, err = s.store.SetFeedbackStatus(ctx, id, st, cb.From.ID)
	}
	if errors.Is(err, postgres.ErrFeedbackNotFound) {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, lang.Pick("Этого отзыва уже нет", "This report is gone"))
		if cb.Message != nil {
			_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, nil)
		}
		return
	}
	if err != nil {
		s.logger.Warn("feedback: set status from Telegram failed", "feedback", id, "err", err)
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, lang.Pick("Ошибка БД", "Database error"))
		return
	}
	_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, toast)
	if cb.Message != nil {
		by := strings.TrimSpace(cb.From.FirstName)
		if by == "" {
			by = strconv.FormatInt(cb.From.ID, 10)
		}
		_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, feedbackKeyboard(lang, id, f.Status, by))
	}
}
