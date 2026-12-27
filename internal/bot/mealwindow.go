package bot

import (
	"context"
	"fmt"
	"log/slog"
	"strings"
	"sync"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
)

// Tunable constants. Album debounce is short (Telegram emits all of a media
// group within ~500ms); hard timeout is generous because the user might
// genuinely walk away mid-meal.
const (
	albumDebounce    = 800 * time.Millisecond
	mealHardTimeout  = 15 * time.Minute
	maxPhotosPerMeal = 10
)

// mealRequest is what gets handed to the worker once a window closes (or, in
// edit mode, when a reply-to-bot-message arrives).
type mealRequest struct {
	UserID      int64
	ChatID      int64
	Caption     string
	Photos      []domain.ImageBlob
	LastMsgID   int64
	EditMealIDs []int64 // non-empty = edit mode; 1 element = single-meal, N = summary-reply
	Confidence  string  // "high" / "" by default, "low" set for hard-timeout flush
	Reason      string  // free-form, just for logging
	// ReceiptText is the text layer of a PDF store receipt. Set = this turn
	// is about PURCHASES, not food: no photos, no vision, straight to the
	// agent's save_receipt.
	ReceiptText string
	// ReplyContext is the text of the bot message this one replied to, when
	// the reply wasn't routed anywhere more specific.
	ReplyContext string
}

type mealWindow struct {
	UserID int64
	ChatID int64
	// OpenMsgID is the message that opened this window. Background work
	// started for that photo uses it to make sure it is still acting on the
	// same window and not on a later, unrelated one.
	OpenMsgID     int64
	OpenedAt      time.Time
	Caption       string
	Photos        []domain.ImageBlob
	LastMsgID     int64
	MediaGroupID  string
	KeyboardMsgID int64 // message_id of our keyboard message (so we can edit it)
	albumTimer    *time.Timer
	timeoutTimer  *time.Timer
}

// MealWindowMgr collects photos sent by users — both as Telegram media groups
// and as a series of standalone photos — and pushes a single mealRequest to
// the worker once the user explicitly closes the window (button, /done,
// trigger text) or the hard timeout fires.
type MealWindowMgr struct {
	mu  sync.Mutex
	tg  *telegram.Client
	log *slog.Logger
	out chan<- mealRequest

	wins map[int64]*mealWindow // userID → open window
}

func NewMealWindowMgr(tg *telegram.Client, out chan<- mealRequest, log *slog.Logger) *MealWindowMgr {
	return &MealWindowMgr{
		tg:   tg,
		log:  log,
		out:  out,
		wins: make(map[int64]*mealWindow),
	}
}

// OnPhoto registers a photo from the user into the (possibly new) window.
// It downloads the image bytes synchronously — keep the caller off the main
// polling loop or it will block on slow downloads.
func (m *MealWindowMgr) OnPhoto(ctx context.Context, msg *Message, photoBytes []byte, mime string) {
	if msg == nil || msg.From == nil {
		return
	}
	userID := msg.From.ID
	chatID := msg.Chat.ID

	m.mu.Lock()
	w, ok := m.wins[userID]
	if !ok {
		w = &mealWindow{
			UserID:    userID,
			ChatID:    chatID,
			OpenMsgID: msg.MessageID,
			OpenedAt:  time.Now(),
		}
		m.wins[userID] = w
		w.timeoutTimer = time.AfterFunc(mealHardTimeout, func() {
			m.flushTimeout(userID)
		})
	}

	// Cap to keep the LLM payload bounded.
	if len(w.Photos) >= maxPhotosPerMeal {
		m.mu.Unlock()
		_, _ = m.tg.SendPlain(ctx, chatID, fmt.Sprintf("⚠️ Уже %d фото — больше не добавляю. Нажми «Готово».", maxPhotosPerMeal),
			telegram.SendMessageOptions{ReplyToMessageID: msg.MessageID})
		return
	}

	w.Photos = append(w.Photos, domain.ImageBlob{MimeType: mime, Data: photoBytes})
	w.LastMsgID = msg.MessageID
	if w.Caption == "" && strings.TrimSpace(msg.Caption) != "" {
		w.Caption = strings.TrimSpace(msg.Caption)
	}

	// Two paths:
	//  - this photo is part of a Telegram media group → quiet, debounce keyboard
	//  - this is a standalone photo → send/update keyboard immediately
	isAlbum := msg.MediaGroupID != ""
	w.MediaGroupID = msg.MediaGroupID

	count := len(w.Photos)
	keyboardMsgID := w.KeyboardMsgID
	m.mu.Unlock()

	if isAlbum {
		// Restart the per-album debounce timer. After it fires we send/update
		// the keyboard exactly once with the final photo count.
		m.mu.Lock()
		if w.albumTimer != nil {
			w.albumTimer.Stop()
		}
		w.albumTimer = time.AfterFunc(albumDebounce, func() {
			m.showKeyboard(userID)
		})
		m.mu.Unlock()
		return
	}

	// Standalone photo: show or refresh keyboard right away.
	if keyboardMsgID == 0 {
		newID, err := m.tg.SendHTML(ctx, chatID, photoCountText(count),
			telegram.SendMessageOptions{
				ReplyToMessageID: msg.MessageID,
				ReplyMarkup:      mealKeyboard(),
			})
		if err != nil {
			m.log.Warn("send keyboard failed", "user", userID, "err", err)
			return
		}
		m.mu.Lock()
		if w2, ok := m.wins[userID]; ok {
			w2.KeyboardMsgID = newID
		}
		m.mu.Unlock()
	} else {
		// Just update the existing keyboard (the count is in the button label).
		if err := m.tg.EditMessageReplyMarkup(ctx, chatID, keyboardMsgID, mealKeyboardWithCount(count)); err != nil {
			m.log.Debug("edit keyboard failed (ok if already detached)", "user", userID, "err", err)
		}
	}
}

