package bot

import (
	"sync"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

type pendingEntry struct {
	meal        domain.MealEntry
	refinements []string
	// splitDays > 1: on Save, spread the meal evenly over N days starting
	// today instead of writing one entry.
	splitDays int
	// msgID is the bot message that shows this draft (to detach its buttons
	// when the draft is resolved from elsewhere, e.g. the reply keyboard).
	msgID int64
}

// pendingRegistry хранит «черновик» нового приёма пищи на каждого юзера,
// созданный агентом через propose_meal_entry. Живёт до подтверждения/отмены
// (инлайн-кнопки, ✅ Готово / ❌ Отмена снизу, /done, /cancel) или до
// перезаписи новым предложением — без таймаута.
type pendingRegistry struct {
	mu sync.Mutex
	m  map[int64]*pendingEntry
}

func newPendingRegistry() *pendingRegistry { return &pendingRegistry{m: make(map[int64]*pendingEntry)} }

// Set перезаписывает текущее предложение для юзера (новое предложение
// автоматически отменяет предыдущее).
func (r *pendingRegistry) Set(userID int64, meal domain.MealEntry, refinements []string, splitDays int) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.m[userID] = &pendingEntry{meal: meal, refinements: refinements, splitDays: splitDays}
}

// SetMessageID records which bot message currently displays the draft.
func (r *pendingRegistry) SetMessageID(userID, msgID int64) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if e, ok := r.m[userID]; ok {
		e.msgID = msgID
	}
}

// Has reports whether the user has a live draft.
func (r *pendingRegistry) Has(userID int64) bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	_, ok := r.m[userID]
	return ok
}

// SetSplit changes the split for the live draft (0/1 = don't split). Returns
// false if there is no draft.
func (r *pendingRegistry) SetSplit(userID int64, days int) bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	e, ok := r.m[userID]
	if !ok {
		return false
	}
	if days < 2 {
		days = 0
	}
	e.splitDays = days
	return true
}

// Peek returns the live draft without consuming it (for re-rendering).
// PeekWithMessage is Peek plus the id of the message the draft is shown in,
// so a reply to that card can be recognised as being about the draft.
func (r *pendingRegistry) PeekWithMessage(userID int64) (domain.MealEntry, []string, int, int64, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	e, ok := r.m[userID]
	if !ok {
		return domain.MealEntry{}, nil, 0, 0, false
	}
	return e.meal, e.refinements, e.splitDays, e.msgID, true
}

func (r *pendingRegistry) Peek(userID int64) (domain.MealEntry, []string, int, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	e, ok := r.m[userID]
	if !ok {
		return domain.MealEntry{}, nil, 0, false
	}
	return e.meal, e.refinements, e.splitDays, true
}

// PeekRefinement returns the refinement label at index i without removing the
// pending entry (the draft stays alive until Save/Cancel).
func (r *pendingRegistry) PeekRefinement(userID int64, i int) (string, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	e, ok := r.m[userID]
	if !ok {
		return "", false
	}
	if i < 0 || i >= len(e.refinements) {
		return "", false
	}
	return e.refinements[i], true
}

// Pop возвращает (и удаляет) предложение вместе с выбранным разбиением по
// дням и id сообщения-черновика, если оно есть.
func (r *pendingRegistry) Pop(userID int64) (meal domain.MealEntry, splitDays int, msgID int64, ok bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	e, found := r.m[userID]
	if !found {
		return domain.MealEntry{}, 0, 0, false
	}
	delete(r.m, userID)
	return e.meal, e.splitDays, e.msgID, true
}

// Discard просто стирает запись (для кнопки «❌ Отмена»).
func (r *pendingRegistry) Discard(userID int64) bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	_, ok := r.m[userID]
	delete(r.m, userID)
	return ok
}
