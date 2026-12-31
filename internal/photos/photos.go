// Package photos takes the app's photo uploads and serves them back
// (CaptureService.UploadPhoto / GetPhoto, docs/app/ADR-0001-app.md).
//
// An upload is checked (size, type by its bytes, dimensions), re-encoded to
// JPEG when its long edge is larger than the vision model reads anyway or the
// file larger than the model accepts, stored content-addressed in the photo storage
// (objects.PutPhoto, S3 or a directory) and recorded in the
// uploads table, idempotently by the app's photo id and deduplicated by the
// bytes. A served photo is authorised against the caller (their key prefix,
// their uploads, their meals and receipts), scaled to the requested edge and
// cached.
package photos

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"log/slog"
	"math"
	"net/http"
	"strings"
	"time"
	"unicode"

	"github.com/minio/minio-go/v7"
	"golang.org/x/sync/semaphore"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/storage/objects"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

const (
	// MaxBytes is the largest upload (the gRPC server accepts 8 MiB messages).
	MaxBytes = 8 << 20
	// MaxLongEdge: Claude's high-resolution tier reads up to 2576 px on the
	// long edge and downscales anything larger itself, so a larger photo only
	// costs storage and bandwidth. Larger uploads are re-encoded.
	MaxLongEdge = 2576
	// MaxStoredBytes: the Claude API takes at most 10 MB of base64 per image
	// (about 7.5 MB of bytes), and the photos go to it as stored. A larger
	// upload (a big PNG, a JPEG at quality 100) is re-encoded, smaller if
	// needed, until it fits.
	MaxStoredBytes = 5 << 20
	// MaxPixels bounds the decoded size of a stored photo (a 25 MP RGBA image is 100 MB of RAM).
	MaxPixels = 25_000_000
	// MaxUploadEdge and MaxUploadPixels bound a new upload: the app sends ≤ 2048 px, a phone's own
	// 12 MP photo (4032 × 3024) still fits.
	MaxUploadEdge   = 4096
	MaxUploadPixels = MaxUploadEdge * MaxUploadEdge
	// MaxServeEdge bounds GetPhoto's max_edge.
	MaxServeEdge = 4096
	// JPEGQuality of re-encoded uploads and of served photos.
	JPEGQuality = 85
	// decodeBudget bounds what the decodes running at once hold (decodeCost): one costlier than all of it
	// is refused as too large.
	decodeBudget = 160 << 20
)

// serveEdges are the sizes GetPhoto renders: a max_edge is rounded up to one of them, so the cache serves
// every request of a list or a viewer and a photo is rendered at most once per size.
var serveEdges = []int{160, 320, 640, 1280, 2048, MaxServeEdge}

func snapEdge(edge int) int {
	if edge <= 0 {
		return 0
	}
	for _, e := range serveEdges {
		if edge <= e {
			return e
		}
	}
	return MaxServeEdge
}

// Objects is the photo storage: *objects.Client in production.
type Objects interface {
	PutPhoto(ctx context.Context, userID int64, data []byte, mime string) (string, error)
	Get(ctx context.Context, key string) ([]byte, string, error)
}

// ErrObjectMissing is what an Objects implementation may return for a key it
// does not have: objects.ErrNotFound, which both storage backends return (the S3 one with MinIO's NoSuchKey
// in the chain, which is recognised too).
var ErrObjectMissing = objects.ErrNotFound

// Kind tells the API layer which status an Error maps to.
type Kind int

const (
	KindInvalid     Kind = iota + 1 // INVALID_ARGUMENT
	KindTooLarge                    // INVALID_ARGUMENT, reason LIMIT
	KindNotFound                    // NOT_FOUND
	KindUnavailable                 // UNAVAILABLE, reason STORAGE_UNAVAILABLE
)

// Error carries a user-presentable message in both languages.
type Error struct {
	Kind Kind
	Msg  i18n.Text
	Err  error // the cause, for logs; never shown
}

func (e *Error) Error() string {
	if e.Err != nil {
		return e.Msg.RU + ": " + e.Err.Error()
	}
	return e.Msg.RU
}

