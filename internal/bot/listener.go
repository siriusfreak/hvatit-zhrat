// Package bot is the Telegram-facing layer. It long-polls getUpdates,
// applies the user-allowlist, routes commands, accumulates photos in
// per-user "meal windows" and ferries finalized meal requests to a single
// worker that calls the agent.
package bot

import (
	"context"
	"fmt"
	"log/slog"
	"strconv"
	"strings"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/accounts"
	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
	"github.com/siriusfreak/hvatit-zhrat/internal/speech/whisper"
	"github.com/siriusfreak/hvatit-zhrat/internal/storage/objects"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
)

const (
	pollTimeoutSec   = 30
	jobQueueCapacity = 16
	agentTimeout     = 10 * time.Minute
	staleGrace       = 30 * time.Second
)

var allowedUpdateTypes = []string{"message", "edited_message", "callback_query"}

type Service struct {
	tg            *telegram.Client
	adminIDs      []int64
	store         *postgres.Store
	objects       *objects.Client
	agent         *agent.Nutritionist
	sessions      *agent.SessionRegistry
	edits         *editRegistry
	wizards       *profileWizardRegistry
	retries       *retryRegistry
	pending       *pendingRegistry
	recipes       *recipeRegistry
	recipeThreads *recipeThreadRegistry
	questions     *questionRegistry
	announces     *announceRegistry
	windows       *MealWindowMgr
	whisper       *whisper.Client // nil = voice transcription disabled
	logger        *slog.Logger
	accounts      *accounts.Service // import keys of the phone app (/app)
	publicBaseURL string            // the app's site, for the /app link (SetPublicBaseURL)

	started time.Time
	jobs    chan mealRequest
}

func New(
	tg *telegram.Client,
	adminIDs []int64,
	store *postgres.Store,
	objs *objects.Client,
	ag *agent.Nutritionist,
	sessions *agent.SessionRegistry,
	stt *whisper.Client,
	logger *slog.Logger,
) *Service {
	jobs := make(chan mealRequest, jobQueueCapacity)
	return &Service{
		tg:            tg,
		adminIDs:      adminIDs,
		store:         store,
		objects:       objs,
		agent:         ag,
		sessions:      sessions,
		edits:         newEditRegistry(),
		wizards:       newProfileWizardRegistry(),
		retries:       newRetryRegistry(),
		pending:       newPendingRegistry(),
		recipes:       newRecipeRegistry(),
		recipeThreads: newRecipeThreadRegistry(),
		questions:     newQuestionRegistry(),
		announces:     newAnnounceRegistry(),
		windows:       NewMealWindowMgr(tg, jobs, logger),
		whisper:       stt,
		logger:        logger,
		accounts:      accounts.New(store, objs, accounts.Policy{AdminTGIDs: adminIDs}, logger),
		started:       time.Now(),
		jobs:          jobs,
	}
}

// isAdmin reports whether the user is a seed admin.
func (s *Service) isAdmin(userID int64) bool {
	for _, id := range s.adminIDs {
		if id == userID {
			return true
		}
	}
	return false
}

func (s *Service) Run(ctx context.Context) error {
	s.logger.Info("starting telegram bot listener")
	go s.worker(ctx)
	return s.poll(ctx)
}

// --- polling loop ---

func (s *Service) poll(ctx context.Context) error {
	var offset int64
	for ctx.Err() == nil {
		ups, err := s.getUpdates(ctx, offset, pollTimeoutSec)
		if err != nil {
			s.logger.Warn("getUpdates failed", "err", err)
			select {
			case <-ctx.Done():
				return ctx.Err()
			case <-time.After(5 * time.Second):
			}
			continue
		}
		for _, u := range ups {
			if u.UpdateID >= offset {
				offset = u.UpdateID + 1
			}
			s.handleUpdate(ctx, u)
		}
	}
	return ctx.Err()
}

func (s *Service) getUpdates(ctx context.Context, offset int64, timeoutSec int) ([]Update, error) {
	var ups []Update
	if err := s.tg.GetUpdates(ctx, offset, timeoutSec, allowedUpdateTypes, &ups); err != nil {
		return nil, err
	}
	return ups, nil
}

// --- routing ---

func (s *Service) handleUpdate(ctx context.Context, u Update) {
	if u.CallbackQuery != nil {
		s.handleCallback(ctx, u.CallbackQuery)
		return
	}
	msg := u.firstMessage()
	if msg == nil {
		return
	}
	if msg.From == nil || msg.From.IsBot {
		return
	}
	if time.Unix(msg.Date, 0).Before(s.started.Add(-staleGrace)) {
		return
	}
	// Access gate: admins pass; approved users pass; everyone else gets a
	// "request sent" notice and the admins get an approve/reject prompt.
	if !s.gateAccess(ctx, msg) {
		return
	}

	// Speech becomes text right here, before any routing looks at it, so a
	// voice message can do anything a typed one can.
	if !s.transcribeInto(ctx, msg) {
		return
	}

	text := strings.TrimSpace(msg.Text)
	if text != "" {
		if cmd, ok := buttonToCommand(text); ok {
			msg.Text = cmd
			text = cmd
		} else if cmd, ok := progressCommand(text); ok {
			msg.Text = cmd
			text = cmd
		} else if cmd, ok := bankCommand(text); ok {
			msg.Text = cmd
			text = cmd
		}
	}

	if strings.HasPrefix(text, "/") {
		if s.handleCommand(ctx, msg) {
			return
		}
	}

	// PDF = электронный чек из магазина. Это никогда не правка приёма, не
	// ввод в мастере профиля и не рецепт — перехватываем раньше всех.
	if doc := pdfOf(msg); doc != nil {
		s.handlePDFReceipt(ctx, msg, doc)
		return
	}

	// PROFILE WIZARD: if the user has a setup wizard armed, anything
	// non-command goes into it (height/weight/age replies). Buttons for
	// gender/goal are handled in handleCallback.
	if s.wizards.IsActive(msg.From.ID) {
		s.handleWizardInput(ctx, msg)
		return
	}

	// ANNOUNCEMENT: an armed admin's next message is the text to broadcast,
	// and must not be mistaken for a meal or an edit.
	if text != "" && s.announces.Awaiting(msg.From.ID) {
		s.handleAnnounceInput(ctx, msg, text)
		return
	}

	// RECEIPT correction: a reply to the receipt card, its КБЖУ summary or an
	// earlier correction — «это были не сельди, а индейка».
	if msg.ReplyToMessage != nil && text != "" && !msg.receiptReplyChecked && len(msg.Photo) == 0 && msg.Document == nil {
		quoted := msg.ReplyToMessage
		receiptIDs, owner, err := s.store.LookupReceiptsByBotMessage(ctx, msg.Chat.ID, quoted.MessageID)
		if err != nil && quoted.From != nil && quoted.From.IsBot {
			// Sent before replies were tracked: recognise it by what it says.
			if ids, ok := s.receiptFromQuote(ctx, msg.From.ID, quoted.Text+"\n"+quoted.Caption); ok {
				receiptIDs, owner, err = ids, msg.From.ID, nil
				for _, id := range ids {
					s.registerReceiptMessage(ctx, msg.Chat.ID, quoted.MessageID, id, msg.From.ID)
				}
			}
		}
		if err == nil && owner == msg.From.ID {
			s.logger.Info("receipt correction reply", "user", msg.From.ID, "receipts", receiptIDs)
			s.handleReceiptFix(ctx, msg, receiptIDs, text)
			return
		}
	}

	// RECIPE follow-up: a reply to one of the bot's recipe messages ("а если
	// с мясом?") continues that recipe conversation with its history instead
	// of falling into the meal-logging agent.
	if msg.ReplyToMessage != nil && text != "" && s.recipeThreads.IsRecipeMessage(msg.From.ID, msg.ReplyToMessage.MessageID) {
		s.handleRecipeFollowUp(ctx, msg, text)
		return
	}

	// EDIT detection #1: did the user reply to a SINGLE-meal bot message
	// (one specific "✅ Записал" we know about)?
	if msg.ReplyToMessage != nil && msg.ReplyToMessage.MessageID != 0 {
		mealID, _, err := s.store.LookupMealByBotMessage(ctx, msg.Chat.ID, msg.ReplyToMessage.MessageID)
		if err == nil && mealID > 0 {
			s.logger.Info("edit-reply detected (single)", "user", msg.From.ID, "reply_to_msg", msg.ReplyToMessage.MessageID, "meal", mealID)
			s.edits.Clear(msg.From.ID)
			s.handleEditReply(ctx, msg, []int64{mealID})
			return
		}
		// EDIT detection #1b: did they reply to a /today (or similar) summary
		// listing several meals? Hand the whole list to the agent and let it
		// pick which entry to edit.
		ids, _, sumErr := s.store.LookupSummaryByBotMessage(ctx, msg.Chat.ID, msg.ReplyToMessage.MessageID)
		if sumErr == nil && len(ids) > 0 {
			s.logger.Info("edit-reply detected (summary)", "user", msg.From.ID, "reply_to_msg", msg.ReplyToMessage.MessageID, "meals", ids)
			s.edits.Clear(msg.From.ID)
			s.handleEditReply(ctx, msg, ids)
			return
		}
		s.logger.Debug("reply seen but no mapping (meal or summary)",
			"user", msg.From.ID, "reply_to_msg", msg.ReplyToMessage.MessageID, "meal_err", err, "summary_err", sumErr)
	}

	// EDIT detection #2: user previously tapped ✏️ Изменить on some meal
	// and this is their follow-up. We consume the registry entry — one
	// button press = one edit turn.
	if mealID, ok := s.edits.Get(msg.From.ID); ok {
		s.logger.Info("edit-button context active", "user", msg.From.ID, "meal", mealID)
		s.edits.Clear(msg.From.ID)
		s.handleEditReply(ctx, msg, []int64{mealID})
		return
	}

	// RECIPE input: user tapped 🍳 Рецепт and this text is their "what I can
	// cook from" answer — route it to the recipe generator, not the meal agent.
	if text != "" && s.recipes.Pop(msg.From.ID) {
		s.handleRecipeInput(ctx, msg, text)
		return
	}

	if fileID, _ := photoFileID(msg); fileID != "" {
		s.recipes.Clear(msg.From.ID)
		s.handlePhoto(ctx, msg)
		return
	}

	// Some other attachment (docx, zip…). Say so instead of silently
	// swallowing it — an ignored message reads as a broken bot.
	if msg.Document != nil {
		s.replyHTML(ctx, msg.Chat.ID, msg.MessageID,
			"📎 Такие файлы я не читаю. Присылай фото еды, фото чека или чек в PDF.")
		return
	}

	if text != "" {
		s.handleText(ctx, msg)
	}
}

