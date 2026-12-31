package rpc

import (
	"context"
	"errors"
	"net/http"
	"strings"
	"time"

	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/encoding/protojson"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/feedback"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/photos"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// People's reports about the app (docs/app/ADR-0006-feedback-and-tour.md): FeedbackService.SubmitFeedback for
// approved accounts (the gate refuses the others), and AdminService's ListFeedback, SetFeedbackStatus and
// GetFeedbackScreenshot. Nothing of a report goes to the AI, so no consent is needed.

const (
	// feedbackNotifyTimeout bounds the Telegram notice, which runs after the answer.
	feedbackNotifyTimeout = 20 * time.Second
	// maxFeedbackPage bounds ListFeedback's limit.
	maxFeedbackPage = 200
)

var (
	msgFeedbackID       = i18n.T("Нужен идентификатор сообщения от приложения.", "The app's report ID is required.")
	msgFeedbackEmpty    = i18n.T("Напиши, что случилось", "Tell what happened")
	msgFeedbackLong     = i18n.T("Не длиннее 4000 знаков", "4000 characters at most")
	msgFeedbackShot     = i18n.T("Снимок экрана не открылся — убери его и отправь ещё раз", "The screenshot didn't open — remove it and send again")
	msgFeedbackShotBig  = i18n.T("Снимок экрана больше 2 МБ — убери его и отправь ещё раз", "The screenshot is over 2 MB — remove it and send again")
	msgFeedbackShotSize = i18n.T("Снимок экрана слишком большой — убери его и отправь ещё раз", "The screenshot is too large — remove it and send again")
	msgFeedbackLimit    = i18n.T("Уже 10 сообщений за сутки — остальное завтра", "10 reports in a day already — the rest tomorrow")
	msgFeedbackLimitTo  = i18n.T("Уже 10 сообщений за сутки — остальное завтра, или напиши %s", "10 reports in a day already — the rest tomorrow, or write to %s")
	msgFeedbackStorage  = i18n.T("Хранилище сейчас недоступно — сообщение подождёт в очереди и уйдёт позже", "Storage is unavailable right now — the report will wait in line and go out later")
	msgFeedbackStoreGet = i18n.T("Хранилище сейчас недоступно — покажу снимок чуть позже", "Storage is unavailable right now — I'll show the screenshot a bit later")
	msgFeedbackNone     = i18n.T("Такого сообщения нет", "There's no such report")
	msgFeedbackNoShot   = i18n.T("У этого сообщения нет снимка экрана", "This report has no screenshot")
	msgFeedbackStatus   = i18n.T("Укажите статус: новое, просмотрено или готово", "Choose the status: new, seen or done")
	msgFeedbackGone     = i18n.T("Аккаунт не найден — войдите снова", "The account is gone — sign in again")
)

// feedbackServer implements hzv1.FeedbackServiceServer.
type feedbackServer struct {
	hzv1.UnimplementedFeedbackServiceServer
	d *Deps
}

func NewFeedbackServer(d *Deps) hzv1.FeedbackServiceServer { return &feedbackServer{d: d} }

func (s *feedbackServer) SubmitFeedback(ctx context.Context, req *hzv1.SubmitFeedbackRequest) (*hzv1.SubmitFeedbackResponse, error) {
	c, err := MustCaller(ctx)
	if err != nil {
		return nil, err
	}
	cid := strings.TrimSpace(req.GetClientFeedbackId())
	if !feedback.ValidClientID(cid) {
		return nil, status.Error(codes.InvalidArgument, say(ctx, msgFeedbackID))
	}
	// A repeat (the app's queue after a lost answer) is answered before anything else is looked at.
	if f, err := s.d.Store.FeedbackByClientID(ctx, c.UserID, cid); err == nil {
		return &hzv1.SubmitFeedbackResponse{FeedbackId: f.ID, Duplicate: true}, nil
	} else if !errors.Is(err, postgres.ErrFeedbackNotFound) {
		return nil, s.d.Internal(ctx, "feedback: find", err)
	}
	text, problem := feedback.NormalizeText(req.GetText())
	switch problem {
	case feedback.TextEmpty:
		return nil, status.Error(codes.InvalidArgument, say(ctx, msgFeedbackEmpty))
	case feedback.TextTooLong:
		return nil, status.Error(codes.InvalidArgument, say(ctx, msgFeedbackLong))
	}
	shot := req.GetScreenshot()
	if len(shot) > feedback.MaxScreenshotBytes {
		return nil, StatusReason(ctx, codes.ResourceExhausted, hzv1.Reason_REASON_LIMIT, say(ctx, msgFeedbackShotBig))
	}
	if len(shot) > 0 && !screenshotMime(req.GetScreenshotMime(), shot) {
		return nil, status.Error(codes.InvalidArgument, say(ctx, msgFeedbackShot))
	}
	if n, err := s.d.Store.FeedbackSentSince(ctx, c.UserID, feedback.Window); err != nil {
		return nil, s.d.Internal(ctx, "feedback: count", err)
	} else if n >= feedback.PerDay {
		return nil, s.limitErr(ctx)
	}
	diag := cleanDiagnostics(req.GetDiagnostics())
	var diagJSON []byte
	if diag != nil {
		// The account is the caller's, whatever the app wrote there (a modified client, a report queued before
		// a merge with Telegram).
		diag.UserId = c.UserID
		if diagJSON, err = protojson.Marshal(diag); err != nil {
			return nil, s.d.Internal(ctx, "feedback: diagnostics", err)
		}
	}

	nf := postgres.NewFeedback{
		UserID: c.UserID, ClientID: cid, Kind: feedbackKindToDB(req.GetKind()), Source: feedbackSourceToDB(req.GetSource()),
		Text: text, Diagnostics: diagJSON, CreatedAt: plausibleCreatedAt(TimeOf(req.GetCreatedAt()), s.now()),
	}
	// The screenshot is stored first: without storage nothing is kept and the app repeats from its queue.
	if len(shot) > 0 {
		if s.d.Drafts == nil {
			return nil, StatusReason(ctx, codes.Unavailable, hzv1.Reason_REASON_STORAGE_UNAVAILABLE, say(ctx, msgFeedbackStorage))
		}
		p, _, err := s.d.Drafts.UploadPhoto(ctx, c.UserID, photos.UploadInput{
			ClientPhotoID: "feedback-" + cid,
			Data:          shot,
			Mime:          req.GetScreenshotMime(),
			Hint:          feedback.ScreenshotHint,
		})
		if err != nil {
			return nil, s.shotErr(ctx, err)
		}
		nf.ScreenshotKey, nf.ScreenshotW, nf.ScreenshotH = p.Key, p.Width, p.Height
	}
	f, dup, err := s.d.Store.InsertFeedback(ctx, nf, feedback.PerDay, feedback.Window)
	if err != nil {
		releaseUpload(ctx, s.d, c.UserID, nf.ScreenshotKey)
		switch {
		case errors.Is(err, postgres.ErrFeedbackLimit):
			return nil, s.limitErr(ctx)
		case errors.Is(err, postgres.ErrUserNotFound):
			return nil, status.Error(codes.Unauthenticated, say(ctx, msgFeedbackGone))
		}
		return nil, s.d.Internal(ctx, "feedback: insert", err)
	}
	if dup {
		// Another call with this id won the race: its report stands, this screenshot (if a different one) goes.
		if f.ScreenshotKey != nf.ScreenshotKey {
			releaseUpload(ctx, s.d, c.UserID, nf.ScreenshotKey)
		}
		return &hzv1.SubmitFeedbackResponse{FeedbackId: f.ID, Duplicate: true}, nil
	}
	if s.d.Log != nil {
		s.d.Log.InfoContext(ctx, "feedback: report stored", "user", c.UserID, "feedback", f.ID, "kind", f.Kind,
			"source", f.Source, "screenshot", f.ScreenshotKey != "", "diagnostics", diag != nil)
	}
	s.notify(ctx, f, diag, shot)
	return &hzv1.SubmitFeedbackResponse{FeedbackId: f.ID}, nil
}

func (s *feedbackServer) now() time.Time {
	if s.d.Now != nil {
		return s.d.Now()
	}
	return time.Now()
}

func (s *feedbackServer) limitErr(ctx context.Context) error {
	msg := say(ctx, msgFeedbackLimit)
	if contact := strings.TrimSpace(s.d.Site.Contact); contact != "" {
		msg = msgFeedbackLimitTo.F(i18n.From(ctx), contact)
	}
	return StatusReason(ctx, codes.ResourceExhausted, hzv1.Reason_REASON_LIMIT, msg)
}

// shotErr maps an error of storing the screenshot (photos.Service.Upload).
func (s *feedbackServer) shotErr(ctx context.Context, err error) error {
	var pe *photos.Error
	switch {
	case errors.As(err, &pe):
		switch pe.Kind {
		case photos.KindInvalid:
			return status.Error(codes.InvalidArgument, say(ctx, msgFeedbackShot))
		case photos.KindTooLarge:
			return StatusReason(ctx, codes.InvalidArgument, hzv1.Reason_REASON_LIMIT, say(ctx, msgFeedbackShotSize))
		case photos.KindUnavailable:
			if pe.Err != nil && s.d.Log != nil {
				s.d.Log.WarnContext(ctx, "feedback: screenshot storage", "err", pe.Err)
			}
			return StatusReason(ctx, codes.Unavailable, hzv1.Reason_REASON_STORAGE_UNAVAILABLE, say(ctx, msgFeedbackStorage))
		}
	case errors.Is(err, context.Canceled), errors.Is(err, context.DeadlineExceeded):
		return status.FromContextError(err).Err()
	}
	return s.d.Internal(ctx, "feedback: screenshot", err)
}

// notify tells the administrators in Telegram, in the background: the answer does not wait for it, and a
// failure only goes to the log (the report waits in the app's admin list anyway).
func (s *feedbackServer) notify(ctx context.Context, f postgres.Feedback, diag *hzv1.FeedbackDiagnostics, shot []byte) {
	if s.d.Telegram == nil {
		if s.d.Log != nil {
			s.d.Log.InfoContext(ctx, "feedback: no Telegram bot on this server — the report waits in the app's admin list", "feedback", f.ID)
		}
		return
	}
	n := feedback.Notice{
		ID: f.ID, Kind: f.Kind, Source: f.Source, Text: f.Text, UserID: f.UserID, Name: f.DisplayName, Username: f.Username,
	}
	if diag != nil {
		n.Platform = platformName(diag.GetPlatform())
		n.OSVersion, n.DeviceModel = diag.GetOsVersion(), diag.GetDeviceModel()
		n.AppVersion, n.Build, n.Screen = diag.GetAppVersion(), diag.GetBuild(), diag.GetScreen()
	}
	if f.ScreenshotKey != "" {
		n.Screenshot, n.ScreenMime = shot, http.DetectContentType(shot)
	}
	hooks, log := s.d.Telegram, s.d.Log
	go func() {
		nctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), feedbackNotifyTimeout)
		defer cancel()
		if err := hooks.NotifyAdminsFeedback(nctx, n); err != nil && log != nil {
			log.Warn("feedback: notice to the administrators in Telegram failed", "feedback", n.ID, "err", err)
		}
	}()
}

