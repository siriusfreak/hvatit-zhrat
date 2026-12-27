package bot

import (
	"context"
	"errors"
	"fmt"
	"strconv"
	"strings"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
)

// mealActionsKeyboard is the inline keyboard attached to "✅ Записал" /
// "🔄 Обновил" replies. Tapping "✏️ Изменить" arms the edit-registry for
// this user → their next message routes back through agent edit-mode for
// the given meal id.
func mealActionsKeyboard(mealID int64) *telegram.InlineKeyboardMarkup {
	return &telegram.InlineKeyboardMarkup{
		InlineKeyboard: [][]telegram.InlineKeyboardButton{
			{{Text: "✏️ Изменить", CallbackData: fmt.Sprintf("edit:%d", mealID)}},
		},
	}
}

// proposalKeyboard — кнопки под черновиком приёма пищи. Save идёт в БД,
// Cancel дискардит pending без записи. Сверху — до 3 «уточняющих» кнопок
// (refine:N), которые агент предложил исходя из своих сомнений: тап
// пересчитывает черновик с этой поправкой.
func proposalKeyboard(refinements []string, splitDays int) *telegram.InlineKeyboardMarkup {
	var rows [][]telegram.InlineKeyboardButton
	for i, r := range refinements {
		if i >= 3 {
			break
		}
		rows = append(rows, []telegram.InlineKeyboardButton{
			{Text: "🔧 " + r, CallbackData: fmt.Sprintf("refine:%d", i)},
		})
	}
	// "Bought for several days" — spread the draft evenly over N days.
	splitLabel, saveLabel := "📆 Разбить на дни", "✅ Сохранить"
	if splitDays > 1 {
		splitLabel = fmt.Sprintf("📆 На %d дн. ✓ (изменить)", splitDays)
		saveLabel = fmt.Sprintf("✅ Сохранить (%d дн.)", splitDays)
	}
	rows = append(rows, []telegram.InlineKeyboardButton{{Text: splitLabel, CallbackData: "proposal:split"}})
	rows = append(rows, []telegram.InlineKeyboardButton{
		{Text: saveLabel, CallbackData: "proposal:confirm"},
		{Text: "❌ Отмена", CallbackData: "proposal:cancel"},
	})
	return &telegram.InlineKeyboardMarkup{InlineKeyboard: rows}
}

// formatProposalHTML рисует расклад нового приёма пищи: общее имя, каждый
// компонент с граммами и КБЖУ, итоговые числа. Бот покажет это под кнопками
// Save/Cancel перед записью в БД.
func formatProposalHTML(m domain.MealEntry, splitDays int) string {
	var b strings.Builder
	fmt.Fprintf(&b, "<h4>🍽 Готов записать: %s</h4>\n", telegram.EscapeHTML(m.Description))
	if len(m.Items) > 0 {
		b.WriteString(`<table bordered compact><tr><th>Компонент</th><th align="right">г</th><th align="right">ккал</th><th align="right">Б</th><th align="right">Ж</th><th align="right">У</th><th align="right">Кл</th></tr>`)
		var grams float64
		for _, it := range m.Items {
			grams += it.Grams
			fmt.Fprintf(&b, `<tr><td>%s</td><td align="right">%.0f</td><td align="right">%.0f</td><td align="right">%.1f</td><td align="right">%.1f</td><td align="right">%.1f</td><td align="right">%.1f</td></tr>`,
				telegram.EscapeHTML(it.Name), it.Grams, it.Kcal, it.ProteinG, it.FatG, it.CarbsG, it.FiberG)
		}
		if len(m.Items) > 1 {
			fmt.Fprintf(&b, `<tr><td><b>Итого</b></td><td align="right"><b>%.0f</b></td><td align="right"><b>%.0f</b></td><td align="right"><b>%.0f</b></td><td align="right"><b>%.0f</b></td><td align="right"><b>%.0f</b></td><td align="right"><b>%.0f</b></td></tr>`,
				grams, m.TotalKcal, m.TotalProteinG, m.TotalFatG, m.TotalCarbsG, m.TotalFiberG)
		}
		b.WriteString("</table>\n")
	} else {
		fmt.Fprintf(&b, "<p><b>Итого: %.0f ккал</b> (Б/Ж/У %.0f/%.0f/%.0f г)</p>\n",
			m.TotalKcal, m.TotalProteinG, m.TotalFatG, m.TotalCarbsG)
	}
	if m.Confidence != "" && m.Confidence != domain.ConfidenceHigh {
		fmt.Fprintf(&b, "<p><i>Уверенность: %s</i></p>\n", string(m.Confidence))
	}
	if splitDays > 1 {
		f := float64(splitDays)
		fmt.Fprintf(&b, "<p>📆 <b>Разбить на %d дн.</b> — по ~%.0f ккал/день (Б/Ж/У %.0f/%.0f/%.0f), начиная с сегодня.</p>\n",
			splitDays, m.TotalKcal/f, m.TotalProteinG/f, m.TotalFatG/f, m.TotalCarbsG/f)
	}
	if m.WaterML > 0 {
		if splitDays > 1 {
			fmt.Fprintf(&b, "<p>💧 +%s к воде (по ~%s в день)</p>\n", fmtWater(m.WaterML), fmtWater(m.WaterML/splitDays))
		} else {
			fmt.Fprintf(&b, "<p>💧 +%s к воде</p>\n", fmtWater(m.WaterML))
		}
	}
	b.WriteString("<footer>Сохранить или отменить?</footer>")
	return b.String()
}

// retryKeyboard — inline-кнопка «🔁 Повторить» под сообщениями об ошибке.
// Вешается ТОЛЬКО когда у бота в retryRegistry есть сохранённый запрос —
// иначе тапнуть некуда.
func retryKeyboard() *telegram.InlineKeyboardMarkup {
	return &telegram.InlineKeyboardMarkup{
		InlineKeyboard: [][]telegram.InlineKeyboardButton{
			{{Text: "🔁 Повторить", CallbackData: "retry"}},
		},
	}
}

// profileGenderKeyboard / profileGoalKeyboard — inline-кнопки для шагов
// мастера профиля, где открытый текст не нужен (это закрытые множества).
func profileGenderKeyboard() *telegram.InlineKeyboardMarkup {
	return &telegram.InlineKeyboardMarkup{
		InlineKeyboard: [][]telegram.InlineKeyboardButton{
			{
				{Text: "👨 Мужской", CallbackData: "profile:gender:m"},
				{Text: "👩 Женский", CallbackData: "profile:gender:f"},
			},
		},
	}
}

func profileActivityKeyboard() *telegram.InlineKeyboardMarkup {
	return &telegram.InlineKeyboardMarkup{
		InlineKeyboard: [][]telegram.InlineKeyboardButton{
			{{Text: "🛋 Сидячий (×1.2)", CallbackData: "profile:activity:1.2"}},
			{{Text: "🚶 Лёгкий (×1.4)", CallbackData: "profile:activity:1.4"}},
			{{Text: "🏃 Средний (×1.55)", CallbackData: "profile:activity:1.55"}},
			{{Text: "💪 Высокий (×1.725)", CallbackData: "profile:activity:1.725"}},
			{{Text: "🔥 Очень высокий (×1.9)", CallbackData: "profile:activity:1.9"}},
		},
	}
}