func (e *Error) Unwrap() error { return e.Err }

func errorf(kind Kind, cause error, msg i18n.Text) *Error {
	return &Error{Kind: kind, Msg: msg, Err: cause}
}

// The messages the app shows, in both languages (Error.Msg.In(i18n.From(ctx)) at the API).
var (
	msgNoID = i18n.T("Нет id фото — приложение должно его прислать",
		"No photo id — the app must send one")
	msgEmpty = i18n.T("Пустой файл — фото не дошло, попробуйте ещё раз",
		"Empty file — the photo didn't arrive, try again")
	msgTooBig = i18n.T("Фото больше 8 МБ — уменьшите его и отправьте ещё раз",
		"The photo is over 8 MB — make it smaller and send it again")
	msgTooManyPx = i18n.T("Фото слишком большое (больше 25 мегапикселей) — уменьшите его и отправьте ещё раз",
		"The photo is too large (over 25 megapixels) — make it smaller and send it again")
	msgUploadPx = i18n.T("Фото слишком большое (больше 4096 точек по стороне) — уменьшите его и отправьте ещё раз",
		"The photo is too large (over 4096 pixels on a side) — make it smaller and send it again")
	msgCostly = i18n.T("Фото слишком тяжёлое для сервера — уменьшите его или сохраните обычным JPEG и отправьте ещё раз",
		"The photo is too heavy for the server — make it smaller or save it as a regular JPEG and send it again")
	msgHEIC = i18n.T("Фото в формате HEIC сервер не читает — переведите его в JPEG и отправьте ещё раз",
		"The server can't read HEIC photos — convert it to JPEG and send it again")
	msgFormat = i18n.T("Такой формат не подходит: нужен JPEG, PNG или WebP",
		"That format won't do: it needs to be JPEG, PNG or WebP")
	msgBroken = i18n.T("Фото не открывается — похоже, файл повреждён",
		"The photo won't open — the file looks damaged")
	msgStorageDown = i18n.T("Хранилище фото сейчас недоступно — фото подождёт в очереди и уйдёт позже",
		"Photo storage is unavailable right now — the photo will wait in line and go out later")
	msgStorageRead = i18n.T("Хранилище фото сейчас недоступно — покажу фото чуть позже",
		"Photo storage is unavailable right now — I'll show the photo a bit later")
	msgNotFound = i18n.T("Фото не найдено",
		"Photo not found")
)

// encodeSteps are the sizes and qualities an upload is re-encoded at, until
// the JPEG fits MaxStoredBytes. The first one is enough for any real photo;
// the others bound pathological ones (noise, extreme detail).
var encodeSteps = []encodeStep{{MaxLongEdge, JPEGQuality}, {2048, 75}, {1600, 70}}

// Service is the photo pipeline. It is safe for concurrent use.
type Service struct {
	db    *postgres.Store
	objs  Objects // nil: storage not configured, every storage call is UNAVAILABLE
	log   *slog.Logger
	cache *lru
	// work bounds what the decodes running at once hold (decodeCost, at most decodeBudget).
	work *semaphore.Weighted
	now  func() time.Time
}

// New builds the service. objs may be nil (no storage configured).
func New(db *postgres.Store, objs Objects, log *slog.Logger) *Service {
	if log == nil {
		log = slog.Default()
	}
	return &Service{
		db:    db,
		objs:  objs,
		log:   log,
		cache: newLRU(64, 32<<20),
		work:  semaphore.NewWeighted(decodeBudget),
		now:   time.Now,
	}
}

// Available reports whether the storage is configured and was up on its last
// probe (objects.Client tracks that itself).
func (s *Service) Available() bool {
	if s.objs == nil {
		return false
	}
	if a, ok := s.objs.(interface{ Available() bool }); ok {
		return a.Available()
	}
	return true
}

// UploadInput is one photo from the app.
type UploadInput struct {
	ClientPhotoID string
	Data          []byte
	Mime          string // as declared by the app; the bytes decide
	TakenAt       time.Time
	Origin        string // auto | camera | gallery | share
	Hint          string // food | receipt | scale
	Labels        string
}

