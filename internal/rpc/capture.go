package rpc

import (
	"context"
	"errors"
	"fmt"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/diary"
	"github.com/siriusfreak/hvatit-zhrat/internal/photos"
)

// captureServer implements hzv1.CaptureServiceServer over internal/diary (drafts) and internal/photos
// (uploads, served photos). Everything that sends photos or words to the AI needs the person's consent.
type captureServer struct {
	hzv1.UnimplementedCaptureServiceServer
	d *Deps
	// heartbeat is how often WatchDrafts says it is alive (Envoy's stream idle timeout is 1 h, the app's
	// watchdog reconnects after 90 s of silence).
	heartbeat time.Duration
}

func NewCaptureServer(d *Deps) hzv1.CaptureServiceServer {
	return &captureServer{d: d, heartbeat: 30 * time.Second}
}

const (
	msgCaptureConsent = "Сначала разрешите отправлять фото и тексты ИИ — без этого я не посчитаю ни одной калории. Это в настройках приложения"
	msgCaptureDown    = "Черновики сейчас недоступны — попробуйте чуть позже"
	msgWatchExpired   = "Вход устарел — обновите его и подпишитесь снова"
	msgWatchReplaced  = "Черновики открыты на других устройствах — этот поток закрыт, подключитесь снова"
	msgServerError    = "ошибка сервера, попробуйте ещё раз"
)

// begin resolves the caller and the drafts service.
func (s *captureServer) begin(ctx context.Context) (Caller, *diary.Service, error) {
	c, err := MustCaller(ctx)
	if err != nil {
		return Caller{}, nil, err
	}
	if s.d == nil || s.d.Drafts == nil {
		return Caller{}, nil, status.Error(codes.Unavailable, msgCaptureDown)
	}
	return c, s.d.Drafts, nil
}

// beginAI is begin for calls that send the person's photos or words to the AI (App Store 5.1.2(i)).
func (s *captureServer) beginAI(ctx context.Context) (Caller, *diary.Service, error) {
	c, drafts, err := s.begin(ctx)
	if err != nil {
		return Caller{}, nil, err
	}
	if !c.Consent {
		return Caller{}, nil, StatusReason(ctx, codes.FailedPrecondition, hzv1.Reason_REASON_CONSENT_REQUIRED, msgCaptureConsent)
	}
	return c, drafts, nil
}

// beginAIRun is beginAI for calls that start a model run: it takes one from the caller's quota.
func (s *captureServer) beginAIRun(ctx context.Context) (Caller, *diary.Service, error) {
	c, drafts, err := s.beginAI(ctx)
	if err != nil {
		return Caller{}, nil, err
	}
	if err := s.d.spendAI(ctx, c); err != nil {
		return Caller{}, nil, err
	}
	return c, drafts, nil
}

// fail maps the errors of internal/diary and internal/photos to statuses with their Russian messages;
// anything else is logged and becomes INTERNAL.
func (s *captureServer) fail(ctx context.Context, what string, err error) error {
	var de *diary.Error
	var pe *photos.Error
	switch {
	case errors.As(err, &de):
		switch de.Kind {
		case diary.KindInvalid:
			return status.Error(codes.InvalidArgument, de.Msg)
		case diary.KindTooLarge:
			return StatusReason(ctx, codes.InvalidArgument, hzv1.Reason_REASON_LIMIT, de.Msg)
		case diary.KindNotFound:
			return status.Error(codes.NotFound, de.Msg)
		case diary.KindStale:
			return StatusReason(ctx, codes.FailedPrecondition, hzv1.Reason_REASON_STALE_VERSION, de.Msg)
		case diary.KindState:
			return status.Error(codes.FailedPrecondition, de.Msg)
		case diary.KindLimit:
			return StatusReason(ctx, codes.ResourceExhausted, hzv1.Reason_REASON_LIMIT, de.Msg)
		case diary.KindUnavailable:
			if de.Err != nil && s.d.Log != nil {
				s.d.Log.WarnContext(ctx, "rpc: "+what, "err", de.Err)
			}
			return status.Error(codes.Unavailable, de.Msg)
		}
	case errors.As(err, &pe):
		switch pe.Kind {
		case photos.KindInvalid:
			return status.Error(codes.InvalidArgument, pe.Msg)
		case photos.KindTooLarge:
			return StatusReason(ctx, codes.InvalidArgument, hzv1.Reason_REASON_LIMIT, pe.Msg)
		case photos.KindNotFound:
			return status.Error(codes.NotFound, pe.Msg)
		case photos.KindUnavailable:
			if pe.Err != nil && s.d.Log != nil {
				s.d.Log.WarnContext(ctx, "rpc: "+what+": photo storage", "err", pe.Err)
			}
			return StatusReason(ctx, codes.Unavailable, hzv1.Reason_REASON_STORAGE_UNAVAILABLE, pe.Msg)
		}
	case errors.Is(err, context.Canceled), errors.Is(err, context.DeadlineExceeded):
		return status.FromContextError(err).Err()
	}
	return s.d.Internal(ctx, what, err)
}