// profileEditMenuKeyboard — inline-кнопки «что поменять» под сводкой
// текущего профиля. Каждая кнопка арм-ит мастер на ОДИН шаг для этого
// поля; полный re-setup — «🔁 Заново».
func profileEditMenuKeyboard() *telegram.InlineKeyboardMarkup {
	return &telegram.InlineKeyboardMarkup{
		InlineKeyboard: [][]telegram.InlineKeyboardButton{
			{
				{Text: "📏 Рост", CallbackData: "profile:edit:height"},
				{Text: "⚖️ Вес", CallbackData: "profile:edit:weight"},
				{Text: "🎂 Возраст", CallbackData: "profile:edit:age"},
			},
			{
				{Text: "👤 Пол", CallbackData: "profile:edit:gender"},
				{Text: "🏃 Активность", CallbackData: "profile:edit:activity"},
				{Text: "🎯 Цель", CallbackData: "profile:edit:goal"},
			},
			{{Text: "🌍 Часовой пояс", CallbackData: "profile:tzmenu"}},
			{{Text: "🔁 Пройти мастер заново", CallbackData: "profile:edit:all"}},
		},
	}
}

// timezoneOptions are the quick-pick IANA zones offered in the picker.
var timezoneOptions = []struct{ Label, TZ string }{
	{"🇩🇪 Берлин (UTC+1/2)", "Europe/Berlin"},
	{"🇷🇺 Москва (UTC+3)", "Europe/Moscow"},
	{"🇺🇦 Киев (UTC+2/3)", "Europe/Kyiv"},
	{"🇬🇧 Лондон (UTC+0/1)", "Europe/London"},
	{"🇪🇸 Мадрид (UTC+1/2)", "Europe/Madrid"},
	{"🇹🇷 Стамбул (UTC+3)", "Europe/Istanbul"},
	{"🇦🇲 Ереван (UTC+4)", "Asia/Yerevan"},
	{"🇬🇪 Тбилиси (UTC+4)", "Asia/Tbilisi"},
	{"🇦🇪 Дубай (UTC+4)", "Asia/Dubai"},
	{"🇹🇭 Бангкок (UTC+7)", "Asia/Bangkok"},
}

func profileTimezoneKeyboard() *telegram.InlineKeyboardMarkup {
	var rows [][]telegram.InlineKeyboardButton
	for _, o := range timezoneOptions {
		rows = append(rows, []telegram.InlineKeyboardButton{
			{Text: o.Label, CallbackData: "profile:tz:" + o.TZ},
		})
	}
	return &telegram.InlineKeyboardMarkup{InlineKeyboard: rows}
}

func profileGoalKeyboard() *telegram.InlineKeyboardMarkup {
	return &telegram.InlineKeyboardMarkup{
		InlineKeyboard: [][]telegram.InlineKeyboardButton{
			{{Text: "🐢 Похудеть мягко (−10%)", CallbackData: "profile:goal:lose_mild"}},
			{{Text: "📉 Похудеть (−15%)", CallbackData: "profile:goal:lose"}},
			{{Text: "🔥 Похудеть быстро (−25%)", CallbackData: "profile:goal:lose_hard"}},
			{{Text: "⚖️ Поддерживать", CallbackData: "profile:goal:maintain"}},
			{{Text: "📈 Набрать (+10%)", CallbackData: "profile:goal:gain"}},
		},
	}
}

// formatProfileResult — текст после успешного завершения мастера.
func formatProfileResult(p domain.Profile, t domain.DailyTargets) string {
	return fmt.Sprintf(
		"✅ <b>Профиль сохранён</b>\nРост %d см, вес %.1f кг, возраст %d, пол %s, цель — %s.\n\n"+
			"<b>Дневная норма</b>\nккал: <b>%d</b>\nБ/Ж/У: %d / %d / %d г\n\n"+
			"<i>%s</i>\n\nЦели можно пересчитать в любой момент: /profile.",
		p.HeightCM, p.WeightKG, p.Age, genderRu(p.Gender), goalRu(p.Goal),
		t.Kcal, t.ProteinG, t.FatG, t.CarbsG,
		profile.Debug(p, t),
	)
}

func genderRu(g string) string {
	if g == "f" {
		return "ж"
	}
	return "м"
}

func tzOrDefault(tz string) string {
	if tz == "" {
		return "Europe/Moscow"
	}
	return tz
}

func goalRu(g string) string {
	switch g {
	case "lose_mild":
		return "похудеть мягко"
	case "lose":
		return "похудеть"
	case "lose_hard":
		return "похудеть быстро"
	case "gain":
		return "набрать"
	default:
		return "поддерживать"
	}
}

// mainReplyKeyboard is the persistent on-screen keyboard the bot shows under
// the input field. Buttons send their visible label as a plain text message;
// buttonToCommand translates those labels back to the slash-commands above.
//
// We don't put button-labels into the slash-command syntax (no "/today" inside
// the button) — sending pretty labels reads better in the chat history.
// mainReplyKeyboardFor builds the persistent keyboard. Admins get one extra
// row: the broadcast button is theirs alone, and nobody else should even see
// that it exists.
func mainReplyKeyboardFor(isAdmin bool) *telegram.ReplyKeyboardMarkup {
	rows := [][]telegram.KeyboardButton{
		{{Text: "📊 Сегодня"}, {Text: "📅 Неделя"}, {Text: "📈 Графики"}},
		{{Text: "🏦 Банк"}, {Text: "🍳 Рецепт"}, {Text: "💧 Вода"}},
		{{Text: "🧾 Чеки"}, {Text: "⚙️ Профиль"}, {Text: "ℹ️ Помощь"}},
		{{Text: "✅ Готово"}, {Text: "❌ Отмена"}, {Text: "📱 Приложение"}},
	}
	if isAdmin {
		rows = append(rows, []telegram.KeyboardButton{{Text: "📣 Анонс"}, {Text: "👥 Люди"}})
	}
	return &telegram.ReplyKeyboardMarkup{
		ResizeKeyboard: true,
		IsPersistent:   true,
		Keyboard:       rows,
	}
}

// buttonLabels maps a reply-keyboard label to its slash-command equivalent.
// We translate at the very top of the routing path so the rest of the bot
// treats button presses as if the user typed the command.
var buttonLabels = map[string]string{
	"📊 Сегодня":  "/today",
	"📅 Неделя":   "/week",
	"📈 Графики":  "/progress",
	"🏦 Банк":     "/bank",
	"⚙️ Профиль": "/profile",
	// Retired: an old keyboard may still carry it. Mapped so a stale tap
	// gets a short answer (and the current keyboard) instead of reaching
	// the nutritionist as "an apple".
	"🍎 Health":  "/health",
	"🍳 Рецепт":  "/recipe",
	"💧 Вода":    "/water",
	"🧾 Чеки":    "/receipts",
	"📣 Анонс":   "/announce",
	"👥 Люди":    "/users",
	"✅ Готово":  "/done",
	"❌ Отмена":  "/cancel",
	"ℹ️ Помощь": "/help",
	// The import key for the phone app.
	"📱 Приложение": "/app",
}