// Photo is a stored photo.
type Photo struct {
	Key     string
	Width   int
	Height  int
	TakenAt time.Time
	Mime    string
}

func photoOf(u postgres.Upload) Photo {
	return Photo{Key: u.ObjectKey, Width: u.Width, Height: u.Height, TakenAt: u.TakenAt, Mime: u.Mime}
}

// Upload validates and stores one photo of the user. The same client photo
// id, or the same bytes under another id, returns the stored photo with
// duplicate=true.
func (s *Service) Upload(ctx context.Context, userID int64, in UploadInput) (Photo, bool, error) {
	id := strings.TrimSpace(in.ClientPhotoID)
	if id == "" || len(id) > 128 {
		return Photo{}, false, errorf(KindInvalid, nil, msgNoID)
	}
	if u, err := s.db.UploadByClientID(ctx, userID, id); err == nil {
		return photoOf(u), true, nil
	} else if !errors.Is(err, postgres.ErrUploadNotFound) {
		return Photo{}, false, err
	}
	if len(in.Data) == 0 {
		return Photo{}, false, errorf(KindInvalid, nil, msgEmpty)
	}
	if len(in.Data) > MaxBytes {
		return Photo{}, false, errorf(KindTooLarge, nil, msgTooBig)
	}
	taken := plausibleTakenAt(in.TakenAt, s.now())
	sum := sha256.Sum256(in.Data)
	sha := hex.EncodeToString(sum[:])
	row := postgres.Upload{
		UserID: userID, ClientPhotoID: id, SHA256: sha, TakenAt: taken,
		Origin: clip(in.Origin, 32), Hint: clip(in.Hint, 32), Labels: clip(in.Labels, 500),
	}

	// The same bytes again (a retry under a fresh id, the photo in two
	// groups): remember the new id, reuse the stored object.
	if prev, err := s.db.UploadBySHA(ctx, userID, sha); err == nil {
		row.ObjectKey, row.Mime, row.Width, row.Height = prev.ObjectKey, prev.Mime, prev.Width, prev.Height
		if row.TakenAt.IsZero() {
			row.TakenAt = prev.TakenAt
		}
		stored, _, err := s.db.UploadInsert(ctx, row)
		if err != nil {
			return Photo{}, false, err
		}
		return photoOf(stored), true, nil
	} else if !errors.Is(err, postgres.ErrUploadNotFound) {
		return Photo{}, false, err
	}

	data, mime, w, h, err := s.prepare(ctx, in.Data)
	if err != nil {
		return Photo{}, false, err
	}
	if s.objs == nil {
		return Photo{}, false, errorf(KindUnavailable, errors.New("no object storage configured"), msgStorageDown)
	}
	key, err := s.objs.PutPhoto(ctx, userID, data, mime)
	if err != nil {
		if ctx.Err() != nil {
			return Photo{}, false, ctx.Err()
		}
		return Photo{}, false, errorf(KindUnavailable, err, msgStorageDown)
	}
	row.ObjectKey, row.Mime, row.Width, row.Height = key, mime, w, h
	stored, inserted, err := s.db.UploadInsert(ctx, row)
	if err != nil {
		if errors.Is(err, postgres.ErrUserNotFound) {
			// The account was deleted (or merged into its Telegram user) while the photo was on its way: the
			// deletion has collected its keys already, so the object just written would outlive it.
			s.dropOrphan(ctx, userID, key)
		}
		return Photo{}, false, err
	}
	if inserted && len(data) != len(in.Data) {
		s.log.Info("photo re-encoded on upload", "user", userID, "bytes_in", len(in.Data), "bytes_out", len(data), "w", w, "h", h)
	}
	return photoOf(stored), !inserted, nil
}

// remover is the part of the storage that can delete (*objects.Client has it).
type remover interface {
	Delete(ctx context.Context, key string) error
}

