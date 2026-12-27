package bot

import (
	"sync"
	"time"
)

// retryTTL — сколько живёт «последний неуспешный запрос» в памяти. Юзер
// нажмёт 🔁 Повторить → берём оттуда. Дольше 10 минут хранить смысла нет:
// фото уже не актуальны (могла измениться еда, контекст), да и память.
const retryTTL = 10 * time.Minute

type storedRetry struct {
	req     mealRequest
	updated time.Time
}

// retryRegistry — один слот на юзера с TTL. Хранит последний меал-запрос
// который завершился неуспехом, чтобы по кнопке его повторить без
// необходимости юзеру что-то перенабирать или перезагружать фото.
type retryRegistry struct {
	mu sync.Mutex
	m  map[int64]*storedRetry
}

func newRetryRegistry() *retryRegistry { return &retryRegistry{m: make(map[int64]*storedRetry)} }

func (r *retryRegistry) Set(userID int64, req mealRequest) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.m[userID] = &storedRetry{req: req, updated: time.Now()}
}

// Pop забирает (и удаляет) запрос, если он есть и не просрочен.
func (r *retryRegistry) Pop(userID int64) (mealRequest, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	s, ok := r.m[userID]
	if !ok {
		return mealRequest{}, false
	}
	delete(r.m, userID)
	if time.Since(s.updated) > retryTTL {
		return mealRequest{}, false
	}
	return s.req, true
}
