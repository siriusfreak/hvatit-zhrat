package bot

import (
	"sync"
	"time"
)

// editTTL bounds how long an "edit-button context" stays armed after the user
// taps ✏️ Изменить. If they walk away and come back hours later, their next
// random message should NOT silently become an edit.
const editTTL = 10 * time.Minute

type editEntry struct {
	mealID  int64
	chatID  int64
	updated time.Time
}

// editRegistry remembers "user X tapped ✏️ Изменить on meal Y, expects their
// next message to be the edit instruction." Mirrors the shape of the ADK
// session registry — same TTL idea, different timer.
type editRegistry struct {
	mu sync.Mutex
	m  map[int64]editEntry
}

func newEditRegistry() *editRegistry { return &editRegistry{m: make(map[int64]editEntry)} }

func (r *editRegistry) Set(userID, chatID, mealID int64) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.m[userID] = editEntry{mealID: mealID, chatID: chatID, updated: time.Now()}
}

// Get returns the armed meal_id for the user, or (0, false) if no context or
// the context has expired. Side-effect: expired entries are evicted.
func (r *editRegistry) Get(userID int64) (int64, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	e, ok := r.m[userID]
	if !ok {
		return 0, false
	}
	if time.Since(e.updated) > editTTL {
		delete(r.m, userID)
		return 0, false
	}
	return e.mealID, true
}

func (r *editRegistry) Clear(userID int64) {
	r.mu.Lock()
	defer r.mu.Unlock()
	delete(r.m, userID)
}
