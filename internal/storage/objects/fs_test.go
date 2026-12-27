package objects

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"
)

func newTestFS(t *testing.T) (*Client, string) {
	t.Helper()
	dir := filepath.Join(t.TempDir(), "photos")
	c, err := NewFS(dir)
	if err != nil {
		t.Fatal(err)
	}
	if err := c.EnsureBucket(context.Background()); err != nil {
		t.Fatalf("probe: %v", err)
	}
	return c, dir
}

// tempFiles lists what writes left behind under dir.
func tempFiles(t *testing.T, dir string) []string {
	t.Helper()
	var out []string
	_ = filepath.WalkDir(dir, func(p string, d fs.DirEntry, err error) error {
		if err == nil && strings.HasPrefix(d.Name(), fsTempPrefix) {
			out = append(out, p)
		}
		return nil
	})
	return out
}

func TestFSRoundTrip(t *testing.T) {
	c, dir := newTestFS(t)
	ctx := context.Background()
	if c.Kind() != "fs" || !strings.Contains(c.Describe(), dir) || !c.Available() {
		t.Fatalf("kind %q describe %q available %v", c.Kind(), c.Describe(), c.Available())
	}
	if fi, err := os.Stat(dir); err != nil || !fi.IsDir() {
		t.Fatalf("the probe creates the directory: %v", err)
	}

	data := []byte("not really a jpeg, the storage does not care")
	key, err := c.PutPhoto(ctx, -5, data, "image/jpeg")
	if err != nil {
		t.Fatal(err)
	}
	sum := sha256.Sum256(data)
	if want := "meals/-5/" + hex.EncodeToString(sum[:]) + ".jpg"; key != want || key != PhotoKey(-5, data, "image/jpeg") {
		t.Fatalf("key %q, want %q (the same content-addressed key as in S3)", key, want)
	}
	onDisk, err := os.ReadFile(filepath.Join(dir, filepath.FromSlash(key)))
	if err != nil || !bytes.Equal(onDisk, data) {
		t.Fatalf("the file under the key: %v", err)
	}
	got, mime, err := c.Get(ctx, key)
	if err != nil || !bytes.Equal(got, data) || mime != "image/jpeg" {
		t.Fatalf("Get: %q %q %v", got, mime, err)
	}

	// The same photo again: the same key, nothing written twice, no temporary file left.
	if again, err := c.PutPhoto(ctx, -5, data, "image/jpeg"); err != nil || again != key {
		t.Fatalf("idempotent put: %q %v", again, err)
	}
	if left := tempFiles(t, dir); len(left) != 0 {
		t.Fatalf("temporary files left: %v", left)
	}

	png := []byte("\x89PNG\r\n\x1a\n" + strings.Repeat("\x00", 32))
	pkey, err := c.PutPhoto(ctx, 7, png, "image/png")
	if err != nil || !strings.HasSuffix(pkey, ".png") {
		t.Fatalf("png: %q %v", pkey, err)
	}
	if _, mime, err := c.Get(ctx, pkey); err != nil || mime != "image/png" {
		t.Fatalf("png type: %q %v", mime, err)
	}

	if err := c.Delete(ctx, key); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(dir, filepath.FromSlash(key))); !errors.Is(err, fs.ErrNotExist) {
		t.Fatalf("deleted file still there: %v", err)
	}
	if err := c.Delete(ctx, key); err != nil {
		t.Fatalf("deleting a missing key is not an error (as in S3): %v", err)
	}
	if _, _, err := c.Get(ctx, key); !errors.Is(err, ErrNotFound) {
		t.Fatalf("Get of a deleted key: %v, want ErrNotFound", err)
	}
	if !c.Available() {
		t.Fatal("a missing object is not an outage")
	}
	n, failed := c.DeleteMany(ctx, []string{pkey, "meals/7/none.jpg"})
	if n != 2 || len(failed) != 0 {
		t.Fatalf("DeleteMany: %d %v", n, failed)
	}
}

