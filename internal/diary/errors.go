package diary

import (
	"errors"

	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
)

// Kind tells the API layer which status an Error maps to.
type Kind int

const (
	KindInvalid       Kind = iota + 1 // INVALID_ARGUMENT
	KindTooLarge                      // INVALID_ARGUMENT, reason LIMIT
	KindNotFound                      // NOT_FOUND
	KindStale                         // FAILED_PRECONDITION, reason STALE_VERSION
	KindState                         // FAILED_PRECONDITION: not in this status
	KindLimit                         // RESOURCE_EXHAUSTED, reason LIMIT
	KindUnavailable                   // UNAVAILABLE
	KindNothingToUndo                 // FAILED_PRECONDITION, reason NOTHING_TO_UNDO
)

// Error carries a user-presentable message in both languages: Msg.In(i18n.From(ctx)) at the API.
type Error struct {
	Kind Kind
	Msg  i18n.Text
	Err  error // the cause, for logs; never shown
}

func (e *Error) Error() string {
	if e.Err != nil {
		return e.Msg.RU + ": " + e.Err.Error()
	}
	return e.Msg.RU
}

func (e *Error) Unwrap() error { return e.Err }

func fail(kind Kind, msg i18n.Text) *Error { return &Error{Kind: kind, Msg: msg} }

func failCause(kind Kind, cause error, msg i18n.Text) *Error {
	return &Error{Kind: kind, Msg: msg, Err: cause}
}

// KindOf is the kind of a diary error (0 for anything else).
func KindOf(err error) Kind {
	var e *Error
	if errors.As(err, &e) {
		return e.Kind
	}
	return 0
}

