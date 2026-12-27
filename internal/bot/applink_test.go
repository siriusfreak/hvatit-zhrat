package bot

import (
	"context"
	"strings"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/rpc"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// The API process passes the bot's hooks as rpc.TelegramHooks (cmd/foodbot): keep the method set in step.
var _ rpc.TelegramHooks = (*AppHooks)(nil)

func TestAppLinkHTML(t *testing.T) {
	got := appLinkHTML("HZ7K-3MQ9", "https://food.example.org", 15*time.Minute)
	for _, want := range []string{
		"<code>HZ7K-3MQ9</code>",
		"https://food.example.org/link#code=HZ7K-3MQ9",
		"«Импорт из Telegram»",
		"действует 15 минут",
		"одноразовый",
		"/app",
	} {
		if !strings.Contains(got, want) {
			t.Errorf("missing %q in:\n%s", want, got)
		}
	}
	// Security regression: the key never travels in the query string, which access logs keep.
	if strings.Contains(got, "?code=") {
		t.Errorf("the key in the query string:\n%s", got)
	}
	// No site configured: the key and the manual way only, no broken link.
	got = appLinkHTML("HZ7K-3MQ9", "", time.Minute)
	if strings.Contains(got, "/link") || !strings.Contains(got, "<code>HZ7K-3MQ9</code>") || !strings.Contains(got, "1 минуту") {
		t.Errorf("without a site:\n%s", got)
	}
	// Whatever the key is, it reaches Telegram's HTML escaped.
	if got := appLinkHTML("<b>", "https://x.example", time.Minute); strings.Contains(got, "<code><b></code>") || !strings.Contains(got, "&lt;b&gt;") {
		t.Errorf("escaping:\n%s", got)
	}
}

func TestMinutesAccusative(t *testing.T) {
	for n, want := range map[int]string{1: "1 минуту", 3: "3 минуты", 5: "5 минут", 12: "12 минут", 15: "15 минут", 21: "21 минуту", 22: "22 минуты"} {
		if got := minutesAccusative(n); got != want {
			t.Errorf("minutesAccusative(%d) = %q, want %q", n, got, want)
		}
	}
}

func TestAppButtonAndHelp(t *testing.T) {
	for _, in := range []string{"📱 Приложение", "📱 Приложение\ufe0f", "приложение", "App"} {
		if cmd, ok := buttonToCommand(in); !ok || cmd != "/app" {
			t.Errorf("buttonToCommand(%q) = %q %v, want /app", in, cmd, ok)
		}
	}
	for _, kb := range []bool{false, true} {
		found := false
		for _, row := range mainReplyKeyboardFor(kb).Keyboard {
			for _, b := range row {
				if b.Text == "📱 Приложение" {
					found = true
				}
			}
		}
		if !found {
			t.Errorf("admin=%v: the keyboard has no «📱 Приложение»", kb)
		}
	}
	if !strings.Contains(helpText(), "/app") || !strings.Contains(helpText(), "📱 Приложение") {
		t.Error("help must list /app")
	}
	if cmd, _ := splitCommand("/приложение"); cmd != "/приложение" {
		t.Errorf("the Russian command survives splitCommand: %q", cmd)
	}
}

// Announcements go to Telegram users only: a negative id is an app-only account (and negative chat ids
// are groups).
func TestMergeRecipientsSkipsAppAccounts(t *testing.T) {
	got := mergeRecipients([]postgres.PendingUser{{TGUserID: 10}, {TGUserID: -3}, {TGUserID: 20}}, []int64{-1, 99})
	if len(got) != 3 || got[0] != 10 || got[1] != 20 || got[2] != 99 {
		t.Fatalf("recipients %v", got)
	}
}

func TestUsersOverviewMarksAppAccounts(t *testing.T) {
	now := time.Date(2026, 12, 26, 12, 0, 0, 0, time.UTC)
	html := formatUsersHTML([]postgres.UserUsageRow{
		{TGUserID: 1001, FirstName: "Павел", Username: "pavel_p", Access: "approved", TargetsSet: true},
		{TGUserID: 1002, FirstName: "Пётр", Access: "approved", TargetsSet: true, AppAccount: true, AccountUsername: "petr"},
		{TGUserID: -7, FirstName: "Анна", Access: "pending", AppAccount: true, AccountUsername: "anna", OpenDrafts: 2},
	}, now)
	for _, want := range []string{
		"📱 в приложении: <b>2</b>",
		"✅ 📱 Пётр",
		"⏳ 📱 Анна",
		"📱 приложение, вход anna, без Telegram, черновиков ждут: 2",
		"<code>-7</code>",
	} {
		if !strings.Contains(html, want) {
			t.Errorf("missing %q in:\n%s", want, html)
		}
	}
	if strings.Contains(html, "✅ 📱 Павел") {
		t.Error("a Telegram-only user has no app mark")
	}
}

func TestAppAccountRequest(t *testing.T) {
	got := appAccountRequestHTML(accounts.Newcomer{UserID: -17, Name: "Анна <script>", Email: "anna@example.org", EmailVerified: true, Username: "anna"})
	if !strings.Contains(got, "<code>-17</code>") || !strings.Contains(got, "Анна &lt;script&gt;") || !strings.Contains(got, "anna@example.org") ||
		strings.Contains(got, "не подтверждён") || !strings.Contains(got, "логин в сервисе входа: <code>anna</code>") {
		t.Fatalf("request:\n%s", got)
	}
	if got := appAccountRequestHTML(accounts.Newcomer{UserID: -18, Name: " "}); !strings.Contains(got, "Без имени") || strings.Contains(got, " · ") {
		t.Fatalf("no name, no e-mail:\n%s", got)
	}
	// Security regression: the notice presented a self-chosen name and an unchecked e-mail as the person's
	// identity. It says which parts nobody checked.
	got = appAccountRequestHTML(accounts.Newcomer{UserID: -19, Name: "Павел", Email: "boss@example.org", Username: "x<y"})
	for _, want := range []string{"boss@example.org (e-mail не подтверждён)", "<code>x&lt;y</code>", "указывает сам"} {
		if !strings.Contains(got, want) {
			t.Errorf("missing %q in:\n%s", want, got)
		}
	}
	kb := accessKeyboard(-17)
	row := kb.InlineKeyboard[0]
	if row[0].CallbackData != "access:approve:-17" || row[1].CallbackData != "access:reject:-17" {
		t.Fatalf("buttons %+v", row)
	}
}

// The notice of a done link names the login and reaches Telegram's HTML escaped.
func TestAppLinkedHTML(t *testing.T) {
	got := appLinkedHTML("Анна <b>, anna@example.org")
	if !strings.Contains(got, "Анна &lt;b&gt;, anna@example.org") || strings.Contains(got, "<b>,") || !strings.Contains(got, "администратору") {
		t.Fatalf("notice:\n%s", got)
	}
	if err := (&AppHooks{}).NotifyLinked(context.Background(), -5, "x"); err != nil {
		t.Fatal("an app-only id has no chat: nothing is sent")
	}
}

// An app-only user has no chat: the hooks send nothing (and need no Telegram client for it).
func TestNotifyAccessChangedSkipsAppAccounts(t *testing.T) {
	h := &AppHooks{}
	if err := h.NotifyAccessChanged(context.Background(), -17, domain.AccessApproved); err != nil {
		t.Fatal(err)
	}
	if err := h.NotifyAccessChanged(context.Background(), 5, domain.AccessPending); err != nil {
		t.Fatal("pending is not news for a Telegram user")
	}
}