// showKeyboard is the post-debounce action for media groups. It runs in a
// timer goroutine, so we have to re-acquire the lock and re-validate state.
func (m *MealWindowMgr) showKeyboard(userID int64) {
	m.mu.Lock()
	w, ok := m.wins[userID]
	if !ok {
		m.mu.Unlock()
		return
	}
	chatID := w.ChatID
	count := len(w.Photos)
	replyTo := w.LastMsgID
	keyboardMsgID := w.KeyboardMsgID
	m.mu.Unlock()

	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()

	if keyboardMsgID == 0 {
		newID, err := m.tg.SendHTML(ctx, chatID, photoCountText(count),
			telegram.SendMessageOptions{
				ReplyToMessageID: replyTo,
				ReplyMarkup:      mealKeyboardWithCount(count),
			})
		if err != nil {
			m.log.Warn("send album keyboard failed", "user", userID, "err", err)
			return
		}
		m.mu.Lock()
		if w2, ok := m.wins[userID]; ok {
			w2.KeyboardMsgID = newID
		}
		m.mu.Unlock()
	} else {
		_ = m.tg.EditMessageReplyMarkup(ctx, chatID, keyboardMsgID, mealKeyboardWithCount(count))
	}
}

// OnTextDuringWindow is called for free-text messages while a window is open.
// Returns true if the text closed the window. The bot calls this BEFORE
// treating the text as a free-text meal entry.
//
// Closing triggers: explicit /done is handled elsewhere; here we look for
// the short Russian "all done"-style words OR any longer free-text (which
// becomes the caption for the meal).
func (m *MealWindowMgr) OnTextDuringWindow(userID int64, text string) bool {
	m.mu.Lock()
	w, ok := m.wins[userID]
	if !ok {
		m.mu.Unlock()
		return false
	}
	t := strings.TrimSpace(text)
	// If it's a "close" trigger word — flush as-is. If it's longer text — use
	// it as the meal caption (overrides the album caption).
	trigger := isCloseTrigger(t)
	if !trigger {
		w.Caption = t
	}
	m.mu.Unlock()
	m.Flush(userID, "", "user text")
	return true
}

// Flush closes the user's window and sends it to the worker. Safe to call
// when there's no open window (returns silently). confidenceOverride lets
// the hard-timeout path mark the meal as low-confidence.
func (m *MealWindowMgr) Flush(userID int64, confidenceOverride, reason string) {
	if w := m.take(userID, 0); w != nil {
		m.dispatch(w, confidenceOverride, reason)
	}
}

// FlushIfOpenedBy closes the window ONLY if it is still the one opened by
// openMsgID, and reports whether it did. Background detection (a photo that
// turns out to be a receipt) uses this: by the time the answer arrives the
// user may have closed that window and started another one, and closing
// SOMEONE ELSE's window early is exactly the surprise the explicit-close
// design exists to avoid.
func (m *MealWindowMgr) FlushIfOpenedBy(userID, openMsgID int64, reason string) bool {
	w := m.take(userID, openMsgID)
	if w == nil {
		return false
	}
	m.dispatch(w, "", reason)
	return true
}

