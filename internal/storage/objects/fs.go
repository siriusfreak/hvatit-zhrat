package objects

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"net/http"
	"os"
	"path"
	"path/filepath"
	"strings"
	"sync"
	"time"
)

// The fs backend (STORAGE_BACKEND=fs, STORAGE_DIR): photos as files under one directory of the server's own
// disk, for an instance too small to run an object store. A key is its path below the directory
// (meals/<user>/<sha256>.jpg, the same keys as in S3), so a store can move between the backends by copying
// the files (`mc mirror`, `aws s3 sync`) and nothing in the database changes.
//
//   - Every access goes through os.Root: no key, symbolic link or ".." can reach outside the directory.
//     Keys are checked on top of that: path segments of [A-Za-z0-9._-], none starting with a dot.
//   - Writes are atomic: the bytes go to a temporary file in the same directory (".tmp-…", which no key can
//     name), are synced, and are renamed into place; a reader sees the whole photo or none. Temporary files
//     a crash left behind are removed by a sweep after the first successful probe.
//   - The process needs write access to the directory; the files are made 0640, directories 0750.

const (
	fsDirPerm  = 0o750
	fsFilePerm = 0o640
	// fsMaxObject bounds what Get reads into memory: a stored photo is at most a few MiB.
	fsMaxObject = 64 << 20
	// fsMaxKey bounds a key's length (S3 allows 1024 bytes; ours are ~90).
	fsMaxKey = 512
	// fsTempPrefix starts the name of a file being written; fsStaleTemp is the age after which the sweep
	// takes one for a leftover of a crash.
	fsTempPrefix = ".tmp-"
	fsStaleTemp  = time.Hour
)

var errInvalidKey = errors.New("invalid object key")

// NewFS builds the client of a directory. It performs no I/O; EnsureBucket creates the directory and checks
// it is writable.
func NewFS(dir string) (*Client, error) {
	dir = strings.TrimSpace(dir)
	if dir == "" {
		return nil, errors.New("fs storage: no directory")
	}
	abs, err := filepath.Abs(dir)
	if err != nil {
		return nil, fmt.Errorf("fs storage %q: %w", dir, err)
	}
	if filepath.Dir(abs) == abs {
		return nil, fmt.Errorf("fs storage %q: the root of the filesystem is not a photo directory", dir)
	}
	return newClient(&fsBackend{dir: abs}), nil
}

type fsBackend struct {
	dir   string
	sweep sync.Once
	// now is time.Now; tests move it.
	now func() time.Time
}

func (b *fsBackend) kind() string     { return "fs" }
func (b *fsBackend) describe() string { return "fs " + b.dir }

func (b *fsBackend) clock() time.Time {
	if b.now != nil {
		return b.now()
	}
	return time.Now()
}

// open opens the directory as an os.Root for one operation, so a directory replaced or mounted after the
// start is the one used.
func (b *fsBackend) open() (*os.Root, error) {
	return os.OpenRoot(b.dir)
}

// checkKey accepts a relative slash-separated path of segments [A-Za-z0-9._-]+, none of them "." or "..",
// none starting with a dot (temporary files and hidden files can never be named).
func checkKey(key string) error {
	if key == "" || len(key) > fsMaxKey {
		return fmt.Errorf("%w: length %d", errInvalidKey, len(key))
	}
	for _, seg := range strings.Split(key, "/") {
		if seg == "" || seg[0] == '.' {
			return fmt.Errorf("%w: %q", errInvalidKey, key)
		}
		for i := 0; i < len(seg); i++ {
			c := seg[i]
			if !('a' <= c && c <= 'z' || 'A' <= c && c <= 'Z' || '0' <= c && c <= '9' || c == '.' || c == '_' || c == '-') {
				return fmt.Errorf("%w: %q", errInvalidKey, key)
			}
		}
	}
	return nil
}

func randomSuffix() string {
	var b [8]byte
	_, _ = rand.Read(b[:])
	return hex.EncodeToString(b[:])
}

func (b *fsBackend) probe(ctx context.Context) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	if err := os.MkdirAll(b.dir, fsDirPerm); err != nil {
		return err
	}
	root, err := b.open()
	if err != nil {
		return err
	}
	defer root.Close()
	// Writable: a file can be made and removed (a read-only mount or a wrong owner fails here, at startup,
	// rather than at the first photo).
	name := fsTempPrefix + "probe-" + randomSuffix()
	f, err := root.OpenFile(name, os.O_WRONLY|os.O_CREATE|os.O_EXCL, fsFilePerm)
	if err != nil {
		return fmt.Errorf("not writable: %w", err)
	}
	_, werr := f.Write([]byte("ok"))
	cerr := f.Close()
	rerr := root.Remove(name)
	if err := errors.Join(werr, cerr, rerr); err != nil {
		return fmt.Errorf("not writable: %w", err)
	}
	b.sweep.Do(func() { go b.sweepTemp() })
	return nil
}

