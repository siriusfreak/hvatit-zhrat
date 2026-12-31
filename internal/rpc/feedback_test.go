package rpc

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"image"
	"image/png"
	"io"
	"log/slog"
	"net"
	"os"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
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
	"github.com/siriusfreak/hvatit-zhrat/internal/feedback"
	"github.com/siriusfreak/hvatit-zhrat/internal/storage/objects"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

func TestCleanDiagnostics(t *testing.T) {
	if cleanDiagnostics(nil) != nil {
		t.Fatal("left out stays left out")
	}
	in := &hzv1.FeedbackDiagnostics{
		AppVersion: "1.0.0", Build: "42", Platform: hzv1.Platform(99), OsVersion: "27.2", DeviceModel: "iPhone17,1",
		ServerUrl: "https://me:pw@food.example.org/api?token=x", Screen: "/inbox/draft/1234?tab=2", QueuedWrites: -5,
		LogDropped: 2,
	}
	for i := 0; i < 250; i++ {
		in.Log = append(in.Log, &hzv1.FeedbackLogLine{Level: "WARNING", Target: "hz_core::sync",
			Message: fmt.Sprintf("line %d: authorization: Bearer secret%d", i, i)})
	}
	in.Log = append(in.Log, &hzv1.FeedbackLogLine{Level: "error", Message: "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.sig"})
	out := cleanDiagnostics(in)
	if out.GetServerUrl() != "https://food.example.org" || out.GetScreen() != "/inbox/draft/:id" ||
		out.GetPlatform() != hzv1.Platform_PLATFORM_UNSPECIFIED || out.GetQueuedWrites() != 0 || out.GetAppVersion() != "1.0.0" {
		t.Fatalf("fields %+v", out)
	}
	// 251 lines: the oldest 51 over the bound and the last one (all token) are dropped, on top of the app's 2.
	if len(out.GetLog()) != 199 || out.GetLogDropped() != 2+51+1 {
		t.Fatalf("%d lines, %d dropped", len(out.GetLog()), out.GetLogDropped())
	}
	first := out.GetLog()[0]
	if first.GetLevel() != "warn" || first.GetMessage() != "line 51: authorization: <token>" || first.GetTarget() != "hz_core::sync" {
		t.Fatalf("first line %+v", first)
	}
	// The whole stays under 64 KB: long lines are cut first, then the oldest lines go.
	big := &hzv1.FeedbackDiagnostics{}
	for i := 0; i < 200; i++ {
		big.Log = append(big.Log, &hzv1.FeedbackLogLine{Target: strings.Repeat("t", 200), Message: strings.Repeat("ш ", 400)})
	}
	out = cleanDiagnostics(big)
	if len(out.GetLog()) == 200 || out.GetLogDropped() == 0 {
		t.Fatalf("not cut: %d lines", len(out.GetLog()))
	}
}

func TestScreenshotMime(t *testing.T) {
	var buf bytes.Buffer
	if err := png.Encode(&buf, image.NewRGBA(image.Rect(0, 0, 4, 4))); err != nil {
		t.Fatal(err)
	}
	if !screenshotMime("image/png", buf.Bytes()) || screenshotMime("image/webp", buf.Bytes()) || screenshotMime("image/png", []byte("GIF89a....")) {
		t.Error("screenshot types")
	}
	now := time.Date(2026, 12, 29, 12, 0, 0, 0, time.UTC)
	if got := plausibleCreatedAt(now.Add(-time.Hour), now); !got.Equal(now.Add(-time.Hour)) {
		t.Errorf("an hour ago: %v", got)
	}
	if !plausibleCreatedAt(now.Add(time.Hour), now).IsZero() || !plausibleCreatedAt(now.AddDate(-1, 0, 0), now).IsZero() {
		t.Error("a wrong clock says nothing")
	}
}

type feedbackEnv struct {
	t        *testing.T
	ctx      context.Context
	store    *postgres.Store
	objs     *objects.Client
	deps     *Deps
	hooks    *coreHooks
	feedback hzv1.FeedbackServiceClient
	admin    hzv1.AdminServiceClient
	mu       sync.Mutex
	callers  map[string]Caller
}