// A key without one of our extensions is served with the type its bytes have.
func TestFSContentTypeBySniffing(t *testing.T) {
	c, dir := newTestFS(t)
	png := []byte("\x89PNG\r\n\x1a\n" + strings.Repeat("\x00", 32))
	if err := os.MkdirAll(filepath.Join(dir, "meals", "1"), 0o750); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "meals", "1", "legacy"), png, 0o640); err != nil {
		t.Fatal(err)
	}
	if _, mime, err := c.Get(context.Background(), "meals/1/legacy"); err != nil || mime != "image/png" {
		t.Fatalf("sniffed type %q %v", mime, err)
	}
}

func TestPhotoKeyIsTheSameForEveryBackend(t *testing.T) {
	data := []byte{1, 2, 3}
	sum := sha256.Sum256(data)
	hexed := hex.EncodeToString(sum[:])
	for mime, ext := range map[string]string{"image/jpeg": ".jpg", "": ".jpg", "image/png": ".png", "image/webp": ".webp", "image/heic": ""} {
		if got, want := PhotoKey(304, data, mime), fmt.Sprintf("meals/304/%s%s", hexed, ext); got != want {
			t.Errorf("PhotoKey(%q) = %q, want %q", mime, got, want)
		}
	}
}

// Security: no key reaches outside the directory — not with "..", not as an absolute path, not through a
// symbolic link — and no key names a temporary or hidden file. Such keys read as missing and are refused
// for deletion, without marking the storage down.
func TestFSPathTraversal(t *testing.T) {
	c, dir := newTestFS(t)
	ctx := context.Background()
	outside := filepath.Join(filepath.Dir(dir), "outside")
	if err := os.MkdirAll(outside, 0o750); err != nil {
		t.Fatal(err)
	}
	secret := []byte("the operator's secret")
	if err := os.WriteFile(filepath.Join(outside, "secret.jpg"), secret, 0o640); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Join(dir, "meals", "1"), 0o750); err != nil {
		t.Fatal(err)
	}
	// Links planted inside the directory: one relative, one absolute, both pointing out of it.
	if err := os.Symlink("../../../outside", filepath.Join(dir, "meals", "1", "rel")); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(filepath.Join(outside, "secret.jpg"), filepath.Join(dir, "meals", "1", "abs.jpg")); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "meals", "1", ".tmp-half"), []byte("half"), 0o640); err != nil {
		t.Fatal(err)
	}

	for _, key := range []string{
		"../outside/secret.jpg", "meals/../../outside/secret.jpg", filepath.Join(outside, "secret.jpg"), "/etc/passwd",
		"meals/1/rel/secret.jpg", "meals/1/abs.jpg", "meals//1/x.jpg", "meals/1/.tmp-half", ".probe", "meals\\1\\x.jpg",
		"meals/1/x y.jpg", "meals/1/x\x00.jpg", "meals/1/./x.jpg", "", strings.Repeat("a", fsMaxKey+1),
	} {
		data, _, err := c.Get(ctx, key)
		if err == nil || bytes.Contains(data, secret) {
			t.Errorf("Get(%q) = %q, %v: must fail", key, data, err)
		}
		if err := c.Delete(ctx, key); err == nil && !strings.Contains(key, "abs.jpg") {
			// Deleting the planted absolute link itself would be harmless (it removes the link, never the
			// target), but every other key must be refused or missing.
			if _, statErr := os.Lstat(filepath.Join(dir, filepath.FromSlash(key))); statErr == nil {
				t.Errorf("Delete(%q) succeeded on something that exists", key)
			}
		}
	}
	if got, err := os.ReadFile(filepath.Join(outside, "secret.jpg")); err != nil || !bytes.Equal(got, secret) {
		t.Fatalf("the file outside must be untouched: %v", err)
	}
	if !c.Available() {
		t.Fatal("refused keys are not an outage")
	}
	// A key that names a directory is not deleted either.
	if err := c.Delete(ctx, "meals/1"); err == nil {
		t.Fatal("a directory is not an object")
	}
	if fi, err := os.Stat(filepath.Join(dir, "meals", "1")); err != nil || !fi.IsDir() {
		t.Fatalf("the directory must stay: %v", err)
	}
}