// --- callbacks ---

func (s *Service) handleCallback(ctx context.Context, cb *CallbackQuery) {
	if cb.From.IsBot {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		return
	}
	// access:* callbacks are admin-only moderation actions; handle them
	// before the per-user access check (the admin acts on someone else).
	if strings.HasPrefix(cb.Data, "access:") {
		if !s.isAdmin(cb.From.ID) {
			_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Только для админа")
			return
		}
		s.handleAccessCallback(ctx, cb)
		return
	}
	// fb:* are the buttons of the app's reports (feedback.go): administrators only.
	if strings.HasPrefix(cb.Data, "fb:") {
		if !s.isAdmin(cb.From.ID) {
			_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Только для админа")
			return
		}
		s.handleFeedbackCallback(ctx, cb)
		return
	}
	// Everything else requires the presser to be allowed (admin or approved).
	if !s.canUse(ctx, cb.From.ID) {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Нет доступа")
		return
	}
	switch {
	case cb.Data == "meal:done":
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Обрабатываю…")
		if s.windows.HasOpen(cb.From.ID) {
			s.windows.Flush(cb.From.ID, "", "button:done")
		}
	case cb.Data == "meal:more":
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Жду ещё фото")
	case cb.Data == "meal:cancel":
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Отменил")
		if s.windows.Cancel(cb.From.ID) && cb.Message != nil {
			s.replyPlain(ctx, cb.Message.Chat.ID, cb.Message.MessageID, "Отменил, фото забыты.")
		}
	case strings.HasPrefix(cb.Data, "ans:"):
		s.handleAnswer(ctx, cb)
	case strings.HasPrefix(cb.Data, "refine:"):
		s.handleRefine(ctx, cb)
	case cb.Data == "proposal:split":
		s.handleProposalSplitPicker(ctx, cb)
	case strings.HasPrefix(cb.Data, "proposal:splitn:"):
		s.handleProposalSplitPick(ctx, cb)
	case cb.Data == "proposal:confirm":
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Сохраняю…")
		s.handleProposalConfirm(ctx, cb)
	case cb.Data == "proposal:cancel":
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Отменил")
		s.handleProposalCancel(ctx, cb)
	case cb.Data == "retry":
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Повторяю…")
		req, ok := s.retries.Pop(cb.From.ID)
		if !ok {
			if cb.Message != nil {
				s.replyHTML(ctx, cb.Message.Chat.ID, cb.Message.MessageID, "Повторять нечего — запрос устарел.")
			}
			return
		}
		// Detach the retry button from the original error message so a
		// double-tap doesn't queue twice.
		if cb.Message != nil {
			_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, nil)
		}
		select {
		case s.jobs <- req:
		default:
			s.logger.Warn("retry queue full", "user", cb.From.ID)
			if cb.Message != nil {
				s.replyHTML(ctx, cb.Message.Chat.ID, cb.Message.MessageID, "⚠ Очередь занята, попробуй позже.")
			}
		}
	case strings.HasPrefix(cb.Data, "profile:gender:"):
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		val := strings.TrimPrefix(cb.Data, "profile:gender:")
		res, _ := s.wizards.AdvanceGender(cb.From.ID, val)
		s.handleWizardResult(ctx, cb.Message.Chat.ID, cb.Message.MessageID, cb.From.ID, res)
	case strings.HasPrefix(cb.Data, "profile:activity:"):
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		val := strings.TrimPrefix(cb.Data, "profile:activity:")
		res, _ := s.wizards.AdvanceActivity(cb.From.ID, val)
		s.handleWizardResult(ctx, cb.Message.Chat.ID, cb.Message.MessageID, cb.From.ID, res)
	case strings.HasPrefix(cb.Data, "profile:goal:"):
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		val := strings.TrimPrefix(cb.Data, "profile:goal:")
		res, _ := s.wizards.AdvanceGoal(cb.From.ID, val)
		s.handleWizardResult(ctx, cb.Message.Chat.ID, cb.Message.MessageID, cb.From.ID, res)
	case cb.Data == "profile:tzmenu":
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		if cb.Message != nil {
			if _, err := s.tg.SendHTML(ctx, cb.Message.Chat.ID, "🌍 Выбери часовой пояс:", telegram.SendMessageOptions{
				ReplyToMessageID: cb.Message.MessageID,
				ReplyMarkup:      profileTimezoneKeyboard(),
			}); err != nil {
				s.logger.Warn("send tz menu failed", "err", err)
			}
		}
	case strings.HasPrefix(cb.Data, "profile:tz:"):
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		s.handleTimezonePick(ctx, cb)
	case strings.HasPrefix(cb.Data, "profile:edit:"):
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		s.handleProfileEdit(ctx, cb)
	case cb.Data == "announce:send":
		s.handleAnnounceSend(ctx, cb)
	case cb.Data == "announce:cancel":
		s.handleAnnounceCancel(ctx, cb)
	case cb.Data == "burn:pick":
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		if cb.Message != nil {
			s.cmdBurn(ctx, cb.Message.Chat.ID, cb.Message.MessageID, cb.From.ID, "")
		}
	case strings.HasPrefix(cb.Data, "burn:a:"):
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		if cb.Message != nil {
			s.handleBurnActivityPick(ctx, cb, strings.TrimPrefix(cb.Data, "burn:a:"))
		}
	case strings.HasPrefix(cb.Data, "burn:go:"):
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Записываю…")
		if cb.Message == nil {
			return
		}
		parts := strings.Split(strings.TrimPrefix(cb.Data, "burn:go:"), ":")
		if len(parts) != 2 {
			return
		}
		minutes, err := strconv.Atoi(parts[1])
		if err != nil || minutes <= 0 {
			return
		}
		// Detach the buttons so a double tap can't credit twice.
		_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, nil)
		s.applyBurn(ctx, cb.Message.Chat.ID, cb.Message.MessageID, cb.From.ID, parts[0], minutes)
	case strings.HasPrefix(cb.Data, "progress:"):
		s.handleProgressCallback(ctx, cb)
	case cb.Data == "bank:spread":
		s.handleBankSpreadPick(ctx, cb)
	case strings.HasPrefix(cb.Data, "bank:spread:"):
		n, err := strconv.Atoi(strings.TrimPrefix(cb.Data, "bank:spread:"))
		if err != nil || cb.Message == nil {
			_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
			return
		}
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Пересчитываю…")
		// Detach the picker so a second tap can't spread twice.
		_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, nil)
		s.spreadBank(ctx, cb.Message.Chat.ID, cb.Message.MessageID, cb.From.ID, n)
	case cb.Data == "bank":
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		if cb.Message != nil {
			s.cmdBank(ctx, cb.Message.Chat.ID, cb.Message.MessageID, cb.From.ID)
		}
	case cb.Data == "recipe:bought":
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Смотрю, что ты купил…")
		if cb.Message == nil {
			return
		}
		s.recipes.Clear(cb.From.ID)
		_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, nil)
		bought := s.recentPurchaseNames(ctx, cb.From.ID)
		if len(bought) == 0 {
			s.replyHTML(ctx, cb.Message.Chat.ID, cb.Message.MessageID, "В чеках за неделю ничего съедобного не нашёл — напиши, что есть дома.")
			return
		}
		go s.runRecipe(ctx, cb.Message.Chat.ID, cb.Message.MessageID, cb.From.ID, strings.Join(bought, ", "))
	case strings.HasPrefix(cb.Data, "receipt:del:"):
		s.handleReceiptDelete(ctx, cb)
	case strings.HasPrefix(cb.Data, "water:"):
		s.handleWaterCallback(ctx, cb)
	case strings.HasPrefix(cb.Data, "carry:"):
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Разношу…")
		n, err := strconv.Atoi(strings.TrimPrefix(cb.Data, "carry:"))
		if err != nil || n <= 0 {
			return
		}
		if cb.Message != nil {
			// Detach the buttons so a second tap can't double-carry.
			_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, nil)
			s.doCarryover(ctx, cb.Message.Chat.ID, cb.Message.MessageID, cb.From.ID, n)
		}
	case strings.HasPrefix(cb.Data, "edit:"):
		mealID, err := strconv.ParseInt(strings.TrimPrefix(cb.Data, "edit:"), 10, 64)
		if err != nil || mealID <= 0 || cb.Message == nil {
			_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
			return
		}
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Жду правку")
		s.edits.Set(cb.From.ID, cb.Message.Chat.ID, mealID)
		s.replyHTML(ctx, cb.Message.Chat.ID, cb.Message.MessageID,
			fmt.Sprintf("✏️ Редактирую запись <code>#%d</code>. Напиши, что поправить, или пришли фото. <code>/cancel</code> — отменить.", mealID))
	default:
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
	}
}