// dropOrphan removes an object written for a user who is gone, unless some row still names it (the same
// bytes uploaded before and moved with a merge). It runs on its own short context: the call's may be over.
func (s *Service) dropOrphan(ctx context.Context, userID int64, key string) {
	rm, ok := s.objs.(remover)
	if !ok {
		s.log.Warn("photo of a deleted account left in storage (no delete in this storage)", "user", userID, "key", key)
		return
	}
	dctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), 15*time.Second)
	defer cancel()
	used, err := s.db.PhotoKeyReferenced(dctx, key)
	if err != nil {
		s.log.Warn("photo of a deleted account: reference check failed, left in storage", "user", userID, "key", key, "err", err)
		return
	}
	if used {
		return
	}
	if err := rm.Delete(dctx, key); err != nil {
		s.log.Error("photo of a deleted account NOT removed — remove it by hand", "user", userID, "key", key, "err", err)
		return
	}
	s.log.Info("photo of a deleted account removed after its upload", "user", userID, "key", key)
}

// prepare checks the bytes and returns what to store: the original, or an
// upright JPEG re-encode when the long edge exceeds MaxLongEdge or the file
// MaxStoredBytes (bot-flow §5).
func (s *Service) prepare(ctx context.Context, data []byte) ([]byte, string, int, int, error) {
	mime, err := sniff(data)
	if err != nil {
		return nil, "", 0, 0, err
	}
	w, h, err := dimensions(data)
	if err != nil {
		return nil, "", 0, 0, err
	}
	if max(w, h) > MaxUploadEdge || int64(w)*int64(h) > MaxUploadPixels {
		return nil, "", 0, 0, errorf(KindTooLarge, nil, msgUploadPx)
	}
	orient := 1
	if mime == "image/jpeg" {
		orient = jpegOrientation(data)
	}
	if max(w, h) <= MaxLongEdge && len(data) <= MaxStoredBytes {
		if orient > 4 {
			w, h = h, w // what a viewer shows; the bytes are kept as they are
		}
		return data, mime, w, h, nil
	}
	cost := decodeCost(data, mime, w, h, MaxLongEdge)
	if err := s.acquire(ctx, cost); err != nil {
		return nil, "", 0, 0, err
	}
	defer s.release(cost)
	out, ow, oh, err := renderFitting(data, orient, encodeSteps, MaxStoredBytes)
	if err != nil {
		return nil, "", 0, 0, err
	}
	return out, "image/jpeg", ow, oh, nil
}

// acquire waits until a decode of this cost fits the budget; one that never can is too large.
func (s *Service) acquire(ctx context.Context, cost int64) error {
	if cost > decodeBudget {
		return errorf(KindTooLarge, nil, msgCostly)
	}
	return s.work.Acquire(ctx, cost)
}

func (s *Service) release(cost int64) { s.work.Release(cost) }

// Image is a photo as served.
type Image struct {
	Data   []byte
	Mime   string
	Width  int
	Height int
}

// Get returns one of the user's photos as JPEG, scaled to fit maxEdge
// (0 = original size). Someone else's key is NOT_FOUND, never an error that
// tells it exists.
func (s *Service) Get(ctx context.Context, userID int64, key string, maxEdge int) (Image, error) {
	return s.GetPart(ctx, userID, key, maxEdge, Crop{})
}

// Crop is a part of a photo as shares of its upright width and height; the zero Crop is the whole photo.
type Crop struct{ X, Y, W, H float64 }

// cropGrid is the step crops are snapped to (GetPart): what is rendered is what the cache key names, and a
// client cannot make more distinct thumbnails of a photo than the grid has.
const cropGrid = 1000

// Snapped is the crop on the cropGrid.
func (c Crop) Snapped() Crop {
	snap := func(v float64) float64 { return math.Round(v*cropGrid) / cropGrid }
	return Crop{X: snap(c.X), Y: snap(c.Y), W: snap(c.W), H: snap(c.H)}
}

// IsZero reports whether the crop is the whole photo.
func (c Crop) IsZero() bool { return c == Crop{} }

// Valid reports whether the crop lies within the photo: 0 ≤ x, y; 0 < w, h; x + w ≤ 1, y + h ≤ 1 (a little
// rounding of floats allowed), or is the whole photo.
func (c Crop) Valid() bool {
	if c.IsZero() {
		return true
	}
	for _, v := range []float64{c.X, c.Y, c.W, c.H} {
		if math.IsNaN(v) || math.IsInf(v, 0) {
			return false
		}
	}
	const eps = 1e-4
	return c.X >= 0 && c.Y >= 0 && c.W > 0 && c.H > 0 && c.X+c.W <= 1+eps && c.Y+c.H <= 1+eps
}

