package photos

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"errors"
	"fmt"
	"hash/crc32"
	"image"
	"image/color"
	"image/gif"
	"image/jpeg"
	"image/png"
	"log/slog"
	"os"
	"runtime"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/storage/objects"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// memObjects is an in-memory photo storage with the key layout of
// objects.Client (meals/<user>/<sha256><ext>).
type memObjects struct {
	mu   sync.Mutex
	objs map[string][]byte
	mime map[string]string
	puts int
	gets int
	down bool
}

func newMemObjects() *memObjects {
	return &memObjects{objs: map[string][]byte{}, mime: map[string]string{}}
}

func (m *memObjects) PutPhoto(_ context.Context, userID int64, data []byte, mime string) (string, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.down {
		return "", objects.ErrUnavailable
	}
	m.puts++
	sum := sha256.Sum256(data)
	ext := map[string]string{"image/png": ".png", "image/webp": ".webp", "image/jpeg": ".jpg"}[mime]
	key := fmt.Sprintf("meals/%d/%s%s", userID, hex.EncodeToString(sum[:]), ext)
	m.objs[key] = append([]byte(nil), data...)
	m.mime[key] = mime
	return key, nil
}

func (m *memObjects) Get(_ context.Context, key string) ([]byte, string, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.down {
		return nil, "", objects.ErrUnavailable
	}
	m.gets++
	data, ok := m.objs[key]
	if !ok {
		return nil, "", ErrObjectMissing
	}
	return data, m.mime[key], nil
}

func (m *memObjects) counts() (int, int) {
	m.mu.Lock()
	defer m.mu.Unlock()
	return m.puts, m.gets
}

// testEnv is a store on the test database, a raw connection for fixtures and
// the users it created (deleted at the end, their rows cascade).
type testEnv struct {
	db   *postgres.Store
	conn *pgx.Conn
}

func newEnv(t *testing.T) *testEnv {
	t.Helper()
	url := os.Getenv("FOODBOT_TEST_DATABASE_URL")
	if url == "" {
		t.Skip("FOODBOT_TEST_DATABASE_URL is not set")
	}
	ctx := context.Background()
	db, err := postgres.NewStore(ctx, url)
	if err != nil {
		t.Fatalf("NewStore: %v", err)
	}
	conn, err := pgx.Connect(ctx, url)
	if err != nil {
		t.Fatalf("connect: %v", err)
	}
	t.Cleanup(func() { _ = conn.Close(context.Background()); _ = db.Close() })
	return &testEnv{db: db, conn: conn}
}

var userSeq = time.Now().UnixNano() % 1_000_000

func (e *testEnv) user(t *testing.T) int64 {
	t.Helper()
	userSeq++
	id := -(7_000_000_000 + userSeq) // app-only ids are negative
	if err := e.db.EnsureUserApproved(context.Background(), domain.User{TGUserID: id, FirstName: "photos-test"}); err != nil {
		t.Fatalf("seed user: %v", err)
	}
	t.Cleanup(func() {
		_, _ = e.conn.Exec(context.Background(), `DELETE FROM water_entries WHERE tg_user_id = $1`, id)
		_, _ = e.conn.Exec(context.Background(), `DELETE FROM users WHERE tg_user_id = $1`, id)
	})
	return id
}

func jpegOf(t *testing.T, w, h int, fill color.Color) []byte {
	t.Helper()
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			img.Set(x, y, fill)
		}
	}
	// A marker in the top-left quarter, to see where it ends up.
	for y := 0; y < h/4; y++ {
		for x := 0; x < w/4; x++ {
			img.Set(x, y, color.RGBA{R: 255, A: 255})
		}
	}
	var buf bytes.Buffer
	if err := jpeg.Encode(&buf, img, &jpeg.Options{Quality: 90}); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

// withOrientation splices an APP1 Exif segment with an orientation tag right
// after the SOI marker of a JPEG.
func withOrientation(data []byte, orient int, bigEndian bool) []byte {
	var bo binary.AppendByteOrder = binary.LittleEndian
	tiff := []byte("II*\x00")
	if bigEndian {
		bo = binary.BigEndian
		tiff = []byte("MM\x00*")
	}
	tiff = bo.AppendUint32(tiff, 8)      // IFD0 offset
	tiff = bo.AppendUint16(tiff, 1)      // one entry
	tiff = bo.AppendUint16(tiff, 0x0112) // Orientation
	tiff = bo.AppendUint16(tiff, 3)      // SHORT
	tiff = bo.AppendUint32(tiff, 1)      // count
	tiff = bo.AppendUint16(tiff, uint16(orient))
	tiff = append(tiff, 0, 0)       // padding of the value field
	tiff = bo.AppendUint32(tiff, 0) // no next IFD
	seg := append([]byte("Exif\x00\x00"), tiff...)
	out := append([]byte{0xFF, 0xD8, 0xFF, 0xE1}, byte((len(seg)+2)>>8), byte(len(seg)+2))
	out = append(out, seg...)
	return append(out, data[2:]...)
}