// --- photo / text (new meal flow) ---

func (s *Service) handlePhoto(ctx context.Context, msg *Message) {
	fileID, mimeHint := photoFileID(msg)
	if fileID == "" {
		return
	}
	dlCtx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	bytes, mime, err := s.tg.DownloadFile(dlCtx, fileID)
	if err != nil {
		s.logger.Warn("download photo failed", "user", msg.From.ID, "err", err)
		s.replyPlain(ctx, msg.Chat.ID, msg.MessageID, "⚠ Не смог скачать фото: "+err.Error())
		return
	}
	if mimeHint != "" {
		mime = mimeHint
	}
	// Whether this photo OPENS the window has to be read before we add it.
	opensWindow := !s.windows.HasOpen(msg.From.ID)
	s.windows.OnPhoto(ctx, msg, bytes, mime)

	// A receipt should file itself: if the first photo of this window looks
	// like paper, confirm it with the vision model in the background and, on
	// a yes, close the window ourselves — the user sends the receipt and gets
	// it recorded without pressing anything.
	if opensWindow {
		if ok, st := looksLikeReceiptImage(bytes); ok {
			s.logger.Info("photo looks like a receipt, probing", "user", msg.From.ID, "stats", st.String())
			go s.autoFlushIfReceipt(ctx, msg.From.ID, msg.MessageID, domain.ImageBlob{MimeType: mime, Data: bytes})
		}
	}
}

// receiptProbeTimeout bounds the background yes/no vision call. It is not on
// the user's critical path: if it times out, the window simply stays open.
const receiptProbeTimeout = 90 * time.Second

// autoFlushIfReceipt confirms a receipt with the vision model and closes the
// photo window on its own. Everything here is best-effort — on any doubt we
// leave the window alone and the user's «Готово» does the usual thing.
func (s *Service) autoFlushIfReceipt(ctx context.Context, userID, openMsgID int64, img domain.ImageBlob) {
	cctx, cancel := context.WithTimeout(ctx, receiptProbeTimeout)
	defer cancel()

	isReceipt, err := s.agent.IsReceiptPhoto(cctx, img)
	if err != nil {
		s.logger.Warn("receipt probe failed, leaving the window to the user", "user", userID, "err", err)
		return
	}
	if !isReceipt {
		s.logger.Debug("receipt probe says no", "user", userID)
		return
	}
	// Only the window this photo opened may be closed from here: the user
	// could have finished it and started a meal in the meantime.
	if !s.windows.FlushIfOpenedBy(userID, openMsgID, "receipt:auto") {
		s.logger.Info("receipt confirmed but its window is gone — user already closed it", "user", userID)
		return
	}
	s.logger.Info("RECEIPT AUTO-DETECTED — closed the photo window without the user", "user", userID)
}

// photoFileID returns the image to download for this turn: the largest
// compressed photo, an image attached as a file, or — when the message is a
// REPLY and carries no image of its own — the image on the message being
// replied to. The second return is the sender-declared mime type (empty when
// the one derived from the download path is fine).
//
// The reply case is how people actually talk: they answer an old photo with
// «это на 3 дня» and mean that photo. Without it the attachment is invisible
// and the bot answers with its generic "send me a photo" line.
func photoFileID(msg *Message) (string, string) {
	if id, mime := ownPhoto(msg); id != "" {
		return id, mime
	}
	if msg.ReplyToMessage != nil {
		return ownPhoto(msg.ReplyToMessage)
	}
	return "", ""
}

// ownPhoto looks only at what is attached to this very message.
func ownPhoto(msg *Message) (string, string) {
	if msg == nil {
		return "", ""
	}
	if largest := LargestPhoto(msg.Photo); largest.FileID != "" {
		return largest.FileID, ""
	}
	if msg.Document.IsImage() {
		return msg.Document.FileID, strings.ToLower(msg.Document.MimeType)
	}
	return "", ""
}

// pdfOf returns the PDF this turn is about — attached here, or to the
// message being replied to («разбери ещё раз» on an old receipt).
func pdfOf(msg *Message) *Document {
	if msg.Document.IsPDF() {
		return msg.Document
	}
	if msg.ReplyToMessage != nil && msg.ReplyToMessage.Document.IsPDF() {
		return msg.ReplyToMessage.Document
	}
	return nil
}

func (s *Service) handleText(ctx context.Context, msg *Message) {
	text := strings.TrimSpace(msg.Text)
	if text == "" {
		return
	}
	if s.windows.OnTextDuringWindow(msg.From.ID, text) {
		return
	}
	s.jobs <- mealRequest{
		UserID:       msg.From.ID,
		ChatID:       msg.Chat.ID,
		Caption:      text,
		LastMsgID:    msg.MessageID,
		Reason:       "text",
		ReplyContext: s.replyContext(msg),
	}
}