func (b *fsBackend) put(ctx context.Context, key string, data []byte, _ string) error {
	if err := checkKey(key); err != nil {
		return fmt.Errorf("%w: %w", errRefused, err)
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	root, err := b.open()
	if err != nil {
		return err
	}
	defer root.Close()
	dir := path.Dir(key)
	if err := root.MkdirAll(dir, fsDirPerm); err != nil {
		return err
	}
	// Content addressing: a whole file under this key already holds these bytes.
	if fi, err := root.Lstat(key); err == nil && fi.Mode().IsRegular() && fi.Size() == int64(len(data)) {
		return nil
	}
	tmp := path.Join(dir, fsTempPrefix+randomSuffix())
	f, err := root.OpenFile(tmp, os.O_WRONLY|os.O_CREATE|os.O_EXCL, fsFilePerm)
	if err != nil {
		return err
	}
	_, werr := f.Write(data)
	serr := f.Sync()
	cerr := f.Close()
	if err := errors.Join(werr, serr, cerr); err != nil {
		_ = root.Remove(tmp)
		return err
	}
	if err := root.Rename(tmp, key); err != nil {
		_ = root.Remove(tmp)
		return err
	}
	// The rename itself is durable once the directory is synced (best effort: not every filesystem can).
	if d, err := root.Open(dir); err == nil {
		_ = d.Sync()
		_ = d.Close()
	}
	return nil
}

func (b *fsBackend) get(ctx context.Context, key string) ([]byte, string, error) {
	if err := checkKey(key); err != nil {
		return nil, "", fmt.Errorf("%w: %w", ErrNotFound, err)
	}
	if err := ctx.Err(); err != nil {
		return nil, "", err
	}
	root, err := b.open()
	if err != nil {
		return nil, "", err
	}
	defer root.Close()
	f, err := root.Open(key)
	if err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			return nil, "", fmt.Errorf("%s: %w", key, ErrNotFound)
		}
		return nil, "", keyError(root, err, ErrNotFound)
	}
	defer f.Close()
	fi, err := f.Stat()
	if err != nil {
		return nil, "", keyError(root, err, ErrNotFound)
	}
	if !fi.Mode().IsRegular() {
		return nil, "", fmt.Errorf("%s: not a file: %w", key, ErrNotFound)
	}
	if fi.Size() > fsMaxObject {
		return nil, "", fmt.Errorf("%w: %s is %d bytes, not a photo", ErrNotFound, key, fi.Size())
	}
	data, err := io.ReadAll(io.LimitReader(f, fsMaxObject+1))
	if err != nil {
		return nil, "", keyError(root, err, errRefused)
	}
	mime := mimeFromExt(key)
	if mime == "" {
		mime = http.DetectContentType(data)
	}
	return data, mime, nil
}

func (b *fsBackend) remove(ctx context.Context, key string) error {
	if err := checkKey(key); err != nil {
		return fmt.Errorf("%w: %w", errRefused, err)
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	root, err := b.open()
	if err != nil {
		return err
	}
	defer root.Close()
	fi, err := root.Lstat(key)
	switch {
	case errors.Is(err, fs.ErrNotExist):
		return nil
	case err != nil:
		return keyError(root, err, errRefused)
	case fi.IsDir():
		// A key names a photo, never a directory of them.
		return fmt.Errorf("%w: %s is a directory", errRefused, key)
	}
	if err := root.Remove(key); err != nil && !errors.Is(err, fs.ErrNotExist) {
		return keyError(root, err, errRefused)
	}
	return nil
}

// keyError classifies a failed read or delete: while the directory itself is fine, the failure belongs to
// this key (a link that points outside, which os.Root refuses, a file without read permission) and is
// marked as kind (ErrNotFound for a read: the object cannot be had; errRefused for a delete), not an
// outage; otherwise the storage is down.
func keyError(root *os.Root, err, kind error) error {
	if _, serr := root.Stat("."); serr == nil {
		return fmt.Errorf("%w: %w", kind, err)
	}
	return err
}

// sweepTemp removes the temporary files that writes interrupted by a crash left behind (older than
// fsStaleTemp, so a write in progress is never touched). It runs once, after the first successful probe.
func (b *fsBackend) sweepTemp() {
	root, err := b.open()
	if err != nil {
		return
	}
	defer root.Close()
	cutoff := b.clock().Add(-fsStaleTemp)
	_ = fs.WalkDir(root.FS(), ".", func(p string, d fs.DirEntry, err error) error {
		if err != nil {
			return nil // unreadable part of the tree: skip it, the sweep is best effort
		}
		if d.IsDir() || !strings.HasPrefix(d.Name(), fsTempPrefix) {
			return nil
		}
		if info, err := d.Info(); err == nil && info.ModTime().Before(cutoff) {
			_ = root.Remove(p)
		}
		return nil
	})
}