// buttonToCommand returns the slash-command for the given text if it matches
// a known reply-keyboard label OR a single-word lowercase alias that the user
// might type instead of tapping (e.g. "меню" → /help).
func buttonToCommand(text string) (string, bool) {
	text = strings.TrimSpace(text)
	if cmd, ok := buttonLabels[text]; ok {
		return cmd, true
	}
	// Clients are free to send an emoji back with a variation selector the
	// label was written without, or to drop one the label has. Matching raw
	// bytes then quietly fails and the press does nothing at all — so the
	// comparison is made on both sides without those characters.
	if cmd, ok := normalizedLabels[normalizeLabel(text)]; ok {
		return cmd, true
	}
	switch strings.ToLower(text) {
	case "меню", "menu", "помощь", "help", "хелп":
		return "/help", true
	case "сегодня", "today":
		return "/today", true
	case "неделя", "week":
		return "/week", true
	case "профиль", "profile":
		return "/profile", true
	case "перенос", "перенести", "разнести", "carryover", "carry":
		return "/carryover", true
	case "банк", "bank", "долг", "остаток по дням":
		return "/bank", true
	case "графики", "график", "прогресс", "progress", "charts", "chart", "статистика", "stats":
		return "/progress", true
	case "люди", "пользователи", "users", "юзеры":
		return "/users", true
	case "отработать", "погасить", "burn", "тренировка":
		return "/burn", true
	case "рецепт", "что приготовить", "что поесть", "recipe":
		return "/recipe", true
	case "вода", "water":
		return "/water", true
	case "чек", "чеки", "покупки", "receipt", "receipts":
		return "/receipts", true
	case "приложение", "app":
		return "/app", true
	}
	return "", false
}

// normalizedLabels is buttonLabels keyed by the selector-free spelling.
var normalizedLabels = func() map[string]string {
	m := make(map[string]string, len(buttonLabels))
	for label, cmd := range buttonLabels {
		m[normalizeLabel(label)] = cmd
	}
	return m
}()

// normalizeLabel drops emoji presentation selectors and zero-width joiners so
// two spellings of the same button compare equal.
func normalizeLabel(s string) string {
	return strings.Map(func(r rune) rune {
		switch r {
		case '\ufe0f', '\ufe0e', '\u200d':
			return -1
		}
		return r
	}, strings.TrimSpace(s))
}

// handleCommand routes /-prefixed messages. Returns true if the message was
// a command and was handled (or rejected as unknown).
func (s *Service) handleCommand(ctx context.Context, msg *Message) bool {
	text := strings.TrimSpace(msg.Text)
	if !strings.HasPrefix(text, "/") {
		return false
	}
	// Strip @BotName suffix if present (groups send "/today@MyBot")
	cmd, args := splitCommand(text)
	chatID := msg.Chat.ID
	userID := int64(0)
	if msg.From != nil {
		userID = msg.From.ID
	}

	// Any command other than /recipe abandons a pending "what to cook from"
	// prompt so the user's next text isn't mistaken for pantry input.
	if cmd != "/recipe" {
		s.recipes.Clear(userID)
	}

	switch cmd {
	case "/start", "/help":
		// /start and /help also (re)install the persistent reply-keyboard.
		// Telegram keeps it around once delivered; we only need to push it
		// when the user explicitly asks for orientation.
		if _, err := s.tg.SendHTML(ctx, chatID, helpText(), telegram.SendMessageOptions{
			ReplyToMessageID: msg.MessageID,
			ReplyMarkup:      mainReplyKeyboardFor(s.isAdmin(chatID)),
		}); err != nil {
			s.logger.Warn("send help failed", "err", err)
		}
	case "/whoami":
		s.replyHTML(ctx, chatID, msg.MessageID, fmt.Sprintf("Твой Telegram user_id: <code>%d</code>", userID))
	case "/today":
		s.cmdToday(ctx, chatID, msg.MessageID, userID)
	case "/week":
		s.cmdWeek(ctx, chatID, msg.MessageID, userID)
	case "/profile":
		s.cmdProfile(ctx, chatID, msg.MessageID, userID, args)
	case "/health", "/applehealth":
		s.replyHTML(ctx, chatID, msg.MessageID, "Экспорт в Apple Health убран.")
	case "/carryover", "/carry":
		s.cmdCarryover(ctx, chatID, msg.MessageID, userID, args)
	case "/bank":
		if n, err := strconv.Atoi(strings.Fields(args + " x")[0]); err == nil {
			s.spreadBank(ctx, chatID, msg.MessageID, userID, n)
			break
		}
		s.cmdBank(ctx, chatID, msg.MessageID, userID)
	case "/progress", "/charts", "/chart", "/graph", "/stats":
		s.cmdProgress(ctx, chatID, msg.MessageID, userID, args)
	case "/burn", "/отработать":
		s.cmdBurn(ctx, chatID, msg.MessageID, userID, args)
	case "/recipe":
		s.cmdRecipe(ctx, chatID, msg.MessageID, userID)
	case "/water":
		s.cmdWater(ctx, chatID, msg.MessageID, userID, args)
	case "/receipts", "/receipt":
		s.cmdReceipts(ctx, chatID, msg.MessageID, userID)
	case "/announce":
		s.cmdAnnounce(ctx, chatID, msg.MessageID, userID, args)
	case "/users":
		s.cmdUsers(ctx, chatID, msg.MessageID, userID)
	case "/app", "/приложение":
		s.cmdApp(ctx, msg)
	case "/undo":
		s.cmdUndo(ctx, chatID, msg.MessageID, userID)
	case "/done":
		// ✅ Готово means "yes" to whatever is pending: close the photo window,
		// or save the live draft (same as the inline «✅ Сохранить»).
		switch {
		case s.windows.HasOpen(userID):
			s.windows.Flush(userID, "", "/done")
		case s.pending.Has(userID):
			s.confirmPendingProposal(ctx, chatID, msg.MessageID, userID)
		default:
			s.replyHTML(ctx, chatID, msg.MessageID, "Нет открытого окна и черновика — просто пришли фото или текст.")
		}
	case "/cancel":
		// ❌ Отмена means "no" to whatever is pending — including the draft,
		// exactly like the inline «❌ Отмена» under it.
		windowCancelled := s.windows.Cancel(userID)
		s.edits.Clear(userID)
		s.questions.Clear(userID)
		s.announces.Clear(userID)
		wizardActive := s.wizards.IsActive(userID)
		s.wizards.Cancel(userID)
		_, _, propMsgID, hadDraft := s.pending.Pop(userID)
		if hadDraft {
			s.sessions.Clear(userID)
			if propMsgID != 0 {
				_ = s.tg.EditMessageReplyMarkup(ctx, chatID, propMsgID, nil)
			}
		}
		switch {
		case windowCancelled:
			s.replyHTML(ctx, chatID, msg.MessageID, "Окно отменил, фото забыты.")
		case hadDraft:
			s.replyHTML(ctx, chatID, msg.MessageID, "❌ Черновик отменён, в дневник ничего не пошло.")
		case wizardActive:
			s.replyHTML(ctx, chatID, msg.MessageID, "Мастер профиля отменил.")
		default:
			s.replyHTML(ctx, chatID, msg.MessageID, "Ок, ничего не висит.")
		}
	case "/pending", "/approve", "/block":
		// Admin-only access management. Non-admins get the unknown-command path.
		if !s.isAdmin(userID) {
			s.replyHTML(ctx, chatID, msg.MessageID, "Команда только для администратора.")
			return true
		}
		s.handleAdminCommand(ctx, msg, cmd, args)
	default:
		s.replyHTML(ctx, chatID, msg.MessageID, "Неизвестная команда. /help — список.")
	}
	return true
}