// draftAmends reports whether next is prev with changes — every component
// of the old draft still present — as opposed to a different meal that
// happens to replace it. Names are compared loosely: an amendment may well
// rename "Шницель" to "Шницель в панировке (половина)".
func draftAmends(prev, next domain.MealEntry) bool {
	if len(prev.Items) == 0 {
		return true
	}
	names := make([]string, 0, len(next.Items))
	for _, it := range next.Items {
		names = append(names, strings.ToLower(it.Name))
	}
	for _, it := range prev.Items {
		key := strings.ToLower(strings.TrimSpace(it.Name))
		if i := strings.Index(key, " ("); i > 0 {
			key = key[:i] // "шницель в панировке (половина)" → "шницель в панировке"
		}
		found := false
		for _, n := range names {
			if strings.Contains(n, key) || strings.Contains(key, n) {
				found = true
				break
			}
		}
		if !found {
			return false
		}
	}
	return true
}

// replyContext is what the user replied to, for replies nothing else claimed.
// Without it "а если 5 км?" under a bank message, or "тоже половину" under
// a draft, reaches the model with no referent at all. The draft card itself
// is skipped: the draft is handed over in full, which is better than its
// rendered text.
func (s *Service) replyContext(msg *Message) string {
	r := msg.ReplyToMessage
	if r == nil || r.From == nil || !r.From.IsBot {
		return ""
	}
	if _, _, _, draftMsg, ok := s.pending.PeekWithMessage(msg.From.ID); ok && draftMsg == r.MessageID {
		return ""
	}
	if t := strings.TrimSpace(r.Text); t != "" {
		return t
	}
	return strings.TrimSpace(r.Caption)
}

// --- edit-reply flow ---

// handleEditReply turns a "user replied to a known bot message" event into a
// single-turn edit request. mealIDs is the set of meals the user could
// possibly mean — one for a direct meal reply / button, many for a reply on
// a /today-like summary. We download any attached photo here so the worker
// just gets bytes + meal_ids and goes straight to the agent.
func (s *Service) handleEditReply(ctx context.Context, msg *Message, mealIDs []int64) {
	req := mealRequest{
		UserID:      msg.From.ID,
		ChatID:      msg.Chat.ID,
		Caption:     strings.TrimSpace(msg.Text + " " + msg.Caption),
		LastMsgID:   msg.MessageID,
		EditMealIDs: mealIDs,
		Reason:      "edit:reply",
	}
	if fileID, mimeHint := photoFileID(msg); fileID != "" {
		dlCtx, cancel := context.WithTimeout(ctx, 30*time.Second)
		data, mime, err := s.tg.DownloadFile(dlCtx, fileID)
		cancel()
		if err != nil {
			s.logger.Warn("edit: download photo failed", "user", msg.From.ID, "err", err)
		} else {
			if mimeHint != "" {
				mime = mimeHint
			}
			req.Photos = []domain.ImageBlob{{MimeType: mime, Data: data}}
		}
	}
	select {
	case s.jobs <- req:
	default:
		s.logger.Warn("worker queue full, dropping edit request", "user", msg.From.ID)
	}
}

// --- worker ---

func (s *Service) worker(ctx context.Context) {
	for {
		select {
		case <-ctx.Done():
			return
		case job := <-s.jobs:
			s.process(ctx, job)
		}
	}
}

// toolStatus maps an agent tool name to a user-facing "thinking" line shown
// in the streaming draft bubble.
// sendThinking posts the initial "🤔 Думаю…" placeholder (reply to the user's
// message) that we then edit live with progress and finally morph into the
// answer. Returns 0 if it couldn't be sent (we then fall back to fresh sends).
func (s *Service) sendThinking(ctx context.Context, chatID, replyTo int64) int64 {
	// The returned value is a DRAFT id (not a message id): the live status is
	// a native ephemeral draft bubble (sendRichMessageDraft), and the final
	// answer is always sent as a fresh message, which also dismisses it.
	draftID := replyTo
	if draftID == 0 {
		draftID = time.Now().Unix() & 0x7fffffff // non-zero, fits Telegram's Integer
	}
	if err := s.tg.SendRichDraft(ctx, chatID, draftID, "🤔 Думаю…", false); err != nil {
		s.logger.Debug("send thinking draft failed", "err", err)
		_ = s.tg.SendChatAction(ctx, chatID, "typing")
		return 0
	}
	return draftID
}

// makeProgress returns a progress callback that edits the placeholder message
// with the current tool's status. We use the native draft API where possible
// is moot — the public Bot API server rejects sendMessageDraft for plain DM
// bots, so we stream via editMessageText (same approach OpenClaw uses). The
// 429-on-too-many-edits case is handled by the client's retry-after backoff;
// we still dedup identical statuses to keep edits sparse.

// finalize turns the placeholder into the final content (edit in place), or
// sends a fresh reply if we have no placeholder. Returns the message id that
// now holds the content (used for meal↔message registration).
func (s *Service) finalize(ctx context.Context, chatID, replyTo, draftID int64, html string, markup *telegram.InlineKeyboardMarkup) int64 {
	// Stop the heartbeat FIRST so no status draft lands after the answer.
	stopHeartbeat(draftID)
	// Always a fresh rich message: rich content can't be edited into an
	// existing message, and sending a message dismisses the status draft.
	opt := telegram.SendMessageOptions{ReplyToMessageID: replyTo}
	if markup != nil {
		opt.ReplyMarkup = markup
	}
	id, err := s.tg.SendRichHTML(ctx, chatID, html, opt)
	if err != nil {
		s.logger.Warn("finalize send failed", "err", err)
	}
	return id
}