// pngHeader is a PNG that only claims its size: DecodeConfig reads no further.
func pngHeader(w, h int) []byte {
	ihdr := binary.BigEndian.AppendUint32(nil, uint32(w))
	ihdr = binary.BigEndian.AppendUint32(ihdr, uint32(h))
	ihdr = append(ihdr, 8, 2, 0, 0, 0)
	chunk := append([]byte("IHDR"), ihdr...)
	out := []byte("\x89PNG\r\n\x1a\n")
	out = binary.BigEndian.AppendUint32(out, uint32(len(ihdr)))
	out = append(out, chunk...)
	return binary.BigEndian.AppendUint32(out, crc32.ChecksumIEEE(chunk))
}

func kindOf(err error) Kind {
	var pe *Error
	if errors.As(err, &pe) {
		return pe.Kind
	}
	return 0
}

func TestUploadIdempotentAndDeduplicated(t *testing.T) {
	env := newEnv(t)
	objs := newMemObjects()
	svc := New(env.db, objs, slog.Default())
	ctx := context.Background()
	user := env.user(t)
	data := jpegOf(t, 640, 480, color.RGBA{G: 200, A: 255})
	taken := time.Date(2026, 12, 26, 13, 5, 0, 0, time.UTC)

	p, dup, err := svc.Upload(ctx, user, UploadInput{ClientPhotoID: "c-1", Data: data, Mime: "image/jpeg", TakenAt: taken, Origin: "auto", Hint: "food"})
	if err != nil || dup {
		t.Fatalf("first upload: %+v dup=%v err=%v", p, dup, err)
	}
	if !strings.HasPrefix(p.Key, fmt.Sprintf("meals/%d/", user)) || p.Width != 640 || p.Height != 480 || !p.TakenAt.Equal(taken) {
		t.Fatalf("stored photo: %+v", p)
	}
	if stored := objs.objs[p.Key]; !bytes.Equal(stored, data) {
		t.Error("a small JPEG must be stored as it came")
	}

	// The same id again (a retry after a lost answer): no second object.
	again, dup, err := svc.Upload(ctx, user, UploadInput{ClientPhotoID: "c-1", Data: data})
	if err != nil || !dup || again.Key != p.Key {
		t.Fatalf("retry: %+v dup=%v err=%v", again, dup, err)
	}
	// The same bytes under a new id: deduplicated, the new id remembered.
	other, dup, err := svc.Upload(ctx, user, UploadInput{ClientPhotoID: "c-2", Data: data})
	if err != nil || !dup || other.Key != p.Key || !other.TakenAt.Equal(taken) {
		t.Fatalf("same bytes: %+v dup=%v err=%v", other, dup, err)
	}
	if puts, _ := objs.counts(); puts != 1 {
		t.Errorf("objects stored: %d, want 1", puts)
	}
	if u, err := env.db.UploadByClientID(ctx, user, "c-2"); err != nil || u.ObjectKey != p.Key {
		t.Errorf("second id not recorded: %+v %v", u, err)
	}
	// Another user's identical bytes are their own object.
	user2 := env.user(t)
	theirs, dup, err := svc.Upload(ctx, user2, UploadInput{ClientPhotoID: "c-1", Data: data})
	if err != nil || dup || theirs.Key == p.Key {
		t.Fatalf("other user: %+v dup=%v err=%v", theirs, dup, err)
	}
}