// Writers at the same time, of the same and of different photos: every file whole, nothing half-written left.
func TestFSConcurrentWrites(t *testing.T) {
	c, dir := newTestFS(t)
	ctx := context.Background()
	var wg sync.WaitGroup
	keys := make([]string, 32)
	errs := make([]error, 32)
	for i := range 32 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			data := bytes.Repeat([]byte{byte(i % 4)}, 256<<10) // 4 distinct photos, 8 writers each
			keys[i], errs[i] = c.PutPhoto(ctx, 1, data, "image/jpeg")
		}()
	}
	wg.Wait()
	for i := range 32 {
		if errs[i] != nil {
			t.Fatalf("writer %d: %v", i, errs[i])
		}
		got, _, err := c.Get(ctx, keys[i])
		if err != nil || !bytes.Equal(got, bytes.Repeat([]byte{byte(i % 4)}, 256<<10)) {
			t.Fatalf("photo %d is not whole: %d bytes, %v", i, len(got), err)
		}
	}
	if left := tempFiles(t, dir); len(left) != 0 {
		t.Fatalf("temporary files left: %v", left)
	}
}

// A directory the server cannot write is a storage that is down: found at the probe, not at the first photo.
func TestFSNotWritable(t *testing.T) {
	if os.Geteuid() == 0 {
		t.Skip("root writes everywhere")
	}
	dir := filepath.Join(t.TempDir(), "ro")
	if err := os.MkdirAll(dir, 0o500); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = os.Chmod(dir, 0o700) })
	c, err := NewFS(dir)
	if err != nil {
		t.Fatal(err)
	}
	if err := c.EnsureBucket(context.Background()); err == nil || c.Available() {
		t.Fatalf("a read-only directory: %v, available %v", err, c.Available())
	}
	if _, err := c.PutPhoto(context.Background(), 1, []byte("x"), "image/jpeg"); !errors.Is(err, ErrUnavailable) {
		t.Fatalf("PutPhoto while down: %v", err)
	}

	if _, err := NewFS(""); err == nil {
		t.Fatal("no directory")
	}
	if _, err := NewFS("/"); err == nil {
		t.Fatal("the filesystem root")
	}
}

// What a crash left half-written goes at the first probe; a write in progress (a fresh file) stays.
func TestFSSweepsStaleTemporaryFiles(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "photos")
	if err := os.MkdirAll(filepath.Join(dir, "meals", "3"), 0o750); err != nil {
		t.Fatal(err)
	}
	stale := filepath.Join(dir, "meals", "3", fsTempPrefix+"crashed")
	fresh := filepath.Join(dir, "meals", "3", fsTempPrefix+"writing")
	for _, p := range []string{stale, fresh} {
		if err := os.WriteFile(p, []byte("half"), 0o640); err != nil {
			t.Fatal(err)
		}
	}
	old := time.Now().Add(-2 * fsStaleTemp)
	if err := os.Chtimes(stale, old, old); err != nil {
		t.Fatal(err)
	}
	c, err := NewFS(dir)
	if err != nil {
		t.Fatal(err)
	}
	if err := c.EnsureBucket(context.Background()); err != nil {
		t.Fatal(err)
	}
	deadline := time.Now().Add(5 * time.Second)
	for {
		if _, err := os.Stat(stale); errors.Is(err, fs.ErrNotExist) {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("the stale temporary file was not swept")
		}
		time.Sleep(10 * time.Millisecond)
	}
	if _, err := os.Stat(fresh); err != nil {
		t.Fatalf("a write in progress must stay: %v", err)
	}
}