// What the app shows, in both languages (the app's language is the call's, internal/i18n). Friendly, short,
// a little self-ironic where it fits. Stored texts (status lines, a failed draft's error) are written in
// Russian, the reference, and shown in the caller's language by Localize.
var (
	msgDraftNotFound = i18n.T("Черновик не найден",
		"Draft not found")
	msgPhotoNotFound = i18n.T("Фото не найдено — загрузите его ещё раз",
		"Photo not found — upload it again")
	msgMealNotFound = i18n.T("Приём не найден — возможно, его уже удалили",
		"Meal not found — it may have been deleted already")
	msgStale = i18n.T("Черновик изменился, пока вы на него смотрели — обновите и попробуйте ещё раз",
		"The draft changed while you were looking at it — refresh and try again")
	msgBusy = i18n.T("ИИ ещё думает над этим черновиком — подождите немного",
		"The AI is still thinking about this draft — wait a moment")
	msgConfirmed = i18n.T("Этот черновик уже в дневнике",
		"This draft is already in the diary")
	msgRejected = i18n.T("Этот черновик уже отклонён",
		"This draft has already been rejected")
	msgNothingToSave = i18n.T("Пока нечего записывать — сначала ответьте на вопрос",
		"Nothing to save yet — answer the question first")
	msgReceiptNoConfirm = i18n.T("Это чек: он уже в журнале покупок, подтверждать нечего",
		"This is a receipt: it's already in the purchase log, nothing to confirm")
	msgNotFoodNoConfirm = i18n.T("Еды здесь не нашлось — записывать нечего",
		"No food was found here — nothing to save")
	msgFailedNoConfirm = i18n.T("Разбор не удался — сначала повторите его",
		"The analysis failed — retry it first")
	msgNoQuestion = i18n.T("У этого черновика нет вопроса",
		"This draft has no question")
	msgAnswerEmpty = i18n.T("Выберите вариант или напишите ответ",
		"Pick an option or type an answer")
	msgNoRefinement = i18n.T("Такого уточнения нет",
		"That option doesn't exist")
	msgEmptyText = i18n.T("Напишите, что съели, — хотя бы пару слов",
		"Write what you ate — even a couple of words")
	msgPhotoCount = i18n.T("В одном черновике — от 1 до %d фото",
		"A draft holds 1 to %d photos")
	msgTooManyPhotos = i18n.T("В черновике уже %d фото — больше не влезет",
		"The draft already has %d photos — no more will fit")
	msgBadOrigin = i18n.T("Неизвестный источник фото",
		"Unknown photo source")
	msgSplitDays = i18n.T("Разбить можно на 2–14 дней (или 1 — не разбивать)",
		"It can be split over 2–14 days (or 1 — no split)")
	msgSplitEdit = i18n.T("Сохранённый приём на дни не разбивается",
		"A saved meal can't be split across days")
	msgSplitState = i18n.T("Разбить на дни можно только готовый черновик",
		"Only a ready draft can be split across days")
	msgNoRetry = i18n.T("Повторить можно только черновик с ошибкой или без еды",
		"Only a failed draft or one without food can be retried")
	msgFuture = i18n.T("Время приёма не может быть в будущем",
		"A meal's time can't be in the future")
	msgTooOld = i18n.T("Это было слишком давно — больше года назад",
		"That was too long ago — more than a year")
	msgLimit = i18n.T("Хватит на сегодня: за сутки уже %d автоматических черновиков. Остальные фото разберу завтра",
		"That's enough for today: %d automatic drafts already in the last 24 hours. I'll go through the rest of the photos tomorrow")
	msgDayLimit = i18n.T("Хватит на сегодня: за сутки уже %d черновиков. Продолжим завтра",
		"That's enough for today: %d drafts already in the last 24 hours. Let's continue tomorrow")
	msgQueueFull = i18n.T("В очереди уже %d черновиков — подождите, пока я разберу присланное, и отправьте ещё раз",
		"There are already %d drafts in line — wait until I go through what you sent, then send again")
	msgVoiceOff = i18n.T("Голосовой ввод сейчас выключен — напишите текстом",
		"Voice input is off right now — please type instead")
	msgEmptyAudio = i18n.T("Пустая запись — попробуйте ещё раз",
		"Empty recording — try again")
	msgAudioTooBig = i18n.T("Запись больше 20 МБ — запишите покороче",
		"The recording is over 20 MB — record a shorter one")
	msgNoSpeech = i18n.T("В записи не слышно слов — попробуйте ещё раз, поближе к микрофону",
		"No words can be heard in the recording — try again, closer to the microphone")
	msgSTTFailed = i18n.T("Не получилось распознать запись — попробуйте ещё раз",
		"Couldn't recognize the recording — try again")
	msgAmendState = i18n.T("Этот черновик уже не поправить",
		"This draft can't be fixed anymore")
	msgMealGone = i18n.T("Этот приём уже удалён из дневника",
		"This meal has already been deleted from the diary")
	msgPhotosGone = i18n.T("Фото этого черновика пропали из хранилища — добавьте их ещё раз",
		"This draft's photos are gone from storage — add them again")
	msgNoAI = i18n.T("ИИ сейчас недоступен — попробуйте позже",
		"The AI is unavailable right now — try later")
	msgAgentFailed = i18n.T("Что-то пошло не так при разборе — попробуйте ещё раз",
		"Something went wrong during the analysis — try again")
	msgTimeout = i18n.T("ИИ думал слишком долго и сдался — попробуйте ещё раз",
		"The AI thought for too long and gave up — try again")
	msgGaveUp = i18n.T("Не получилось разобрать за три попытки — попробуйте ещё раз",
		"Couldn't analyze it in three tries — try again")
	msgNotFoodDefault = i18n.T("Еды здесь не нашлось",
		"No food was found here")
	msgNoConsent = i18n.T("Без согласия на ИИ разбирать не могу — включите его в настройках и нажмите «Повторить»",
		"I can't analyze without consent to the AI — turn it on in Settings and tap Retry")
	msgNoAccess = i18n.T("Доступ к дневнику сейчас закрыт — черновик не разобран. Когда доступ вернут, нажмите «Повторить»",
		"Access to the diary is closed right now — the draft wasn't analyzed. Once access is back, tap Retry")
	msgMealChanged = i18n.T("Приём успел измениться, пока правка ждала, — пересчитываю её заново, посмотрите ещё раз",
		"The meal changed while the fix was waiting — recalculating it, take another look")
	msgPatchGone = i18n.T("Эта поправка уже не подходит: черновик изменился. Обнови его и попробуй ещё раз.",
		"This correction no longer fits: the draft has changed. Refresh it and try again.")
	msgContainerGone = i18n.T("Этой ёмкости больше нет — выбери другую.",
		"That container is gone — pick another one.")
	msgPatchInvalid = i18n.T("Так не получится: проверь граммы и числа.",
		"That won't work: check the grams and numbers.")
	msgPatchLastItem = i18n.T("Последнюю позицию не убрать — если ничего не ели, удали черновик.",
		"The last item can't go — if nothing was eaten, delete the draft.")
	msgPatchEmptyDraft = i18n.T("Сюда можно только добавить продукты — остальное появится, когда в черновике будет еда.",
		"You can only add food here — the rest appears once the draft has some.")
	msgNothingToUndo = i18n.T("Отменить уже нечего: черновик изменился.",
		"Nothing to undo: the draft has changed.")
	msgDetachNothing = i18n.T("Отделять нечего: в черновике останется пусто.",
		"Nothing to split off: the draft would be empty.")
	lineQueued = i18n.T("В очереди…",
		"Queued…")
	lineStarting = i18n.T("Взялся за черновик…",
		"On it…")
	lineMorePhotos = i18n.T("Добавились новые фото — пересчитываю…",
		"New photos arrived — recalculating…")
	lineRetrying = i18n.T("Повторяю после сбоя…",
		"Retrying after a failure…")
	lineMealChanged = i18n.T("Приём изменился — пересчитываю правку…",
		"The meal changed — recalculating the fix…")
)

// Notes of the meal's thread (the agent's context, never shown as they are).
const (
	threadConfirmed    = "(подтверждено в приложении)"
	threadAutoConfirm  = "(подтверждено автоматически)"
	threadEditConfirm  = "(правка подтверждена в приложении)"
	threadSplitConfirm = "(подтверждено в приложении, разбито на %d дн.)"
)

func failf(kind Kind, format i18n.Text, args ...any) *Error {
	return fail(kind, i18n.T(format.F(i18n.RU, args...), format.F(i18n.EN, args...)))
}

// stored are the texts the service writes into drafts in Russian (status lines, errors), for Localize.
var stored = []i18n.Text{
	msgPhotosGone, msgNoAI, msgAgentFailed, msgTimeout, msgGaveUp, msgNotFoodDefault, msgNoConsent, msgNoAccess,
	msgMealGone, msgMealChanged, msgStale, lineQueued, lineStarting, lineMorePhotos, lineRetrying,
	lineMealChanged, lineStorageWait,
}

// Localize is a text the service stored in a draft (a status line, the error of a failed draft, the not-food
// note), in l; anything else (the AI's own words, already in the person's language) as it is.
func Localize(s string, l i18n.Lang) string {
	if s == "" {
		return s
	}
	for _, t := range stored {
		if s == t.RU || s == t.EN {
			return t.In(l)
		}
	}
	return s
}