// userMessage is the Russian text of an error for per-item results (ConfirmDrafts).
func (s *captureServer) userMessage(ctx context.Context, err error) string {
	var de *diary.Error
	if errors.As(err, &de) {
		return de.Msg
	}
	var pe *photos.Error
	if errors.As(err, &pe) {
		return pe.Msg
	}
	if s.d.Log != nil {
		s.d.Log.ErrorContext(ctx, "rpc: confirm drafts", "err", err)
	}
	return msgServerError
}

func (s *captureServer) now() time.Time {
	if s.d.Now != nil {
		return s.d.Now()
	}
	return time.Now()
}

// --- photos ---

func (s *captureServer) UploadPhoto(ctx context.Context, req *hzv1.UploadPhotoRequest) (*hzv1.UploadPhotoResponse, error) {
	c, drafts, err := s.beginAI(ctx)
	if err != nil {
		return nil, err
	}
	p, dup, err := drafts.UploadPhoto(ctx, c.UserID, photos.UploadInput{
		ClientPhotoID: req.GetClientPhotoId(),
		Data:          req.GetData(),
		Mime:          req.GetMime(),
		TakenAt:       TimeOf(req.GetTakenAt()),
		Origin:        originToDB(req.GetOrigin()),
		Hint:          hintToDB(req.GetHint()),
		Labels:        req.GetLabels(),
	})
	if err != nil {
		return nil, s.fail(ctx, "upload photo", err)
	}
	return &hzv1.UploadPhotoResponse{
		Photo:     &hzv1.Photo{Key: p.Key, Width: int32(p.Width), Height: int32(p.Height), TakenAt: Ts(p.TakenAt)},
		Duplicate: dup,
	}, nil
}

func (s *captureServer) GetPhoto(ctx context.Context, req *hzv1.GetPhotoRequest) (*hzv1.GetPhotoResponse, error) {
	c, drafts, err := s.begin(ctx)
	if err != nil {
		return nil, err
	}
	img, err := drafts.GetPhoto(ctx, c.UserID, req.GetKey(), int(req.GetMaxEdge()))
	if err != nil {
		return nil, s.fail(ctx, "get photo", err)
	}
	return &hzv1.GetPhotoResponse{Data: img.Data, Mime: img.Mime, Width: int32(img.Width), Height: int32(img.Height)}, nil
}

// --- submitting ---

func (s *captureServer) SubmitPhotoGroup(ctx context.Context, req *hzv1.SubmitPhotoGroupRequest) (*hzv1.SubmitPhotoGroupResponse, error) {
	c, drafts, err := s.beginAIRun(ctx)
	if err != nil {
		return nil, err
	}
	v, dup, err := drafts.SubmitPhotoGroup(ctx, c.UserID, diary.PhotoGroup{
		ClientGroupID: req.GetClientGroupId(),
		Keys:          req.GetPhotoKeys(),
		Caption:       req.GetCaption(),
		Origin:        originToDB(req.GetOrigin()),
		Hint:          hintToDB(req.GetHint()),
		Timezone:      c.Timezone,
	})
	if err != nil {
		return nil, s.fail(ctx, "submit photo group", err)
	}
	return &hzv1.SubmitPhotoGroupResponse{Draft: draftToProto(v, LoadLocation(c.Timezone)), Duplicate: dup}, nil
}

func (s *captureServer) SubmitText(ctx context.Context, req *hzv1.SubmitTextRequest) (*hzv1.SubmitTextResponse, error) {
	c, drafts, err := s.beginAIRun(ctx)
	if err != nil {
		return nil, err
	}
	v, _, err := drafts.SubmitText(ctx, c.UserID, diary.TextInput{
		Text:          req.GetText(),
		EatenAt:       TimeOf(req.GetEatenAt()),
		ClientGroupID: req.GetClientGroupId(),
		Timezone:      c.Timezone,
	})
	if err != nil {
		return nil, s.fail(ctx, "submit text", err)
	}
	return &hzv1.SubmitTextResponse{Draft: draftToProto(v, LoadLocation(c.Timezone))}, nil
}