func (s *Service) process(ctx context.Context, job mealRequest) {
	cctx, cancel := context.WithTimeout(ctx, agentTimeout)
	defer cancel()

	// A new turn supersedes any still-open clarifying question.
	s.questions.Clear(job.UserID)

	turnStart := time.Now()
	s.logger.Info("turn start",
		"user", job.UserID,
		"n_photos", len(job.Photos),
		"edit_meals", len(job.EditMealIDs),
		"reason", job.Reason)
	defer func() {
		s.logger.Info("turn done", "user", job.UserID, "latency_ms", time.Since(turnStart).Milliseconds())
	}()

	_ = s.tg.SendChatAction(cctx, job.ChatID, "typing")
	// Live "thinking" placeholder: a real message we edit with per-tool
	// status and finally morph into the answer. (Native sendMessageDraft is
	// rejected by the public Bot API server for plain DM bots.)
	thinkingID := s.sendThinking(cctx, job.ChatID, job.LastMsgID)
	// Heartbeat keeps the ephemeral status bubble alive (Telegram drops it
	// ~30 s after the last update) and shows elapsed time on long calls.
	status := s.newStatusDraft(cctx, job.ChatID, thinkingID)
	defer status.stop()

	// 1) Upload any new photos to MinIO so they survive past this turn.
	//    Keys are content-addressed so re-uploads are idempotent.
	//    Storage is OPTIONAL: if it fails, the turn goes on with the photo
	//    bytes we already hold — the meal just won't be re-editable by photo
	//    later — and the user is told so (admins get the outage alert from
	//    the storage watcher).
	var newKeys []string
	storageWarn := ""
	for _, ph := range job.Photos {
		key, err := s.objects.PutPhoto(cctx, job.UserID, ph.Data, ph.MimeType)
		if err != nil {
			s.logger.Error("PHOTO NOT PERSISTED — storage unavailable, continuing without it", "user", job.UserID, "err", err)
			storageWarn = "\n\n⚠ <b>Хранилище фото недоступно</b> — фото к этой записи не сохранены; поправить её по фото позже не выйдет (текстом — можно)."
			continue
		}
		newKeys = append(newKeys, key)
	}

	// 2) Edit-mode prep.
	//    Single-meal edit (1 id): pre-load the meal + download its existing
	//      photos from MinIO so the agent can re-analyze any of them in this
	//      turn. Pass the FULL canonical photo set (existing+new) as ImageKeys.
	//    Multi-meal edit (N ids, e.g. summary reply): just load the meal
	//      snapshots; we DON'T pre-download every meal's photos (would be
	//      heavy and most edits are text-only). Agent picks which meal to
	//      update; the tool handler merges the chosen meal's existing keys
	//      with this turn's newly-uploaded keys.
	var editing []*domain.MealEntry
	images := append([]domain.ImageBlob(nil), job.Photos...)
	allKeys := append([]string(nil), newKeys...)
	switch len(job.EditMealIDs) {
	case 0:
		// new-meal mode, nothing to do
	case 1:
		meal, err := s.store.GetMeal(cctx, job.EditMealIDs[0], job.UserID)
		if err != nil {
			s.logger.Warn("edit: load meal failed", "meal", job.EditMealIDs[0], "err", err)
			s.finalize(cctx, job.ChatID, job.LastMsgID, thinkingID, "⚠ Не нашёл этот приём в базе.", nil)
			return
		}
		editing = []*domain.MealEntry{&meal}
		for _, k := range meal.ImageKeys {
			if containsString(allKeys, k) {
				continue
			}
			data, mime, err := s.objects.Get(cctx, k)
			if err != nil {
				s.logger.Error("EDIT WITHOUT OLD PHOTOS — storage unavailable", "key", k, "err", err)
				storageWarn = "\n\n⚠ <b>Хранилище фото недоступно</b> — старые фото этого приёма не поднял, правлю по тексту."
				continue
			}
			images = append(images, domain.ImageBlob{MimeType: mime, Data: data})
			allKeys = append(allKeys, k)
		}
	default:
		for _, id := range job.EditMealIDs {
			meal, err := s.store.GetMeal(cctx, id, job.UserID)
			if err != nil {
				s.logger.Warn("edit: load meal in summary failed", "meal", id, "err", err)
				continue
			}
			mealCopy := meal
			editing = append(editing, &mealCopy)
		}
		if len(editing) == 0 {
			s.finalize(cctx, job.ChatID, job.LastMsgID, thinkingID, "⚠ Не смог поднять блюда из этой сводки.", nil)
			return
		}
	}

	// 3) Run the agent. Continue an existing ADK session only in NEW-meal
	//    mode — edit turns are self-contained (meal snapshot in user prompt).
	// Continue the ADK session only for TEXT follow-ups in NEW-meal mode
	// (answers to a pending question, refinements). A turn WITH photos is a
	// new meal: start fresh, otherwise a stale question/plate from an earlier
	// meal bleeds into this one (a herring pack once became "cod with mashed
	// potatoes" that way).
	sessionID := ""
	if len(job.EditMealIDs) == 0 {
		if len(job.Photos) == 0 {
			sessionID = s.sessions.Get(job.UserID)
		} else {
			s.sessions.Clear(job.UserID)
		}
	}
	// Anchor "now" in the user's tz so the agent has an unambiguous default
	// for eaten_at — without this it likes to invent dates from its prior.
	nowLocal, tzName := s.userLocalNow(cctx, job.UserID)

	// A text turn while a draft is on screen is almost always about that
	// draft. Photos start a new meal (see the session handling above), and
	// edit turns work on saved entries, so neither gets it.
	var draft *domain.MealEntry
	var draftSplit int
	if len(job.EditMealIDs) == 0 && len(job.Photos) == 0 && job.ReceiptText == "" {
		if m, _, split, ok := s.pending.Peek(job.UserID); ok {
			draft, draftSplit = &m, split
			s.logger.Info("turn carries the unsaved draft", "user", job.UserID,
				"draft", m.Description, "items", len(m.Items))
		}
	}

	result, err := s.agent.Process(cctx, agent.ProcessInput{
		UserID:          job.UserID,
		ContinueSession: sessionID,
		Caption:         job.Caption,
		Images:          images,
		ImageKeys:       allKeys,
		Editing:         editing,
		Now:             nowLocal,
		Timezone:        tzName,
		ReceiptText:     job.ReceiptText,
		Draft:           draft,
		DraftSplitDays:  draftSplit,
		ReplyContext:    job.ReplyContext,
		Progress:        status.set,
	})
	if err != nil {
		s.logger.Warn("agent process failed", "user", job.UserID, "err", err)
		s.retries.Set(job.UserID, job)
		s.finalize(cctx, job.ChatID, job.LastMsgID, thinkingID,
			telegram.EscapeHTML("⚠ Ошибка обработки: "+err.Error()), retryKeyboard())
		return
	}

	// 4) Session tracking for clarification follow-ups (NEW-meal flow only —
	//    edit replies use the reply-to-bot-message anchor instead).
	if len(job.EditMealIDs) == 0 {
		if result.Finalized || result.Receipt != nil {
			s.sessions.Clear(job.UserID)
		} else {
			s.sessions.Set(job.UserID, result.SessionID)
		}
	}

	// 5) Send the reply. If a meal was saved/updated, attach an inline
	//    "✏️ Изменить" button (callback wires through to edit mode). Other
	//    bot messages refresh the persistent reply-keyboard instead — a
	//    single message can't carry both kinds of markup, but the
	//    reply-keyboard persists on the user's chat from earlier messages.
	// A store receipt is already in the DB by the time we get here (it is
	// reference data, not a diary entry). Draw its card first: the same turn
	// may ALSO carry a meal — "вот чек и вот что я из этого съел" — and both
	// deserve their own message with their own buttons.
	if result.Receipt != nil {
		cardID := s.finalize(cctx, job.ChatID, job.LastMsgID, thinkingID,
			formatReceiptHTML(*result.Receipt)+storageWarn, receiptKeyboard(result.Receipt.ID))
		s.registerReceiptMessage(cctx, job.ChatID, cardID, result.Receipt.ID, job.UserID)
		storageWarn = "" // shown once
		// Enrich right away, in the background: the card is already on the
		// user's screen and nutrition lookups must not hold the turn open.
		// ctx (not cctx) — the turn's context dies with this function.
		go s.enrichReceiptAsync(ctx, job.ChatID, cardID, job.UserID, result.Receipt.ID)
		// The receipt is settled; don't let it bleed into the next meal turn.
		s.sessions.Clear(job.UserID)
		if result.Proposed == nil && result.Question == nil {
			return
		}
	}

	// Clarifying question via ask_user: render the QUESTION FROM THE TOOL ARGS
	// with one button per answer — never the model's free text, which tends to
	// carry its inner monologue. A tap continues this same session.
	// Only a question (no draft): render it with answer buttons.
	if result.Question != nil && result.Proposed == nil {
		s.questions.Set(job.UserID, result.Question.Options)
		s.finalize(cctx, job.ChatID, job.LastMsgID, thinkingID,
			"❓ "+telegram.EscapeHTML(result.Question.Text)+"\n<i>Нажми вариант или напиши ответ текстом.</i>"+storageWarn,
			questionKeyboard(result.Question.Options))
		return
	}

	// Special path: agent built a NEW-meal proposal. Stash it and render
	// the breakdown with Save/Cancel buttons — nothing hits the DB until
	// the user confirms. THE DRAFT ALWAYS WINS: if the model also called
	// ask_user in the same turn (it happens despite the prompt), the draft
	// must not be dropped — the model remembers a successful propose call and
	// will later tell the user to "press ✅" on a card that never existed.
	// The question's options become 🔧 refine buttons instead.
	if result.Proposed != nil {
		refs := result.Refinements
		html := formatProposalHTML(*result.Proposed, result.SplitDays)
		if result.Question != nil {
			if len(refs) == 0 {
				refs = result.Question.Options
			}
			html += "\n<p>❓ " + telegram.EscapeHTML(result.Question.Text) + " <i>(варианты — кнопками ниже)</i></p>"
		}
		// There is one live draft per user, so a new proposal REPLACES the
		// previous one. Two things must follow from that: the old card's
		// buttons have to go (left alone, its «✅ Сохранить» would save the
		// NEW draft), and if the new draft is not simply the old one amended,
		// the user must be told the old one is gone rather than lose it
		// without a word.
		if old, _, _, oldMsg, had := s.pending.PeekWithMessage(job.UserID); had {
			if oldMsg != 0 {
				_ = s.tg.EditMessageReplyMarkup(cctx, job.ChatID, oldMsg, nil)
			}
			if !draftAmends(old, *result.Proposed) {
				html += "<p>↩ <i>Несохранённый черновик «" + telegram.EscapeHTML(old.Description) +
					"» заменён этим — если он нужен, опиши его заново.</i></p>"
				s.logger.Info("pending draft replaced by a different one", "user", job.UserID,
					"old", old.Description, "new", result.Proposed.Description)
			}
		}
		s.pending.Set(job.UserID, *result.Proposed, refs, result.SplitDays)
		pid := s.finalize(cctx, job.ChatID, job.LastMsgID, thinkingID, html+storageWarn, proposalKeyboard(refs, result.SplitDays))
		s.pending.SetMessageID(job.UserID, pid)
		return
	}

	response := result.Response + storageWarn
	// If the agent updated/deleted a meal but didn't produce a final-text
	// reply (e.g. tool-call budget exhausted right after the call), build
	// a deterministic ack from the saved row + today summary so the user
	// always sees a confirmation instead of silence.
	if result.MealID > 0 && result.Finalized && strings.TrimSpace(response) == "" {
		if synth := s.synthAck(cctx, result.MealID, job.UserID); synth != "" {
			response = synth
		}
	}

	// Three outcomes, three keyboards:
	//   - updated/deleted successfully → "✏️ Изменить" inline
	//   - no save and empty text     → "🔁 Повторить" inline + stash for replay
	//   - no save but agent did talk → persistent reply-keyboard
	isFail := strings.TrimSpace(response) == "" && !(result.MealID > 0 && result.Finalized)
	var markup *telegram.InlineKeyboardMarkup
	switch {
	case isFail:
		response = "⚠ Не получил ответа от модели — попробуй ещё раз."
		s.retries.Set(job.UserID, job)
		markup = retryKeyboard()
	case result.MealID > 0 && result.Finalized:
		response += "\n\n<i>💬 Reply или жми «✏️ Изменить», чтобы поправить.</i>"
		markup = mealActionsKeyboard(result.MealID)
	default:
		// Clarifying question / plain text. editMessageText can't carry a
		// reply-keyboard, but it persists from earlier messages — fine.
		markup = nil
	}
	botMsgID := s.finalize(cctx, job.ChatID, job.LastMsgID, thinkingID, response, markup)

	// 6) If a meal was saved/updated, register the bot reply ↔ meal_id link
	//    so the user can edit later by replying to this message, and append
	//    the turn to the meal's audit thread.
	if result.MealID > 0 && botMsgID > 0 {
		if err := s.store.RegisterBotMessage(cctx, job.ChatID, botMsgID, result.MealID, job.UserID); err != nil {
			s.logger.Warn("register bot message failed", "err", err)
		}
		_ = s.store.AppendThreadTurn(cctx, result.MealID, "user", job.Caption, newKeys)
		_ = s.store.AppendThreadTurn(cctx, result.MealID, "assistant", result.Response, nil)
	}
}

