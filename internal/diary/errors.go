package diary

import (
	"errors"
	"fmt"
)

// Kind tells the API layer which status an Error maps to.
type Kind int

const (
	KindInvalid     Kind = iota + 1 // INVALID_ARGUMENT
	KindTooLarge                    // INVALID_ARGUMENT, reason LIMIT
	KindNotFound                    // NOT_FOUND
	KindStale                       // FAILED_PRECONDITION, reason STALE_VERSION
	KindState                       // FAILED_PRECONDITION: not in this status
	KindLimit                       // RESOURCE_EXHAUSTED, reason LIMIT
	KindUnavailable                 // UNAVAILABLE
)

// Error carries a Russian, user-presentable message.
type Error struct {
	Kind Kind
	Msg  string
	Err  error // the cause, for logs; never shown
}

func (e *Error) Error() string {
	if e.Err != nil {
		return e.Msg + ": " + e.Err.Error()
	}
	return e.Msg
}

func (e *Error) Unwrap() error { return e.Err }

func fail(kind Kind, msg string) *Error { return &Error{Kind: kind, Msg: msg} }

func failCause(kind Kind, cause error, msg string) *Error {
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

// What the app shows. Friendly, short, a little self-ironic where it fits.
const (
	msgDraftNotFound    = "Черновик не найден"
	msgPhotoNotFound    = "Фото не найдено — загрузите его ещё раз"
	msgMealNotFound     = "Приём не найден — возможно, его уже удалили"
	msgStale            = "Черновик изменился, пока вы на него смотрели — обновите и попробуйте ещё раз"
	msgBusy             = "ИИ ещё думает над этим черновиком — подождите немного"
	msgConfirmed        = "Этот черновик уже в дневнике"
	msgRejected         = "Этот черновик уже отклонён"
	msgNothingToSave    = "Пока нечего записывать — сначала ответьте на вопрос"
	msgReceiptNoConfirm = "Это чек: он уже в журнале покупок, подтверждать нечего"
	msgNotFoodNoConfirm = "Еды здесь не нашлось — записывать нечего"
	msgFailedNoConfirm  = "Разбор не удался — сначала повторите его"
	msgNoQuestion       = "У этого черновика нет вопроса"
	msgAnswerEmpty      = "Выберите вариант или напишите ответ"
	msgNoRefinement     = "Такого уточнения нет"
	msgEmptyText        = "Напишите, что съели, — хотя бы пару слов"
	msgPhotoCount       = "В одном черновике — от 1 до %d фото"
	msgTooManyPhotos    = "В черновике уже %d фото — больше не влезет"
	msgBadOrigin        = "Неизвестный источник фото"
	msgSplitDays        = "Разбить можно на 2–14 дней (или 1 — не разбивать)"
	msgSplitEdit        = "Сохранённый приём на дни не разбивается"
	msgSplitState       = "Разбить на дни можно только готовый черновик"
	msgNoRetry          = "Повторить можно только черновик с ошибкой или без еды"
	msgFuture           = "Время приёма не может быть в будущем"
	msgTooOld           = "Это было слишком давно — больше года назад"
	msgLimit            = "Хватит на сегодня: за сутки уже %d автоматических черновиков. Остальные фото разберу завтра"
	msgDayLimit         = "Хватит на сегодня: за сутки уже %d черновиков. Продолжим завтра"
	msgQueueFull        = "В очереди уже %d черновиков — подождите, пока я разберу присланное, и отправьте ещё раз"
	msgVoiceOff         = "Голосовой ввод сейчас выключен — напишите текстом"
	msgEmptyAudio       = "Пустая запись — попробуйте ещё раз"
	msgAudioTooBig      = "Запись больше 20 МБ — запишите покороче"
	msgNoSpeech         = "В записи не слышно слов — попробуйте ещё раз, поближе к микрофону"
	msgSTTFailed        = "Не получилось распознать запись — попробуйте ещё раз"
	msgAmendState       = "Этот черновик уже не поправить"
	msgMealGone         = "Этот приём уже удалён из дневника"
	msgPhotosGone       = "Фото этого черновика пропали из хранилища — добавьте их ещё раз"
	msgNoAI             = "ИИ сейчас недоступен — попробуйте позже"
	msgAgentFailed      = "Что-то пошло не так при разборе — попробуйте ещё раз"
	msgTimeout          = "ИИ думал слишком долго и сдался — попробуйте ещё раз"
	msgGaveUp           = "Не получилось разобрать за три попытки — попробуйте ещё раз"
	msgNotFoodDefault   = "Еды здесь не нашлось"
	msgNoConsent        = "Без согласия на ИИ разбирать не могу — включите его в настройках и нажмите «Повторить»"
	msgNoAccess         = "Доступ к дневнику сейчас закрыт — черновик не разобран. Когда доступ вернут, нажмите «Повторить»"
	msgMealChanged      = "Приём успел измениться, пока правка ждала, — пересчитываю её заново, посмотрите ещё раз"
	lineQueued          = "В очереди…"
	lineStarting        = "Взялся за черновик…"
	lineMorePhotos      = "Добавились новые фото — пересчитываю…"
	lineRetrying        = "Повторяю после сбоя…"
	lineMealChanged     = "Приём изменился — пересчитываю правку…"
	threadConfirmed     = "(подтверждено в приложении)"
	threadAutoConfirm   = "(подтверждено автоматически)"
	threadEditConfirm   = "(правка подтверждена в приложении)"
	threadSplitConfirm  = "(подтверждено в приложении, разбито на %d дн.)"
)

func failf(kind Kind, format string, args ...any) *Error {
	return fail(kind, fmt.Sprintf(format, args...))
}