func TestUploadValidation(t *testing.T) {
	env := newEnv(t)
	objs := newMemObjects()
	svc := New(env.db, objs, slog.Default())
	ctx := context.Background()
	user := env.user(t)

	var gifBuf bytes.Buffer
	_ = gif.Encode(&gifBuf, image.NewPaletted(image.Rect(0, 0, 4, 4), []color.Color{color.Black, color.White}), nil)
	heic := append([]byte{0, 0, 0, 0x18}, []byte("ftypheic\x00\x00\x00\x00mif1heic")...)

	cases := []struct {
		name string
		data []byte
		kind Kind
		msg  string
	}{
		{"HEIC is refused with a hint to convert", heic, KindInvalid, msgHEIC.RU},
		{"AVIF too", append([]byte{0, 0, 0, 0x1c}, []byte("ftypavif\x00\x00\x00\x00avifmif1")...), KindInvalid, msgHEIC.RU},
		{"GIF is not a photo format here", gifBuf.Bytes(), KindInvalid, msgFormat.RU},
		{"text", []byte("definitely not an image"), KindInvalid, msgFormat.RU},
		{"a broken JPEG", append([]byte{0xFF, 0xD8, 0xFF, 0xE0}, bytes.Repeat([]byte{7}, 64)...), KindInvalid, msgBroken.RU},
		{"empty", nil, KindInvalid, msgEmpty.RU},
		{"over 8 MiB", append(jpegOf(t, 8, 8, color.White), make([]byte, MaxBytes)...), KindTooLarge, msgTooBig.RU},
		{"a decompression bomb", pngHeader(6000, 5000), KindTooLarge, msgTooManyPx.RU},
	}
	for i, c := range cases {
		_, _, err := svc.Upload(ctx, user, UploadInput{ClientPhotoID: fmt.Sprintf("bad-%d", i), Data: c.data, Mime: "image/jpeg"})
		var pe *Error
		if !errors.As(err, &pe) || pe.Kind != c.kind || pe.Msg.RU != c.msg {
			t.Errorf("%s: got %v, want kind %d %q", c.name, err, c.kind, c.msg)
		}
	}
	if _, _, err := svc.Upload(ctx, user, UploadInput{ClientPhotoID: " ", Data: jpegOf(t, 8, 8, color.White)}); kindOf(err) != KindInvalid {
		t.Errorf("missing id: %v", err)
	}
	if puts, _ := objs.counts(); puts != 0 {
		t.Errorf("refused uploads reached the storage: %d", puts)
	}

	// Storage down: UNAVAILABLE, and nothing recorded.
	objs.down = true
	_, _, err := svc.Upload(ctx, user, UploadInput{ClientPhotoID: "down-1", Data: jpegOf(t, 16, 16, color.White)})
	var pe *Error
	if !errors.As(err, &pe) || pe.Kind != KindUnavailable || pe.Msg != msgStorageDown || !IsStorageDown(err) {
		t.Fatalf("storage down: %v", err)
	}
	if _, err := env.db.UploadByClientID(ctx, user, "down-1"); !errors.Is(err, postgres.ErrUploadNotFound) {
		t.Errorf("a failed upload left a row: %v", err)
	}
	// And without any storage configured.
	if _, _, err := New(env.db, nil, nil).Upload(ctx, user, UploadInput{ClientPhotoID: "none-1", Data: jpegOf(t, 16, 16, color.White)}); kindOf(err) != KindUnavailable {
		t.Errorf("no storage: %v", err)
	}
}