func startFeedbackEnv(t *testing.T) *feedbackEnv {
	t.Helper()
	url := os.Getenv("FOODBOT_TEST_DATABASE_URL")
	if url == "" {
		t.Skip("FOODBOT_TEST_DATABASE_URL is not set")
	}
	ctx := context.Background()
	store, err := postgres.NewStore(ctx, url)
	if err != nil {
		t.Fatalf("store: %v", err)
	}
	objs, err := objects.NewFS(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	if err := objs.EnsureBucket(ctx); err != nil {
		t.Fatal(err)
	}
	log := slog.New(slog.NewTextHandler(io.Discard, nil))
	drafts := diary.New(store, objs, nil, nil, diary.Options{FakeAgent: true, DatabaseURL: url}, log)
	e := &feedbackEnv{t: t, ctx: ctx, store: store, objs: objs, hooks: newCoreHooks(), callers: map[string]Caller{}}
	e.deps = &Deps{Store: store, Objects: objs, Drafts: drafts, Log: log, Telegram: e.hooks,
		Site: SiteInfo{Contact: "food@example.org"}}

	srv := grpc.NewServer(grpc.UnaryInterceptor(func(ctx context.Context, req any, _ *grpc.UnaryServerInfo, h grpc.UnaryHandler) (any, error) {
		md, _ := metadata.FromIncomingContext(ctx)
		if v := md.Get("x-test-user"); len(v) == 1 {
			e.mu.Lock()
			c, ok := e.callers[v[0]]
			e.mu.Unlock()
			if ok {
				ctx = WithCaller(ctx, c)
			}
		}
		return h(ctx, req)
	}), grpc.MaxRecvMsgSize(8<<20))
	hzv1.RegisterFeedbackServiceServer(srv, NewFeedbackServer(e.deps))
	hzv1.RegisterAdminServiceServer(srv, NewAdminServer(e.deps))
	lis := bufconn.Listen(1 << 20)
	go func() { _ = srv.Serve(lis) }()
	conn, err := grpc.NewClient("passthrough:///bufnet",
		grpc.WithContextDialer(func(ctx context.Context, _ string) (net.Conn, error) { return lis.DialContext(ctx) }),
		grpc.WithTransportCredentials(insecure.NewCredentials()), grpc.WithDefaultCallOptions(grpc.MaxCallSendMsgSize(8<<20)))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		_ = conn.Close()
		srv.Stop()
		_ = store.Close()
	})
	e.feedback = hzv1.NewFeedbackServiceClient(conn)
	e.admin = hzv1.NewAdminServiceClient(conn)
	return e
}

// person makes an approved user and returns a context that calls as them.
func (e *feedbackEnv) person(name string, admin bool) (context.Context, int64) {
	e.t.Helper()
	id := -(7_000_000_000 + time.Now().UnixNano()%1_000_000_000)
	if err := e.store.EnsureUserApproved(e.ctx, domain.User{TGUserID: id, FirstName: name, Username: strings.ToLower(name)}); err != nil {
		e.t.Fatal(err)
	}
	e.t.Cleanup(func() { _, _ = e.store.DeleteUserData(context.Background(), id) })
	key := fmt.Sprint(id)
	e.mu.Lock()
	e.callers[key] = Caller{UserID: id, Name: name, Access: domain.AccessApproved, IsAdmin: admin}
	e.mu.Unlock()
	return metadata.AppendToOutgoingContext(context.Background(), "x-test-user", key), id
}

