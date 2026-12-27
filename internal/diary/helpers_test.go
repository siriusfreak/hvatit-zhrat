package diary

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"image"
	"image/color"
	"image/jpeg"
	"log/slog"
	"net/url"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/photos"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// testDatabaseURL is a database of this package's own on the server of
// FOODBOT_TEST_DATABASE_URL: workers claim drafts of any user, so packages
// testing in parallel must not share one.
func testDatabaseURL(t *testing.T, name string) string {
	t.Helper()
	base := os.Getenv("FOODBOT_TEST_DATABASE_URL")
	if base == "" {
		t.Skip("FOODBOT_TEST_DATABASE_URL is not set")
	}
	ctx := context.Background()
	conn, err := pgx.Connect(ctx, base)
	if err != nil {
		t.Fatalf("connect: %v", err)
	}
	defer conn.Close(ctx)
	if _, err := conn.Exec(ctx, "CREATE DATABASE "+name); err != nil {
		var pe *pgconn.PgError
		if !errors.As(err, &pe) || (pe.Code != "42P04" && pe.Code != "23505") { // exists (or a parallel create)
			t.Fatalf("create database %s: %v", name, err)
		}
	}
	u, err := url.Parse(base)
	if err != nil {
		t.Fatalf("parse url: %v", err)
	}
	u.Path = "/" + name
	return u.String()
}

// memObjects is an in-memory photo storage with objects.Client's key layout.
type memObjects struct {
	mu   sync.Mutex
	objs map[string][]byte
	down bool
}

func (m *memObjects) PutPhoto(_ context.Context, userID int64, data []byte, mime string) (string, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.down {
		return "", errors.New("storage down")
	}
	sum := sha256.Sum256(data)
	key := fmt.Sprintf("meals/%d/%s.jpg", userID, hex.EncodeToString(sum[:]))
	m.objs[key] = append([]byte(nil), data...)
	return key, nil
}

func (m *memObjects) Get(_ context.Context, key string) ([]byte, string, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.down {
		return nil, "", errors.New("storage down")
	}
	data, ok := m.objs[key]
	if !ok {
		return nil, "", photos.ErrObjectMissing
	}
	return data, "image/jpeg", nil
}

type env struct {
	t     *testing.T
	url   string
	store *postgres.Store
	conn  *pgx.Conn
	objs  *memObjects
	svc   *Service
	stop  func()
}

var dbOnce sync.Once
var dbURL string

func newEnv(t *testing.T, tune func(*Options)) *env {
	t.Helper()
	dbOnce.Do(func() { dbURL = testDatabaseURL(t, "foodbot_diary_test") })
	if dbURL == "" {
		t.Skip("FOODBOT_TEST_DATABASE_URL is not set")
	}
	ctx := context.Background()
	store, err := postgres.NewStore(ctx, dbURL)
	if err != nil {
		t.Fatalf("NewStore: %v", err)
	}
	conn, err := pgx.Connect(ctx, dbURL)
	if err != nil {
		t.Fatalf("connect: %v", err)
	}
	objs := &memObjects{objs: map[string][]byte{}}
	opts := Options{
		Workers:       2,
		FakeAgent:     true,
		Objects:       objs,
		PollEvery:     50 * time.Millisecond,
		MaintainEvery: time.Hour, // tests call maintainOnce themselves
	}
	if tune != nil {
		tune(&opts)
	}
	e := &env{t: t, url: dbURL, store: store, conn: conn, objs: objs}
	e.svc = New(store, nil, nil, nil, opts, slog.New(slog.NewTextHandler(os.Stderr, &slog.HandlerOptions{Level: slog.LevelWarn})))
	t.Cleanup(func() {
		if e.stop != nil {
			e.stop()
		}
		_ = conn.Close(context.Background())
		_ = store.Close()
	})
	return e
}