// handleAdminCommand implements /pending, /approve <id>, /block <id>.
func (s *Service) handleAdminCommand(ctx context.Context, msg *Message, cmd, args string) {
	chatID := msg.Chat.ID
	switch cmd {
	case "/pending":
		users, err := s.store.ListUsersByAccess(ctx, domain.AccessPending, 50)
		if err != nil {
			s.replyHTML(ctx, chatID, msg.MessageID, telegram.EscapeHTML("Ошибка: "+err.Error()))
			return
		}
		if len(users) == 0 {
			s.replyHTML(ctx, chatID, msg.MessageID, "Нет заявок в ожидании.")
			return
		}
		for _, u := range users {
			uname := u.Username
			switch {
			case u.TGUserID < 0:
				uname = "📱 аккаунт в приложении"
			case uname == "":
				uname = "(без username)"
			default:
				uname = "@" + uname
			}
			text := fmt.Sprintf("⏳ <b>%s</b> %s\nid: <code>%d</code>",
				telegram.EscapeHTML(u.FirstName), telegram.EscapeHTML(uname), u.TGUserID)
			kb := &telegram.InlineKeyboardMarkup{InlineKeyboard: [][]telegram.InlineKeyboardButton{{
				{Text: "✅ Одобрить", CallbackData: fmt.Sprintf("access:approve:%d", u.TGUserID)},
				{Text: "❌ Отклонить", CallbackData: fmt.Sprintf("access:reject:%d", u.TGUserID)},
			}}}
			if _, err := s.tg.SendHTML(ctx, chatID, text, telegram.SendMessageOptions{ReplyMarkup: kb}); err != nil {
				s.logger.Warn("send pending item failed", "err", err)
			}
		}
	case "/approve", "/block":
		id, err := strconv.ParseInt(strings.TrimSpace(args), 10, 64)
		if err != nil || id == 0 {
			s.replyHTML(ctx, chatID, msg.MessageID, "Использование: <code>"+cmd+" &lt;tg_user_id&gt;</code>")
			return
		}
		access := domain.AccessApproved
		word := "одобрен"
		if cmd == "/block" {
			access = domain.AccessBlocked
			word = "заблокирован"
		}
		if err := s.store.SetAccess(ctx, id, access); err != nil {
			s.replyHTML(ctx, chatID, msg.MessageID, telegram.EscapeHTML("Ошибка: "+err.Error()))
			return
		}
		s.replyHTML(ctx, chatID, msg.MessageID, fmt.Sprintf("Пользователь %d %s.", id, word))
		if id < 0 {
			return // an account made in the phone app has no Telegram chat to tell
		}
		notice := "✅ Доступ открыт! Пришли фото еды или жми /start."
		if access == domain.AccessBlocked {
			notice = "Администратор закрыл доступ к боту."
		}
		// The keyboard belongs to the person receiving it, not to the admin
		// issuing the command.
		if _, err := s.tg.SendHTML(ctx, id, telegram.EscapeHTML(notice), telegram.SendMessageOptions{ReplyMarkup: mainReplyKeyboardFor(s.isAdmin(id))}); err != nil {
			s.logger.Warn("notify user of manual access change failed", "target", id, "err", err)
		}
	}
}

func splitCommand(text string) (cmd string, args string) {
	parts := strings.SplitN(text, " ", 2)
	cmd = parts[0]
	if i := strings.IndexByte(cmd, '@'); i >= 0 {
		cmd = cmd[:i]
	}
	if len(parts) > 1 {
		args = strings.TrimSpace(parts[1])
	}
	return strings.ToLower(cmd), args
}

func helpText() string {
	return `Привет! Я веду твой пищевой дневник.

Как использовать:
• Пришли фото еды (одно, альбом, или несколько подряд) — я распознаю и запишу.
• Пришли текст («съел два варёных яйца и 50 г хлеба») — тоже запишу.
• На штрихкоде продукта — посмотрю в Open Food Facts.
• Пришли <b>чек из магазина</b> — фото или PDF. Он не идёт в калории: я разбираю его на позиции и потом понимаю, какой именно продукт ты имеешь в виду («два кусочка хлеба» + чек с цельнозерновым = цельнозерновой).

Снизу — постоянная клавиатура. Кнопки эквивалентны командам:
📊 Сегодня — сводка за сегодня
📅 Неделя — сводка за 7 дней
📈 Графики — калории по дням и сколько веса ушло по расчёту, за срок от недели до года (дефицит к уровню поддержания из профиля, 7 700 ккал = 1 кг). Можно словами: «график за 3 месяца»
🏦 Банк — какая норма будет в ближайшие дни, пока действуют переносы; там же — чем закрыть долг движением и кнопка 🔁 пересчитать: разложить весь банк поровну на N дней (<code>/bank 7</code>)
🏃 <code>/burn</code> [сколько] [активность] — отработать долг в любой единице: «/burn 45 вело», «/burn 12 км ходьба», «/burn 150 этажей». Без аргументов — выбор кнопками
⚙️ Профиль — рост/вес/возраст/цель → норма ккал и КБЖУ
🍳 Рецепт — что приготовить на остаток дневной нормы (reply на рецепт — уточнить: «а если с мясом?»)
💧 Вода — сколько выпито за день; +250/+330/+500 кнопками, /water 300, или просто «выпил стакан воды»
🧾 Чеки — что куплено за последний месяц (из присланных чеков)
✅ Готово / ❌ Отмена — закрыть/отменить окно фото
📱 Приложение — ключ, чтобы перенести дневник в приложение «Хватит жрать» для телефона (<code>/app</code>)
ℹ️ Помощь — это сообщение

Перебрал или недоел вчера? <code>/carryover</code> [дней] — перебор разнесёт на следующие дни (снизив их норму), недобор добавит к ним (не больше 25 % нормы и только если день записан). По умолчанию 3 дня; кнопка появится и в /today.

Удалить запись — Reply на «✅ Записал: …» с текстом «удали» или из /today жми ✏️ Изменить → «удали».
Узнать свой Telegram user_id — /whoami.

Голосом тоже можно: наговори сообщение — расшифрую и обработаю как текст.`
}

