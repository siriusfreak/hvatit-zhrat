package agent

import (
	"sync"
	"time"
)

// sessionTTL is how long a per-user agent session stays alive between turns
// before we throw it away and start fresh. The whole point of a session is to
// remember a clarification ("is this the same oatmeal as yesterday?") across
// two messages; anything longer than this is unlikely to still belong to the
// same logical conversation.
const sessionTTL = 30 * time.Minute

type sessionEntry struct {
	id      string
	updated time.Time
}

// SessionRegistry maps userID → current ADK sessionID. It is a hint, not a
// source of truth: the actual session data lives in ADK's session.Service.
// We use this to decide whether to continue a previous conversation or start
// a new one.
type SessionRegistry struct {
	mu sync.Mutex
	m  map[int64]sessionEntry
}

func NewSessionRegistry() *SessionRegistry {
	return &SessionRegistry{m: make(map[int64]sessionEntry)}
}

// Get returns the cached sessionID for the user if it has not expired,
// otherwise the empty string.
func (r *SessionRegistry) Get(userID int64) string {
	r.mu.Lock()
	defer r.mu.Unlock()
	e, ok := r.m[userID]
	if !ok {
		return ""
	}
	if time.Since(e.updated) > sessionTTL {
		delete(r.m, userID)
		return ""
	}
	return e.id
}

// Set remembers the sessionID for the user and bumps the activity timestamp.
func (r *SessionRegistry) Set(userID int64, sessionID string) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.m[userID] = sessionEntry{id: sessionID, updated: time.Now()}
}

// Clear forgets the user's cached session (e.g. after the agent finalized
// with save_meal_entry).
func (r *SessionRegistry) Clear(userID int64) {
	r.mu.Lock()
	defer r.mu.Unlock()
	delete(r.m, userID)
}