// run starts the service; the returned func (also run at cleanup) stops it
// and waits for it.
func (e *env) run() func() {
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- e.svc.Run(ctx) }()
	var once sync.Once
	e.stop = func() {
		once.Do(func() {
			cancel()
			select {
			case <-done:
			case <-time.After(15 * time.Second):
				e.t.Error("Run did not stop")
			}
		})
	}
	return e.stop
}

var userCounter atomic.Int64

func init() { userCounter.Store(time.Now().UnixNano() % 1_000_000) }

func (e *env) user(tz string) int64 {
	e.t.Helper()
	id := -(8_000_000_000 + userCounter.Add(1))
	ctx := context.Background()
	if err := e.store.EnsureUserApproved(ctx, domain.User{TGUserID: id, FirstName: "diary-test"}); err != nil {
		e.t.Fatalf("seed user: %v", err)
	}
	// The workers send nothing to the AI without the person's consent.
	if err := e.store.SetConsent(ctx, id, true, time.Now(), "test-ai"); err != nil {
		e.t.Fatalf("consent: %v", err)
	}
	if tz != "" {
		if err := e.store.SetTimezone(ctx, id, tz); err != nil {
			e.t.Fatal(err)
		}
	}
	e.t.Cleanup(func() {
		ctx := context.Background()
		_, _ = e.conn.Exec(ctx, `DELETE FROM water_entries WHERE tg_user_id = $1`, id)
		_, _ = e.conn.Exec(ctx, `DELETE FROM receipt_items WHERE tg_user_id = $1`, id)
		_, _ = e.conn.Exec(ctx, `DELETE FROM users WHERE tg_user_id = $1`, id)
	})
	return id
}

var photoCounter atomic.Int64

// photo uploads a small JPEG with unique bytes.
func (e *env) photo(user int64, taken time.Time) string {
	e.t.Helper()
	n := photoCounter.Add(1)
	img := image.NewRGBA(image.Rect(0, 0, 32, 24))
	for i := range img.Pix {
		img.Pix[i] = byte(n*31 + int64(i)%7)
	}
	img.Set(0, 0, color.RGBA{R: byte(n), G: byte(n >> 8), B: byte(n >> 16), A: 255})
	var buf bytes.Buffer
	if err := jpeg.Encode(&buf, img, &jpeg.Options{Quality: 100}); err != nil {
		e.t.Fatal(err)
	}
	p, _, err := e.svc.UploadPhoto(context.Background(), user, photos.UploadInput{
		ClientPhotoID: fmt.Sprintf("p-%d", n), Data: buf.Bytes(), TakenAt: taken,
	})
	if err != nil {
		e.t.Fatalf("upload: %v", err)
	}
	return p.Key
}

// wait polls the draft until cond holds.
func (e *env) wait(user, id int64, what string, cond func(View) bool) View {
	e.t.Helper()
	deadline := time.Now().Add(15 * time.Second)
	var last View
	for time.Now().Before(deadline) {
		v, err := e.svc.GetDraft(context.Background(), user, id)
		if err != nil {
			e.t.Fatalf("GetDraft: %v", err)
		}
		last = v
		if cond(v) {
			return v
		}
		time.Sleep(20 * time.Millisecond)
	}
	e.t.Fatalf("draft %d never became %s; last: status=%s error=%q line=%q", id, what, last.Status, last.Error, last.StatusLine)
	return last
}

func (e *env) waitStatus(user, id int64, status string) View {
	e.t.Helper()
	return e.wait(user, id, status, func(v View) bool { return v.Status == status })
}

func (e *env) exec(sql string, args ...any) {
	e.t.Helper()
	if _, err := e.conn.Exec(context.Background(), sql, args...); err != nil {
		e.t.Fatalf("exec %q: %v", sql, err)
	}
}

func near(a, b float64) bool {
	d := a - b
	return d < 0.01 && d > -0.01
}

func containsAll(s string, parts ...string) bool {
	for _, p := range parts {
		if !strings.Contains(s, p) {
			return false
		}
	}
	return true
}