// screenshotMime: the declared type is JPEG or PNG, and so are the bytes.
func screenshotMime(declared string, data []byte) bool {
	declared = strings.ToLower(strings.TrimSpace(declared))
	if declared != "image/jpeg" && declared != "image/png" && declared != "image/jpg" {
		return false
	}
	got := http.DetectContentType(data)
	return got == "image/jpeg" || got == "image/png"
}

// plausibleCreatedAt keeps the device's moment of sending unless it is in the future or older than a month (a
// clock that is wrong says nothing).
func plausibleCreatedAt(t, now time.Time) time.Time {
	if t.IsZero() || t.After(now.Add(10*time.Minute)) || t.Before(now.AddDate(0, -1, 0)) {
		return time.Time{}
	}
	return t
}

// releaseUpload lets go of a screenshot no report keeps (Store.ReleaseUpload, then the object when nobody else
// has it): best effort, a failure only goes to the log.
func releaseUpload(ctx context.Context, d *Deps, userID int64, key string) {
	if key == "" {
		return
	}
	ctx = context.WithoutCancel(ctx)
	purge, err := d.Store.ReleaseUpload(ctx, userID, key)
	if err != nil {
		if d.Log != nil {
			d.Log.WarnContext(ctx, "feedback: the screenshot is not released", "user", userID, "err", err)
		}
		return
	}
	if !purge || d.Objects == nil {
		return
	}
	if err := d.Objects.Delete(ctx, key); err != nil && d.Log != nil {
		d.Log.WarnContext(ctx, "feedback: the screenshot is not removed from storage — remove it by hand", "user", userID, "key", key, "err", err)
	}
}