// take removes the user's window from the map and stops its timers. A
// non-zero openMsgID makes it conditional: nothing is taken unless the open
// window is the one that message started.
func (m *MealWindowMgr) take(userID, openMsgID int64) *mealWindow {
	m.mu.Lock()
	defer m.mu.Unlock()
	w, ok := m.wins[userID]
	if !ok {
		return nil
	}
	if openMsgID != 0 && w.OpenMsgID != openMsgID {
		return nil
	}
	delete(m.wins, userID)
	if w.albumTimer != nil {
		w.albumTimer.Stop()
	}
	if w.timeoutTimer != nil {
		w.timeoutTimer.Stop()
	}
	return w
}

// dispatch hands a closed window to the worker.
func (m *MealWindowMgr) dispatch(w *mealWindow, confidenceOverride, reason string) {
	userID := w.UserID
	if len(w.Photos) == 0 {
		// Nothing to do — keyboard probably came from a phantom edge case.
		m.log.Debug("flush with no photos", "user", userID, "reason", reason)
		return
	}

	// Turn the "Дописать ещё или обработать?" prompt into a persistent
	// breadcrumb (and drop its buttons): the live status bubble is ephemeral,
	// so this line is what stays visible if the turn takes a while.
	if w.KeyboardMsgID != 0 {
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		_ = m.tg.EditMessageText(ctx, w.ChatID, w.KeyboardMsgID,
			fmt.Sprintf("📸 Получил %s — обрабатываю ⏳", pluralizePhotos(len(w.Photos))),
			&telegram.InlineKeyboardMarkup{InlineKeyboard: [][]telegram.InlineKeyboardButton{}})
		cancel()
	}

	req := mealRequest{
		UserID:     userID,
		ChatID:     w.ChatID,
		Caption:    w.Caption,
		Photos:     w.Photos,
		LastMsgID:  w.LastMsgID,
		Confidence: confidenceOverride,
		Reason:     reason,
	}

	select {
	case m.out <- req:
	default:
		m.log.Warn("worker queue full, dropping meal request", "user", userID)
	}
}

// Cancel drops the user's window without sending anything to the worker.
func (m *MealWindowMgr) Cancel(userID int64) bool {
	m.mu.Lock()
	w, ok := m.wins[userID]
	if !ok {
		m.mu.Unlock()
		return false
	}
	delete(m.wins, userID)
	if w.albumTimer != nil {
		w.albumTimer.Stop()
	}
	if w.timeoutTimer != nil {
		w.timeoutTimer.Stop()
	}
	chatID := w.ChatID
	keyboardMsgID := w.KeyboardMsgID
	count := len(w.Photos)
	m.mu.Unlock()

	if keyboardMsgID != 0 {
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		_ = m.tg.EditMessageReplyMarkup(ctx, chatID, keyboardMsgID, nil)
		cancel()
	}
	m.log.Info("cancelled meal window", "user", userID, "photos", count)
	return true
}

// HasOpen reports whether a window exists for the user.
func (m *MealWindowMgr) HasOpen(userID int64) bool {
	m.mu.Lock()
	defer m.mu.Unlock()
	_, ok := m.wins[userID]
	return ok
}

// flushTimeout is invoked by the hard-timeout AfterFunc.
func (m *MealWindowMgr) flushTimeout(userID int64) {
	m.log.Warn("meal window hard-timeout", "user", userID)
	m.Flush(userID, "low", "hard timeout")
}

// --- helpers ---

func photoCountText(n int) string {
	return fmt.Sprintf("📸 Получил %s. Дописать ещё или обработать?", pluralizePhotos(n))
}

func pluralizePhotos(n int) string {
	switch {
	case n == 1:
		return "1 фото"
	case n%10 == 1 && n%100 != 11:
		return fmt.Sprintf("%d фото", n)
	default:
		return fmt.Sprintf("%d фото", n)
	}
}

func mealKeyboard() *telegram.InlineKeyboardMarkup {
	return mealKeyboardWithCount(0)
}

func mealKeyboardWithCount(n int) *telegram.InlineKeyboardMarkup {
	done := "✅ Готово"
	if n > 0 {
		done = fmt.Sprintf("✅ Готово (%d)", n)
	}
	return &telegram.InlineKeyboardMarkup{
		InlineKeyboard: [][]telegram.InlineKeyboardButton{
			{
				{Text: done, CallbackData: "meal:done"},
				{Text: "➕ Жду ещё", CallbackData: "meal:more"},
				{Text: "❌ Отмена", CallbackData: "meal:cancel"},
			},
		},
	}
}

var closeTriggers = []string{
	"всё", "все", "готово", "обработай", "посчитай", "хватит", "это всё", "done",
}

func isCloseTrigger(s string) bool {
	low := strings.ToLower(strings.TrimSpace(s))
	for _, t := range closeTriggers {
		if low == t {
			return true
		}
	}
	return false
}
