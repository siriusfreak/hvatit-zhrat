package bot

import (
	"sync"
	"time"
)

// recipeTTL — сколько ждём вводную «из чего готовим» после нажатия 🍳 Рецепт.
const recipeTTL = 15 * time.Minute

// recipeRegistry marks that a user tapped 🍳 Рецепт and their next text message
// should be treated as the "what I can cook from" input rather than a meal.
type recipeRegistry struct {
	mu sync.Mutex
	m  map[int64]time.Time
}

func newRecipeRegistry() *recipeRegistry { return &recipeRegistry{m: make(map[int64]time.Time)} }

func (r *recipeRegistry) Set(userID int64) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.m[userID] = time.Now()
}

func (r *recipeRegistry) IsActive(userID int64) bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	t, ok := r.m[userID]
	return ok && time.Since(t) <= recipeTTL
}

// Pop reports whether the user was awaiting recipe input and clears the state.
func (r *recipeRegistry) Pop(userID int64) bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	t, ok := r.m[userID]
	delete(r.m, userID)
	return ok && time.Since(t) <= recipeTTL
}

func (r *recipeRegistry) Clear(userID int64) {
	r.mu.Lock()
	defer r.mu.Unlock()
	delete(r.m, userID)
}