// cleanDiagnostics is what the server keeps of the app's diagnostics: every field scrubbed again (§3.3), the
// server's address without login, path or query, the route without ids, the newest MaxLogLines lines of at most
// MaxLogLineRunes each, and the whole at most MaxDiagnosticsBytes (oldest lines dropped first). Every line left
// out is counted in log_dropped. nil stays nil (the person left it out).
func cleanDiagnostics(in *hzv1.FeedbackDiagnostics) *hzv1.FeedbackDiagnostics {
	if in == nil {
		return nil
	}
	out := &hzv1.FeedbackDiagnostics{
		AppVersion:    feedback.ScrubField(in.GetAppVersion()),
		Build:         feedback.ScrubField(in.GetBuild()),
		Platform:      in.GetPlatform(),
		OsVersion:     feedback.ScrubField(in.GetOsVersion()),
		DeviceModel:   feedback.ScrubField(in.GetDeviceModel()),
		Flavor:        feedback.ScrubField(in.GetFlavor()),
		Locale:        feedback.ScrubField(in.GetLocale()),
		DeviceLocale:  feedback.ScrubField(in.GetDeviceLocale()),
		Timezone:      feedback.ScrubField(in.GetTimezone()),
		ServerUrl:     feedback.ServerURL(in.GetServerUrl()),
		UserId:        in.GetUserId(),
		ApiRevision:   max(in.GetApiRevision(), 0),
		Screen:        feedback.Screen(in.GetScreen()),
		Online:        in.GetOnline(),
		QueuedWrites:  max(in.GetQueuedWrites(), 0),
		QueuedUploads: max(in.GetQueuedUploads(), 0),
		LastSyncAt:    in.GetLastSyncAt(),
		LogDropped:    max(in.GetLogDropped(), 0),
	}
	if _, ok := hzv1.Platform_name[int32(out.Platform)]; !ok {
		out.Platform = hzv1.Platform_PLATFORM_UNSPECIFIED
	}
	if out.LastSyncAt != nil && !out.LastSyncAt.IsValid() {
		out.LastSyncAt = nil
	}
	lines := in.GetLog()
	if extra := len(lines) - feedback.MaxLogLines; extra > 0 {
		out.LogDropped += int32(extra)
		lines = lines[extra:]
	}
	for _, l := range lines {
		msg, keep := feedback.Scrub(l.GetMessage())
		if !keep {
			out.LogDropped++
			continue
		}
		line := &hzv1.FeedbackLogLine{Level: logLevel(l.GetLevel()), Target: feedback.Clip(feedback.ScrubField(l.GetTarget()), 80), Message: msg}
		if at := l.GetAt(); at != nil && at.IsValid() {
			line.At = at
		}
		out.Log = append(out.Log, line)
	}
	for len(out.Log) > 0 { // a tenth of the oldest lines at a time until it fits
		b, err := protojson.Marshal(out)
		if err != nil || len(b) <= feedback.MaxDiagnosticsBytes {
			break
		}
		cut := max(len(out.Log)/10, 1)
		out.Log = out.Log[cut:]
		out.LogDropped += int32(cut)
	}
	return out
}