func (s *Service) cmdToday(ctx context.Context, chatID, replyTo, userID int64) {
	if err := s.ensureUser(ctx, userID); err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	sum, err := s.store.TodaySummary(ctx, userID)
	if err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	user, err := s.store.GetUser(ctx, userID)
	if err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	meals, err := s.store.MealsForDay(ctx, userID, 0)
	if err != nil {
		s.logger.Warn("meals for day failed", "err", err)
	}
	adjToday, _ := s.store.KcalAdjustmentForDay(ctx, userID, 0)
	waterML, _, _ := s.store.WaterForDay(ctx, userID, 0)
	nowLocal, _ := s.userLocalNow(ctx, userID)
	html := formatTodayHTML(sum, user.Targets, adjToday, waterML, profile.WaterGoalML(user.Profile.WeightKG), meals, nowLocal)
	// Send the summary and register the bot message → [meal_ids] mapping so
	// the user can reply to the summary to edit any specific entry from it.
	msgID, err := s.tg.SendRichHTML(ctx, chatID, html, telegram.SendMessageOptions{
		ReplyToMessageID: replyTo,
		ReplyMarkup:      mainReplyKeyboardFor(s.isAdmin(chatID)),
	})
	if err != nil {
		s.logger.Warn("send /today failed", "err", err)
		return
	}
	if len(meals) > 0 && msgID > 0 {
		ids := make([]int64, len(meals))
		for i, m := range meals {
			ids[i] = m.ID
		}
		if err := s.store.RegisterSummaryMessage(ctx, chatID, msgID, userID, ids, "today"); err != nil {
			s.logger.Warn("register summary message failed", "err", err)
		}
	}

	// If yesterday ended off target and hasn't been carried yet, offer a
	// one-tap button: a surplus lowers the next days' targets, a (capped)
	// banked deficit raises them.
	if p, skip := s.yesterdayCarry(ctx, userID); skip == "" {
		var text string
		if p.deficit {
			text = fmt.Sprintf("🏦 Вчера недобор <b>%d ккал</b>", p.amount)
			if p.capped > 0 {
				text += fmt.Sprintf(" (из %d — кап %d%% нормы)", p.capped, int(carryDeficitCapFrac*100))
			}
			text += ". Добавить к следующим дням?"
		} else {
			text = fmt.Sprintf("📅 Вчера перебор <b>%d ккал</b>. Разнести на следующие дни?", p.amount)
		}
		s.tg.SendHTML(ctx, chatID, text, telegram.SendMessageOptions{ReplyMarkup: carryoverKeyboard()})
	}
}

// cmdCarryover handles the /carryover [N] command (N = days to spread over,
// default 3).
func (s *Service) cmdCarryover(ctx context.Context, chatID, replyTo, userID int64, args string) {
	n := 3
	if f := strings.Fields(strings.TrimSpace(args)); len(f) > 0 {
		if v, err := strconv.Atoi(f[0]); err == nil {
			n = v
		}
	}
	s.doCarryover(ctx, chatID, replyTo, userID, n)
}

// doCarryover redistributes yesterday's kcal surplus over the next `spreadDays`
// days (starting today) by writing negative day-adjustments. Idempotent per
// source day via the "carry:<date>" reason tag.
func (s *Service) doCarryover(ctx context.Context, chatID, replyTo, userID int64, spreadDays int) {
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
	if spreadDays < 1 {
		spreadDays = 1
	}
	if spreadDays > 14 {
		spreadDays = 14
	}

	p, skip := s.yesterdayCarry(ctx, userID)
	if skip != "" {
		s.replyHTML(ctx, chatID, replyTo, skip)
		return
	}

	// Spread the amount as evenly as possible over today..today+spreadDays-1.
	// A surplus LOWERS the next days' targets; a banked deficit RAISES them.
	sign := -1
	if p.deficit {
		sign = 1
	}
	base := p.amount / spreadDays
	rem := p.amount - base*spreadDays
	for k := 0; k < spreadDays; k++ {
		amt := base
		if k < rem {
			amt++
		}
		if amt == 0 {
			continue
		}
		if err := s.store.AddDayAdjustment(ctx, userID, -k, sign*amt, p.reason); err != nil {
			s.logger.Warn("carryover: add adjustment failed", "user", userID, "day_offset", -k, "err", err)
			s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка при переносе: "+err.Error()))
			return
		}
	}

	// A surplus creates a debt — and a workout logged before it existed
	// should pay into it now.
	credited := ""
	if !p.deficit {
		credited = s.creditPendingActivity(ctx, userID)
	}
	adjToday, _ := s.store.KcalAdjustmentForDay(ctx, userID, 0)
	perDay := (p.amount + spreadDays - 1) / spreadDays // ceil, for a readable "~X/day"
	if p.deficit {
		msg := fmt.Sprintf("🏦 Перенёс вчерашний недобор <b>%d ккал</b> на <b>%d дн.</b> (≈+%d ккал/день).\nЦель на сегодня теперь <b>%d ккал</b>.",
			p.amount, spreadDays, perDay, user.Targets.Kcal+adjToday)
		if p.capped > 0 {
			msg += fmt.Sprintf("\n<i>Недобор был %d ккал — переношу не больше %d%% нормы, остальное сгорает.</i>",
				p.capped, int(carryDeficitCapFrac*100))
		}
		s.sendWithBankButton(ctx, chatID, replyTo, msg)
		return
	}
	msg := fmt.Sprintf("📅 Разнёс вчерашний перебор <b>%d ккал</b> на <b>%d дн.</b> (≈%d ккал/день).",
		p.amount, spreadDays, perDay)
	if credited != "" {
		msg += "\n" + credited
	}
	msg += fmt.Sprintf("\nЦель на сегодня теперь <b>%d ккал</b>.", user.Targets.Kcal+adjToday)
	s.sendWithBankButton(ctx, chatID, replyTo, msg)
}

// sendWithBankButton posts a carryover confirmation with a one-tap way to see
// the resulting schedule — the question right after "разнёс на 3 дня" is
// always "и какая теперь норма в эти дни?".
func (s *Service) sendWithBankButton(ctx context.Context, chatID, replyTo int64, html string) {
	if _, err := s.tg.SendHTML(ctx, chatID, html, telegram.SendMessageOptions{
		ReplyToMessageID: replyTo,
		ReplyMarkup:      bankKeyboard(),
	}); err != nil {
		s.logger.Warn("send carryover result failed", "err", err)
	}
}

// cmdRecipe starts the recipe flow: check there's budget left, then ask the
// user what they can cook from. Their next text answer is handled by
// handleRecipeInput.
func (s *Service) cmdRecipe(ctx context.Context, chatID, replyTo, userID int64) {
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
	sum, err := s.store.TodaySummary(ctx, userID)
	if err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	adj, _ := s.store.KcalAdjustmentForDay(ctx, userID, 0)
	remKcal := user.Targets.Kcal + adj - int(sum.TotalKcal+0.5)
	if remKcal <= 0 {
		s.replyHTML(ctx, chatID, replyTo, fmt.Sprintf("Дневная норма на сегодня уже исчерпана (перебор %d ккал). На сегодня лучше остановиться 🙂", -remKcal))
		return
	}

	s.recipes.Set(userID)
	text := fmt.Sprintf(
		"🍳 Осталось на сегодня <b>~%d ккал</b>. Из чего готовим?\n\n"+
			"Напиши, что есть дома (например: «курица, рис, помидоры, яйца»). "+
			"Чего не хватит — подскажу, что докупить. Можно написать «куплю всё», «на своё усмотрение» или «закажу» — предложу и вариант доставки.",
		remKcal)
	// If receipts show what was bought lately, offer it as a one-tap answer.
	opt := telegram.SendMessageOptions{ReplyToMessageID: replyTo}
	if bought := s.recentPurchaseNames(ctx, userID); len(bought) > 0 {
		text += "\n\n🧾 По чекам недавно куплено: <i>" + telegram.EscapeHTML(strings.Join(bought, ", ")) + "</i>"
		// Assigned only when there IS a keyboard: a nil *InlineKeyboardMarkup
		// in the `any` field is not a nil interface and would go out as
		// "reply_markup": null.
		opt.ReplyMarkup = &telegram.InlineKeyboardMarkup{InlineKeyboard: [][]telegram.InlineKeyboardButton{
			{{Text: "🧾 Готовить из купленного", CallbackData: "recipe:bought"}},
		}}
	}
	if _, err := s.tg.SendHTML(ctx, chatID, text, opt); err != nil {
		s.logger.Warn("send recipe prompt failed", "err", err)
	}
}