func TestUploadReencodesLargePhotos(t *testing.T) {
	env := newEnv(t)
	objs := newMemObjects()
	svc := New(env.db, objs, slog.Default())
	ctx := context.Background()
	user := env.user(t)

	big := jpegOf(t, 3000, 2000, color.RGBA{B: 200, A: 255})
	p, _, err := svc.Upload(ctx, user, UploadInput{ClientPhotoID: "big", Data: big})
	if err != nil {
		t.Fatal(err)
	}
	if p.Width != 2576 || p.Height != 1717 || p.Mime != "image/jpeg" {
		t.Fatalf("re-encoded size: %+v", p)
	}
	cfg, format, err := image.DecodeConfig(bytes.NewReader(objs.objs[p.Key]))
	if err != nil || format != "jpeg" || cfg.Width != 2576 || cfg.Height != 1717 {
		t.Fatalf("stored object: %+v %s %v", cfg, format, err)
	}

	// A sideways phone photo (EXIF orientation 6) is stored upright.
	sideways := withOrientation(jpegOf(t, 3000, 2000, color.RGBA{B: 200, A: 255}), 6, true)
	if o := jpegOrientation(sideways); o != 6 {
		t.Fatalf("orientation read back: %d", o)
	}
	p, _, err = svc.Upload(ctx, user, UploadInput{ClientPhotoID: "sideways", Data: sideways})
	if err != nil {
		t.Fatal(err)
	}
	if p.Width != 1717 || p.Height != 2576 {
		t.Fatalf("upright size: %+v", p)
	}
	img, err := jpeg.Decode(bytes.NewReader(objs.objs[p.Key]))
	if err != nil {
		t.Fatal(err)
	}
	// The red marker was top-left in the stored orientation; turned 90°
	// clockwise it is top-right.
	if !reddish(img.At(img.Bounds().Dx()-20, 20)) || reddish(img.At(20, 20)) {
		t.Errorf("orientation not applied: top-left %v, top-right %v", img.At(20, 20), img.At(img.Bounds().Dx()-20, 20))
	}
	// A small sideways photo is kept as is, its size reported upright.
	small := withOrientation(jpegOf(t, 400, 300, color.White), 8, false)
	p, _, err = svc.Upload(ctx, user, UploadInput{ClientPhotoID: "small-sideways", Data: small})
	if err != nil || p.Width != 300 || p.Height != 400 || !bytes.Equal(objs.objs[p.Key], small) {
		t.Fatalf("small sideways: %+v %v", p, err)
	}

	// A file over 5 MiB within the edge limit (a PNG of a detailed scene) is
	// too big for the vision model as it is: re-encoded, its size kept.
	var pngBuf bytes.Buffer
	if err := png.Encode(&pngBuf, noise(1600, 1200, 1)); err != nil {
		t.Fatal(err)
	}
	if n := pngBuf.Len(); n <= MaxStoredBytes || n > MaxBytes {
		t.Fatalf("fixture: %d bytes, want between %d and %d", n, MaxStoredBytes, MaxBytes)
	}
	p, _, err = svc.Upload(ctx, user, UploadInput{ClientPhotoID: "heavy-png", Data: pngBuf.Bytes()})
	if err != nil {
		t.Fatal(err)
	}
	stored := objs.objs[p.Key]
	cfg, format, err = image.DecodeConfig(bytes.NewReader(stored))
	if err != nil || format != "jpeg" || p.Mime != "image/jpeg" || len(stored) > MaxStoredBytes ||
		cfg.Width != 1600 || cfg.Height != 1200 || p.Width != 1600 || p.Height != 1200 {
		t.Fatalf("heavy PNG stored as %s, %d bytes, %dx%d (%+v): %v", format, len(stored), cfg.Width, cfg.Height, p, err)
	}
}

// noise is an opaque image of random pixels: nothing compresses it.
func noise(w, h int, seed uint64) *image.RGBA {
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	x := seed*0x9E3779B97F4A7C15 + 1
	for i := 0; i < len(img.Pix); i += 4 {
		x ^= x << 13
		x ^= x >> 7
		x ^= x << 17
		img.Pix[i], img.Pix[i+1], img.Pix[i+2], img.Pix[i+3] = byte(x), byte(x>>8), byte(x>>16), 255
	}
	return img
}

// The encode ladder goes down in size and quality until the JPEG fits.
func TestRenderFittingLadder(t *testing.T) {
	var buf bytes.Buffer
	if err := jpeg.Encode(&buf, noise(900, 600, 2), &jpeg.Options{Quality: 95}); err != nil {
		t.Fatal(err)
	}
	data := buf.Bytes()
	steps := []encodeStep{{600, 85}, {450, 75}, {300, 70}}
	first, w, h, err := renderFitting(data, 1, steps, 0)
	if err != nil || w != 600 || h != 400 {
		t.Fatalf("first step: %dx%d %v", w, h, err)
	}
	second, w, h, err := renderFitting(data, 1, steps, len(first)-1)
	if err != nil || w != 450 || h != 300 || len(second) >= len(first) {
		t.Fatalf("second step: %dx%d, %d bytes (first %d): %v", w, h, len(second), len(first), err)
	}
	if _, _, _, err := renderFitting(data, 1, steps, 1); kindOf(err) != KindTooLarge {
		t.Fatalf("nothing fits: %v", err)
	}
	if encodeSteps[0].edge != MaxLongEdge || encodeSteps[0].quality != JPEGQuality {
		t.Errorf("uploads must first try the vision model's edge at the usual quality: %+v", encodeSteps[0])
	}
}

func reddish(c color.Color) bool {
	r, g, b, _ := c.RGBA()
	return r > 0xc000 && g < 0x4000 && b < 0x4000
}