func logLevel(l string) string {
	switch l = strings.ToLower(strings.TrimSpace(l)); l {
	case "error", "warn", "info", "debug", "trace":
		return l
	case "warning":
		return "warn"
	}
	return "info"
}

func feedbackKindToDB(k hzv1.FeedbackKind) string {
	switch k {
	case hzv1.FeedbackKind_FEEDBACK_KIND_BUG:
		return feedback.KindBug
	case hzv1.FeedbackKind_FEEDBACK_KIND_IDEA:
		return feedback.KindIdea
	}
	return feedback.KindOther
}

func feedbackKindToProto(k string) hzv1.FeedbackKind {
	switch k {
	case feedback.KindBug:
		return hzv1.FeedbackKind_FEEDBACK_KIND_BUG
	case feedback.KindIdea:
		return hzv1.FeedbackKind_FEEDBACK_KIND_IDEA
	}
	return hzv1.FeedbackKind_FEEDBACK_KIND_OTHER
}

func feedbackSourceToDB(s hzv1.FeedbackSource) string {
	switch s {
	case hzv1.FeedbackSource_FEEDBACK_SOURCE_SETTINGS:
		return feedback.SourceSettings
	case hzv1.FeedbackSource_FEEDBACK_SOURCE_SHAKE:
		return feedback.SourceShake
	}
	return ""
}

func feedbackSourceToProto(s string) hzv1.FeedbackSource {
	switch s {
	case feedback.SourceSettings:
		return hzv1.FeedbackSource_FEEDBACK_SOURCE_SETTINGS
	case feedback.SourceShake:
		return hzv1.FeedbackSource_FEEDBACK_SOURCE_SHAKE
	}
	return hzv1.FeedbackSource_FEEDBACK_SOURCE_UNSPECIFIED
}

