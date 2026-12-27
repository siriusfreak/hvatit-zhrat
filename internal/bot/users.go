package bot

import (
	"context"
	"fmt"
	"strings"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
)

// The admin's view of who uses the bot and how much. Counters only —
// nobody's food, photos or receipts are shown here; the question this
// answers is "is anyone actually using it", not "what did they eat".

const usersLimit = 100

func (s *Service) cmdUsers(ctx context.Context, chatID, replyTo, userID int64) {
	if !s.isAdmin(userID) {
		s.replyHTML(ctx, chatID, replyTo, "Команда только для администратора.")
		return
	}
	rows, err := s.store.UsersWithUsage(ctx, usersLimit)
	if err != nil {
		s.logger.Error("USERS: query failed", "err", err)
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	if len(rows) == 0 {
		s.replyHTML(ctx, chatID, replyTo, "Пользователей ещё нет.")
		return
	}
	nowLocal, _ := s.userLocalNow(ctx, userID)
	if _, err := s.tg.SendRichHTML(ctx, chatID, formatUsersHTML(rows, nowLocal), telegram.SendMessageOptions{
		ReplyToMessageID: replyTo,
		ReplyMarkup:      mainReplyKeyboardFor(true),
	}); err != nil {
		s.logger.Error("SEND /users FAILED", "err", err)
	}
}

// formatUsersHTML draws the overview: a table of who is active, then the
// details each user's row cannot hold.
func formatUsersHTML(rows []postgres.UserUsageRow, now time.Time) string {
	var b strings.Builder
	var approved, pending, blocked, weekTotal, activeWeek, inApp int
	for _, u := range rows {
		if u.AppAccount {
			inApp++
		}
		switch domain.Access(u.Access) {
		case domain.AccessApproved:
			approved++
		case domain.AccessBlocked:
			blocked++
		default:
			pending++
		}
		weekTotal += u.MealsWeek
		if u.MealsWeek > 0 {
			activeWeek++
		}
	}

	fmt.Fprintf(&b, "<h4>👥 Пользователи — %d</h4>\n", len(rows))
	fmt.Fprintf(&b, "<p>✅ %d · ⏳ %d · ⛔ %d · активны за неделю: <b>%d</b> (%d записей)</p>\n",
		approved, pending, blocked, activeWeek, weekTotal)
	if inApp > 0 {
		fmt.Fprintf(&b, "<p>📱 в приложении: <b>%d</b></p>\n", inApp)
	}

	b.WriteString(`<table bordered striped compact><tr><th>Кто</th><th align="right">Всего</th><th align="right">7дн</th><th>Был</th></tr>`)
	for _, u := range rows {
		fmt.Fprintf(&b, `<tr><td>%s %s%s</td><td align="right">%d</td><td align="right">%d</td><td>%s</td></tr>`,
			accessMark(u.Access), appMark(u), telegram.EscapeHTML(userLabel(u)),
			u.Meals, u.MealsWeek, lastSeenRu(u.LastMeal, now))
	}
	b.WriteString("</table>\n")

	b.WriteString("<details><summary>Подробно</summary><ul>")
	for _, u := range rows {
		var extra []string
		extra = append(extra, fmt.Sprintf("<code>%d</code>", u.TGUserID))
		extra = append(extra, "с "+u.CreatedAt.In(now.Location()).Format("02.01.2006"))
		if u.Days > 0 {
			extra = append(extra, fmt.Sprintf("дней с записями: %d", u.Days))
		}
		if u.Receipts > 0 {
			extra = append(extra, fmt.Sprintf("чеков: %d", u.Receipts))
		}
		if u.Waters > 0 {
			extra = append(extra, fmt.Sprintf("воды: %d", u.Waters))
		}
		if !u.TargetsSet {
			extra = append(extra, "<i>профиль не заполнен</i>")
		}
		if u.AppAccount {
			app := "📱 приложение"
			if u.AccountUsername != "" {
				app += ", вход " + telegram.EscapeHTML(u.AccountUsername)
			}
			if u.TGUserID < 0 {
				app += ", без Telegram"
			}
			if u.OpenDrafts > 0 {
				app += fmt.Sprintf(", черновиков ждут: %d", u.OpenDrafts)
			}
			extra = append(extra, app)
		}
		fmt.Fprintf(&b, "<li>%s %s%s — %s</li>",
			accessMark(u.Access), appMark(u), telegram.EscapeHTML(userLabel(u)), strings.Join(extra, " · "))
	}
	b.WriteString("</ul></details>\n")

	if pending > 0 {
		fmt.Fprintf(&b, "<p>⏳ Ждут одобрения: <b>%d</b> — <code>/pending</code>.</p>\n", pending)
	}
	b.WriteString("<footer>Только счётчики: что именно люди едят, здесь не показывается.</footer>")
	return b.String()
}

// userLabel is the most recognisable name available, kept short enough for
// a table cell on a phone.
func userLabel(u postgres.UserUsageRow) string {
	name := strings.TrimSpace(u.FirstName)
	if un := strings.TrimSpace(u.Username); un != "" {
		if name == "" {
			name = "@" + un
		} else {
			name += " @" + un
		}
	}
	if name == "" {
		name = fmt.Sprintf("id %d", u.TGUserID)
	}
	if r := []rune(name); len(r) > 18 {
		name = strings.TrimSpace(string(r[:17])) + "…"
	}
	return name
}

// appMark flags a person who signed in to the phone app (an app-only account or a linked Telegram user).
func appMark(u postgres.UserUsageRow) string {
	if u.AppAccount {
		return "📱 "
	}
	return ""
}

func accessMark(access string) string {
	switch domain.Access(access) {
	case domain.AccessApproved:
		return "✅"
	case domain.AccessBlocked:
		return "⛔"
	}
	return "⏳"
}

// lastSeenRu renders recency the way a person reads it. Days are counted in
// calendar terms, in the admin's timezone, so "вчера" means yesterday and
// not "26 hours ago".
func lastSeenRu(t *time.Time, now time.Time) string {
	if t == nil {
		return "—"
	}
	loc := now.Location()
	then := t.In(loc)
	midnight := func(t time.Time) time.Time {
		y, m, d := t.Date()
		return time.Date(y, m, d, 0, 0, 0, 0, loc)
	}
	days := int(midnight(now.In(loc)).Sub(midnight(then)).Hours() / 24)
	switch {
	case days <= 0:
		return "сегодня"
	case days == 1:
		return "вчера"
	case days < 7:
		return fmt.Sprintf("%d дн.", days)
	case days < 30:
		return fmt.Sprintf("%d нед.", days/7)
	}
	return then.Format("02.01.06")
}