// GetPart is Get of a part of the photo (a container's thumbnail, ADR-0005): crop of the upright picture, then
// scaled to fit maxEdge. An invalid crop is the whole photo.
func (s *Service) GetPart(ctx context.Context, userID int64, key string, maxEdge int, crop Crop) (Image, error) {
	crop = crop.Snapped()
	if !crop.Valid() || crop == (Crop{X: 0, Y: 0, W: 1, H: 1}) {
		crop = Crop{}
	}
	key = strings.TrimSpace(key)
	if !validKey(key) {
		return Image{}, errorf(KindNotFound, nil, msgNotFound)
	}
	if !strings.HasPrefix(key, fmt.Sprintf("meals/%d/", userID)) {
		ok, err := s.db.PhotoKeyOwned(ctx, userID, key)
		if err != nil {
			return Image{}, err
		}
		if !ok {
			return Image{}, errorf(KindNotFound, nil, msgNotFound)
		}
	}
	maxEdge = snapEdge(maxEdge)
	cacheKey := fmt.Sprintf("%s@%d", key, maxEdge)
	if !crop.IsZero() {
		cacheKey += fmt.Sprintf("#%.3f,%.3f,%.3f,%.3f", crop.X, crop.Y, crop.W, crop.H)
	}
	if img, ok := s.cache.get(cacheKey); ok {
		return img, nil
	}
	data, mime, err := s.fetch(ctx, key)
	if err != nil {
		return Image{}, err
	}
	var img Image
	if crop.IsZero() {
		img, err = s.serve(ctx, data, mime, maxEdge)
	} else {
		img, err = s.serveCrop(ctx, data, mime, maxEdge, crop)
	}
	if err != nil {
		return Image{}, err
	}
	s.cache.put(cacheKey, img)
	return img, nil
}

// Load returns a stored photo as it is, for the vision model.
func (s *Service) Load(ctx context.Context, key string) (domain.ImageBlob, error) {
	data, mime, err := s.fetch(ctx, key)
	if err != nil {
		return domain.ImageBlob{}, err
	}
	if sniffed, err := sniff(data); err == nil {
		mime = sniffed
	}
	return domain.ImageBlob{MimeType: mime, Data: data}, nil
}

// fetch reads a stored photo. Its storage-down message is about showing the
// photo (GetPhoto); the workers that Load photos only look at the kind.
func (s *Service) fetch(ctx context.Context, key string) ([]byte, string, error) {
	if s.objs == nil {
		return nil, "", errorf(KindUnavailable, errors.New("no object storage configured"), msgStorageRead)
	}
	data, mime, err := s.objs.Get(ctx, key)
	if err == nil {
		return data, mime, nil
	}
	if ctx.Err() != nil {
		return nil, "", ctx.Err()
	}
	if missing(err) {
		return nil, "", errorf(KindNotFound, err, msgNotFound)
	}
	return nil, "", errorf(KindUnavailable, err, msgStorageRead)
}

// serve renders stored bytes for GetPhoto: the bytes themselves when they
// already are an upright JPEG that fits, else a scaled JPEG.
func (s *Service) serve(ctx context.Context, data []byte, mime string, maxEdge int) (Image, error) {
	if sniffed, err := sniff(data); err == nil {
		mime = sniffed
	} else {
		return Image{}, errorf(KindNotFound, err, msgNotFound) // not a photo we can show
	}
	w, h, err := dimensions(data)
	if err != nil {
		return Image{}, err
	}
	orient := 1
	if mime == "image/jpeg" {
		orient = jpegOrientation(data)
	}
	if mime == "image/jpeg" && orient == 1 && (maxEdge == 0 || max(w, h) <= maxEdge) {
		return Image{Data: data, Mime: "image/jpeg", Width: w, Height: h}, nil
	}
	edge := maxEdge
	if edge == 0 {
		edge = max(w, h)
	}
	cost := decodeCost(data, mime, w, h, edge)
	if err := s.acquire(ctx, cost); err != nil {
		return Image{}, err
	}
	defer s.release(cost)
	out, ow, oh, err := render(data, orient, edge)
	if err != nil {
		return Image{}, err
	}
	return Image{Data: out, Mime: "image/jpeg", Width: ow, Height: oh}, nil
}