func feedbackStatusToDB(s hzv1.FeedbackStatus) (string, bool) {
	switch s {
	case hzv1.FeedbackStatus_FEEDBACK_STATUS_NEW:
		return feedback.StatusNew, true
	case hzv1.FeedbackStatus_FEEDBACK_STATUS_SEEN:
		return feedback.StatusSeen, true
	case hzv1.FeedbackStatus_FEEDBACK_STATUS_DONE:
		return feedback.StatusDone, true
	}
	return "", false
}

func feedbackStatusToProto(s string) hzv1.FeedbackStatus {
	switch s {
	case feedback.StatusNew:
		return hzv1.FeedbackStatus_FEEDBACK_STATUS_NEW
	case feedback.StatusSeen:
		return hzv1.FeedbackStatus_FEEDBACK_STATUS_SEEN
	case feedback.StatusDone:
		return hzv1.FeedbackStatus_FEEDBACK_STATUS_DONE
	}
	return hzv1.FeedbackStatus_FEEDBACK_STATUS_UNSPECIFIED
}

func feedbackToProto(f postgres.Feedback) *hzv1.FeedbackReport {
	r := &hzv1.FeedbackReport{
		Id: f.ID, ReceivedAt: Ts(f.ReceivedAt), UserId: f.UserID, DisplayName: f.DisplayName, Username: f.Username,
		Kind: feedbackKindToProto(f.Kind), Source: feedbackSourceToProto(f.Source), Text: f.Text,
		HasScreenshot: f.ScreenshotKey != "", ScreenshotWidth: int32(f.ScreenshotW), ScreenshotHeight: int32(f.ScreenshotH),
		Status: feedbackStatusToProto(f.Status), StatusByUserId: f.StatusBy,
	}
	if !f.CreatedAt.IsZero() {
		r.CreatedAt = Ts(f.CreatedAt)
	}
	if !f.StatusAt.IsZero() {
		r.StatusAt = Ts(f.StatusAt)
	}
	if len(f.Diagnostics) > 0 {
		var d hzv1.FeedbackDiagnostics
		if err := (protojson.UnmarshalOptions{DiscardUnknown: true}).Unmarshal(f.Diagnostics, &d); err == nil {
			// The author as the row says now: a merge with Telegram moves the report to the other account.
			d.UserId = f.UserID
			r.Diagnostics = &d
		}
	}
	return r
}

// --- AdminService ---

func (s *adminServer) ListFeedback(ctx context.Context, req *hzv1.ListFeedbackRequest) (*hzv1.ListFeedbackResponse, error) {
	if _, err := s.admin(ctx); err != nil {
		return nil, err
	}
	var statuses []string
	for _, st := range req.GetStatuses() {
		if v, ok := feedbackStatusToDB(st); ok {
			statuses = append(statuses, v)
		}
	}
	if len(req.GetStatuses()) > 0 && len(statuses) == 0 {
		return nil, status.Error(codes.InvalidArgument, say(ctx, msgFeedbackStatus))
	}
	limit := int(req.GetLimit())
	if limit <= 0 {
		limit = 50
	}
	limit = min(limit, maxFeedbackPage)
	// One more than asked tells whether there is a next page.
	list, err := s.d.Store.ListFeedback(ctx, statuses, limit+1, req.GetBeforeId())
	if err != nil {
		return nil, s.d.Internal(ctx, "list feedback", err)
	}
	newCount, err := s.d.Store.FeedbackNewCount(ctx)
	if err != nil {
		return nil, s.d.Internal(ctx, "feedback new count", err)
	}
	resp := &hzv1.ListFeedbackResponse{NewCount: int32(newCount)}
	if len(list) > limit {
		list = list[:limit]
		resp.NextBeforeId = list[len(list)-1].ID
	}
	for _, f := range list {
		resp.Reports = append(resp.Reports, feedbackToProto(f))
	}
	return resp, nil
}