// recentPurchaseNames lists the edible things the user bought lately, newest
// first and de-duplicated — the kitchen's likely contents.
func (s *Service) recentPurchaseNames(ctx context.Context, userID int64) []string {
	rows, err := s.store.FindPurchases(ctx, userID, "", recipePurchaseDays, 30)
	if err != nil {
		s.logger.Warn("recipe: load purchases failed", "user", userID, "err", err)
		return nil
	}
	seen := make(map[string]struct{}, len(rows))
	out := make([]string, 0, recipePurchaseMax)
	for _, r := range rows {
		if r.NotFood || strings.TrimSpace(r.Name) == "" {
			continue
		}
		key := strings.ToLower(r.Name)
		if _, dup := seen[key]; dup {
			continue
		}
		seen[key] = struct{}{}
		out = append(out, r.Name)
		if len(out) == recipePurchaseMax {
			break
		}
	}
	return out
}

const (
	// A week of receipts is roughly "what is in the kitchen now"; older than
	// that and we would be suggesting meals from food already eaten.
	recipePurchaseDays = 7
	recipePurchaseMax  = 20
)

// handleRecipeInput takes the user's "what I can cook from" text and generates
// a suggestion. Budget is recomputed fresh (may have changed since the prompt).
func (s *Service) handleRecipeInput(ctx context.Context, msg *Message, pantry string) {
	s.runRecipe(ctx, msg.Chat.ID, msg.MessageID, msg.From.ID, pantry)
}

// runRecipe builds the budget snapshot and asks the model. Shared by the
// typed answer and the «готовить из купленного» button.
func (s *Service) runRecipe(ctx context.Context, chatID, replyTo, userID int64, pantry string) {
	user, err := s.store.GetUser(ctx, userID)
	if err != nil || !user.Targets.IsSet() {
		s.replyHTML(ctx, chatID, replyTo, "Сначала задай дневную норму: /profile.")
		return
	}
	sum, err := s.store.TodaySummary(ctx, userID)
	if err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	adj, _ := s.store.KcalAdjustmentForDay(ctx, userID, 0)
	remKcal := user.Targets.Kcal + adj - int(sum.TotalKcal+0.5)
	if remKcal <= 0 {
		s.replyHTML(ctx, chatID, replyTo, "Дневная норма уже исчерпана — на сегодня лучше остановиться 🙂")
		return
	}

	nowLocal, _ := s.userLocalNow(ctx, userID)
	in := agent.RecipeInput{
		RemainingKcal:    remKcal,
		RemainingProtein: user.Targets.ProteinG - int(sum.TotalProteinG+0.5),
		RemainingFat:     user.Targets.FatG - int(sum.TotalFatG+0.5),
		RemainingCarbs:   user.Targets.CarbsG - int(sum.TotalCarbsG+0.5),
		RemainingFiber:   profile.FiberGoalG(user.Targets.Kcal) - int(sum.TotalFiberG+0.5),
		Now:              nowLocal,
		Pantry:           pantry,
		Purchases:        s.recentPurchaseNames(ctx, userID),
	}
	if meals, err := s.store.MealsForDay(ctx, userID, 0); err == nil {
		for _, m := range meals {
			in.EatenToday = append(in.EatenToday, m.Description)
		}
	}

	thinkingID := s.sendThinking(ctx, chatID, replyTo)
	s.newStatusDraft(ctx, chatID, thinkingID).set("🍳 Придумываю, что приготовить…") // finalize() stops it
	go func() {
		gctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
		defer cancel()
		prompt := agent.BuildRecipePrompt(in)
		text, err := s.agent.RunRecipe(gctx, []agent.RecipeTurn{{Role: "user", Text: prompt}})
		if err != nil {
			s.logger.Warn("recipe suggestion failed", "user", userID, "err", err)
			s.finalize(gctx, chatID, replyTo, thinkingID, "⚠ Не смог придумать рецепт, попробуй ещё раз.", nil)
			return
		}
		header := fmt.Sprintf("<h4>🍳 На остаток ~%d ккал</h4><p><i>Б %d · Ж %d · У %d</i></p>\n",
			in.RemainingKcal, maxInt(in.RemainingProtein, 0), maxInt(in.RemainingFat, 0), maxInt(in.RemainingCarbs, 0))
		msgID := s.finalize(gctx, chatID, replyTo, thinkingID, header+text, nil)
		// Remember the conversation so a reply to this message continues it.
		s.recipeThreads.Start(userID, prompt, text, msgID)
	}()
}

// handleRecipeFollowUp continues a recipe conversation when the user replies
// to one of the bot's recipe messages ("а если с мясом?", "без риса"). The
// full history plus a fresh budget snapshot go back to the model.
func (s *Service) handleRecipeFollowUp(ctx context.Context, msg *Message, text string) {
	userID, chatID, replyTo := msg.From.ID, msg.Chat.ID, msg.MessageID
	turns := s.recipeThreads.Turns(userID)
	if len(turns) == 0 {
		s.replyHTML(ctx, chatID, replyTo, "Этот рецепт уже не в памяти — жми 🍳 Рецепт заново.")
		return
	}

	// Fresh numbers, so the model doesn't plan against a stale remainder.
	note := ""
	if user, err := s.store.GetUser(ctx, userID); err == nil && user.Targets.IsSet() {
		if sum, err := s.store.TodaySummary(ctx, userID); err == nil {
			adj, _ := s.store.KcalAdjustmentForDay(ctx, userID, 0)
			nowLocal, _ := s.userLocalNow(ctx, userID)
			note = fmt.Sprintf("\n\n(Сейчас %s. Актуальный остаток: %d ккал, Б %d, Ж %d, У %d, клетчатка %d. Ответь в том же формате, что и раньше.)",
				nowLocal.Format("15:04"),
				user.Targets.Kcal+adj-int(sum.TotalKcal+0.5),
				user.Targets.ProteinG-int(sum.TotalProteinG+0.5),
				user.Targets.FatG-int(sum.TotalFatG+0.5),
				user.Targets.CarbsG-int(sum.TotalCarbsG+0.5),
				profile.FiberGoalG(user.Targets.Kcal)-int(sum.TotalFiberG+0.5))
		}
	}
	userTurn := text + note
	turns = append(turns, agent.RecipeTurn{Role: "user", Text: userTurn})

	thinkingID := s.sendThinking(ctx, chatID, replyTo)
	s.newStatusDraft(ctx, chatID, thinkingID).set("🍳 Пересобираю рецепт…") // finalize() stops it
	go func() {
		gctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
		defer cancel()
		out, err := s.agent.RunRecipe(gctx, turns)
		if err != nil {
			s.logger.Warn("recipe follow-up failed", "user", userID, "err", err)
			s.finalize(gctx, chatID, replyTo, thinkingID, "⚠ Не смог пересобрать рецепт, попробуй ещё раз.", nil)
			return
		}
		msgID := s.finalize(gctx, chatID, replyTo, thinkingID, out, nil)
		s.recipeThreads.Append(userID, userTurn, out, msgID)
	}()
}