// userLocalNow returns time.Now() converted into the user's stored timezone
// (defaults to Europe/Moscow when missing or invalid). The agent uses this
// to anchor eaten_at instead of guessing dates from training data.
func (s *Service) userLocalNow(ctx context.Context, userID int64) (time.Time, string) {
	tz := "Europe/Moscow"
	if u, err := s.store.GetUser(ctx, userID); err == nil && u.Timezone != "" {
		tz = u.Timezone
	}
	loc, err := time.LoadLocation(tz)
	if err != nil {
		loc = time.UTC
		tz = "UTC"
	}
	return time.Now().In(loc), tz
}

// handleProposalConfirm — кнопка «✅ Сохранить» под черновиком: достаём
// предложение из pendingRegistry, пишем в БД, регаем bot↔meal маппинг и
// отвечаем юзеру стандартным «✅ Записал».
func (s *Service) handleProposalConfirm(ctx context.Context, cb *CallbackQuery) {
	if cb.Message == nil {
		return
	}
	s.confirmPendingProposal(ctx, cb.Message.Chat.ID, cb.Message.MessageID, cb.From.ID)
}

// confirmPendingProposal persists the user's live draft. Shared by the inline
// «✅ Сохранить» button, the reply-keyboard «✅ Готово» and /done, so every
// "yes" does the same thing.
func (s *Service) confirmPendingProposal(ctx context.Context, chatID, replyTo, userID int64) {
	meal, splitDays, propMsgID, ok := s.pending.Pop(userID)
	if !ok {
		s.replyHTML(ctx, chatID, replyTo, "Черновик уже не активен (или просрочен).")
		return
	}
	// Снять кнопки у сообщения-черновика, чтоб не путать.
	if propMsgID != 0 {
		_ = s.tg.EditMessageReplyMarkup(ctx, chatID, propMsgID, nil)
	}
	// The meal is settled — drop its agent session so the next meal starts clean.
	s.sessions.Clear(userID)

	// Food bought for several days → N even daily portions instead of one entry.
	if splitDays > 1 {
		s.saveSplitMeal(ctx, chatID, replyTo, userID, meal, splitDays)
		return
	}

	id, err := s.store.InsertMeal(ctx, meal)
	if err != nil {
		s.logger.Warn("confirm: insert meal failed", "user", userID, "err", err)
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("⚠ Не смог сохранить: "+err.Error()))
		return
	}
	ack := s.synthAck(ctx, id, userID)
	if ack == "" {
		ack = "✅ Записал."
	}
	// Drinks/soups hydrate (BHI ≈ water): log the meal's water contribution,
	// linked to the meal so it is removed together with it.
	if meal.WaterML > 0 {
		if _, werr := s.store.AddWaterAt(ctx, userID, meal.WaterML, meal.EatenAt, id); werr != nil {
			s.logger.Warn("confirm: add water failed", "meal", id, "err", werr)
		} else if total, _, err := s.store.WaterForDay(ctx, userID, 0); err == nil {
			goal := 2000
			if u, err := s.store.GetUser(ctx, userID); err == nil {
				goal = profile.WaterGoalML(u.Profile.WeightKG)
			}
			ack += fmt.Sprintf("\n💧 +%s к воде · сегодня %s / %s", fmtWater(meal.WaterML), fmtWater(total), fmtWater(goal))
		}
	}
	ack += "\n\n<i>💬 Reply или жми «✏️ Изменить», чтобы поправить.</i>"
	botMsgID, err := s.tg.SendHTML(ctx, chatID, ack, telegram.SendMessageOptions{
		ReplyToMessageID: replyTo,
		ReplyMarkup:      mealActionsKeyboard(id),
	})
	if err != nil {
		s.logger.Warn("confirm: send ack failed", "err", err)
		return
	}
	if botMsgID > 0 {
		if err := s.store.RegisterBotMessage(ctx, chatID, botMsgID, id, userID); err != nil {
			s.logger.Warn("confirm: register bot message failed", "err", err)
		}
		_ = s.store.AppendThreadTurn(ctx, id, "user", "(подтверждение через кнопку)", nil)
		_ = s.store.AppendThreadTurn(ctx, id, "assistant", ack, nil)
	}
}

// handleRefine — тап по «🔧 уточнению» под черновиком. Берём текст поправки,
// снимаем кнопки у старого черновика и переотправляем запрос агенту в той же
// сессии (фото уже проанализированы ранее) — он пересчитает и пришлёт новый
// черновик.
func (s *Service) handleRefine(ctx context.Context, cb *CallbackQuery) {
	if cb.Message == nil {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		return
	}
	idx, err := strconv.Atoi(strings.TrimPrefix(cb.Data, "refine:"))
	if err != nil {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		return
	}
	refinement, ok := s.pending.PeekRefinement(cb.From.ID, idx)
	if !ok {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Черновик устарел")
		s.replyHTML(ctx, cb.Message.Chat.ID, cb.Message.MessageID, "Черновик уже не активен — опиши заново.")
		return
	}
	_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Пересчитываю…")
	// Detach buttons from the old proposal so it isn't acted on twice.
	_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, nil)

	caption := "Уточнение от пользователя: «" + refinement + "». Пересчитай этот же приём пищи с учётом поправки и снова вызови propose_meal_entry. Фото уже проанализировано ранее в этом диалоге — НЕ вызывай analyze_images заново."
	select {
	case s.jobs <- mealRequest{
		UserID:    cb.From.ID,
		ChatID:    cb.Message.Chat.ID,
		Caption:   caption,
		LastMsgID: cb.Message.MessageID,
		Reason:    "refine",
	}:
	default:
		s.logger.Warn("refine queue full", "user", cb.From.ID)
	}
}