func (s *adminServer) SetFeedbackStatus(ctx context.Context, req *hzv1.SetFeedbackStatusRequest) (*hzv1.SetFeedbackStatusResponse, error) {
	c, err := s.admin(ctx)
	if err != nil {
		return nil, err
	}
	st, ok := feedbackStatusToDB(req.GetStatus())
	if !ok {
		return nil, status.Error(codes.InvalidArgument, say(ctx, msgFeedbackStatus))
	}
	if req.GetFeedbackId() <= 0 {
		return nil, status.Error(codes.NotFound, say(ctx, msgFeedbackNone))
	}
	f, err := s.d.Store.SetFeedbackStatus(ctx, req.GetFeedbackId(), st, c.UserID)
	if errors.Is(err, postgres.ErrFeedbackNotFound) {
		return nil, status.Error(codes.NotFound, say(ctx, msgFeedbackNone))
	}
	if err != nil {
		return nil, s.d.Internal(ctx, "set feedback status", err)
	}
	newCount, err := s.d.Store.FeedbackNewCount(ctx)
	if err != nil {
		return nil, s.d.Internal(ctx, "feedback new count", err)
	}
	return &hzv1.SetFeedbackStatusResponse{Report: feedbackToProto(f), NewCount: int32(newCount)}, nil
}

func (s *adminServer) GetFeedbackScreenshot(ctx context.Context, req *hzv1.GetFeedbackScreenshotRequest) (*hzv1.GetFeedbackScreenshotResponse, error) {
	if _, err := s.admin(ctx); err != nil {
		return nil, err
	}
	if req.GetFeedbackId() <= 0 {
		return nil, status.Error(codes.NotFound, say(ctx, msgFeedbackNone))
	}
	f, err := s.d.Store.FeedbackByID(ctx, req.GetFeedbackId())
	if errors.Is(err, postgres.ErrFeedbackNotFound) {
		return nil, status.Error(codes.NotFound, say(ctx, msgFeedbackNone))
	}
	if err != nil {
		return nil, s.d.Internal(ctx, "feedback screenshot: read", err)
	}
	if f.ScreenshotKey == "" {
		return nil, status.Error(codes.NotFound, say(ctx, msgFeedbackNoShot))
	}
	if s.d.Drafts == nil {
		return nil, StatusReason(ctx, codes.Unavailable, hzv1.Reason_REASON_STORAGE_UNAVAILABLE, say(ctx, msgFeedbackStoreGet))
	}
	edge := min(max(int(req.GetMaxEdge()), 0), photos.MaxServeEdge)
	// Served as the author's photo: the key is authorised against them, as their own thumbnails are.
	img, err := s.d.Drafts.GetPhotoPart(ctx, f.UserID, f.ScreenshotKey, edge, photos.Crop{})
	if err != nil {
		var pe *photos.Error
		if errors.As(err, &pe) {
			switch pe.Kind {
			case photos.KindNotFound:
				return nil, status.Error(codes.NotFound, say(ctx, msgFeedbackNoShot))
			case photos.KindUnavailable:
				return nil, StatusReason(ctx, codes.Unavailable, hzv1.Reason_REASON_STORAGE_UNAVAILABLE, say(ctx, msgFeedbackStoreGet))
			}
		}
		return nil, s.d.Internal(ctx, "feedback screenshot", err)
	}
	return &hzv1.GetFeedbackScreenshotResponse{Data: img.Data, Mime: img.Mime, Width: int32(img.Width), Height: int32(img.Height)}, nil
}

// --- retention ---

// PurgeFeedback removes the reports in DONE received more than days ago, with their screenshots (FEEDBACK_RETENTION_DAYS;
// days ≤ 0 keeps them all). It returns how many reports went.
func PurgeFeedback(ctx context.Context, d *Deps, days int) (int, error) {
	if days <= 0 {
		return 0, nil
	}
	now := time.Now()
	if d.Now != nil {
		now = d.Now()
	}
	n, shots, err := d.Store.PurgeFeedback(ctx, now.AddDate(0, 0, -days))
	if err != nil {
		return 0, err
	}
	for _, sh := range shots {
		releaseUpload(ctx, d, sh.UserID, sh.Key)
	}
	return n, nil
}

// RunFeedbackRetention runs PurgeFeedback now and then every `every` until ctx ends.
func RunFeedbackRetention(ctx context.Context, d *Deps, days int, every time.Duration) {
	if days <= 0 {
		return
	}
	t := time.NewTicker(every)
	defer t.Stop()
	for {
		n, err := PurgeFeedback(ctx, d, days)
		switch {
		case err != nil && ctx.Err() == nil && d.Log != nil:
			d.Log.Warn("feedback: removing old reports failed", "err", err)
		case n > 0 && d.Log != nil:
			d.Log.Info("feedback: old reports removed", "reports", n, "retention_days", days)
		}
		select {
		case <-ctx.Done():
			return
		case <-t.C:
		}
	}
}
