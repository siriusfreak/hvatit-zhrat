package bot

import (
	"strings"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

func at(t *testing.T, s string) *time.Time {
	t.Helper()
	v, err := time.Parse("2006-01-02 15:04", s)
	if err != nil {
		t.Fatalf("bad time %q: %v", s, err)
	}
	return &v
}

// Recency is what the admin actually scans for, and it has to be counted in
// calendar days: an entry at 23:50 yesterday is "вчера", not "10 часов".
func TestLastSeenRu(t *testing.T) {
	now := time.Date(2026, 9, 27, 9, 0, 0, 0, time.UTC)
	cases := []struct {
		in   *time.Time
		want string
	}{
		{nil, "—"},
		{at(t, "2026-09-27 08:00"), "сегодня"},
		{at(t, "2026-09-27 00:10"), "сегодня"},
		{at(t, "2026-09-26 23:50"), "вчера"}, // ten hours ago, but yesterday
		{at(t, "2026-09-25 12:00"), "2 дн."},
		{at(t, "2026-09-22 12:00"), "5 дн."},
		{at(t, "2026-09-18 12:00"), "1 нед."},
		{at(t, "2026-09-05 12:00"), "3 нед."},
		{at(t, "2026-07-01 12:00"), "01.07.26"},
	}
	for _, c := range cases {
		if got := lastSeenRu(c.in, now); got != c.want {
			t.Errorf("lastSeenRu(%v) = %q, want %q", c.in, got, c.want)
		}
	}
}

func TestUserLabel(t *testing.T) {
	cases := []struct {
		row  postgres.UserUsageRow
		want string
	}{
		{postgres.UserUsageRow{FirstName: "Павел", Username: "pavel_p"}, "Павел @pavel_p"},
		{postgres.UserUsageRow{Username: "someone"}, "@someone"},
		{postgres.UserUsageRow{FirstName: "Аня"}, "Аня"},
		{postgres.UserUsageRow{TGUserID: 42}, "id 42"},
	}
	for _, c := range cases {
		if got := userLabel(c.row); got != c.want {
			t.Errorf("userLabel(%+v) = %q, want %q", c.row, got, c.want)
		}
	}
	// A long name must not blow the table cell apart on a phone.
	long := userLabel(postgres.UserUsageRow{FirstName: strings.Repeat("Иван", 10)})
	if len([]rune(long)) > 18 {
		t.Errorf("label is %d runes, too wide: %q", len([]rune(long)), long)
	}
}

// The overview answers "is anyone using this" — and must not turn into a
// window onto what people eat.
func TestFormatUsersHTML(t *testing.T) {
	now := time.Date(2026, 9, 27, 9, 0, 0, 0, time.UTC)
	rows := []postgres.UserUsageRow{
		{TGUserID: 1, FirstName: "Павел", Username: "pavel_p", Access: "approved",
			CreatedAt: now.AddDate(0, -3, 0), TargetsSet: true,
			Meals: 412, MealsWeek: 23, LastMeal: at(t, "2026-09-27 08:00"), Receipts: 4, Waters: 90, Days: 88},
		{TGUserID: 2, FirstName: "Аня", Access: "pending", CreatedAt: now.AddDate(0, 0, -1)},
		{TGUserID: 3, Username: "spam", Access: "blocked", CreatedAt: now.AddDate(0, 0, -9),
			Meals: 2, LastMeal: at(t, "2026-09-20 10:00")},
	}
	got := formatUsersHTML(rows, now)

	for _, want := range []string{
		"👥 Пользователи — 3",
		"✅ 1 · ⏳ 1 · ⛔ 1",
		"активны за неделю: <b>1</b> (23 записей)",
		"Павел @pavel_p", "412", "сегодня",
		"чеков: 4", "дней с записями: 88",
		"<i>профиль не заполнен</i>", // Аня has no targets
		"Ждут одобрения: <b>1</b>",
		"<code>1</code>", // the id, for /approve and /block
	} {
		if !strings.Contains(got, want) {
			t.Errorf("missing %q in:\n%s", want, got)
		}
	}
	// Never a window into anyone's diary.
	for _, forbidden := range []string{"ккал", "Б/Ж/У", "съел"} {
		if strings.Contains(got, forbidden) {
			t.Errorf("the overview leaks diary content (%q):\n%s", forbidden, got)
		}
	}

	// A user who never logged anything reads as such, not as zero-activity noise.
	empty := formatUsersHTML([]postgres.UserUsageRow{
		{TGUserID: 9, FirstName: "Новый", Access: "approved", CreatedAt: now},
	}, now)
	if !strings.Contains(empty, "—") {
		t.Errorf("a user with no entries should show a dash for last-seen:\n%s", empty)
	}
}
