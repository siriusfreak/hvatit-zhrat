package objects

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"sync"
	"testing"
)

// fakeS3 answers the two requests Delete needs: HEAD of the bucket (the availability probe) and DELETE of a
// key. Keys under "broken/" are refused (403), which says nothing about the backend being down.
type fakeS3 struct {
	mu      sync.Mutex
	deleted []string
}

func (f *fakeS3) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	path := strings.TrimPrefix(r.URL.Path, "/foodbot")
	switch {
	case r.Method == http.MethodHead && (path == "" || path == "/"):
		w.WriteHeader(http.StatusOK)
	case r.Method == http.MethodDelete && strings.HasPrefix(path, "/broken/"):
		w.Header().Set("Content-Type", "application/xml")
		w.WriteHeader(http.StatusForbidden)
		_, _ = w.Write([]byte(`<?xml version="1.0" encoding="UTF-8"?><Error><Code>AccessDenied</Code><Message>no</Message></Error>`))
	case r.Method == http.MethodDelete:
		f.mu.Lock()
		f.deleted = append(f.deleted, strings.TrimPrefix(path, "/"))
		f.mu.Unlock()
		w.WriteHeader(http.StatusNoContent)
	default:
		http.Error(w, "unexpected "+r.Method+" "+r.URL.Path, http.StatusBadRequest)
	}
}

func TestDelete(t *testing.T) {
	fake := &fakeS3{}
	srv := httptest.NewServer(fake)
	defer srv.Close()
	u, _ := url.Parse(srv.URL)
	c, err := New(Config{Endpoint: u.Host, AccessKey: "a", SecretKey: "b", Bucket: "foodbot", Region: "us-east-1"})
	if err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	if err := c.EnsureBucket(ctx); err != nil {
		t.Fatalf("probe: %v", err)
	}

	if err := c.Delete(ctx, "meals/-17/abc.jpg"); err != nil {
		t.Fatalf("Delete: %v", err)
	}
	n, failed := c.DeleteMany(ctx, []string{"meals/1/a.jpg", "broken/b.jpg", "meals/1/c.jpg"})
	if n != 2 || len(failed) != 1 || failed["broken/b.jpg"] == nil {
		t.Fatalf("DeleteMany: deleted %d, failed %v", n, failed)
	}
	if !c.Available() {
		t.Fatal("a refused request is not an outage")
	}
	fake.mu.Lock()
	got := strings.Join(fake.deleted, ",")
	fake.mu.Unlock()
	for _, want := range []string{"meals/-17/abc.jpg", "meals/1/a.jpg", "meals/1/c.jpg"} {
		if !strings.Contains(got, want) {
			t.Errorf("%s not deleted: %s", want, got)
		}
	}
	if n, failed := c.DeleteMany(ctx, nil); n != 0 || len(failed) != 0 {
		t.Fatalf("nothing to delete: %d %v", n, failed)
	}

	// Known-down: no network, ErrUnavailable for every key.
	c.record(errors.New("503"))
	n, failed = c.DeleteMany(ctx, []string{"meals/1/x.jpg", "meals/1/y.jpg"})
	if n != 0 || len(failed) != 2 || !errors.Is(failed["meals/1/x.jpg"], ErrUnavailable) {
		t.Fatalf("while down: %d %v", n, failed)
	}
}
