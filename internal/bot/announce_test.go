package bot

import (
	"strings"
	"testing"

	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// A broadcast goes to everyone who uses the bot, each of them exactly once.
func TestMergeRecipients(t *testing.T) {
	users := []postgres.PendingUser{{TGUserID: 10}, {TGUserID: 20}, {TGUserID: 30}}

	got := mergeRecipients(users, []int64{99})
	if len(got) != 4 || got[3] != 99 {
		t.Fatalf("an admin who was never approved must still be included: %v", got)
	}

	// An admin who is also an approved user gets one message, not two.
	got = mergeRecipients(users, []int64{20, 99})
	if len(got) != 4 {
		t.Fatalf("admin 20 is already in the user list; want 4 recipients, got %v", got)
	}
	seen := map[int64]int{}
	for _, id := range got {
		seen[id]++
	}
	for id, n := range seen {
		if n != 1 {
			t.Errorf("recipient %d appears %d times", id, n)
		}
	}

	// Duplicates in either source collapse, and a zero id is never a chat.
	got = mergeRecipients([]postgres.PendingUser{{TGUserID: 7}, {TGUserID: 7}, {TGUserID: 0}}, []int64{7, 0})
	if len(got) != 1 || got[0] != 7 {
		t.Fatalf("want exactly [7], got %v", got)
	}
	if len(mergeRecipients(nil, nil)) != 0 {
		t.Error("no users and no admins means nobody to write to")
	}
}

// The broadcast button is the admin's alone — a regular user should not even
// learn that it exists.
func TestAnnounceButtonIsAdminOnly(t *testing.T) {
	plain := mainReplyKeyboardFor(false)
	for _, row := range plain.Keyboard {
		for _, b := range row {
			if strings.Contains(b.Text, "Анонс") {
				t.Fatalf("a non-admin sees the broadcast button: %q", b.Text)
			}
		}
	}
	admin := mainReplyKeyboardFor(true)
	found := false
	for _, row := range admin.Keyboard {
		for _, b := range row {
			if strings.Contains(b.Text, "Анонс") {
				found = true
			}
		}
	}
	if !found {
		t.Fatal("the admin keyboard has no broadcast button")
	}
	if len(admin.Keyboard) != len(plain.Keyboard)+1 {
		t.Errorf("the admin keyboard should differ by exactly one row: %d vs %d",
			len(admin.Keyboard), len(plain.Keyboard))
	}
	// And the label has to reach the command, like every other button.
	if cmd, ok := buttonToCommand("📣 Анонс"); !ok || cmd != "/announce" {
		t.Errorf(`buttonToCommand("📣 Анонс") = (%q, %v), want "/announce"`, cmd, ok)
	}
}

// The draft is armed, filled, then consumed exactly once — a second tap on
// "send" must not broadcast the same text again.
func TestAnnounceRegistry(t *testing.T) {
	r := newAnnounceRegistry()
	const admin = int64(1)

	if r.Awaiting(admin) {
		t.Error("nothing is armed yet")
	}
	r.Arm(admin)
	if !r.Awaiting(admin) {
		t.Error("armed but not awaiting text")
	}
	if _, ok := r.Take(admin); ok {
		t.Error("an armed-but-empty draft has nothing to send")
	}

	r.SetText(admin, "привет")
	if r.Awaiting(admin) {
		t.Error("once the text is in, we are no longer waiting for it")
	}
	text, ok := r.Take(admin)
	if !ok || text != "привет" {
		t.Fatalf("Take = (%q, %v)", text, ok)
	}
	if _, ok := r.Take(admin); ok {
		t.Error("the draft must be consumable only once")
	}

	// Cancelling drops it.
	r.SetText(admin, "ещё")
	r.Clear(admin)
	if _, ok := r.Take(admin); ok {
		t.Error("a cancelled draft must not survive")
	}
	// And one admin's draft is not another's.
	r.SetText(admin, "мой")
	if _, ok := r.Take(2); ok {
		t.Error("drafts leaked between admins")
	}
}

// Recipients should see that it is an announcement, not the bot glitching.
func TestAnnouncementHTML(t *testing.T) {
	got := announcementHTML("Завтра обновление")
	if got != "<p>📣 <b>Объявление</b><br/><br/>Завтра обновление</p>" {
		t.Errorf("announcementHTML = %q", got)
	}
	// An admin who writes block markup keeps their own layout.
	withBlocks := announcementHTML("<h4>Заголовок</h4><p>Текст</p>")
	if withBlocks != "<p>📣 <b>Объявление</b></p><h4>Заголовок</h4><p>Текст</p>" {
		t.Errorf("authored markup was rewritten: %q", withBlocks)
	}
}

// The announcement a person types is plain text with real line breaks; the
// rich dialect would swallow them and deliver one run-on paragraph.
func TestAnnouncementKeepsLineBreaks(t *testing.T) {
	got := announcementHTML("Первая строка\nВторая строка\n\nНовый абзац")
	for _, want := range []string{
		"📣 <b>Объявление</b><br/><br/>",   // a real blank line after the header
		"Первая строка<br/>Вторая строка", // a single newline stays a single break
		"Вторая строка<br/><br/>Новый абзац",
	} {
		if !strings.Contains(got, want) {
			t.Errorf("missing %q in %q", want, got)
		}
	}
	// The header must not run into the body.
	if strings.Contains(got, "Объявление</b>Первая") || strings.Contains(got, "Объявление</b> Первая") {
		t.Errorf("header merged with the first line: %q", got)
	}
}