// handleProposalCancel — кнопка «❌ Отмена»: дискардим черновик.
func (s *Service) handleProposalCancel(ctx context.Context, cb *CallbackQuery) {
	if cb.Message == nil {
		return
	}
	s.pending.Discard(cb.From.ID)
	s.sessions.Clear(cb.From.ID) // cancelled meal → forget its context too
	_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, nil)
	s.replyHTML(ctx, cb.Message.Chat.ID, cb.Message.MessageID, "❌ Черновик отменён, в дневник ничего не пошло.")
}

// synthAck builds a deterministic "✅ Записал: …" reply directly from the DB
// for the case where the agent saved a meal but ran out of tool-call budget
// before writing the final-text reply itself. The shape mirrors what the
// agent would have produced.
func (s *Service) synthAck(ctx context.Context, mealID, userID int64) string {
	meal, err := s.store.GetMeal(ctx, mealID, userID)
	if err != nil {
		s.logger.Warn("synthAck: get meal failed", "meal", mealID, "err", err)
		return ""
	}
	day, err := s.store.TodaySummary(ctx, userID)
	if err != nil {
		s.logger.Warn("synthAck: today summary failed", "user", userID, "err", err)
	}
	user, _ := s.store.GetUser(ctx, userID)

	var b strings.Builder
	fmt.Fprintf(&b, "✅ Записал: <b>%s</b> ~%.0f ккал\nБ/Ж/У: %.0f / %.0f / %.0f г · клетчатка %.0f г",
		telegram.EscapeHTML(meal.Description),
		meal.TotalKcal, meal.TotalProteinG, meal.TotalFatG, meal.TotalCarbsG, meal.TotalFiberG)
	if day.Entries > 0 {
		if user.Targets.IsSet() {
			target := user.Targets.Kcal
			adj, _ := s.store.KcalAdjustmentForDay(ctx, userID, 0)
			target += adj
			light := lightCap(day.TotalKcal, float64(target), 0.10)
			if adj != 0 {
				fmt.Fprintf(&b, "\n\n%sСегодня: <b>%.0f / %d ккал</b> (осталось %.0f, с учётом переноса %+d)",
					light, day.TotalKcal, target, float64(target)-day.TotalKcal, adj)
			} else {
				fmt.Fprintf(&b, "\n\n%sСегодня: <b>%.0f / %d ккал</b> (осталось %.0f)",
					light, day.TotalKcal, target, float64(target)-day.TotalKcal)
			}
		} else {
			fmt.Fprintf(&b, "\n\nСегодня: <b>%.0f ккал</b> (цели не заданы — /profile)", day.TotalKcal)
		}
	}
	return b.String()
}

// --- access control ---

// canUse reports whether the user may interact with the bot (admin or
// DB-approved). Used for callback gating where we don't have a full message.
func (s *Service) canUse(ctx context.Context, userID int64) bool {
	if s.isAdmin(userID) {
		return true
	}
	u, err := s.store.GetUser(ctx, userID)
	if err != nil {
		return false
	}
	return u.Access == domain.AccessApproved
}

// gateAccess enforces the approve-on-first-contact policy. Returns true if the
// message should be processed further.
func (s *Service) gateAccess(ctx context.Context, msg *Message) bool {
	from := msg.From

	// Admins always pass; keep their row consistent (approved).
	if s.isAdmin(from.ID) {
		if err := s.store.EnsureUserApproved(ctx, domain.User{
			TGUserID: from.ID, Username: from.Username, FirstName: from.FirstName,
		}); err != nil {
			s.logger.Warn("ensure admin failed", "user", from.ID, "err", err)
		}
		return true
	}

	isNew, access, err := s.store.EnsureUser(ctx, domain.User{
		TGUserID: from.ID, Username: from.Username, FirstName: from.FirstName,
	})
	if err != nil {
		s.logger.Warn("ensure user failed", "user", from.ID, "err", err)
		return false
	}

	switch access {
	case domain.AccessApproved:
		return true
	case domain.AccessBlocked:
		// Tell them once-ish; cheap and avoids confusion.
		_, _ = s.tg.SendPlain(ctx, msg.Chat.ID, "Доступ к боту закрыт администратором.",
			telegram.SendMessageOptions{ReplyToMessageID: msg.MessageID})
		return false
	default: // pending
		if isNew {
			s.notifyAdminsAccessRequest(ctx, from)
			_, _ = s.tg.SendPlain(ctx, msg.Chat.ID,
				"Привет! Это приватный бот для учёта калорий. Заявка на доступ отправлена администратору — подожди подтверждения 🙌",
				telegram.SendMessageOptions{ReplyToMessageID: msg.MessageID})
			s.logger.Info("new access request", "user", from.ID, "username", from.Username)
		} else {
			_, _ = s.tg.SendPlain(ctx, msg.Chat.ID, "Заявка ещё на рассмотрении у администратора ⏳",
				telegram.SendMessageOptions{ReplyToMessageID: msg.MessageID})
		}
		return false
	}
}

// notifyAdminsAccessRequest DMs every admin with an approve/reject prompt.
// In DMs chat_id == user_id, so we send to the admin's own id.
// NotifyAdmins sends an HTML message to every seed admin. Used for loud
// operational alerts (storage outage/recovery) — failures are logged, never
// fatal.
func (s *Service) NotifyAdmins(ctx context.Context, html string) {
	if len(s.adminIDs) == 0 {
		s.logger.Warn("NotifyAdmins: no admins configured; alert only in logs", "text", html)
		return
	}
	for _, adminID := range s.adminIDs {
		if _, err := s.tg.SendHTML(ctx, adminID, html, telegram.SendMessageOptions{}); err != nil {
			s.logger.Warn("notify admin failed", "admin", adminID, "err", err)
		}
	}
}

func (s *Service) notifyAdminsAccessRequest(ctx context.Context, from *User) {
	uname := from.Username
	if uname == "" {
		uname = "(без username)"
	} else {
		uname = "@" + uname
	}
	text := fmt.Sprintf("🔔 <b>Запрос доступа</b>\n%s %s\nid: <code>%d</code>",
		telegram.EscapeHTML(from.FirstName), telegram.EscapeHTML(uname), from.ID)
	kb := &telegram.InlineKeyboardMarkup{
		InlineKeyboard: [][]telegram.InlineKeyboardButton{
			{
				{Text: "✅ Одобрить", CallbackData: fmt.Sprintf("access:approve:%d", from.ID)},
				{Text: "❌ Отклонить", CallbackData: fmt.Sprintf("access:reject:%d", from.ID)},
			},
		},
	}
	for _, adminID := range s.adminIDs {
		if _, err := s.tg.SendHTML(ctx, adminID, text, telegram.SendMessageOptions{ReplyMarkup: kb}); err != nil {
			s.logger.Warn("notify admin failed", "admin", adminID, "err", err)
		}
	}
}