func TestGetPhotoAuthorisationAndScaling(t *testing.T) {
	env := newEnv(t)
	objs := newMemObjects()
	svc := New(env.db, objs, slog.Default())
	ctx := context.Background()
	owner, stranger := env.user(t), env.user(t)

	// A transparent PNG: served as JPEG on white.
	rgba := image.NewNRGBA(image.Rect(0, 0, 800, 400))
	var pngBuf bytes.Buffer
	if err := png.Encode(&pngBuf, rgba); err != nil {
		t.Fatal(err)
	}
	p, _, err := svc.Upload(ctx, owner, UploadInput{ClientPhotoID: "png", Data: pngBuf.Bytes()})
	if err != nil {
		t.Fatal(err)
	}
	img, err := svc.Get(ctx, owner, p.Key, 320)
	if err != nil {
		t.Fatalf("Get: %v", err)
	}
	if img.Mime != "image/jpeg" || img.Width != 320 || img.Height != 160 {
		t.Fatalf("thumbnail: %s %dx%d", img.Mime, img.Width, img.Height)
	}
	dec, err := jpeg.Decode(bytes.NewReader(img.Data))
	if err != nil {
		t.Fatal(err)
	}
	if r, g, b, _ := dec.At(100, 80).RGBA(); r < 0xf000 || g < 0xf000 || b < 0xf000 {
		t.Errorf("transparency must become white: %v", dec.At(100, 80))
	}

	// A JPEG that fits is served as stored; the cache answers the repeat.
	jp, _, err := svc.Upload(ctx, owner, UploadInput{ClientPhotoID: "jpg", Data: jpegOf(t, 300, 200, color.White)})
	if err != nil {
		t.Fatal(err)
	}
	full, err := svc.Get(ctx, owner, jp.Key, 0)
	if err != nil || !bytes.Equal(full.Data, objs.objs[jp.Key]) || full.Width != 300 {
		t.Fatalf("original: %v", err)
	}
	_, getsBefore := objs.counts()
	if _, err := svc.Get(ctx, owner, jp.Key, 0); err != nil {
		t.Fatal(err)
	}
	if _, gets := objs.counts(); gets != getsBefore {
		t.Errorf("a cached photo went to the storage again")
	}

	// Someone else's key is NOT_FOUND, and so is a key that walks away.
	for _, key := range []string{p.Key, "meals/1/../x.jpg", "", "meals/" + fmt.Sprint(owner) + "/x\n.jpg"} {
		if _, err := svc.Get(ctx, stranger, key, 320); kindOf(err) != KindNotFound {
			t.Errorf("stranger reading %q: %v", key, err)
		}
	}
	// A key with a foreign prefix that the user owns through an upload row
	// (photos of a merged account keep the old id in their keys) …
	if _, _, err := env.db.UploadInsert(ctx, postgres.Upload{UserID: stranger, ClientPhotoID: "merged", SHA256: "x",
		ObjectKey: p.Key, Mime: "image/png", Width: 800, Height: 400}); err != nil {
		t.Fatal(err)
	}
	if _, err := svc.Get(ctx, stranger, p.Key, 320); err != nil {
		t.Errorf("merged upload: %v", err)
	}
	// … or through one of their meals (old Telegram photos have no upload).
	tgKey := fmt.Sprintf("meals/%d/telegram.jpg", 424242)
	objs.objs[tgKey], objs.mime[tgKey] = jpegOf(t, 64, 64, color.White), "image/jpeg"
	meal := domain.MealEntry{TGUserID: owner, EatenAt: time.Now(), Description: "Борщ", Source: domain.SourcePhoto,
		Items: []domain.MealItem{{Name: "Борщ", Grams: 300, Kcal: 210}}, ImageKeys: []string{tgKey}}
	if _, err := env.db.InsertMeal(ctx, meal); err != nil {
		t.Fatal(err)
	}
	if _, err := svc.Get(ctx, owner, tgKey, 0); err != nil {
		t.Errorf("meal photo: %v", err)
	}
	if _, err := svc.Get(ctx, stranger, tgKey, 0); kindOf(err) != KindNotFound {
		t.Errorf("someone else's meal photo: %v", err)
	}
	// A missing object under the user's own prefix: NOT_FOUND, not an outage.
	if _, err := svc.Get(ctx, owner, fmt.Sprintf("meals/%d/nothing.jpg", owner), 0); kindOf(err) != KindNotFound {
		t.Errorf("missing object: %v", err)
	}
	// Storage down: UNAVAILABLE, said about showing the photo, not about a
	// queue of uploads (a cached thumbnail still comes back).
	objs.down = true
	_, err = svc.Get(ctx, owner, fmt.Sprintf("meals/%d/other.jpg", owner), 320)
	var pe *Error
	if !errors.As(err, &pe) || pe.Kind != KindUnavailable || pe.Msg != msgStorageRead {
		t.Errorf("storage down: %v", err)
	}
	if _, err := svc.Get(ctx, owner, p.Key, 320); err != nil {
		t.Errorf("cached thumbnail while down: %v", err)
	}
}