// serveCrop renders a part of stored bytes for GetPhoto (always a new JPEG).
func (s *Service) serveCrop(ctx context.Context, data []byte, mime string, maxEdge int, crop Crop) (Image, error) {
	if sniffed, err := sniff(data); err == nil {
		mime = sniffed
	} else {
		return Image{}, errorf(KindNotFound, err, msgNotFound)
	}
	w, h, err := dimensions(data)
	if err != nil {
		return Image{}, err
	}
	orient := 1
	if mime == "image/jpeg" {
		orient = jpegOrientation(data)
	}
	edge := maxEdge
	if edge == 0 {
		edge = max(w, h)
	}
	// The whole picture is decoded, copied and turned before the part is cut out.
	cost := decodeCost(data, mime, w, h, edge) + 8*int64(w)*int64(h)
	if err := s.acquire(ctx, cost); err != nil {
		return Image{}, err
	}
	defer s.release(cost)
	out, ow, oh, err := renderCrop(data, orient, [4]float64{crop.X, crop.Y, crop.W, crop.H}, edge)
	if err != nil {
		return Image{}, err
	}
	return Image{Data: out, Mime: "image/jpeg", Width: ow, Height: oh}, nil
}

// sniff decides the type by the bytes: JPEG, PNG or WebP. HEIC/HEIF/AVIF get
// their own message, because the app is expected to convert them.
func sniff(data []byte) (string, error) {
	if isHEIF(data) {
		return "", errorf(KindInvalid, nil, msgHEIC)
	}
	switch ct := http.DetectContentType(data); ct {
	case "image/jpeg", "image/png", "image/webp":
		return ct, nil
	}
	return "", errorf(KindInvalid, nil, msgFormat)
}

// isHEIF recognises the ISO base media file brands of HEIC, HEIF and AVIF.
func isHEIF(data []byte) bool {
	if len(data) < 12 || string(data[4:8]) != "ftyp" {
		return false
	}
	switch string(data[8:12]) {
	case "heic", "heix", "hevc", "hevx", "heim", "heis", "hevm", "hevs", "mif1", "msf1", "avif", "avis":
		return true
	}
	return false
}

// missing reports a key the storage does not have (as opposed to an outage).
func missing(err error) bool {
	if errors.Is(err, ErrObjectMissing) {
		return true
	}
	var er minio.ErrorResponse
	return errors.As(err, &er) && er.Code == "NoSuchKey"
}

// IsStorageDown reports an error that means the photo storage is down.
func IsStorageDown(err error) bool {
	var pe *Error
	if errors.As(err, &pe) {
		return pe.Kind == KindUnavailable
	}
	return errors.Is(err, objects.ErrUnavailable)
}

// validKey accepts the shapes the bot and the app store (meals/<id>/<hex>.<ext>)
// and refuses anything that could walk out of them.
func validKey(key string) bool {
	if key == "" || len(key) > 512 || strings.HasPrefix(key, "/") || strings.Contains(key, "..") || strings.Contains(key, "\\") {
		return false
	}
	for _, r := range key {
		if unicode.IsControl(r) || unicode.IsSpace(r) {
			return false
		}
	}
	return true
}

// plausibleTakenAt drops capture times that cannot be real (a camera clock
// at its epoch, a date far in the future).
func plausibleTakenAt(t, now time.Time) time.Time {
	if t.IsZero() || t.Year() < 2000 || t.After(now.Add(24*time.Hour)) {
		return time.Time{}
	}
	return t
}

func clip(s string, n int) string {
	s = strings.TrimSpace(s)
	if r := []rune(s); len(r) > n {
		return string(r[:n])
	}
	return s
}