func maxInt(a, b int) int {
	if a > b {
		return a
	}
	return b
}

// carryoverKeyboard offers spreading yesterday's surplus over N days.
func carryoverKeyboard() *telegram.InlineKeyboardMarkup {
	return &telegram.InlineKeyboardMarkup{
		InlineKeyboard: [][]telegram.InlineKeyboardButton{{
			{Text: "На 2 дня", CallbackData: "carry:2"},
			{Text: "На 3 дня", CallbackData: "carry:3"},
			{Text: "На 5 дней", CallbackData: "carry:5"},
		}},
	}
}

// Deficit-banking safeguards: a day's under-eating is carried at most this
// share of the base target (a skipped/sick day must not become a binge
// budget), only when the day looks actually logged (missed entries would
// create a fake bonus), and never for crumbs.
const (
	carryDeficitCapFrac    = 0.25
	carryDeficitMinEntries = 2
	carryMinKcal           = 50
)

// carryPlan is what /carryover would do with yesterday's balance.
type carryPlan struct {
	amount  int    // kcal to redistribute (magnitude)
	deficit bool   // true → raise the next days' targets; false → lower them
	capped  int    // the original deficit when it was capped (0 otherwise)
	reason  string // "carry:<yesterday>" idempotency tag
}

// yesterdayCarry computes yesterday's carry-over: a surplus (spread as
// negative adjustments) or a banked deficit (positive ones, capped). skip is a
// human-readable reason when there is nothing to carry.
func (s *Service) yesterdayCarry(ctx context.Context, userID int64) (carryPlan, string) {
	var p carryPlan
	user, err := s.store.GetUser(ctx, userID)
	if err != nil || !user.Targets.IsSet() {
		return p, "Сначала задай дневную норму: /profile."
	}
	nowLocal, _ := s.userLocalNow(ctx, userID)
	p.reason = "carry:" + nowLocal.AddDate(0, 0, -1).Format("2006-01-02")
	if done, _ := s.store.AdjustmentReasonExists(ctx, userID, p.reason); done {
		return p, "Вчерашний баланс уже перенесён."
	}
	ySum, err := s.store.DaySummary(ctx, userID, 1)
	if err != nil {
		return p, telegram.EscapeHTML("Ошибка: " + err.Error())
	}
	if ySum.Entries == 0 {
		return p, "За вчера записей нет — переносить нечего."
	}
	yAdj, _ := s.store.KcalAdjustmentForDay(ctx, userID, 1)
	target := user.Targets.Kcal + yAdj
	balance := int(ySum.TotalKcal+0.5) - target
	switch {
	case balance >= carryMinKcal:
		p.amount = balance
	case balance <= -carryMinKcal:
		if ySum.Entries < carryDeficitMinEntries {
			return p, fmt.Sprintf("Вчера всего %d запись — похоже, день записан не полностью; недобор не переношу.", ySum.Entries)
		}
		p.deficit = true
		p.amount = -balance
		if limit := int(float64(user.Targets.Kcal)*carryDeficitCapFrac + 0.5); p.amount > limit {
			p.capped = p.amount
			p.amount = limit
		}
	default:
		return p, fmt.Sprintf("Вчера вышло почти по норме (итог %.0f при цели %d) — переносить нечего.", ySum.TotalKcal, target)
	}
	return p, ""
}

func (s *Service) cmdWeek(ctx context.Context, chatID, replyTo, userID int64) {
	if err := s.ensureUser(ctx, userID); err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	days, err := s.store.RangeSummary(ctx, userID, 7)
	if err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	if len(days) == 0 {
		s.replyHTML(ctx, chatID, replyTo, "За последнюю неделю записей нет.")
		return
	}
	meals, err := s.store.MealsInRange(ctx, userID, 7)
	if err != nil {
		s.logger.Warn("meals in range failed", "err", err)
	}
	user, _ := s.store.GetUser(ctx, userID)
	html := formatWeekHTML(days, meals, user)

	msgID, err := s.tg.SendRichHTML(ctx, chatID, html, telegram.SendMessageOptions{
		ReplyToMessageID: replyTo,
		ReplyMarkup:      mainReplyKeyboardFor(s.isAdmin(chatID)),
	})
	if err != nil {
		s.logger.Warn("send /week failed", "err", err)
		return
	}
	// Register every meal_id in this week-summary so a reply on it routes
	// to multi-edit mode and the agent can pick by #N or description.
	if len(meals) > 0 && msgID > 0 {
		ids := make([]int64, len(meals))
		for i, m := range meals {
			ids[i] = m.ID
		}
		if err := s.store.RegisterSummaryMessage(ctx, chatID, msgID, userID, ids, "week"); err != nil {
			s.logger.Warn("register week summary failed", "err", err)
		}
	}
}

func (s *Service) cmdProfile(ctx context.Context, chatID, replyTo, userID int64, args string) {
	if err := s.ensureUser(ctx, userID); err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}

	// `/profile 2200 150 70 250` — escape hatch для тех, кто хочет руками.
	// Любой непустой args парсим как 4 числа.
	if args != "" {
		t, err := parseTargets(args)
		if err != nil {
			s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML(err.Error()))
			return
		}
		if err := s.store.SetTargets(ctx, userID, t); err != nil {
			s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
			return
		}
		s.replyHTML(ctx, chatID, replyTo, fmt.Sprintf("Сохранил вручную: %d ккал, Б %d, Ж %d, У %d", t.Kcal, t.ProteinG, t.FatG, t.CarbsG))
		return
	}

	// `/profile` без аргументов:
	//   - есть готовый профиль → показываем текущие значения + inline-меню
	//     «что поменять»; ничего не стартуем пока юзер не нажмёт.
	//   - нет → сразу запускаем полный мастер.
	user, err := s.store.GetUser(ctx, userID)
	if err == nil && user.Profile.IsSet() {
		html := formatProfileMenu(user)
		if _, err := s.tg.SendHTML(ctx, chatID, html, telegram.SendMessageOptions{
			ReplyToMessageID: replyTo,
			ReplyMarkup:      profileEditMenuKeyboard(),
		}); err != nil {
			s.logger.Warn("send profile menu failed", "err", err)
		}
		return
	}
	prompt := s.wizards.Start(userID)
	s.replyHTML(ctx, chatID, replyTo, "Заводим профиль. "+telegram.EscapeHTML(prompt))
}

// formatProfileMenu — сводка текущего профиля для меню /profile.
func formatProfileMenu(u domain.User) string {
	activity := u.Profile.Activity
	if activity <= 0 {
		activity = 1.4
	}
	return fmt.Sprintf(
		"<b>Твой профиль</b>\n"+
			"📏 рост: %d см\n"+
			"⚖️ вес: %.1f кг\n"+
			"🎂 возраст: %d\n"+
			"👤 пол: %s\n"+
			"🏃 активность: ×%.2f (%s)\n"+
			"🎯 цель: %s\n"+
			"🌍 часовой пояс: %s\n\n"+
			"<b>Дневная норма</b>\n"+
			"ккал: <b>%d</b>\nБ/Ж/У: %d / %d / %d г\n\n"+
			"<i>Что поменять?</i>",
		u.Profile.HeightCM, u.Profile.WeightKG, u.Profile.Age,
		genderRu(u.Profile.Gender), activity, profile.ActivityRu(activity), goalRu(u.Profile.Goal),
		tzOrDefault(u.Timezone),
		u.Targets.Kcal, u.Targets.ProteinG, u.Targets.FatG, u.Targets.CarbsG,
	)
}