func (s *captureServer) SubmitVoice(ctx context.Context, req *hzv1.SubmitVoiceRequest) (*hzv1.SubmitVoiceResponse, error) {
	c, drafts, err := s.beginAIRun(ctx)
	if err != nil {
		return nil, err
	}
	v, transcript, err := drafts.SubmitVoice(ctx, c.UserID, diary.VoiceInput{
		Audio:         req.GetAudio(),
		Mime:          req.GetMime(),
		ClientGroupID: req.GetClientGroupId(),
		Timezone:      c.Timezone,
	})
	if err != nil {
		return nil, s.fail(ctx, "submit voice", err)
	}
	return &hzv1.SubmitVoiceResponse{Draft: draftToProto(v, LoadLocation(c.Timezone)), Transcript: transcript}, nil
}

// Transcribe only turns speech into text (the speech-to-text service of WHISPER_BASE_URL, nothing goes to
// the AI), so it needs no consent; what the person then sends with the text does. It takes a run of the
// caller's quota all the same: a self-hosted whisper's GPU is shared by everyone on the server.
func (s *captureServer) Transcribe(ctx context.Context, req *hzv1.TranscribeRequest) (*hzv1.TranscribeResponse, error) {
	c, drafts, err := s.begin(ctx)
	if err != nil {
		return nil, err
	}
	if err := s.d.spendAI(ctx, c); err != nil {
		return nil, err
	}
	text, err := drafts.Transcribe(ctx, c.UserID, req.GetAudio(), req.GetMime())
	if err != nil {
		return nil, s.fail(ctx, "transcribe", err)
	}
	return &hzv1.TranscribeResponse{Text: text}, nil
}

func (s *captureServer) EditMealWithText(ctx context.Context, req *hzv1.EditMealWithTextRequest) (*hzv1.EditMealWithTextResponse, error) {
	c, drafts, err := s.beginAIRun(ctx)
	if err != nil {
		return nil, err
	}
	v, err := drafts.EditMealWithText(ctx, c.UserID, req.GetMealId(), req.GetText(), c.Timezone)
	if err != nil {
		return nil, s.fail(ctx, "edit meal with text", err)
	}
	return &hzv1.EditMealWithTextResponse{Draft: draftToProto(v, LoadLocation(c.Timezone))}, nil
}

// --- reading ---

func (s *captureServer) ListDrafts(ctx context.Context, req *hzv1.ListDraftsRequest) (*hzv1.ListDraftsResponse, error) {
	c, drafts, err := s.begin(ctx)
	if err != nil {
		return nil, err
	}
	views, open, err := drafts.ListDrafts(ctx, c.UserID, req.GetIncludeClosed(), int(req.GetLimit()))
	if err != nil {
		return nil, s.fail(ctx, "list drafts", err)
	}
	loc := LoadLocation(c.Timezone)
	out := &hzv1.ListDraftsResponse{OpenCount: int32(open), Drafts: make([]*hzv1.Draft, 0, len(views))}
	for _, v := range views {
		out.Drafts = append(out.Drafts, draftToProto(v, loc))
	}
	return out, nil
}

func (s *captureServer) GetDraft(ctx context.Context, req *hzv1.GetDraftRequest) (*hzv1.GetDraftResponse, error) {
	c, drafts, err := s.begin(ctx)
	if err != nil {
		return nil, err
	}
	v, err := drafts.GetDraft(ctx, c.UserID, req.GetDraftId())
	if err != nil {
		return nil, s.fail(ctx, "get draft", err)
	}
	return &hzv1.GetDraftResponse{Draft: draftToProto(v, LoadLocation(c.Timezone))}, nil
}

// resyncMargin widens the window of closed drafts a resync re-sends: the clocks of this process and of
// the database differ a little, and a draft's updated_at is when its transaction began.
const resyncMargin = 2 * time.Minute