func feedbackPNG(t *testing.T, w, h int) []byte {
	t.Helper()
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	for i := range img.Pix {
		img.Pix[i] = byte(i % 251)
	}
	var buf bytes.Buffer
	if err := png.Encode(&buf, img); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

func TestFeedbackService(t *testing.T) {
	e := startFeedbackEnv(t)
	author, authorID := e.person("Саша", false)
	adminCtx, adminID := e.person("Админ", true)

	cid := fmt.Sprintf("3f2a1b4c-%d", time.Now().UnixNano())
	shot := feedbackPNG(t, 120, 260)
	req := &hzv1.SubmitFeedbackRequest{
		ClientFeedbackId: cid, Kind: hzv1.FeedbackKind_FEEDBACK_KIND_BUG, Text: "  Не грузится фото  ",
		Screenshot: shot, ScreenshotMime: "image/png", Source: hzv1.FeedbackSource_FEEDBACK_SOURCE_SHAKE,
		CreatedAt: timestamppb.New(time.Now().Add(-time.Minute)),
		Diagnostics: &hzv1.FeedbackDiagnostics{AppVersion: "1.0.0", Build: "42", Platform: hzv1.Platform_PLATFORM_IOS,
			OsVersion: "27.2", DeviceModel: "iPhone17,1", ServerUrl: "https://food.example.org/x?y", Screen: "/today",
			UserId: 999999, // a client's word: the server keeps the caller's id
			Log:    []*hzv1.FeedbackLogLine{{Level: "error", Target: "hz_core::sync", Message: "refresh_token=abc failed for sasha@example.org"}}},
	}

	// Refusals first: nothing is stored by them.
	for name, bad := range map[string]struct {
		edit func(*hzv1.SubmitFeedbackRequest)
		code codes.Code
	}{
		"no id":        {func(r *hzv1.SubmitFeedbackRequest) { r.ClientFeedbackId = "" }, codes.InvalidArgument},
		"bad id":       {func(r *hzv1.SubmitFeedbackRequest) { r.ClientFeedbackId = "a/b" }, codes.InvalidArgument},
		"no text":      {func(r *hzv1.SubmitFeedbackRequest) { r.Text = " \n " }, codes.InvalidArgument},
		"long text":    {func(r *hzv1.SubmitFeedbackRequest) { r.Text = strings.Repeat("я", 4001) }, codes.InvalidArgument},
		"webp":         {func(r *hzv1.SubmitFeedbackRequest) { r.ScreenshotMime = "image/webp" }, codes.InvalidArgument},
		"not an image": {func(r *hzv1.SubmitFeedbackRequest) { r.Screenshot = []byte("hello, not a png") }, codes.InvalidArgument},
		"over 2 MB":    {func(r *hzv1.SubmitFeedbackRequest) { r.Screenshot = make([]byte, 2<<20+1) }, codes.ResourceExhausted},
	} {
		r := &hzv1.SubmitFeedbackRequest{ClientFeedbackId: cid + "-bad", Text: "x", Screenshot: shot, ScreenshotMime: "image/png"}
		bad.edit(r)
		if _, err := e.feedback.SubmitFeedback(author, r); status.Code(err) != bad.code {
			t.Errorf("%s: %v", name, err)
		}
	}
	if _, err := e.feedback.SubmitFeedback(context.Background(), req); status.Code(err) != codes.Unauthenticated {
		t.Errorf("no caller: %v", err)
	}

	resp, err := e.feedback.SubmitFeedback(author, req)
	if err != nil || resp.GetFeedbackId() == 0 || resp.GetDuplicate() {
		t.Fatalf("submit %+v %v", resp, err)
	}
	again, err := e.feedback.SubmitFeedback(author, req)
	if err != nil || !again.GetDuplicate() || again.GetFeedbackId() != resp.GetFeedbackId() {
		t.Fatalf("repeat %+v %v", again, err)
	}
	select {
	case n := <-e.hooks.feedback:
		if n.ID != resp.GetFeedbackId() || n.Kind != feedback.KindBug || n.Source != feedback.SourceShake || n.Text != "Не грузится фото" ||
			n.UserID != authorID || n.Name != "Саша" || n.Platform != "ios" || n.DeviceModel != "iPhone17,1" || !bytes.Equal(n.Screenshot, shot) ||
			n.ScreenMime != "image/png" {
			t.Fatalf("notice %+v", n)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("no notice to the administrators")
	}
	select {
	case n := <-e.hooks.feedback:
		t.Fatalf("a repeat notified again: %+v", n)
	case <-time.After(200 * time.Millisecond):
	}

	// The administrators' list: newest first, scrubbed again on the server.
	if _, err := e.admin.ListFeedback(author, &hzv1.ListFeedbackRequest{}); status.Code(err) != codes.PermissionDenied {
		t.Fatalf("not an admin: %v", err)
	}
	list, err := e.admin.ListFeedback(adminCtx, &hzv1.ListFeedbackRequest{Statuses: []hzv1.FeedbackStatus{hzv1.FeedbackStatus_FEEDBACK_STATUS_NEW}, Limit: 200})
	if err != nil || list.GetNewCount() < 1 {
		t.Fatalf("list %+v %v", list, err)
	}
	var rep *hzv1.FeedbackReport
	for _, r := range list.GetReports() {
		if r.GetId() == resp.GetFeedbackId() {
			rep = r
		}
	}
	if rep == nil {
		t.Fatalf("the report is not listed: %+v", list)
	}
	d := rep.GetDiagnostics()
	if rep.GetUserId() != authorID || rep.GetDisplayName() != "Саша" || rep.GetText() != "Не грузится фото" || !rep.GetHasScreenshot() ||
		rep.GetScreenshotWidth() != 120 || rep.GetScreenshotHeight() != 260 || rep.GetStatus() != hzv1.FeedbackStatus_FEEDBACK_STATUS_NEW ||
		rep.GetSource() != hzv1.FeedbackSource_FEEDBACK_SOURCE_SHAKE || rep.GetCreatedAt() == nil || rep.GetStatusAt() != nil ||
		d.GetServerUrl() != "https://food.example.org" || d.GetUserId() != authorID || len(d.GetLog()) != 1 || d.GetLog()[0].GetMessage() != "refresh_token=<redacted> failed for <email>" {
		t.Fatalf("report %+v", rep)
	}
	if _, err := e.admin.ListFeedback(adminCtx, &hzv1.ListFeedbackRequest{Statuses: []hzv1.FeedbackStatus{hzv1.FeedbackStatus(42)}}); status.Code(err) != codes.InvalidArgument {
		t.Fatalf("an unknown status filter: %v", err)
	}
	page, err := e.admin.ListFeedback(adminCtx, &hzv1.ListFeedbackRequest{Limit: 1, BeforeId: resp.GetFeedbackId() + 1})
	if err != nil || len(page.GetReports()) != 1 || page.GetReports()[0].GetId() != resp.GetFeedbackId() {
		t.Fatalf("one per page %+v %v", page, err)
	}

	// The screenshot, scaled.
	img, err := e.admin.GetFeedbackScreenshot(adminCtx, &hzv1.GetFeedbackScreenshotRequest{FeedbackId: resp.GetFeedbackId(), MaxEdge: 160})
	if err != nil || len(img.GetData()) == 0 || max(img.GetWidth(), img.GetHeight()) > 160 {
		t.Fatalf("screenshot %d bytes %dx%d %v", len(img.GetData()), img.GetWidth(), img.GetHeight(), err)
	}
	if _, err := e.admin.GetFeedbackScreenshot(author, &hzv1.GetFeedbackScreenshotRequest{FeedbackId: resp.GetFeedbackId()}); status.Code(err) != codes.PermissionDenied {
		t.Fatalf("screenshot for a non-admin: %v", err)
	}

	// Status.
	if _, err := e.admin.SetFeedbackStatus(adminCtx, &hzv1.SetFeedbackStatusRequest{FeedbackId: resp.GetFeedbackId()}); status.Code(err) != codes.InvalidArgument {
		t.Fatalf("unspecified status: %v", err)
	}
	if _, err := e.admin.SetFeedbackStatus(adminCtx, &hzv1.SetFeedbackStatusRequest{FeedbackId: 1 << 60, Status: hzv1.FeedbackStatus_FEEDBACK_STATUS_DONE}); status.Code(err) != codes.NotFound {
		t.Fatalf("unknown report: %v", err)
	}
	set, err := e.admin.SetFeedbackStatus(adminCtx, &hzv1.SetFeedbackStatusRequest{FeedbackId: resp.GetFeedbackId(), Status: hzv1.FeedbackStatus_FEEDBACK_STATUS_DONE})
	if err != nil || set.GetReport().GetStatus() != hzv1.FeedbackStatus_FEEDBACK_STATUS_DONE || set.GetReport().GetStatusByUserId() != adminID || set.GetReport().GetStatusAt() == nil {
		t.Fatalf("done %+v %v", set, err)
	}

	// A report without a screenshot or diagnostics.
	plain, err := e.feedback.SubmitFeedback(author, &hzv1.SubmitFeedbackRequest{ClientFeedbackId: cid + "-plain", Text: "Идея: тёмная тема", Kind: hzv1.FeedbackKind_FEEDBACK_KIND_IDEA})
	if err != nil {
		t.Fatal(err)
	}
	if n := <-e.hooks.feedback; n.ID != plain.GetFeedbackId() || n.Screenshot != nil || n.Platform != "" || n.Kind != feedback.KindIdea {
		t.Fatalf("plain notice %+v", n)
	}
	if _, err := e.admin.GetFeedbackScreenshot(adminCtx, &hzv1.GetFeedbackScreenshotRequest{FeedbackId: plain.GetFeedbackId()}); status.Code(err) != codes.NotFound {
		t.Fatalf("no screenshot: %v", err)
	}

	// Retention: the done report goes with its screenshot, the other stays.
	f, err := e.store.FeedbackByID(e.ctx, resp.GetFeedbackId())
	if err != nil {
		t.Fatal(err)
	}
	db, err := pgx.Connect(e.ctx, os.Getenv("FOODBOT_TEST_DATABASE_URL"))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close(e.ctx)
	if _, err := db.Exec(e.ctx, `UPDATE feedback SET received_at = NOW() - interval '200 days' WHERE id = ANY($1)`,
		[]int64{resp.GetFeedbackId(), plain.GetFeedbackId()}); err != nil {
		t.Fatal(err)
	}
	if _, err := PurgeFeedback(e.ctx, e.deps, feedback.RetentionDays); err != nil {
		t.Fatal(err)
	}
	if _, err := e.store.FeedbackByID(e.ctx, resp.GetFeedbackId()); !errors.Is(err, postgres.ErrFeedbackNotFound) {
		t.Fatalf("the old done report stayed: %v", err)
	}
	if _, err := e.store.FeedbackByID(e.ctx, plain.GetFeedbackId()); err != nil {
		t.Fatalf("a report not done stays: %v", err)
	}
	if _, _, err := e.objs.Get(e.ctx, f.ScreenshotKey); !errors.Is(err, objects.ErrNotFound) {
		t.Fatalf("the screenshot is still stored: %v", err)
	}
}

// Ten reports a day; the eleventh names the contact. Storage down keeps nothing.
func TestFeedbackLimits(t *testing.T) {
	e := startFeedbackEnv(t)
	ctx, _ := e.person("Лимит", false)
	base := fmt.Sprintf("lim-%d", time.Now().UnixNano())
	for i := 0; i < feedback.PerDay; i++ {
		if _, err := e.feedback.SubmitFeedback(ctx, &hzv1.SubmitFeedbackRequest{ClientFeedbackId: fmt.Sprintf("%s-%d", base, i), Text: "раз"}); err != nil {
			t.Fatalf("report %d: %v", i, err)
		}
		<-e.hooks.feedback
	}
	var md metadata.MD
	_, err := e.feedback.SubmitFeedback(ctx, &hzv1.SubmitFeedbackRequest{ClientFeedbackId: base + "-x", Text: "ещё"}, grpc.Trailer(&md))
	if status.Code(err) != codes.ResourceExhausted || !strings.Contains(status.Convert(err).Message(), "food@example.org") || captureReason(md) != "LIMIT" {
		t.Fatalf("eleventh: %v %v", err, md)
	}
	// A repeat of a stored one is still answered.
	if r, err := e.feedback.SubmitFeedback(ctx, &hzv1.SubmitFeedbackRequest{ClientFeedbackId: base + "-0", Text: "раз"}); err != nil || !r.GetDuplicate() {
		t.Fatalf("repeat over the limit %+v %v", r, err)
	}

	other, otherID := e.person("Без хранилища", false)
	e.deps.Drafts = nil
	_, err = e.feedback.SubmitFeedback(other, &hzv1.SubmitFeedbackRequest{ClientFeedbackId: base + "-s", Text: "снимок", Screenshot: feedbackPNG(t, 10, 10), ScreenshotMime: "image/png"},
		grpc.Trailer(&md))
	if status.Code(err) != codes.Unavailable || captureReason(md) != "STORAGE_UNAVAILABLE" {
		t.Fatalf("no storage: %v %v", err, md)
	}
	if _, err := e.store.FeedbackByClientID(e.ctx, otherID, base+"-s"); !errors.Is(err, postgres.ErrFeedbackNotFound) {
		t.Fatalf("stored without its screenshot: %v", err)
	}
}
