package bot

import (
	"strings"
	"sync"
	"testing"
	"time"
	"unicode/utf8"

	"github.com/siriusfreak/hvatit-zhrat/internal/feedback"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
)

func TestFeedbackNoticeHTML(t *testing.T) {
	n := feedback.Notice{
		ID: 123, Kind: feedback.KindBug, Source: feedback.SourceShake, Text: "Не <грузится> фото & всё",
		UserID: 412, Name: "Саша <b>", Username: "sasha", Platform: "ios", OSVersion: "27.2", DeviceModel: "iPhone17,1",
		AppVersion: "1.0.0", Build: "42", Screen: "/today",
	}
	ru := feedbackNoticeHTML(i18n.RU, n, 0)
	for _, w := range []string{
		"<b>🐞 Ошибка</b> · №123 · встряхнул\n",
		"Саша &lt;b&gt; (@sasha) · id <code>412</code>\n",
		"iOS 27.2 · iPhone17,1 · 1.0.0 (42) · /today\n",
		"Не &lt;грузится&gt; фото &amp; всё",
		"Настройки → Админ → Отзывы",
	} {
		if !strings.Contains(ru, w) {
			t.Errorf("ru notice: missing %q in\n%s", w, ru)
		}
	}
	en := feedbackNoticeHTML(i18n.EN, feedback.Notice{ID: 7, Kind: feedback.KindIdea, Text: "Dark mode", UserID: -3,
		Platform: "android", OSVersion: "Android 16 (API 36)"}, 0)
	for _, w := range []string{"<b>💡 Idea</b> · №7\n", "No name · id <code>-3</code>\n", "Android 16 (API 36)\n", "Settings → Admin → Reports"} {
		if !strings.Contains(en, w) {
			t.Errorf("en notice: missing %q in\n%s", w, en)
		}
	}
	if strings.Contains(en, "Android Android") || strings.Contains(en, "shaken") {
		t.Errorf("en notice: %s", en)
	}

	// The text is quoted up to 700 characters; a photo's caption fits Telegram's 1024.
	long := n
	long.Text = strings.Repeat("ю", 3000)
	if got := feedbackNoticeHTML(i18n.RU, long, 0); strings.Count(got, "ю") != feedback.NoticeTextRunes-1 || !strings.Contains(got, "…") {
		t.Errorf("long text: %d characters quoted", strings.Count(got, "ю"))
	}
	long.Text = strings.Repeat("&", 3000) // every one becomes &amp;
	if got := feedbackNoticeHTML(i18n.RU, long, captionMax); utf8.RuneCountInString(got) > captionMax {
		t.Errorf("caption is %d characters", utf8.RuneCountInString(got))
	}
}

func TestFeedbackKeyboard(t *testing.T) {
	kb := feedbackKeyboard(i18n.RU, 5, "", "")
	if row := kb.InlineKeyboard[0]; len(row) != 2 || row[0].CallbackData != "fb:seen:5" || row[1].CallbackData != "fb:done:5" {
		t.Fatalf("fresh keyboard %+v", kb)
	}
	kb = feedbackKeyboard(i18n.RU, 5, feedback.StatusSeen, "Саша")
	if row := kb.InlineKeyboard[0]; len(row) != 2 || row[0].Text != "👀 Видел — Саша" || row[0].CallbackData != "fb:noop:5" || row[1].CallbackData != "fb:done:5" {
		t.Fatalf("seen keyboard %+v", kb)
	}
	kb = feedbackKeyboard(i18n.EN, 5, feedback.StatusDone, "Sasha")
	if row := kb.InlineKeyboard[0]; len(row) != 1 || row[0].Text != "✅ Done — Sasha" {
		t.Fatalf("done keyboard %+v", kb)
	}
	if got := feedbackHeldText(i18n.RU, 7); !strings.HasPrefix(got, "Ещё 7\u00A0отзывов за час") {
		t.Errorf("held summary %q", got)
	}
}

// At most 20 notices an hour; the rest are summed up once at the end of it, and the next hour starts afresh.
func TestFeedbackGate(t *testing.T) {
	now := time.Date(2026, 12, 29, 10, 0, 0, 0, time.UTC)
	var mu sync.Mutex
	var flushed []int
	g := &feedbackGate{now: func() time.Time { mu.Lock(); defer mu.Unlock(); return now }, flush: func(n int) {
		mu.Lock()
		defer mu.Unlock()
		flushed = append(flushed, n)
	}}
	for i := 0; i < feedbackNoticesPerHour; i++ {
		if !g.take() {
			t.Fatalf("notice %d held", i+1)
		}
	}
	for i := 0; i < 3; i++ {
		if g.take() {
			t.Fatal("over the hour's bound")
		}
	}
	if g.timer == nil {
		t.Fatal("no summary scheduled")
	}
	g.timer.Stop()
	g.release()
	mu.Lock()
	if len(flushed) != 1 || flushed[0] != 3 {
		t.Fatalf("summary %v", flushed)
	}
	now = now.Add(time.Hour)
	mu.Unlock()
	if !g.take() {
		t.Fatal("a new hour sends again")
	}
}