// WatchDrafts sends the open drafts, then `synced`, then every change of the caller's drafts with the
// open count, and a heartbeat every 30 s. When changes may have been missed (the LISTEN connection
// dropped, or this stream fell behind) the snapshot comes again: the open drafts, the drafts confirmed
// or rejected since the stream began (CONFIRMED / REJECTED: the app drops them from its inbox), and
// `synced` again. It ends with UNAUTHENTICATED when the access token expires (the app refreshes it and
// subscribes again) and when the call ends.
func (s *captureServer) WatchDrafts(_ *hzv1.WatchDraftsRequest, stream grpc.ServerStreamingServer[hzv1.WatchDraftsResponse]) error {
	ctx := stream.Context()
	c, drafts, err := s.begin(ctx)
	if err != nil {
		return err
	}
	loc := LoadLocation(c.Timezone)
	wctx, cancel := context.WithCancel(ctx)
	defer cancel()
	// Subscribe before the snapshot: a change in between arrives as an event, never slips through.
	// Nothing can be missed before the subscription, so a resync looks back to here.
	since := s.now().Add(-resyncMargin)
	events := drafts.Watch(wctx, c.UserID)

	if err := s.sendSnapshot(ctx, stream, drafts, c, loc, time.Time{}); err != nil {
		return err
	}

	every := s.heartbeat
	if every <= 0 {
		every = 30 * time.Second
	}
	heartbeat := time.NewTicker(every)
	defer heartbeat.Stop()
	var expired <-chan time.Time
	if !c.TokenExp.IsZero() {
		t := time.NewTimer(time.Until(c.TokenExp))
		defer t.Stop()
		expired = t.C
	}
	for {
		select {
		case <-ctx.Done():
			return status.FromContextError(ctx.Err()).Err()
		case <-expired:
			return status.Error(codes.Unauthenticated, msgWatchExpired)
		case <-heartbeat.C:
			n, err := drafts.OpenCount(ctx, c.UserID)
			if err != nil {
				return s.fail(ctx, "watch drafts", err)
			}
			beat := &hzv1.WatchDraftsResponse{Event: &hzv1.WatchDraftsResponse_Heartbeat{Heartbeat: Ts(s.now())}, OpenCount: int32(n)}
			if err := stream.Send(beat); err != nil {
				return err
			}
		case ev, ok := <-events:
			if !ok {
				if ctx.Err() != nil { // the subscription ended with the call
					return status.FromContextError(ctx.Err()).Err()
				}
				// The person opened more streams than diary.MaxWatchers: this, the oldest, gives way.
				return status.Error(codes.Unavailable, msgWatchReplaced)
			}
			if ev.Resync {
				start := s.now()
				if err := s.sendSnapshot(ctx, stream, drafts, c, loc, since); err != nil {
					return err
				}
				// The app is in step again as of this snapshot.
				since = start.Add(-resyncMargin)
				continue
			}
			v, err := drafts.GetDraft(ctx, c.UserID, ev.DraftID)
			if diary.KindOf(err) == diary.KindNotFound {
				continue // gone with its account, or not the caller's after all
			}
			if err != nil {
				return s.fail(ctx, "watch drafts", err)
			}
			n, err := drafts.OpenCount(ctx, c.UserID)
			if err != nil {
				return s.fail(ctx, "watch drafts", err)
			}
			if err := stream.Send(&hzv1.WatchDraftsResponse{Event: &hzv1.WatchDraftsResponse_Draft{Draft: draftToProto(v, loc)}, OpenCount: int32(n)}); err != nil {
				return err
			}
		}
	}
}

// sendSnapshot sends every open draft, one event each, then the drafts closed at or after closedSince
// (none when it is zero), then `synced`.
func (s *captureServer) sendSnapshot(ctx context.Context, stream grpc.ServerStreamingServer[hzv1.WatchDraftsResponse], drafts *diary.Service, c Caller, loc *time.Location, closedSince time.Time) error {
	views, open, err := drafts.ListDrafts(ctx, c.UserID, false, 200)
	if err != nil {
		return s.fail(ctx, "watch drafts", err)
	}
	if !closedSince.IsZero() {
		closed, err := drafts.ClosedSince(ctx, c.UserID, closedSince)
		if err != nil {
			return s.fail(ctx, "watch drafts", err)
		}
		views = append(views, closed...)
	}
	for _, v := range views {
		if err := stream.Send(&hzv1.WatchDraftsResponse{Event: &hzv1.WatchDraftsResponse_Draft{Draft: draftToProto(v, loc)}, OpenCount: int32(open)}); err != nil {
			return err
		}
	}
	return stream.Send(&hzv1.WatchDraftsResponse{Event: &hzv1.WatchDraftsResponse_Synced{Synced: true}, OpenCount: int32(open)})
}