// handleAccessCallback processes an admin's approve/reject tap.
func (s *Service) handleAccessCallback(ctx context.Context, cb *CallbackQuery) {
	parts := strings.SplitN(cb.Data, ":", 3) // access : approve|reject : <id>
	if len(parts) != 3 {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		return
	}
	action := parts[1]
	targetID, err := strconv.ParseInt(parts[2], 10, 64)
	if err != nil || targetID == 0 {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Битый id")
		return
	}

	var newAccess domain.Access
	var adminToast, userMsg string
	switch action {
	case "approve":
		newAccess, adminToast = domain.AccessApproved, "Одобрено ✅"
		userMsg = "✅ Доступ открыт! Можешь пользоваться ботом — пришли фото еды или жми /start."
	case "reject":
		newAccess, adminToast = domain.AccessBlocked, "Отклонено ❌"
		userMsg = "К сожалению, администратор отклонил доступ к боту."
	default:
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		return
	}

	if err := s.store.SetAccess(ctx, targetID, newAccess); err != nil {
		s.logger.Warn("set access failed", "target", targetID, "err", err)
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Ошибка БД")
		return
	}
	_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, adminToast)

	// Strip buttons from the admin's prompt and annotate the outcome.
	if cb.Message != nil {
		_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, nil)
		_, _ = s.tg.SendPlain(ctx, cb.Message.Chat.ID,
			fmt.Sprintf("%s для id %d.", adminToast, targetID),
			telegram.SendMessageOptions{ReplyToMessageID: cb.Message.MessageID})
	}

	// An account made in the phone app (negative id) has no Telegram chat:
	// the app shows the new access on its next call.
	if targetID < 0 {
		return
	}

	// Notify the user (DM: chat_id == user_id). On approve, also push the
	// help text + keyboard so they're oriented.
	if _, err := s.tg.SendHTML(ctx, targetID, telegram.EscapeHTML(userMsg), telegram.SendMessageOptions{
		ReplyMarkup: mainReplyKeyboardFor(s.isAdmin(targetID)),
	}); err != nil {
		s.logger.Warn("notify user of access decision failed", "target", targetID, "err", err)
	}
	if newAccess == domain.AccessApproved {
		_, _ = s.tg.SendHTML(ctx, targetID, helpText(), telegram.SendMessageOptions{ReplyMarkup: mainReplyKeyboardFor(s.isAdmin(targetID))})
	}
}

// --- profile wizard helpers ---

func (s *Service) handleWizardInput(ctx context.Context, msg *Message) {
	res, _ := s.wizards.AdvanceText(msg.From.ID, msg.Text)
	s.handleWizardResult(ctx, msg.Chat.ID, msg.MessageID, msg.From.ID, res)
}

// handleTimezonePick saves the chosen IANA timezone (validated) for the user.
func (s *Service) handleTimezonePick(ctx context.Context, cb *CallbackQuery) {
	if cb.Message == nil {
		return
	}
	tz := strings.TrimPrefix(cb.Data, "profile:tz:")
	if _, err := time.LoadLocation(tz); err != nil {
		s.replyHTML(ctx, cb.Message.Chat.ID, cb.Message.MessageID, "Неизвестный часовой пояс.")
		return
	}
	if err := s.store.SetTimezone(ctx, cb.From.ID, tz); err != nil {
		s.replyHTML(ctx, cb.Message.Chat.ID, cb.Message.MessageID, telegram.EscapeHTML("Не смог сохранить: "+err.Error()))
		return
	}
	_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, nil)
	s.replyHTML(ctx, cb.Message.Chat.ID, cb.Message.MessageID,
		fmt.Sprintf("🌍 Часовой пояс: <b>%s</b>. Границы дня и «сегодня» теперь считаются по нему.", telegram.EscapeHTML(tz)))
}

// handleProfileEdit обрабатывает клик по кнопке из меню /profile
// (callback_data "profile:edit:<field>"). Для большинства полей арм-ит
// одношаговый wizard, для "all" — запускает полный мастер.
func (s *Service) handleProfileEdit(ctx context.Context, cb *CallbackQuery) {
	if cb.Message == nil {
		return
	}
	field := strings.TrimPrefix(cb.Data, "profile:edit:")
	chatID := cb.Message.Chat.ID
	replyTo := cb.Message.MessageID

	if field == "all" {
		prompt := s.wizards.Start(cb.From.ID)
		s.replyHTML(ctx, chatID, replyTo, "Запускаю мастер заново. "+telegram.EscapeHTML(prompt))
		return
	}

	user, err := s.store.GetUser(ctx, cb.From.ID)
	if err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Не могу загрузить твой профиль: "+err.Error()))
		return
	}
	prompt, ok := s.wizards.StartEdit(cb.From.ID, field, user.Profile)
	if !ok {
		s.replyHTML(ctx, chatID, replyTo, "Неизвестное поле для редактирования.")
		return
	}
	opts := telegram.SendMessageOptions{ReplyToMessageID: replyTo}
	switch field {
	case "gender":
		opts.ReplyMarkup = profileGenderKeyboard()
	case "activity":
		opts.ReplyMarkup = profileActivityKeyboard()
	case "goal":
		opts.ReplyMarkup = profileGoalKeyboard()
	default:
		opts.ReplyMarkup = mainReplyKeyboardFor(s.isAdmin(chatID))
	}
	if _, err := s.tg.SendHTML(ctx, chatID, telegram.EscapeHTML(prompt), opts); err != nil {
		s.logger.Warn("send profile-edit prompt failed", "err", err)
	}
}

// handleWizardResult — единая точка отрисовки: либо просим следующий ввод
// (с inline-кнопками или без), либо считаем и сохраняем профиль.
func (s *Service) handleWizardResult(ctx context.Context, chatID, replyTo, userID int64, res wizardAdvanceResult) {
	if res.ErrorMessage != "" {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML(res.ErrorMessage))
		return
	}
	if res.Done {
		s.finishProfileWizard(ctx, chatID, replyTo, userID, res.Inputs)
		return
	}
	opts := telegram.SendMessageOptions{ReplyToMessageID: replyTo}
	switch {
	case res.NeedGenderButtons:
		opts.ReplyMarkup = profileGenderKeyboard()
	case res.NeedActivityButtons:
		opts.ReplyMarkup = profileActivityKeyboard()
	case res.NeedGoalButtons:
		opts.ReplyMarkup = profileGoalKeyboard()
	default:
		opts.ReplyMarkup = mainReplyKeyboardFor(s.isAdmin(chatID))
	}
	if _, err := s.tg.SendHTML(ctx, chatID, telegram.EscapeHTML(res.Prompt), opts); err != nil {
		s.logger.Warn("wizard prompt failed", "err", err)
	}
}

func (s *Service) finishProfileWizard(ctx context.Context, chatID, replyTo, userID int64, p domain.Profile) {
	targets := profile.Compute(p)
	if err := s.store.SetProfile(ctx, userID, p, targets); err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Не смог сохранить профиль: "+err.Error()))
		return
	}
	html := formatProfileResult(p, targets)
	s.replyHTML(ctx, chatID, replyTo, html)
}

// --- helpers used by commands.go ---

// replyHTML sends an HTML message reply and ALWAYS re-installs the persistent
// reply keyboard, so the user gets the bottom-row buttons after their very
// first interaction (instead of having to /start first). Once the keyboard
// is on a user's chat Telegram persists it; re-sending each turn is cheap
// (~200 bytes) and immune to the user accidentally hiding it.
func (s *Service) replyHTML(ctx context.Context, chatID, replyTo int64, html string) {
	if _, err := s.tg.SendHTML(ctx, chatID, html, telegram.SendMessageOptions{
		ReplyToMessageID: replyTo,
		ReplyMarkup:      mainReplyKeyboardFor(s.isAdmin(chatID)),
	}); err != nil {
		s.logger.Warn("reply failed", "err", err)
	}
}

// replyPlain mirrors replyHTML for short ack / error messages — escapes the
// text and attaches the same persistent keyboard.
func (s *Service) replyPlain(ctx context.Context, chatID, replyTo int64, text string) {
	if _, err := s.tg.SendPlain(ctx, chatID, text, telegram.SendMessageOptions{
		ReplyToMessageID: replyTo,
		ReplyMarkup:      mainReplyKeyboardFor(s.isAdmin(chatID)),
	}); err != nil {
		s.logger.Warn("reply failed", "err", err)
	}
}

// ensureUser inserts a row if missing — every command path assumes the user
// exists (e.g. /today needs user.timezone for boundary math).
func (s *Service) ensureUser(ctx context.Context, userID int64) error {
	if userID == 0 {
		return fmt.Errorf("zero user id")
	}
	return s.store.UpsertUser(ctx, domain.User{TGUserID: userID})
}

func containsString(ss []string, t string) bool {
	for _, s := range ss {
		if s == t {
			return true
		}
	}
	return false
}

func truncate(s string, n int) string {
	if len(s) <= n {
		return s
	}
	return s[:n] + "…"
}