func TestLoadForVision(t *testing.T) {
	env := newEnv(t)
	objs := newMemObjects()
	svc := New(env.db, objs, slog.Default())
	user := env.user(t)
	p, _, err := svc.Upload(context.Background(), user, UploadInput{ClientPhotoID: "v", Data: jpegOf(t, 50, 50, color.White)})
	if err != nil {
		t.Fatal(err)
	}
	blob, err := svc.Load(context.Background(), p.Key)
	if err != nil || blob.MimeType != "image/jpeg" || len(blob.Data) == 0 {
		t.Fatalf("Load: %+v %v", blob.MimeType, err)
	}
	if _, err := svc.Load(context.Background(), "meals/1/none.jpg"); kindOf(err) != KindNotFound {
		t.Errorf("missing: %v", err)
	}
}

func TestLRUBounds(t *testing.T) {
	c := newLRU(3, 100)
	for i := 0; i < 5; i++ {
		c.put(fmt.Sprint(i), Image{Data: make([]byte, 10)})
	}
	if n, b := c.len(); n != 3 || b != 30 {
		t.Fatalf("count bound: %d entries, %d bytes", n, b)
	}
	if _, ok := c.get("0"); ok {
		t.Error("the oldest entry should be gone")
	}
	c.get("2") // now most recent
	c.put("big", Image{Data: make([]byte, 24)})
	if _, ok := c.get("2"); !ok {
		t.Error("a recently used entry was evicted")
	}
	c.put("huge", Image{Data: make([]byte, 26)}) // over a quarter of the budget: not cached
	if _, ok := c.get("huge"); ok {
		t.Error("an oversized entry was cached")
	}
	c.put("a", Image{Data: make([]byte, 25)})
	c.put("b", Image{Data: make([]byte, 25)})
	c.put("c", Image{Data: make([]byte, 25)})
	if _, b := c.len(); b > 100 {
		t.Errorf("byte bound exceeded: %d", b)
	}
}

func TestOrientationMaps(t *testing.T) {
	// 2×1: red, blue. Every orientation puts red where EXIF says it goes.
	src := image.NewRGBA(image.Rect(0, 0, 2, 1))
	src.Set(0, 0, color.RGBA{R: 255, A: 255})
	src.Set(1, 0, color.RGBA{B: 255, A: 255})
	want := map[int]image.Point{1: {0, 0}, 2: {1, 0}, 3: {1, 0}, 4: {0, 0}, 5: {0, 0}, 6: {0, 0}, 7: {0, 1}, 8: {0, 1}}
	for o, at := range want {
		out := orientRGBA(src, o)
		if r, _, _, _ := out.At(at.X, at.Y).RGBA(); r != 0xffff {
			t.Errorf("orientation %d: red not at %v (%dx%d)", o, at, out.Bounds().Dx(), out.Bounds().Dy())
		}
	}
	if jpegOrientation([]byte("not a jpeg")) != 1 || exifOrientation([]byte("Exif\x00\x00short")) != 0 {
		t.Error("garbage must read as upright")
	}
}

// hookObjects is memObjects that can delete, with a hook after every put (a deletion of the account that
// commits while the photo is on its way).
type hookObjects struct {
	*memObjects
	afterPut func()
	deleted  []string
}

func (h *hookObjects) PutPhoto(ctx context.Context, userID int64, data []byte, mime string) (string, error) {
	key, err := h.memObjects.PutPhoto(ctx, userID, data, mime)
	if h.afterPut != nil {
		h.afterPut()
	}
	return key, err
}

func (h *hookObjects) Delete(_ context.Context, key string) error {
	h.mu.Lock()
	defer h.mu.Unlock()
	delete(h.objs, key)
	h.deleted = append(h.deleted, key)
	return nil
}