// --- corrections ---

func (s *captureServer) AmendDraft(ctx context.Context, req *hzv1.AmendDraftRequest) (*hzv1.AmendDraftResponse, error) {
	c, drafts, err := s.beginAIRun(ctx)
	if err != nil {
		return nil, err
	}
	v, err := drafts.AmendDraft(ctx, c.UserID, req.GetDraftId(), int(req.GetVersion()), req.GetText())
	if err != nil {
		return nil, s.fail(ctx, "amend draft", err)
	}
	return &hzv1.AmendDraftResponse{Draft: draftToProto(v, LoadLocation(c.Timezone))}, nil
}

func (s *captureServer) AnswerDraftQuestion(ctx context.Context, req *hzv1.AnswerDraftQuestionRequest) (*hzv1.AnswerDraftQuestionResponse, error) {
	c, drafts, err := s.beginAIRun(ctx)
	if err != nil {
		return nil, err
	}
	v, err := drafts.AnswerQuestion(ctx, c.UserID, req.GetDraftId(), int(req.GetVersion()), int(req.GetOptionIndex()), req.GetText())
	if err != nil {
		return nil, s.fail(ctx, "answer draft question", err)
	}
	return &hzv1.AnswerDraftQuestionResponse{Draft: draftToProto(v, LoadLocation(c.Timezone))}, nil
}

func (s *captureServer) ApplyRefinement(ctx context.Context, req *hzv1.ApplyRefinementRequest) (*hzv1.ApplyRefinementResponse, error) {
	c, drafts, err := s.beginAIRun(ctx)
	if err != nil {
		return nil, err
	}
	v, err := drafts.ApplyRefinement(ctx, c.UserID, req.GetDraftId(), int(req.GetVersion()), int(req.GetIndex()))
	if err != nil {
		return nil, s.fail(ctx, "apply refinement", err)
	}
	return &hzv1.ApplyRefinementResponse{Draft: draftToProto(v, LoadLocation(c.Timezone))}, nil
}

func (s *captureServer) AddPhotosToDraft(ctx context.Context, req *hzv1.AddPhotosToDraftRequest) (*hzv1.AddPhotosToDraftResponse, error) {
	c, drafts, err := s.beginAIRun(ctx)
	if err != nil {
		return nil, err
	}
	v, err := drafts.AddPhotos(ctx, c.UserID, req.GetDraftId(), req.GetPhotoKeys())
	if err != nil {
		return nil, s.fail(ctx, "add photos to draft", err)
	}
	return &hzv1.AddPhotosToDraftResponse{Draft: draftToProto(v, LoadLocation(c.Timezone))}, nil
}

func (s *captureServer) SetDraftSplit(ctx context.Context, req *hzv1.SetDraftSplitRequest) (*hzv1.SetDraftSplitResponse, error) {
	c, drafts, err := s.begin(ctx)
	if err != nil {
		return nil, err
	}
	v, err := drafts.SetSplit(ctx, c.UserID, req.GetDraftId(), int(req.GetVersion()), int(req.GetDays()))
	if err != nil {
		return nil, s.fail(ctx, "set draft split", err)
	}
	return &hzv1.SetDraftSplitResponse{Draft: draftToProto(v, LoadLocation(c.Timezone))}, nil
}

func (s *captureServer) RetryDraft(ctx context.Context, req *hzv1.RetryDraftRequest) (*hzv1.RetryDraftResponse, error) {
	c, drafts, err := s.beginAIRun(ctx)
	if err != nil {
		return nil, err
	}
	v, err := drafts.RetryDraft(ctx, c.UserID, req.GetDraftId())
	if err != nil {
		return nil, s.fail(ctx, "retry draft", err)
	}
	return &hzv1.RetryDraftResponse{Draft: draftToProto(v, LoadLocation(c.Timezone))}, nil
}

// --- the outcome ---

