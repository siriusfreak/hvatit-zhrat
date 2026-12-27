package bot

import (
	"context"
	"fmt"
	"net/url"
	"strings"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
)

// /app (also /приложение and the «📱 Приложение» button): the import key for the phone app
// (docs/app/ADR-0001-app.md, A8). The app presents it to AccountService.LinkTelegram and the whole diary
// of this Telegram user becomes the app account's.

// SetPublicBaseURL sets the app's site (PUBLIC_BASE_URL) for the link /app hands out; without it /app says the
// app is not set up for this bot and hands out no key. Call before Run.
func (s *Service) SetPublicBaseURL(base string) {
	s.publicBaseURL = strings.TrimRight(strings.TrimSpace(base), "/")
}

func (s *Service) cmdApp(ctx context.Context, msg *Message) {
	if msg.From == nil || msg.From.ID <= 0 {
		return
	}
	userID, chatID := msg.From.ID, msg.Chat.ID
	// The key opens the whole diary: never in a group, where everybody would see it.
	if chatID != userID {
		s.replyHTML(ctx, chatID, msg.MessageID, "🔒 Ключ для приложения выдаю только в личных сообщениях — напиши мне в личку.")
		return
	}
	// Without the app's server (PUBLIC_BASE_URL) a key leads nowhere: say so instead of handing one out.
	if s.publicBaseURL == "" {
		s.replyHTML(ctx, chatID, msg.MessageID, appNotSetUpHTML)
		return
	}
	code, expires, err := s.accounts.CreateLinkCode(ctx, userID)
	if err != nil {
		s.logger.Error("APP: link code failed", "user", userID, "err", err)
		s.replyHTML(ctx, chatID, msg.MessageID, "Не получилось выдать ключ — попробуй ещё раз через минуту.")
		return
	}
	s.logger.Info("app link code issued", "user", userID, "expires", expires)
	if _, err := s.tg.SendHTML(ctx, chatID, appLinkHTML(code, s.publicBaseURL, accounts.LinkCodeTTL), telegram.SendMessageOptions{
		ReplyToMessageID: msg.MessageID,
		DisablePreview:   true, // a preview card of the link page is noise next to the key
		ReplyMarkup:      mainReplyKeyboardFor(s.isAdmin(userID)),
	}); err != nil {
		s.logger.Warn("send app link code failed", "user", userID, "err", err)
	}
}

// appNotSetUpHTML is the answer to /app of a bot whose server has no app (PUBLIC_BASE_URL is not set).
const appNotSetUpHTML = "📱 Приложение «Хватит жрать» для этого бота пока не подключено: администратор не указал адрес " +
	"его сервера. Дневник здесь, в Telegram, работает как обычно."

// appLinkHTML is the answer to /app: the key, the link that carries it into the app, how long it lives
// and what to do by hand.
func appLinkHTML(code, publicBaseURL string, ttl time.Duration) string {
	var b strings.Builder
	b.WriteString("📱 <b>Ключ для приложения «Хватит жрать»</b>\n\n")
	fmt.Fprintf(&b, "<code>%s</code>\n\n", telegram.EscapeHTML(code))
	if publicBaseURL != "" {
		// The key goes in the fragment: browsers never send it, so it stays out of every access log on the
		// way (the page reads it with its own script, the app from the link it is handed).
		link := publicBaseURL + "/link#code=" + url.QueryEscape(code)
		fmt.Fprintf(&b, "Открой ссылку на телефоне, где стоит приложение, — ключ подставится сам:\n%s\n\n", telegram.EscapeHTML(link))
		b.WriteString("Или открой в приложении «Импорт из Telegram» и введи ключ вручную.\n\n")
	} else {
		b.WriteString("Открой в приложении «Импорт из Telegram» и введи этот ключ.\n\n")
	}
	fmt.Fprintf(&b, "⏳ Ключ одноразовый и действует %s. Никому его не показывай: с ним видно весь твой дневник.\n", minutesAccusative(int(ttl/time.Minute)))
	b.WriteString("Всё, что ты записал здесь, окажется в приложении, а я продолжу работать как раньше — можно пользоваться и тем и другим. Новый ключ — снова /app.")
	return b.String()
}

// minutesAccusative says "1 минуту", "3 минуты", "15 минут" (after «действует»).
func minutesAccusative(n int) string {
	form := "минут"
	switch m := n % 100; {
	case m >= 11 && m <= 14:
	case m%10 == 1:
		form = "минуту"
	case m%10 >= 2 && m%10 <= 4:
		form = "минуты"
	}
	return fmt.Sprintf("%d %s", n, form)
}