func parseTargets(args string) (domain.DailyTargets, error) {
	parts := strings.Fields(args)
	if len(parts) != 4 {
		return domain.DailyTargets{}, errors.New("ожидаю 4 числа: kcal protein fat carbs (в граммах)")
	}
	var nums [4]int
	for i, p := range parts {
		n, err := strconv.Atoi(p)
		if err != nil || n < 0 {
			return domain.DailyTargets{}, fmt.Errorf("неверное число %q", p)
		}
		nums[i] = n
	}
	return domain.DailyTargets{Kcal: nums[0], ProteinG: nums[1], FatG: nums[2], CarbsG: nums[3]}, nil
}

func (s *Service) cmdUndo(ctx context.Context, chatID, replyTo, userID int64) {
	if err := s.ensureUser(ctx, userID); err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	row, err := s.store.UndoLast(ctx, userID)
	if errors.Is(err, postgres.ErrNoMealsToUndo) {
		s.replyHTML(ctx, chatID, replyTo, "Нет записей для удаления.")
		return
	}
	if err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	s.replyHTML(ctx, chatID, replyTo, fmt.Sprintf("Удалил: <b>%s</b> (~%.0f ккал)",
		telegram.EscapeHTML(row.Description), row.TotalKcal))
}

// formatWeekHTML рисует «Последние 7 дней» с группировкой по дням, каждое
// блюдо с #ID и временем в TZ юзера. В конце — подсказка про reply-edit.
func formatWeekHTML(days []domain.DaySummary, meals []postgres.RecentMealRow, user domain.User) string {
	loc, err := time.LoadLocation(user.Timezone)
	if err != nil || loc == nil {
		loc = time.UTC
	}
	// Группируем блюда по дате (в TZ юзера). Ключ — "02.01".
	mealsByDay := make(map[string][]postgres.RecentMealRow)
	for _, m := range meals {
		key := m.EatenAt.In(loc).Format("02.01")
		mealsByDay[key] = append(mealsByDay[key], m)
	}

	var b strings.Builder
	b.WriteString("<h4>📅 Последние 7 дней</h4>\n")
	for _, d := range days {
		key := d.Day.In(loc).Format("02.01")
		fmt.Fprintf(&b, "<h5>%s — %.0f ккал <i>(Б/Ж/У %.0f/%.0f/%.0f · Кл %.0f · записей: %d)</i></h5>\n",
			key, d.TotalKcal, d.TotalProteinG, d.TotalFatG, d.TotalCarbsG, d.TotalFiberG, d.Entries)
		// Внутри дня блюда уже отсортированы DESC (как пришли); хочется ASC
		// чтобы читалось от завтрака к ужину.
		dayMeals := mealsByDay[key]
		if len(dayMeals) == 0 {
			continue
		}
		b.WriteString(`<table compact><tr><th>#</th><th>Время</th><th>Блюдо</th><th align="right">ккал</th><th align="right">Б/Ж/У</th></tr>`)
		for i := len(dayMeals) - 1; i >= 0; i-- {
			m := dayMeals[i]
			fmt.Fprintf(&b, `<tr><td><code>#%d</code></td><td>%s</td><td>%s</td><td align="right">%.0f</td><td align="right">%.0f/%.0f/%.0f</td></tr>`,
				m.ID, m.EatenAt.In(loc).Format("15:04"), telegram.EscapeHTML(m.Description),
				m.TotalKcal, m.TotalProteinG, m.TotalFatG, m.TotalCarbsG)
		}
		b.WriteString("</table>\n")
	}
	b.WriteString("<footer>💬 Reply на это сообщение, чтобы поправить — укажи #N или опиши («удали #4», «перенеси #5 на сегодня»).</footer>")
	return b.String()
}

func formatTodayHTML(sum domain.DaySummary, targets domain.DailyTargets, adjKcal, waterML, waterGoalML int, meals []postgres.RecentMealRow, nowLocal time.Time) string {
	if sum.Entries == 0 && waterML == 0 {
		return "Сегодня записей пока нет."
	}
	prog := dayProgress(nowLocal)
	var b strings.Builder
	fmt.Fprintf(&b, "<h4>📊 Сегодня, %s</h4>\n", sum.Day.Format("02.01"))
	fmt.Fprintf(&b, "<p>%s💧 Вода: <b>%s</b> / %s</p>\n",
		lightFloor(float64(waterML), float64(waterGoalML), prog), fmtWater(waterML), fmtWater(waterGoalML))
	if sum.Entries == 0 {
		b.WriteString("<p><i>Еды сегодня пока не записано.</i></p>\n")
	} else if targets.IsSet() {
		effKcal := targets.Kcal + adjKcal
		// kcal / fat / carbs are budgets (over = bad); protein is a goal paced
		// through the day (see traffic.go).
		fmt.Fprintf(&b, "<p>%sккал: <b>%.0f / %d</b> (осталось %.0f",
			lightCap(sum.TotalKcal, float64(effKcal), 0.10), sum.TotalKcal, effKcal, float64(effKcal)-sum.TotalKcal)
		if adjKcal != 0 {
			fmt.Fprintf(&b, ", перенос %+d", adjKcal)
		}
		b.WriteString(")<br/>")
		fiberGoal := profile.FiberGoalG(targets.Kcal)
		fmt.Fprintf(&b, "%sБ: %.0f / %d · %sЖ: %.0f / %d · %sУ: %.0f / %d · %sКл: %.0f / %d</p>\n",
			lightFloor(sum.TotalProteinG, float64(targets.ProteinG), prog), sum.TotalProteinG, targets.ProteinG,
			lightCap(sum.TotalFatG, float64(targets.FatG), 0.15), sum.TotalFatG, targets.FatG,
			lightCap(sum.TotalCarbsG, float64(targets.CarbsG), 0.15), sum.TotalCarbsG, targets.CarbsG,
			lightFloor(sum.TotalFiberG, float64(fiberGoal), prog), sum.TotalFiberG, fiberGoal)
	} else {
		fmt.Fprintf(&b, "<p>ккал: %.0f, Б/Ж/У: %.0f/%.0f/%.0f<br/><i>Цели не заданы — /profile</i></p>\n",
			sum.TotalKcal, sum.TotalProteinG, sum.TotalFatG, sum.TotalCarbsG)
	}
	if len(meals) > 0 {
		b.WriteString(`<table compact><tr><th>#</th><th>Время</th><th>Блюдо</th><th align="right">ккал</th><th align="right">Б/Ж/У</th></tr>`)
		for _, m := range meals {
			fmt.Fprintf(&b, `<tr><td><code>#%d</code></td><td>%s</td><td>%s</td><td align="right">%.0f</td><td align="right">%.0f/%.0f/%.0f</td></tr>`,
				m.ID,
				m.EatenAt.Format("15:04"),
				telegram.EscapeHTML(m.Description),
				m.TotalKcal, m.TotalProteinG, m.TotalFatG, m.TotalCarbsG)
		}
		b.WriteString("</table>\n<footer>💬 Reply на это сообщение, чтобы поправить — укажи #N или просто опиши.</footer>")
	}
	return b.String()
}
