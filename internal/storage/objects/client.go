// Package objects is the photo storage of the bot and the app's API: an S3-compatible bucket (MinIO, AWS S3,
// Garage, …; STORAGE_BACKEND=s3) or a directory on the server's own disk (STORAGE_BACKEND=fs, for small
// instances). Both store the same content-addressed keys (PhotoKey), so a photo keeps its key whichever
// backend holds it, and the rows that name it (meals, receipts, uploads) never change.
//
// The storage is an OPTIONAL dependency at runtime: when it is unreachable the bot must keep logging meals
// (photos just aren't persisted and edit-by-photo degrades) and the API answers photo calls with
// UNAVAILABLE. So this client never blocks startup, tracks its own availability, fails fast while the
// backend is known to be down, probes for recovery in the background, and reports every up/down transition
// through OnChange — that's where the loud admin alerts come from.
package objects

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"sync"
	"time"
)

var (
	// ErrUnavailable is returned by PutPhoto/Get/Delete without touching the backend while it is known to be
	// down (the watcher re-probes it).
	ErrUnavailable = errors.New("object storage unavailable")
	// ErrNotFound: the storage has no object under the key (the S3 backend's error keeps MinIO's NoSuchKey in
	// the chain as well).
	ErrNotFound = errors.New("object not found")
)

// opTimeout bounds a single storage operation so a hung backend can't stall
// a user's turn.
const opTimeout = 20 * time.Second

// backend is one kind of storage. The Client around it computes the keys, tracks availability and fails
// fast; a backend only moves bytes.
type backend interface {
	// probe checks the storage is reachable and usable (and creates its bucket or directory).
	probe(ctx context.Context) error
	// put stores data under key; the same key always holds the same bytes (content addressing).
	put(ctx context.Context, key string, data []byte, mime string) error
	// get returns the object and its content type; a missing key is an error wrapping ErrNotFound.
	get(ctx context.Context, key string) ([]byte, string, error)
	// remove deletes the object; a key that does not exist is not an error. An error wrapping errRefused
	// means the backend answered and refused this one request, which says nothing about an outage.
	remove(ctx context.Context, key string) error
	// kind is "s3" or "fs"; describe says where, for logs (no credentials).
	kind() string
	describe() string
}

// errRefused marks a request the backend refused (S3 4xx, an invalid key): not an outage.
var errRefused = errors.New("refused by the storage")

type Client struct {
	b backend

	mu          sync.Mutex
	up          bool
	initialized bool // first probe result recorded (no transition alert for it)
	lastErr     error
	since       time.Time // when the current state started
	onChange    func(up bool, err error)
}

func newClient(b backend) *Client { return &Client{b: b, since: time.Now()} }

// Kind is the backend: "s3" or "fs".
func (c *Client) Kind() string { return c.b.kind() }

// Describe says where the photos are (endpoint and bucket, or the directory), for logs and alerts. It
// carries no credentials.
func (c *Client) Describe() string { return c.b.describe() }

// EnsureBucket probes the backend and makes sure the bucket (or directory) exists. It
// records the result as the client's availability state.
func (c *Client) EnsureBucket(ctx context.Context) error {
	pctx, cancel := context.WithTimeout(ctx, opTimeout)
	defer cancel()
	err := c.b.probe(pctx)
	c.record(err)
	if err != nil {
		return fmt.Errorf("probe %s: %w", c.b.describe(), err)
	}
	return nil
}

// Available reports whether the backend answered the last probe/operation.
func (c *Client) Available() bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.up
}

// Status returns the current state, the last error (nil when up) and when the
// state started — for logs and alert texts.
func (c *Client) Status() (up bool, lastErr error, since time.Time) {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.up, c.lastErr, c.since
}

// OnChange registers a callback invoked (in its own goroutine) on every
// up→down / down→up transition. The initial probe never fires it.
func (c *Client) OnChange(fn func(up bool, err error)) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.onChange = fn
}

