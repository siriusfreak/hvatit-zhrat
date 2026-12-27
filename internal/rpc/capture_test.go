package rpc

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
	"io"
	"log/slog"
	"net"
	"net/url"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/credentials/insecure"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"
	"google.golang.org/grpc/test/bufconn"
	"google.golang.org/protobuf/types/known/timestamppb"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/diary"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/photos"
	"github.com/siriusfreak/hvatit-zhrat/internal/storage/objects"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// captureDatabase is a database of the capture tests' own: the draft workers claim drafts of any
// user, and other tests of this package share the main test database.
func captureDatabase(t *testing.T) string {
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
	if _, err := conn.Exec(ctx, "CREATE DATABASE foodbot_capture_test"); err != nil {
		var pe *pgconn.PgError
		if !errors.As(err, &pe) || (pe.Code != "42P04" && pe.Code != "23505") {
			t.Fatalf("create database: %v", err)
		}
	}
	u, err := url.Parse(base)
	if err != nil {
		t.Fatal(err)
	}
	u.Path = "/foodbot_capture_test"
	return u.String()
}

// captureObjects is an in-memory photo storage with objects.Client's key layout.
type captureObjects struct {
	mu   sync.Mutex
	objs map[string][]byte
	down atomic.Bool
}

func (m *captureObjects) PutPhoto(_ context.Context, userID int64, data []byte, mime string) (string, error) {
	if m.down.Load() {
		return "", objects.ErrUnavailable
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	sum := sha256.Sum256(data)
	key := fmt.Sprintf("meals/%d/%s.jpg", userID, hex.EncodeToString(sum[:]))
	m.objs[key] = append([]byte(nil), data...)
	return key, nil
}

func (m *captureObjects) Get(_ context.Context, key string) ([]byte, string, error) {
	if m.down.Load() {
		return nil, "", objects.ErrUnavailable
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	data, ok := m.objs[key]
	if !ok {
		return nil, "", photos.ErrObjectMissing
	}
	return data, "image/jpeg", nil
}

type captureEnv struct {
	t       *testing.T
	store   *postgres.Store
	conn    *pgx.Conn
	objs    *captureObjects
	drafts  *diary.Service
	deps    *Deps
	client  hzv1.CaptureServiceClient
	mu      sync.Mutex
	callers map[string]Caller // by the "x-test-user" header
}

// captureTestStream carries the test caller into a stream's context.
type captureTestStream struct {
	grpc.ServerStream
	ctx context.Context
}

func (s captureTestStream) Context() context.Context { return s.ctx }

func startCaptureEnv(t *testing.T) *captureEnv {
	t.Helper()
	dbURL := captureDatabase(t)
	ctx := context.Background()
	store, err := postgres.NewStore(ctx, dbURL)
	if err != nil {
		t.Fatalf("store: %v", err)
	}
	conn, err := pgx.Connect(ctx, dbURL)
	if err != nil {
		t.Fatal(err)
	}
	objs := &captureObjects{objs: map[string][]byte{}}
	log := slog.New(slog.NewTextHandler(io.Discard, nil))
	drafts := diary.New(store, nil, nil, nil, diary.Options{
		Workers: 2, FakeAgent: true, Objects: objs, DatabaseURL: dbURL,
		PollEvery: 50 * time.Millisecond, MaintainEvery: time.Hour,
	}, log)
	e := &captureEnv{t: t, store: store, conn: conn, objs: objs, drafts: drafts, callers: map[string]Caller{}}
	e.deps = &Deps{Store: store, Drafts: drafts, Log: log}

	pick := func(ctx context.Context) context.Context {
		md, _ := metadata.FromIncomingContext(ctx)
		if v := md.Get("x-test-user"); len(v) == 1 {
			e.mu.Lock()
			c, ok := e.callers[v[0]]
			e.mu.Unlock()
			if ok {
				return WithCaller(ctx, c)
			}
		}
		return ctx
	}
	srv := grpc.NewServer(
		grpc.UnaryInterceptor(func(ctx context.Context, req any, _ *grpc.UnaryServerInfo, h grpc.UnaryHandler) (any, error) {
			return h(pick(ctx), req)
		}),
		grpc.StreamInterceptor(func(srv any, ss grpc.ServerStream, _ *grpc.StreamServerInfo, h grpc.StreamHandler) error {
			return h(srv, captureTestStream{ServerStream: ss, ctx: pick(ss.Context())})
		}),
		grpc.MaxRecvMsgSize(24<<20),
	)
	hzv1.RegisterCaptureServiceServer(srv, &captureServer{d: e.deps, heartbeat: 100 * time.Millisecond})
	lis := bufconn.Listen(1 << 20)
	go func() { _ = srv.Serve(lis) }()
	cc, err := grpc.NewClient("passthrough:///bufnet",
		grpc.WithContextDialer(func(ctx context.Context, _ string) (net.Conn, error) { return lis.DialContext(ctx) }),
		grpc.WithTransportCredentials(insecure.NewCredentials()),
		grpc.WithDefaultCallOptions(grpc.MaxCallSendMsgSize(24<<20)))
	if err != nil {
		t.Fatal(err)
	}
	e.client = hzv1.NewCaptureServiceClient(cc)

	runCtx, stop := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() { _ = drafts.Run(runCtx); close(done) }()
	t.Cleanup(func() {
		_ = cc.Close()
		srv.Stop()
		stop()
		<-done
		_ = conn.Close(context.Background())
		_ = store.Close()
	})
	return e
}

var captureUsers atomic.Int64

func init() { captureUsers.Store(time.Now().UnixNano() % 1_000_000) }

// person creates an approved user and returns a context that calls as them.
func (e *captureEnv) person(consent bool) (context.Context, int64) {
	e.t.Helper()
	id := -(6_000_000_000 + captureUsers.Add(1))
	if err := e.store.EnsureUserApproved(context.Background(), domain.User{TGUserID: id, FirstName: "capture-test"}); err != nil {
		e.t.Fatal(err)
	}
	// The draft workers read the consent from the database, the RPC layer from the caller.
	if err := e.store.SetConsent(context.Background(), id, consent, time.Now(), "test-ai"); err != nil {
		e.t.Fatal(err)
	}
	e.t.Cleanup(func() {
		_, _ = e.conn.Exec(context.Background(), `DELETE FROM water_entries WHERE tg_user_id = $1`, id)
		_, _ = e.conn.Exec(context.Background(), `DELETE FROM users WHERE tg_user_id = $1`, id)
	})
	name := fmt.Sprint(id)
	e.setCaller(name, Caller{UserID: id, Timezone: "Europe/Moscow", Access: domain.AccessApproved, Consent: consent})
	return metadata.AppendToOutgoingContext(context.Background(), "x-test-user", name), id
}

func (e *captureEnv) setCaller(name string, c Caller) {
	e.mu.Lock()
	defer e.mu.Unlock()
	e.callers[name] = c
}

var capturePhotos atomic.Int64

func captureJPEG(t *testing.T, w, h int) []byte {
	t.Helper()
	n := capturePhotos.Add(1)
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	for i := range img.Pix {
		img.Pix[i] = byte(int64(i)%13 + n*17)
	}
	img.Set(0, 0, color.RGBA{R: byte(n), G: byte(n >> 8), A: 255})
	var buf bytes.Buffer
	if err := jpeg.Encode(&buf, img, &jpeg.Options{Quality: 100}); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

func captureReason(md metadata.MD) string {
	if v := md.Get("hz-reason"); len(v) > 0 {
		return v[0]
	}
	return ""
}

func captureCode(t *testing.T, what string, err error, want codes.Code) {
	t.Helper()
	if status.Code(err) != want {
		t.Errorf("%s: got %v, want %v", what, err, want)
	}
}

func (e *captureEnv) upload(ctx context.Context, taken time.Time) *hzv1.Photo {
	e.t.Helper()
	resp, err := e.client.UploadPhoto(ctx, &hzv1.UploadPhotoRequest{
		ClientPhotoId: fmt.Sprintf("cp-%d", capturePhotos.Add(1)), Data: captureJPEG(e.t, 48, 32), Mime: "image/jpeg",
		TakenAt: timestamppb.New(taken), Origin: hzv1.DraftOrigin_DRAFT_ORIGIN_AUTO, Hint: hzv1.PhotoHint_PHOTO_HINT_FOOD,
	})
	if err != nil {
		e.t.Fatalf("upload: %v", err)
	}
	return resp.GetPhoto()
}

func TestCaptureConsentAndCaller(t *testing.T) {
	e := startCaptureEnv(t)
	ctx, user := e.person(false)

	var md metadata.MD
	_, err := e.client.UploadPhoto(ctx, &hzv1.UploadPhotoRequest{ClientPhotoId: "x", Data: captureJPEG(t, 8, 8)}, grpc.Trailer(&md))
	if status.Code(err) != codes.FailedPrecondition || captureReason(md) != "CONSENT_REQUIRED" {
		t.Fatalf("upload without consent: %v reason=%q", err, captureReason(md))
	}
	md = nil
	_, err = e.client.SubmitText(ctx, &hzv1.SubmitTextRequest{Text: "борщ"}, grpc.Trailer(&md))
	if status.Code(err) != codes.FailedPrecondition || captureReason(md) != "CONSENT_REQUIRED" {
		t.Fatalf("text without consent: %v %q", err, captureReason(md))
	}
	for name, call := range map[string]func() error{
		"photo group": func() error {
			_, err := e.client.SubmitPhotoGroup(ctx, &hzv1.SubmitPhotoGroupRequest{PhotoKeys: []string{"k"}})
			return err
		},
		"voice": func() error {
			_, err := e.client.SubmitVoice(ctx, &hzv1.SubmitVoiceRequest{Audio: []byte{1}})
			return err
		},
		"edit": func() error {
			_, err := e.client.EditMealWithText(ctx, &hzv1.EditMealWithTextRequest{MealId: 1, Text: "x"})
			return err
		},
		"amend": func() error {
			_, err := e.client.AmendDraft(ctx, &hzv1.AmendDraftRequest{DraftId: 1, Version: 1, Text: "x"})
			return err
		},
	} {
		captureCode(t, name+" without consent", call(), codes.FailedPrecondition)
	}
	// Reading needs no consent.
	if _, err := e.client.ListDrafts(ctx, &hzv1.ListDraftsRequest{}); err != nil {
		t.Errorf("list without consent: %v", err)
	}
	captureCode(t, "a missing photo", func() error {
		_, err := e.client.GetPhoto(ctx, &hzv1.GetPhotoRequest{Key: fmt.Sprintf("meals/%d/none.jpg", user)})
		return err
	}(), codes.NotFound)
	// No caller at all.
	_, err = e.client.ListDrafts(context.Background(), &hzv1.ListDraftsRequest{})
	captureCode(t, "no caller", err, codes.Unauthenticated)
}

func TestCapturePhotosOverTheWire(t *testing.T) {
	e := startCaptureEnv(t)
	ctx, user := e.person(true)
	strangerCtx, _ := e.person(true)
	taken := time.Date(2026, 12, 26, 9, 15, 0, 0, time.UTC)
	data := captureJPEG(t, 640, 480)

	first, err := e.client.UploadPhoto(ctx, &hzv1.UploadPhotoRequest{ClientPhotoId: "u-1", Data: data, Mime: "image/jpeg", TakenAt: timestamppb.New(taken)})
	if err != nil || first.GetDuplicate() || !strings.HasPrefix(first.GetPhoto().GetKey(), fmt.Sprintf("meals/%d/", user)) ||
		first.GetPhoto().GetWidth() != 640 || !first.GetPhoto().GetTakenAt().AsTime().Equal(taken) {
		t.Fatalf("upload: %+v %v", first, err)
	}
	again, err := e.client.UploadPhoto(ctx, &hzv1.UploadPhotoRequest{ClientPhotoId: "u-1", Data: data})
	if err != nil || !again.GetDuplicate() || again.GetPhoto().GetKey() != first.GetPhoto().GetKey() {
		t.Fatalf("retry: %+v %v", again, err)
	}
	thumb, err := e.client.GetPhoto(ctx, &hzv1.GetPhotoRequest{Key: first.GetPhoto().GetKey(), MaxEdge: 320})
	if err != nil || thumb.GetMime() != "image/jpeg" || thumb.GetWidth() != 320 || thumb.GetHeight() != 240 {
		t.Fatalf("thumbnail: %v %s %dx%d", err, thumb.GetMime(), thumb.GetWidth(), thumb.GetHeight())
	}
	if _, err := e.client.GetPhoto(strangerCtx, &hzv1.GetPhotoRequest{Key: first.GetPhoto().GetKey()}); status.Code(err) != codes.NotFound {
		t.Errorf("someone else's photo: %v", err)
	}

	heic := append([]byte{0, 0, 0, 0x18}, []byte("ftypheic\x00\x00\x00\x00mif1heic")...)
	_, err = e.client.UploadPhoto(ctx, &hzv1.UploadPhotoRequest{ClientPhotoId: "u-heic", Data: heic, Mime: "image/heic"})
	if status.Code(err) != codes.InvalidArgument || !strings.Contains(status.Convert(err).Message(), "JPEG") {
		t.Errorf("HEIC: %v", err)
	}
	var md metadata.MD
	_, err = e.client.UploadPhoto(ctx, &hzv1.UploadPhotoRequest{ClientPhotoId: "u-big", Data: make([]byte, photos.MaxBytes+1)}, grpc.Trailer(&md))
	if status.Code(err) != codes.InvalidArgument || captureReason(md) != "LIMIT" {
		t.Errorf("over 8 MiB: %v %q", err, captureReason(md))
	}
	e.objs.down.Store(true)
	md = nil
	_, err = e.client.UploadPhoto(ctx, &hzv1.UploadPhotoRequest{ClientPhotoId: "u-down", Data: captureJPEG(t, 16, 16)}, grpc.Trailer(&md))
	e.objs.down.Store(false)
	if status.Code(err) != codes.Unavailable || captureReason(md) != "STORAGE_UNAVAILABLE" {
		t.Errorf("storage down: %v %q", err, captureReason(md))
	}
}

// recvUntil reads the stream until pick returns true.
func captureRecvUntil(t *testing.T, s hzv1.CaptureService_WatchDraftsClient, what string, pick func(*hzv1.WatchDraftsResponse) bool) *hzv1.WatchDraftsResponse {
	t.Helper()
	type got struct {
		r   *hzv1.WatchDraftsResponse
		err error
	}
	deadline := time.After(15 * time.Second)
	for {
		ch := make(chan got, 1)
		go func() { r, err := s.Recv(); ch <- got{r, err} }()
		select {
		case g := <-ch:
			if g.err != nil {
				t.Fatalf("waiting for %s: %v", what, g.err)
			}
			if pick(g.r) {
				return g.r
			}
		case <-deadline:
			t.Fatalf("timed out waiting for %s", what)
		}
	}
}

// The whole loop over the wire: photos found by the app become a draft that the worker fills (the fake
// agent), WatchDrafts shows it, the person confirms what they saw.
func TestCaptureDraftLoop(t *testing.T) {
	e := startCaptureEnv(t)
	ctx, user := e.person(true)
	msk, _ := time.LoadLocation("Europe/Moscow")
	t1 := time.Now().In(msk).Add(-3 * time.Hour).Truncate(time.Second)
	p2 := e.upload(ctx, t1.Add(6*time.Minute))
	p1 := e.upload(ctx, t1)

	wctx, cancel := context.WithCancel(ctx)
	defer cancel()
	watch, err := e.client.WatchDrafts(wctx, &hzv1.WatchDraftsRequest{})
	if err != nil {
		t.Fatal(err)
	}
	captureRecvUntil(t, watch, "synced", func(r *hzv1.WatchDraftsResponse) bool { return r.GetSynced() })

	sub, err := e.client.SubmitPhotoGroup(ctx, &hzv1.SubmitPhotoGroupRequest{
		ClientGroupId: "grp-1", PhotoKeys: []string{p2.GetKey(), p1.GetKey()}, Origin: hzv1.DraftOrigin_DRAFT_ORIGIN_AUTO,
		Hint: hzv1.PhotoHint_PHOTO_HINT_FOOD,
	})
	if err != nil {
		t.Fatalf("submit: %v", err)
	}
	d := sub.GetDraft()
	if d.GetOrigin() != hzv1.DraftOrigin_DRAFT_ORIGIN_AUTO || len(d.GetPhotos()) != 2 || d.GetPhotos()[0].GetKey() != p1.GetKey() ||
		d.GetPhotos()[0].GetWidth() != 48 || !d.GetCapturedFrom().AsTime().Equal(t1) {
		t.Fatalf("submitted draft: %+v", d)
	}
	dup, err := e.client.SubmitPhotoGroup(ctx, &hzv1.SubmitPhotoGroupRequest{ClientGroupId: "grp-1", PhotoKeys: []string{p1.GetKey()}})
	if err != nil || !dup.GetDuplicate() || dup.GetDraft().GetId() != d.GetId() {
		t.Fatalf("repeated group: %v %v", err, dup.GetDuplicate())
	}

	ev := captureRecvUntil(t, watch, "the draft ready", func(r *hzv1.WatchDraftsResponse) bool {
		return r.GetDraft().GetId() == d.GetId() && r.GetDraft().GetStatus() == hzv1.DraftStatus_DRAFT_STATUS_READY
	})
	ready := ev.GetDraft()
	if ev.GetOpenCount() != 1 || !ready.GetConfident() || ready.GetProposal().GetId() != 0 ||
		!ready.GetProposal().GetEatenAt().AsTime().Equal(t1) || ready.GetProposal().GetTotals().GetKcal() != 700 ||
		len(ready.GetProposal().GetPhotos()) != 2 || ready.GetProposal().GetPhotos()[0].GetWidth() != 48 || len(ready.GetRefinements()) != 2 {
		t.Fatalf("ready draft: open=%d %+v", ev.GetOpenCount(), ready)
	}

	// The person saw version N; a change in between makes their confirmation stale.
	split, err := e.client.SetDraftSplit(ctx, &hzv1.SetDraftSplitRequest{DraftId: d.GetId(), Version: ready.GetVersion(), Days: 2})
	if err != nil {
		t.Fatal(err)
	}
	var md metadata.MD
	_, err = e.client.ConfirmDraft(ctx, &hzv1.ConfirmDraftRequest{DraftId: d.GetId(), Version: ready.GetVersion()}, grpc.Trailer(&md))
	if status.Code(err) != codes.FailedPrecondition || captureReason(md) != "STALE_VERSION" {
		t.Fatalf("stale confirm: %v %q", err, captureReason(md))
	}
	back, err := e.client.SetDraftSplit(ctx, &hzv1.SetDraftSplitRequest{DraftId: d.GetId(), Version: split.GetDraft().GetVersion(), Days: 1})
	if err != nil || back.GetDraft().GetSplitDays() != 0 {
		t.Fatalf("back to one day: %v", err)
	}
	conf, err := e.client.ConfirmDraft(ctx, &hzv1.ConfirmDraftRequest{DraftId: d.GetId(), Version: back.GetDraft().GetVersion()})
	if err != nil {
		t.Fatalf("confirm: %v", err)
	}
	if conf.GetDraft().GetStatus() != hzv1.DraftStatus_DRAFT_STATUS_CONFIRMED || len(conf.GetMeals()) != 1 ||
		conf.GetDraft().GetMealIds()[0] != conf.GetMeals()[0].GetId() {
		t.Fatalf("confirmed: %+v", conf)
	}
	meal := conf.GetMeals()[0]
	if !meal.GetEatenAt().AsTime().Equal(t1) || meal.GetTotals().GetKcal() != 700 || meal.GetPhotos()[0].GetWidth() != 48 ||
		meal.GetSource() != hzv1.MealSource_MEAL_SOURCE_PHOTO || meal.GetChangeSeq() == 0 {
		t.Fatalf("saved meal: %+v", meal)
	}
	if day := conf.GetDay(); day == nil {
		t.Error("the confirmation carries no day")
	} else if dt := day.GetDate(); dt.GetDay() != int32(t1.Day()) || len(day.GetMeals()) != 1 {
		t.Errorf("day: %+v", day)
	}
	captureRecvUntil(t, watch, "the confirmation", func(r *hzv1.WatchDraftsResponse) bool {
		return r.GetDraft().GetId() == d.GetId() && r.GetDraft().GetStatus() == hzv1.DraftStatus_DRAFT_STATUS_CONFIRMED && r.GetOpenCount() == 0
	})
	var n int
	_ = e.conn.QueryRow(context.Background(), `SELECT COUNT(*) FROM meal_entries WHERE tg_user_id = $1`, user).Scan(&n)
	if n != 1 {
		t.Errorf("meals: %d", n)
	}
}

func TestWatchDraftsSnapshotHeartbeatAndExpiry(t *testing.T) {
	e := startCaptureEnv(t)
	ctx, user := e.person(true)
	open, err := e.client.SubmitText(ctx, &hzv1.SubmitTextRequest{Text: "кефир"})
	if err != nil {
		t.Fatal(err)
	}
	closed, err := e.client.SubmitText(ctx, &hzv1.SubmitTextRequest{Text: "яблоко"})
	if err != nil {
		t.Fatal(err)
	}
	if _, err := e.client.RejectDraft(ctx, &hzv1.RejectDraftRequest{DraftId: closed.GetDraft().GetId(), Reason: hzv1.RejectReason_REJECT_REASON_DUPLICATE}); err != nil {
		t.Fatal(err)
	}
	// Wait for the open one to be ready, so the snapshot is stable.
	deadline := time.Now().Add(15 * time.Second)
	for {
		g, err := e.client.GetDraft(ctx, &hzv1.GetDraftRequest{DraftId: open.GetDraft().GetId()})
		if err == nil && g.GetDraft().GetStatus() == hzv1.DraftStatus_DRAFT_STATUS_READY {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("draft never ready")
		}
		time.Sleep(30 * time.Millisecond)
	}

	wctx, cancel := context.WithCancel(ctx)
	defer cancel()
	watch, err := e.client.WatchDrafts(wctx, &hzv1.WatchDraftsRequest{})
	if err != nil {
		t.Fatal(err)
	}
	first, err := watch.Recv()
	if err != nil || first.GetDraft().GetId() != open.GetDraft().GetId() || first.GetOpenCount() != 1 {
		t.Fatalf("snapshot: %+v %v (the rejected draft must not be in it)", first, err)
	}
	synced, err := watch.Recv()
	if err != nil || !synced.GetSynced() || synced.GetOpenCount() != 1 {
		t.Fatalf("synced: %+v %v", synced, err)
	}
	start := time.Now()
	beat := captureRecvUntil(t, watch, "a heartbeat", func(r *hzv1.WatchDraftsResponse) bool { return r.GetHeartbeat() != nil })
	if time.Since(start) > 2*time.Second || beat.GetOpenCount() != 1 {
		t.Errorf("heartbeat after %v, open=%d", time.Since(start), beat.GetOpenCount())
	}
	cancel()

	// A token that expires ends the stream with UNAUTHENTICATED.
	name := fmt.Sprint(user)
	e.setCaller(name, Caller{UserID: user, Timezone: "Europe/Moscow", Access: domain.AccessApproved, Consent: true,
		TokenExp: time.Now().Add(400 * time.Millisecond)})
	short, err := e.client.WatchDrafts(ctx, &hzv1.WatchDraftsRequest{})
	if err != nil {
		t.Fatal(err)
	}
	for {
		_, err := short.Recv()
		if err != nil {
			if status.Code(err) != codes.Unauthenticated {
				t.Fatalf("expired token: %v", err)
			}
			break
		}
	}
}

func TestCaptureCorrectionsAndOutcomes(t *testing.T) {
	e := startCaptureEnv(t)
	ctx, _ := e.person(true)

	q, err := e.client.SubmitText(ctx, &hzv1.SubmitTextRequest{Text: "что-то вкусное?", ClientGroupId: "t-1"})
	if err != nil {
		t.Fatal(err)
	}
	waitFor := func(id int64, what string, ok func(*hzv1.Draft) bool) *hzv1.Draft {
		t.Helper()
		deadline := time.Now().Add(15 * time.Second)
		for time.Now().Before(deadline) {
			g, err := e.client.GetDraft(ctx, &hzv1.GetDraftRequest{DraftId: id})
			if err != nil {
				t.Fatal(err)
			}
			if ok(g.GetDraft()) {
				return g.GetDraft()
			}
			time.Sleep(30 * time.Millisecond)
		}
		t.Fatalf("draft %d never %s", id, what)
		return nil
	}
	asks := waitFor(q.GetDraft().GetId(), "asked", func(d *hzv1.Draft) bool {
		return d.GetStatus() == hzv1.DraftStatus_DRAFT_STATUS_NEEDS_ANSWER
	})
	if asks.GetQuestion().GetText() != "Сколько съели?" || len(asks.GetQuestion().GetOptions()) != 2 || asks.GetProposal() != nil {
		t.Fatalf("question: %+v", asks)
	}
	ans, err := e.client.AnswerDraftQuestion(ctx, &hzv1.AnswerDraftQuestionRequest{DraftId: asks.GetId(), Version: asks.GetVersion(), OptionIndex: -1, Text: "половину"})
	if err != nil || ans.GetDraft().GetQuestion() != nil {
		t.Fatalf("answer: %v", err)
	}
	ready := waitFor(asks.GetId(), "ready", func(d *hzv1.Draft) bool { return d.GetStatus() == hzv1.DraftStatus_DRAFT_STATUS_READY })
	amended, err := e.client.AmendDraft(ctx, &hzv1.AmendDraftRequest{DraftId: ready.GetId(), Version: ready.GetVersion(), Text: "и хлеб"})
	if err != nil || amended.GetDraft().GetStatus() == hzv1.DraftStatus_DRAFT_STATUS_READY {
		t.Fatalf("amend: %v %s", err, amended.GetDraft().GetStatus())
	}
	again := waitFor(ready.GetId(), "ready again", func(d *hzv1.Draft) bool {
		return d.GetStatus() == hzv1.DraftStatus_DRAFT_STATUS_READY && d.GetVersion() > amended.GetDraft().GetVersion()
	})
	if n := len(again.GetProposal().GetItems()); n != 2 || !strings.Contains(again.GetProposal().GetItems()[1].GetName(), "и хлеб") {
		t.Fatalf("amended proposal: %+v", again.GetProposal())
	}
	if len(again.GetThread()) < 3 {
		t.Errorf("thread: %+v", again.GetThread())
	}

	other, err := e.client.SubmitText(ctx, &hzv1.SubmitTextRequest{Text: "сырники"})
	if err != nil {
		t.Fatal(err)
	}
	otherReady := waitFor(other.GetDraft().GetId(), "ready", func(d *hzv1.Draft) bool { return d.GetStatus() == hzv1.DraftStatus_DRAFT_STATUS_READY })
	all, err := e.client.ConfirmDrafts(ctx, &hzv1.ConfirmDraftsRequest{Drafts: []*hzv1.DraftRef{
		{DraftId: again.GetId(), Version: again.GetVersion()},
		{DraftId: otherReady.GetId(), Version: otherReady.GetVersion() - 1},
	}})
	if err != nil {
		t.Fatal(err)
	}
	if len(all.GetResults()) != 2 || !all.GetResults()[0].GetOk() || len(all.GetResults()[0].GetMealIds()) != 1 ||
		all.GetResults()[1].GetOk() || !strings.Contains(all.GetResults()[1].GetError(), "изменился") || all.GetOpenCount() != 1 {
		t.Fatalf("confirm all: %+v", all)
	}
	rej, err := e.client.RejectDraft(ctx, &hzv1.RejectDraftRequest{DraftId: otherReady.GetId(), Reason: hzv1.RejectReason_REJECT_REASON_NOT_MINE})
	if err != nil || rej.GetDraft().GetStatus() != hzv1.DraftStatus_DRAFT_STATUS_REJECTED || rej.GetOpenCount() != 0 {
		t.Fatalf("reject: %v %+v", err, rej)
	}
	list, err := e.client.ListDrafts(ctx, &hzv1.ListDraftsRequest{IncludeClosed: true})
	if err != nil || len(list.GetDrafts()) != 2 || list.GetOpenCount() != 0 {
		t.Fatalf("list all: %v %d", err, len(list.GetDrafts()))
	}
	if open, _ := e.client.ListDrafts(ctx, &hzv1.ListDraftsRequest{}); len(open.GetDrafts()) != 0 {
		t.Errorf("open drafts left: %d", len(open.GetDrafts()))
	}

	// Errors and their reasons.
	var md metadata.MD
	_, err = e.client.GetDraft(ctx, &hzv1.GetDraftRequest{DraftId: 999999999})
	captureCode(t, "unknown draft", err, codes.NotFound)
	_, err = e.client.SetDraftSplit(ctx, &hzv1.SetDraftSplitRequest{DraftId: again.GetId(), Version: 1, Days: 30})
	captureCode(t, "30 days", err, codes.InvalidArgument)
	_, err = e.client.RetryDraft(ctx, &hzv1.RetryDraftRequest{DraftId: again.GetId()})
	captureCode(t, "retrying a confirmed draft", err, codes.FailedPrecondition)
	_, err = e.client.SubmitVoice(ctx, &hzv1.SubmitVoiceRequest{Audio: []byte("x")}, grpc.Trailer(&md))
	captureCode(t, "voice is off", err, codes.Unavailable)
	_, err = e.client.SubmitPhotoGroup(ctx, &hzv1.SubmitPhotoGroupRequest{PhotoKeys: []string{"meals/1/nope.jpg"}})
	captureCode(t, "a photo that was never uploaded", err, codes.NotFound)
}

// When notifications may have been missed (here: a draft is rejected without one, then the LISTEN
// connection drops), the stream sends its snapshot again with the drafts closed meanwhile, so the app
// drops them from its inbox, and `synced` again.
func TestWatchDraftsResyncCarriesClosedDrafts(t *testing.T) {
	e := startCaptureEnv(t)
	ctx, _ := e.person(true)
	sub, err := e.client.SubmitText(ctx, &hzv1.SubmitTextRequest{Text: "кефир"})
	if err != nil {
		t.Fatal(err)
	}
	id := sub.GetDraft().GetId()
	deadline := time.Now().Add(15 * time.Second)
	for {
		g, err := e.client.GetDraft(ctx, &hzv1.GetDraftRequest{DraftId: id})
		if err == nil && g.GetDraft().GetStatus() == hzv1.DraftStatus_DRAFT_STATUS_READY {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("draft never ready")
		}
		time.Sleep(30 * time.Millisecond)
	}
	wctx, cancel := context.WithCancel(ctx)
	defer cancel()
	watch, err := e.client.WatchDrafts(wctx, &hzv1.WatchDraftsRequest{})
	if err != nil {
		t.Fatal(err)
	}
	captureRecvUntil(t, watch, "synced", func(r *hzv1.WatchDraftsResponse) bool { return r.GetSynced() })

	// Rejected with no notification: as if it had been lost.
	if _, err := e.conn.Exec(context.Background(), `UPDATE meal_drafts SET status = 'rejected', version = version + 1, updated_at = NOW()
		WHERE id = $1`, id); err != nil {
		t.Fatal(err)
	}
	// The LISTEN connection drops (once it is up).
	for killed := 0; killed == 0; {
		if err := e.conn.QueryRow(context.Background(), `SELECT COUNT(pg_terminate_backend(pid)) FROM pg_stat_activity
			WHERE datname = current_database() AND query = 'LISTEN hz_drafts' AND pid <> pg_backend_pid()`).Scan(&killed); err != nil {
			t.Fatal(err)
		}
		if killed == 0 {
			if time.Now().After(deadline.Add(10 * time.Second)) {
				t.Fatal("no LISTEN connection to drop")
			}
			time.Sleep(50 * time.Millisecond)
		}
	}
	closed := captureRecvUntil(t, watch, "the rejected draft", func(r *hzv1.WatchDraftsResponse) bool {
		return r.GetDraft().GetId() == id && r.GetDraft().GetStatus() == hzv1.DraftStatus_DRAFT_STATUS_REJECTED
	})
	if closed.GetOpenCount() != 0 {
		t.Errorf("open count with the rejected draft: %d", closed.GetOpenCount())
	}
	captureRecvUntil(t, watch, "synced again", func(r *hzv1.WatchDraftsResponse) bool { return r.GetSynced() })
}

// Security regression (medium): one account opened 10 000 WatchDrafts streams, and every change of a draft
// was read once per stream (60 000 events and 120 000 transactions for 10 texts; other callers' GetDay went
// from 10 ms to 6 s). A person keeps diary.MaxWatchers streams: a new one closes the oldest with
// UNAVAILABLE (the app reconnects if it is still there), the others go on.
func TestWatchDraftsPerPersonCap(t *testing.T) {
	e := startCaptureEnv(t)
	ctx, _ := e.person(true)
	wctx, cancel := context.WithCancel(ctx)
	defer cancel()
	streams := make([]hzv1.CaptureService_WatchDraftsClient, 0, diary.MaxWatchers+1)
	for range diary.MaxWatchers + 1 {
		w, err := e.client.WatchDrafts(wctx, &hzv1.WatchDraftsRequest{})
		if err != nil {
			t.Fatal(err)
		}
		// Subscribed once the snapshot is through.
		captureRecvUntil(t, w, "synced", func(r *hzv1.WatchDraftsResponse) bool { return r.GetSynced() })
		streams = append(streams, w)
	}
	for {
		_, err := streams[0].Recv()
		if err == nil {
			continue
		}
		if status.Code(err) != codes.Unavailable {
			t.Fatalf("the oldest stream: %v", err)
		}
		break
	}
	// The newest still hears about a change.
	if _, err := e.client.SubmitText(ctx, &hzv1.SubmitTextRequest{Text: "кефир"}); err != nil {
		t.Fatal(err)
	}
	captureRecvUntil(t, streams[diary.MaxWatchers], "the new draft", func(r *hzv1.WatchDraftsResponse) bool { return r.GetDraft() != nil })
}

// Security regression (low): ConfirmDrafts took any number of refs (2.8 million fit in a request), one
// transaction each, one after another. Now at most maxConfirmRefs, a draft named twice is confirmed once.
func TestConfirmDraftsBounds(t *testing.T) {
	e := startCaptureEnv(t)
	ctx, _ := e.person(true)
	refs := make([]*hzv1.DraftRef, maxConfirmRefs+1)
	for i := range refs {
		refs[i] = &hzv1.DraftRef{DraftId: int64(i + 1), Version: 1}
	}
	var trailer metadata.MD
	_, err := e.client.ConfirmDrafts(ctx, &hzv1.ConfirmDraftsRequest{Drafts: refs}, grpc.Trailer(&trailer))
	if status.Code(err) != codes.InvalidArgument || captureReason(trailer) != "LIMIT" {
		t.Fatalf("%d refs: %v %q", len(refs), err, captureReason(trailer))
	}
	res, err := e.client.ConfirmDrafts(ctx, &hzv1.ConfirmDraftsRequest{Drafts: []*hzv1.DraftRef{{DraftId: 999999999, Version: 1}, {DraftId: 999999999, Version: 1}}})
	if err != nil || len(res.GetResults()) != 1 {
		t.Fatalf("a draft named twice: %+v %v", res, err)
	}
}
