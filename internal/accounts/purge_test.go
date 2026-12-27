package accounts

import (
	"bytes"
	"context"
	"encoding/json"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"net/url"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/storage/objects"
)

// flakyS3 is a storage that is down (its bucket probe refused) until up is set, and refuses the first
// DELETE of every key once.
type flakyS3 struct {
	mu      sync.Mutex
	up      bool
	probes  int
	refused map[string]bool
	deleted []string
}

func (f *flakyS3) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	f.mu.Lock()
	defer f.mu.Unlock()
	path := strings.TrimPrefix(r.URL.Path, "/foodbot")
	switch {
	case r.Method == http.MethodHead && (path == "" || path == "/"):
		f.probes++
		if !f.up {
			w.WriteHeader(http.StatusForbidden)
			return
		}
		w.WriteHeader(http.StatusOK)
	case r.Method == http.MethodDelete && f.up:
		key := strings.TrimPrefix(path, "/")
		if !f.refused[key] {
			f.refused[key] = true
			w.Header().Set("Content-Type", "application/xml")
			w.WriteHeader(http.StatusForbidden)
			_, _ = w.Write([]byte(`<?xml version="1.0" encoding="UTF-8"?><Error><Code>AccessDenied</Code><Message>not now</Message></Error>`))
			return
		}
		f.deleted = append(f.deleted, key)
		w.WriteHeader(http.StatusNoContent)
	default:
		http.Error(w, "unexpected "+r.Method+" "+r.URL.Path, http.StatusBadRequest)
	}
}

func (f *flakyS3) setUp() {
	f.mu.Lock()
	f.up = true
	f.mu.Unlock()
}

type syncBuf struct {
	mu sync.Mutex
	b  bytes.Buffer
}

func (s *syncBuf) Write(p []byte) (int, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.b.Write(p)
}

func (s *syncBuf) lines(t *testing.T) []map[string]any {
	s.mu.Lock()
	defer s.mu.Unlock()
	var out []map[string]any
	for _, l := range strings.Split(strings.TrimSpace(s.b.String()), "\n") {
		var m map[string]any
		if err := json.Unmarshal([]byte(l), &m); err != nil {
			t.Fatalf("log line %q: %v", l, err)
		}
		out = append(out, m)
	}
	return out
}

func purgeService(t *testing.T, fake http.Handler) (*Service, *syncBuf) {
	t.Helper()
	srv := httptest.NewServer(fake)
	t.Cleanup(srv.Close)
	u, _ := url.Parse(srv.URL)
	objs, err := objects.New(objects.Config{Endpoint: u.Host, AccessKey: "a", SecretKey: "b", Bucket: "foodbot", Region: "us-east-1"})
	if err != nil {
		t.Fatal(err)
	}
	logs := &syncBuf{}
	svc := New(nil, objs, Policy{}, slog.New(slog.NewJSONHandler(logs, nil)))
	svc.purgeBackoff = []time.Duration{10 * time.Millisecond}
	return svc, logs
}

// The storage is down when the account is deleted and refuses each photo once more after it is back: the
// removal waits, asks the storage again, retries what failed and ends with every photo gone.
func TestPurgePhotosRetries(t *testing.T) {
	fake := &flakyS3{refused: map[string]bool{}}
	svc, logs := purgeService(t, fake)
	keys := []string{"meals/-5/a.jpg", "meals/-5/b.jpg"}
	time.AfterFunc(80*time.Millisecond, fake.setUp)

	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	deleted, failed := svc.PurgePhotos(ctx, -5, keys)
	if deleted != 2 || failed != 0 {
		t.Fatalf("deleted %d, failed %d", deleted, failed)
	}
	fake.mu.Lock()
	got, probes := slices.Sorted(slices.Values(fake.deleted)), fake.probes
	fake.mu.Unlock()
	if !slices.Equal(got, keys) || probes < 2 {
		t.Fatalf("storage saw deletes %v after %d probes", got, probes)
	}
	// Every key was logged when the removal started.
	lines := logs.lines(t)
	if lines[0]["msg"] != "accounts: removing the photos of a deleted account" || len(lines[0]["keys"].([]any)) != 2 {
		t.Fatalf("first log line %v", lines[0])
	}
	if last := lines[len(lines)-1]; last["msg"] != "accounts: photos of a deleted account removed" || last["deleted"] != float64(2) {
		t.Fatalf("last log line %v", last)
	}
}

// A removal that cannot finish — the storage stays down until the server stops — logs every key it leaves,
// as an error, in lines of purgeLogChunk.
func TestPurgePhotosLogsWhatIsLeft(t *testing.T) {
	fake := &flakyS3{refused: map[string]bool{}}
	svc, logs := purgeService(t, fake)
	var keys []string
	for i := range purgeLogChunk + 3 {
		keys = append(keys, "meals/-6/"+strings.Repeat("x", i+1)+".jpg")
	}
	stop, cancel := context.WithCancel(context.Background())
	time.AfterFunc(60*time.Millisecond, cancel)

	deleted, failed := svc.PurgePhotos(stop, -6, keys)
	if deleted != 0 || failed != len(keys) {
		t.Fatalf("deleted %d, failed %d", deleted, failed)
	}
	var left []string
	for _, l := range logs.lines(t) {
		if l["level"] == "ERROR" {
			if l["why"] != "the server is stopping" || l["photos"] != float64(len(keys)) {
				t.Fatalf("error line %v", l)
			}
			for _, k := range l["keys"].([]any) {
				left = append(left, k.(string))
			}
		}
	}
	if !slices.Equal(left, keys) {
		t.Fatalf("logged as left: %d keys, want all %d", len(left), len(keys))
	}

	errorLines := func() int {
		n := 0
		for _, l := range logs.lines(t) {
			if l["level"] == "ERROR" {
				n++
			}
		}
		return n
	}

	// PurgeLater runs in the service's lifetime: End stops it, and it has said what it left by the time End
	// returns.
	life := NewLifetime()
	svc.SetLifetime(life)
	svc.PurgeLater(-6, keys[:1])
	time.Sleep(30 * time.Millisecond) // a round or two against the storage that is down
	if !life.End(5 * time.Second) {
		t.Fatal("the removal did not stop in time")
	}
	if n := errorLines(); n != 3 { // two lines for the 53 keys above, one for this one
		t.Fatalf("after End: %d error lines, want 3", n)
	}
	// After End a removal does not start in the background: it gives up at once and says so.
	svc.PurgeLater(-6, keys[:1])
	if n := errorLines(); n != 4 {
		t.Fatalf("a removal after End: %d error lines, want 4", n)
	}
}

func TestLifetime(t *testing.T) {
	l := NewLifetime()
	var mu sync.Mutex
	var order []string
	l.Go(func(ctx context.Context) {
		<-ctx.Done()
		time.Sleep(20 * time.Millisecond)
		mu.Lock()
		order = append(order, "wound down")
		mu.Unlock()
	})
	if !l.End(5 * time.Second) {
		t.Fatal("End timed out")
	}
	mu.Lock()
	if len(order) != 1 {
		t.Fatalf("End returned before the work did: %v", order)
	}
	mu.Unlock()
	// Work that will not stop: End gives up after its timeout.
	stuck := NewLifetime()
	release := make(chan struct{})
	stuck.Go(func(context.Context) { <-release })
	if stuck.End(30 * time.Millisecond) {
		t.Fatal("End must report work that did not stop")
	}
	close(release)
}