// record folds an operation result into the availability state. Errors
// caused by the CALLER's context (cancelled turn, deadline) say nothing about
// the backend and are ignored.
func (c *Client) record(err error) {
	if err != nil && (errors.Is(err, context.Canceled) || errors.Is(err, context.DeadlineExceeded)) {
		return
	}
	up := err == nil
	c.mu.Lock()
	prev, wasInit := c.up, c.initialized
	if !wasInit || prev != up {
		c.since = time.Now()
	}
	c.up = up
	c.initialized = true
	if up {
		c.lastErr = nil
	} else {
		c.lastErr = err
	}
	cb := c.onChange
	c.mu.Unlock()
	if wasInit && prev != up && cb != nil {
		go cb(up, err)
	}
}

// Watch re-probes the backend forever: every downEvery while it is down (to
// notice recovery quickly) and every upEvery while it is up (to notice an
// outage even when no photos are flowing). Transitions go to OnChange.
func (c *Client) Watch(ctx context.Context, downEvery, upEvery time.Duration) {
	for {
		wait := upEvery
		if !c.Available() {
			wait = downEvery
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(wait):
		}
		_ = c.EnsureBucket(ctx)
	}
}

// PhotoKey is the content-addressed key of a photo of the user:
//
//	meals/<userID>/<sha256 of the bytes><.jpg|.png|.webp>
//
// Content addressing makes duplicate uploads idempotent (the same photo always gets the same key, even if
// the user re-uploads it), and every backend uses exactly this key.
func PhotoKey(userID int64, data []byte, mime string) string {
	sum := sha256.Sum256(data)
	return fmt.Sprintf("meals/%d/%s%s", userID, hex.EncodeToString(sum[:]), extFromMime(mime))
}

// PutPhoto stores photo bytes under their PhotoKey and returns the key.
// Fails fast with ErrUnavailable while the backend is known to be down.
func (c *Client) PutPhoto(ctx context.Context, userID int64, data []byte, mime string) (string, error) {
	if !c.Available() {
		return "", ErrUnavailable
	}
	key := PhotoKey(userID, data, mime)
	pctx, cancel := context.WithTimeout(ctx, opTimeout)
	defer cancel()
	err := c.b.put(pctx, key, data, mime)
	if errors.Is(err, errRefused) {
		c.record(nil) // the backend answered: this request is wrong, the storage is fine
	} else {
		c.record(err)
	}
	if err != nil {
		return "", fmt.Errorf("put object %s: %w", key, err)
	}
	return key, nil
}

// Get fetches the object bytes for the given key. Fails fast with
// ErrUnavailable while the backend is known to be down; a missing object is an error wrapping ErrNotFound.
func (c *Client) Get(ctx context.Context, key string) ([]byte, string, error) {
	if !c.Available() {
		return nil, "", ErrUnavailable
	}
	pctx, cancel := context.WithTimeout(ctx, opTimeout)
	defer cancel()
	data, mime, err := c.b.get(pctx, key)
	if err != nil {
		// A missing object (or a key the backend refuses) is not an outage; anything else is.
		if !errors.Is(err, ErrNotFound) && !errors.Is(err, errRefused) {
			c.record(err)
		}
		return nil, "", err
	}
	c.record(nil)
	if mime == "" {
		mime = "image/jpeg"
	}
	return data, mime, nil
}

func extFromMime(mime string) string {
	switch mime {
	case "image/png":
		return ".png"
	case "image/webp":
		return ".webp"
	case "image/jpeg", "":
		return ".jpg"
	default:
		return ""
	}
}

// mimeFromExt is the content type of a stored key by its extension (what extFromMime gave it); "" when the
// key has none of them.
func mimeFromExt(key string) string {
	switch {
	case hasSuffixFold(key, ".jpg"), hasSuffixFold(key, ".jpeg"):
		return "image/jpeg"
	case hasSuffixFold(key, ".png"):
		return "image/png"
	case hasSuffixFold(key, ".webp"):
		return "image/webp"
	}
	return ""
}

func hasSuffixFold(s, suffix string) bool {
	if len(s) < len(suffix) {
		return false
	}
	tail := s[len(s)-len(suffix):]
	for i := 0; i < len(suffix); i++ {
		a, b := tail[i], suffix[i]
		if 'A' <= a && a <= 'Z' {
			a += 'a' - 'A'
		}
		if a != b {
			return false
		}
	}
	return true
}