// Security regression: an UploadPhoto that passed the gate before the account's deletion committed stored
// its object, failed on the vanished user and left the photo in storage for good. The object goes — unless
// another row still names it (the same bytes moved to the Telegram user by a merge).
func TestUploadForAVanishedUserLeavesNoObject(t *testing.T) {
	e := newEnv(t)
	ctx := context.Background()
	user := e.user(t)
	objs := &hookObjects{memObjects: newMemObjects()}
	svc := New(e.db, objs, slog.New(slog.DiscardHandler))
	objs.afterPut = func() {
		if _, err := e.db.DeleteUserData(context.Background(), user); err != nil {
			t.Errorf("delete: %v", err)
		}
	}
	_, _, err := svc.Upload(ctx, user, UploadInput{ClientPhotoID: "p1", Data: jpegOf(t, 64, 48, color.RGBA{R: 200, A: 255})})
	if !errors.Is(err, postgres.ErrUserNotFound) {
		t.Fatalf("upload for a vanished user: %v", err)
	}
	if len(objs.objs) != 0 || len(objs.deleted) != 1 {
		t.Fatalf("the object must be removed: left %d, deleted %v", len(objs.objs), objs.deleted)
	}

	// The same bytes, uploaded before and moved with a merge: the key is still named, the object stays.
	from, into := e.user(t), e.user(t)
	objs2 := &hookObjects{memObjects: newMemObjects()}
	svc2 := New(e.db, objs2, slog.New(slog.DiscardHandler))
	data := jpegOf(t, 64, 48, color.RGBA{G: 200, A: 255})
	first, _, err := svc2.Upload(ctx, from, UploadInput{ClientPhotoID: "p1", Data: data})
	if err != nil {
		t.Fatal(err)
	}
	if _, err := e.conn.Exec(ctx, `UPDATE uploads SET tg_user_id = $2 WHERE tg_user_id = $1`, from, into); err != nil {
		t.Fatal(err)
	}
	objs2.afterPut = func() { _, _ = e.db.DeleteUserData(context.Background(), from) }
	if _, _, err := svc2.Upload(ctx, from, UploadInput{ClientPhotoID: "p2", Data: data}); !errors.Is(err, postgres.ErrUserNotFound) {
		t.Fatalf("second upload: %v", err)
	}
	if _, ok := objs2.objs[first.Key]; !ok || len(objs2.deleted) != 0 {
		t.Fatalf("an object another row names was removed: %v", objs2.deleted)
	}
}