func (s *captureServer) ConfirmDraft(ctx context.Context, req *hzv1.ConfirmDraftRequest) (*hzv1.ConfirmDraftResponse, error) {
	c, drafts, err := s.begin(ctx)
	if err != nil {
		return nil, err
	}
	res, err := drafts.ConfirmDraft(ctx, c.UserID, req.GetDraftId(), int(req.GetVersion()), TimeOf(req.GetEatenAt()))
	if err != nil {
		return nil, s.fail(ctx, "confirm draft", err)
	}
	loc := LoadLocation(c.Timezone)
	out := &hzv1.ConfirmDraftResponse{Draft: draftToProto(res.Draft, loc)}
	var keys []string
	for _, m := range res.Meals {
		keys = append(keys, m.ImageKeys...)
	}
	ups, err := s.d.Store.UploadsByKeys(ctx, c.UserID, keys)
	if err != nil {
		return nil, s.fail(ctx, "confirm draft: photos", err)
	}
	dims := uploadDims(ups)
	for _, m := range res.Meals {
		out.Meals = append(out.Meals, draftMealToProto(m, loc, dims))
	}
	if len(res.Meals) > 0 {
		out.Day = s.dayOf(ctx, c, res.Meals[0].EatenAt.In(loc))
	}
	return out, nil
}

// dayOf is the diary day of t (a local instant) after saving. The meal is already saved: a failure
// here only leaves the day out (the app reloads it), and it must not put an error reason into the
// trailers of a call that succeeded.
func (s *captureServer) dayOf(ctx context.Context, c Caller, t time.Time) (day *hzv1.Day) {
	defer func() {
		if r := recover(); r != nil {
			if s.d.Log != nil {
				s.d.Log.ErrorContext(ctx, "rpc: confirm draft: day panicked", "panic", r)
			}
			day = nil
		}
	}()
	qctx := grpc.NewContextWithServerTransportStream(ctx, quietStream{})
	civil := time.Date(t.Year(), t.Month(), t.Day(), 0, 0, 0, 0, time.UTC)
	d, err := LoadDay(qctx, s.d, c, civil)
	if err != nil {
		if s.d.Log != nil {
			s.d.Log.WarnContext(ctx, "rpc: confirm draft: day", "err", err)
		}
		return nil
	}
	return d
}

// quietStream swallows the headers and trailers a nested call sets.
type quietStream struct{}

func (quietStream) Method() string               { return "" }
func (quietStream) SetHeader(metadata.MD) error  { return nil }
func (quietStream) SendHeader(metadata.MD) error { return nil }
func (quietStream) SetTrailer(metadata.MD) error { return nil }

// maxConfirmRefs bounds ConfirmDrafts («Подтвердить все»): each draft is its own transaction.
const maxConfirmRefs = 100

func (s *captureServer) ConfirmDrafts(ctx context.Context, req *hzv1.ConfirmDraftsRequest) (*hzv1.ConfirmDraftsResponse, error) {
	c, drafts, err := s.begin(ctx)
	if err != nil {
		return nil, err
	}
	if len(req.GetDrafts()) > maxConfirmRefs {
		return nil, StatusReason(ctx, codes.InvalidArgument, hzv1.Reason_REASON_LIMIT,
			fmt.Sprintf("Не больше %d черновиков за раз", maxConfirmRefs))
	}
	refs := make([]diary.DraftRef, 0, len(req.GetDrafts()))
	for _, r := range req.GetDrafts() {
		refs = append(refs, diary.DraftRef{ID: r.GetDraftId(), Version: int(r.GetVersion())})
	}
	results, open, err := drafts.ConfirmDrafts(ctx, c.UserID, refs)
	if err != nil {
		return nil, s.fail(ctx, "confirm drafts", err)
	}
	out := &hzv1.ConfirmDraftsResponse{OpenCount: int32(open)}
	for _, r := range results {
		item := &hzv1.ConfirmDraftResult{DraftId: r.DraftID, Ok: r.Err == nil, MealIds: r.MealIDs}
		if r.Err != nil {
			item.Error = s.userMessage(ctx, r.Err)
		}
		out.Results = append(out.Results, item)
	}
	return out, nil
}

func (s *captureServer) RejectDraft(ctx context.Context, req *hzv1.RejectDraftRequest) (*hzv1.RejectDraftResponse, error) {
	c, drafts, err := s.begin(ctx)
	if err != nil {
		return nil, err
	}
	v, open, err := drafts.RejectDraft(ctx, c.UserID, req.GetDraftId(), rejectReasonToDB(req.GetReason()), req.GetDeleteReceipt())
	if err != nil {
		return nil, s.fail(ctx, "reject draft", err)
	}
	return &hzv1.RejectDraftResponse{Draft: draftToProto(v, LoadLocation(c.Timezone)), OpenCount: int32(open)}, nil
}
