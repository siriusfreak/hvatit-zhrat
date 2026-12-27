package objects

import (
	"context"
	"errors"
	"fmt"
	"sync"
)

// deleteParallel is how many objects are removed at once by DeleteMany.
const deleteParallel = 4

// Delete removes one object. A key that does not exist is not an error (S3 answers 204 either way).
// Fails fast with ErrUnavailable while the backend is known to be down.
func (c *Client) Delete(ctx context.Context, key string) error {
	if !c.Available() {
		return ErrUnavailable
	}
	pctx, cancel := context.WithTimeout(ctx, opTimeout)
	defer cancel()
	err := c.b.remove(pctx, key)
	switch {
	case err == nil:
		c.record(nil)
		return nil
	case errors.Is(err, errRefused):
		// The backend answered and refused this one request (access, a bad key): not an outage.
		c.record(nil)
	default:
		c.record(err)
	}
	return fmt.Errorf("remove object %s: %w", key, err)
}

// DeleteMany removes the objects, a few at a time, and returns how many went and the keys that failed with
// their errors. Once ctx has ended or the backend is known to be down, the remaining keys fail at once,
// without network round-trips.
func (c *Client) DeleteMany(ctx context.Context, keys []string) (deleted int, failed map[string]error) {
	failed = make(map[string]error)
	var mu sync.Mutex
	work := make(chan string)
	var wg sync.WaitGroup
	for range min(deleteParallel, max(len(keys), 1)) {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for key := range work {
				err := c.Delete(ctx, key)
				mu.Lock()
				if err != nil {
					failed[key] = err
				} else {
					deleted++
				}
				mu.Unlock()
			}
		}()
	}
	for _, key := range keys {
		work <- key
	}
	close(work)
	wg.Wait()
	return deleted, failed
}
