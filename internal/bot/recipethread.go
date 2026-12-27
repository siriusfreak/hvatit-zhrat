package bot

import (
	"sync"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
)

// recipeThreadTTL — how long a recipe conversation stays resumable. Recipes
// are same-day things; three hours covers "a question over lunch".
const recipeThreadTTL = 3 * time.Hour

// recipeThreadMaxTurns caps history so a chatty thread doesn't grow unbounded.
const recipeThreadMaxTurns = 12

type recipeThread struct {
	turns   []agent.RecipeTurn
	msgIDs  map[int64]struct{} // bot message ids that belong to this thread
	updated time.Time
}

// recipeThreadRegistry remembers each user's latest recipe conversation so a
// reply to any of the bot's recipe messages ("а если с мясом?") continues it
// with full context instead of falling into the meal-logging agent.
type recipeThreadRegistry struct {
	mu sync.Mutex
	m  map[int64]*recipeThread
}

func newRecipeThreadRegistry() *recipeThreadRegistry {
	return &recipeThreadRegistry{m: make(map[int64]*recipeThread)}
}

// Start begins a fresh thread with the opening user prompt and the model's
// first answer, tagging botMsgID as belonging to it.
func (r *recipeThreadRegistry) Start(userID int64, userMsg, assistantMsg string, botMsgID int64) {
	r.mu.Lock()
	defer r.mu.Unlock()
	t := &recipeThread{
		turns:   []agent.RecipeTurn{{Role: "user", Text: userMsg}, {Role: "model", Text: assistantMsg}},
		msgIDs:  make(map[int64]struct{}),
		updated: time.Now(),
	}
	if botMsgID > 0 {
		t.msgIDs[botMsgID] = struct{}{}
	}
	r.m[userID] = t
}

// Append adds a follow-up exchange to the user's thread (starting one if
// none is alive) and tags the new bot message id.
func (r *recipeThreadRegistry) Append(userID int64, userMsg, assistantMsg string, botMsgID int64) {
	r.mu.Lock()
	defer r.mu.Unlock()
	t, ok := r.m[userID]
	if !ok || time.Since(t.updated) > recipeThreadTTL {
		t = &recipeThread{msgIDs: make(map[int64]struct{})}
		r.m[userID] = t
	}
	t.turns = append(t.turns, agent.RecipeTurn{Role: "user", Text: userMsg}, agent.RecipeTurn{Role: "model", Text: assistantMsg})
	if len(t.turns) > recipeThreadMaxTurns {
		// Keep the opening prompt (it carries the budget/pantry context) plus
		// the most recent exchanges.
		head := t.turns[:2]
		tail := t.turns[len(t.turns)-(recipeThreadMaxTurns-2):]
		t.turns = append(append([]agent.RecipeTurn{}, head...), tail...)
	}
	if botMsgID > 0 {
		t.msgIDs[botMsgID] = struct{}{}
	}
	t.updated = time.Now()
}

// IsRecipeMessage reports whether msgID is one of the bot's recipe messages
// in the user's live thread.
func (r *recipeThreadRegistry) IsRecipeMessage(userID, msgID int64) bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	t, ok := r.m[userID]
	if !ok || time.Since(t.updated) > recipeThreadTTL {
		return false
	}
	_, hit := t.msgIDs[msgID]
	return hit
}

// Turns returns a copy of the live thread's history (nil if none).
func (r *recipeThreadRegistry) Turns(userID int64) []agent.RecipeTurn {
	r.mu.Lock()
	defer r.mu.Unlock()
	t, ok := r.m[userID]
	if !ok || time.Since(t.updated) > recipeThreadTTL {
		return nil
	}
	return append([]agent.RecipeTurn(nil), t.turns...)
}