// pngOf is a w×h PNG of one color (a few KB however large), 16 bits a channel when deep.
func pngOf(t *testing.T, w, h int, deep bool) []byte {
	t.Helper()
	var img image.Image
	if deep {
		m := image.NewNRGBA64(image.Rect(0, 0, w, h))
		for i := range m.Pix {
			m.Pix[i] = 0x80
		}
		img = m
	} else {
		m := image.NewNRGBA(image.Rect(0, 0, w, h))
		for i := range m.Pix {
			m.Pix[i] = 0x80
		}
		img = m
	}
	var buf bytes.Buffer
	if err := (&png.Encoder{CompressionLevel: png.BestSpeed}).Encode(&buf, img); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

// allocated is how many bytes f allocated.
func allocated(f func()) uint64 {
	runtime.GC()
	var before, after runtime.MemStats
	runtime.ReadMemStats(&before)
	f()
	runtime.ReadMemStats(&after)
	return after.TotalAlloc - before.TotalAlloc
}

// Security regression (high): a 197 KB 5000×5000 16-bit PNG (25 MP, under the old cap) cost 610 MiB to
// re-encode — the decoded image and a 412 MB buffer of the Catmull-Rom scaler — and two at once killed
// the pod. An upload over 4096 px is refused before decoding; a decode that would not fit the budget is
// refused; the rest decode within the budget, one after another when they must, with a scaler that keeps
// no buffer the size of the photo.
func TestUploadDecodeBombs(t *testing.T) {
	e := newEnv(t)
	ctx := context.Background()
	user := e.user(t)
	svc := New(e.db, newMemObjects(), slog.New(slog.DiscardHandler))

	var err error
	big := pngOf(t, 5000, 5000, true)
	if n := allocated(func() { _, _, err = svc.Upload(ctx, user, UploadInput{ClientPhotoID: "bomb", Data: big}) }); n > 64<<20 {
		t.Errorf("a refused 25 MP upload allocated %d MiB", n>>20)
	}
	if kindOf(err) != KindTooLarge {
		t.Fatalf("5000×5000: %v", err)
	}
	if _, _, err := svc.Upload(ctx, user, UploadInput{ClientPhotoID: "deep", Data: pngOf(t, 4096, 4096, true)}); kindOf(err) != KindTooLarge {
		t.Fatalf("a 16 MP 16-bit PNG costs more than the whole budget: %v", err)
	}
	var p Photo
	n := allocated(func() {
		p, _, err = svc.Upload(ctx, user, UploadInput{ClientPhotoID: "ok", Data: pngOf(t, 3000, 3000, false)})
	})
	if err != nil || max(p.Width, p.Height) != MaxLongEdge {
		t.Fatalf("a 9 MP PNG is re-encoded to %d px: %+v %v", MaxLongEdge, p, err)
	}
	if n > 160<<20 {
		t.Errorf("re-encoding 9 MP allocated %d MiB (the old scaler alone took 247 MiB)", n>>20)
	}
}

// The decode budget: what does not fit waits, what never fits is too large.
func TestDecodeBudget(t *testing.T) {
	svc := New(nil, newMemObjects(), slog.New(slog.DiscardHandler))
	if err := svc.acquire(context.Background(), 100<<20); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	if err := svc.acquire(ctx, 100<<20); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("a second decode that does not fit must wait: %v", err)
	}
	svc.release(100 << 20)
	if err := svc.acquire(context.Background(), 100<<20); err != nil {
		t.Fatal(err)
	}
	svc.release(100 << 20)
	if err := svc.acquire(context.Background(), decodeBudget+1); kindOf(err) != KindTooLarge {
		t.Fatalf("more than the whole budget: %v", err)
	}

	// The estimate sees what a file is: a progressive JPEG keeps its coefficients, a 16-bit PNG is wider.
	base := jpegOf(t, 64, 64, color.Gray{Y: 100})
	if comps, prog := jpegLayout(base); comps != 3 || prog {
		t.Errorf("baseline JPEG: %d components, progressive %v", comps, prog)
	}
	progressive := bytes.Replace(bytes.Clone(base), []byte{0xFF, 0xC0}, []byte{0xFF, 0xC2}, 1)
	if _, prog := jpegLayout(progressive); !prog {
		t.Error("a progressive JPEG not recognised")
	}
	if a, b := decodeCost(base, "image/jpeg", 4000, 3000, 2576), decodeCost(progressive, "image/jpeg", 4000, 3000, 2576); b <= a {
		t.Errorf("progressive %d ≤ baseline %d", b, a)
	}
	if a, b := decodeCost(pngOf(t, 8, 8, false), "image/png", 4000, 3000, 2576), decodeCost(pngOf(t, 8, 8, true), "image/png", 4000, 3000, 2576); b <= a {
		t.Errorf("16-bit %d ≤ 8-bit %d", b, a)
	}
}

// Security regression (high): max_edge was part of the cache key as sent, so 2575, 2574, … each decoded
// and scaled a stored PNG anew. Edges are rounded up to a few sizes: one render serves them all.
func TestGetPhotoSnapsTheEdge(t *testing.T) {
	e := newEnv(t)
	ctx := context.Background()
	user := e.user(t)
	objs := newMemObjects()
	svc := New(e.db, objs, slog.New(slog.DiscardHandler))
	p, _, err := svc.Upload(ctx, user, UploadInput{ClientPhotoID: "png", Data: pngOf(t, 2576, 2576, false)})
	if err != nil {
		t.Fatal(err)
	}
	for _, edge := range []int{2575, 2574, 2100, 4000} {
		img, err := svc.Get(ctx, user, p.Key, edge)
		if err != nil || img.Width != 2576 || img.Mime != "image/jpeg" {
			t.Fatalf("edge %d: %+v %v", edge, img, err)
		}
	}
	if _, gets := objs.counts(); gets != 1 {
		t.Fatalf("one render for every edge that rounds to the same size, %d reads", gets)
	}
	for in, want := range map[int]int{0: 0, -5: 0, 1: 160, 320: 320, 321: 640, 1280: 1280, 2000: 2048, 9999: MaxServeEdge} {
		if got := snapEdge(in); got != want {
			t.Errorf("snapEdge(%d) = %d, want %d", in, got, want)
		}
	}
}
