package bot

import (
	"testing"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

func items(names ...string) []domain.MealItem {
	out := make([]domain.MealItem, len(names))
	for i, n := range names {
		out[i] = domain.MealItem{Name: n}
	}
	return out
}

// An amended draft replaces the old one quietly; a different meal replacing
// it has to be announced, or the unsaved draft vanishes without a word.
func TestDraftAmends(t *testing.T) {
	prev := domain.MealEntry{Items: items(
		"Грибной крем-суп (половина)", "Шницель в панировке (половина)", "Лимонад")}

	amended := domain.MealEntry{Items: items(
		"Грибной крем-суп (половина)", "Шницель в панировке (половина)",
		"Медальоны из свинины (половина)", "Шпецле (половина)", "Лимонад")}
	if !draftAmends(prev, amended) {
		t.Error("adding medallions to the same meal is an amendment")
	}

	// Renamed but still recognisably the same components.
	renamed := domain.MealEntry{Items: items("Грибной крем-суп", "Шницель в панировке", "Лимонад 0.5 л")}
	if !draftAmends(prev, renamed) {
		t.Error("dropping the '(половина)' note is still the same draft")
	}

	other := domain.MealEntry{Items: items("Овсянка на молоке")}
	if draftAmends(prev, other) {
		t.Error("oatmeal replacing the soup-and-schnitzel draft is a different meal")
	}

	// Removing a component the user says they didn't eat is a legitimate
	// amendment in intent, but it does lose something from the card — so it
	// is flagged, which errs on the side of telling the user.
	shrunk := domain.MealEntry{Items: items("Грибной крем-суп (половина)", "Лимонад")}
	if draftAmends(prev, shrunk) {
		t.Error("a draft that lost a component should be flagged, not passed off as a pure amendment")
	}

	if !draftAmends(domain.MealEntry{}, other) {
		t.Error("an empty previous draft has nothing to lose")
	}
}

// The model gets what the user replied to — except for the draft card,
// which is handed over in full instead, and except for the user's own
// messages, which are not context.
func TestReplyContext(t *testing.T) {
	s := &Service{pending: newPendingRegistry()}
	const user = int64(7)
	bot := &User{ID: 1, IsBot: true}
	me := &User{ID: user}

	// Nothing replied to.
	if got := s.replyContext(&Message{From: me, Text: "привет"}); got != "" {
		t.Errorf("no reply → %q", got)
	}
	// A bot message.
	msg := &Message{From: me, Text: "а если 5 км?", ReplyToMessage: &Message{
		MessageID: 50, From: bot, Text: "🏦 Банк переносов: сегодня −440"}}
	if got := s.replyContext(msg); got != "🏦 Банк переносов: сегодня −440" {
		t.Errorf("reply to a bot message → %q", got)
	}
	// A caption-only bot message.
	msg.ReplyToMessage = &Message{MessageID: 51, From: bot, Caption: "подпись"}
	if got := s.replyContext(msg); got != "подпись" {
		t.Errorf("caption fallback → %q", got)
	}
	// The user replying to their own message is not context.
	msg.ReplyToMessage = &Message{MessageID: 52, From: me, Text: "моё"}
	if got := s.replyContext(msg); got != "" {
		t.Errorf("own message leaked in as context: %q", got)
	}
	// The draft card: skipped, the draft itself goes to the model.
	s.pending.Set(user, domain.MealEntry{Description: "суп"}, nil, 0)
	s.pending.SetMessageID(user, 60)
	msg.ReplyToMessage = &Message{MessageID: 60, From: bot, Text: "🍽 Готов записать: суп"}
	if got := s.replyContext(msg); got != "" {
		t.Errorf("reply to the draft card should defer to the draft, got %q", got)
	}
}
