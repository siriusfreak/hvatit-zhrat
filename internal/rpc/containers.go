package rpc

import (
	"context"
	"errors"
	"math"
	"strings"
	"time"
	"unicode/utf8"

	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/photos"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// The person's water containers (docs/app/ADR-0005-water-containers.md §2): WaterService's ListContainers,
// AnalyzeContainerPhoto, CreateContainer, UpdateContainer, DeleteContainer, ReorderContainers. Writes need no AI
// consent (it is the person's own data, like their weight); only AnalyzeContainerPhoto sends the photo to the AI.

const (
	maxContainerIDLen = 64
	// analyzeEdge is the size of the photo the vision model gets for AnalyzeContainerPhoto.
	analyzeEdge = 1568
)

var (
	msgContainerName = i18n.T("Название ёмкости — от 1 до 40 символов.", "A container's name is 1 to 40 characters.")
	msgContainerVol  = i18n.T("Объём ёмкости — от 30 до 5000 мл.", "A container holds 30 to 5000 ml.")
	msgContainerFeat = i18n.T("Приметы — не больше 400 символов.", "Features are 400 characters at most.")
	msgContainerCrop = i18n.T("Рамка выходит за фото.", "The frame lies outside the photo.")
	msgContainerKey  = i18n.T("Такого фото нет — загрузите его снова.", "There's no such photo — upload it again.")
	msgContainerCID  = i18n.T("Нужен идентификатор ёмкости от приложения.", "The app's container ID is required.")
	msgContainerNone = i18n.T("Такой ёмкости нет — возможно, её уже удалили.", "There's no such container — it may have been deleted already.")
	msgContainerMax  = i18n.T("Ёмкостей уже 30 — удалите ненужную.", "You already have 30 containers — delete one you don't use.")
	msgContainerOld  = i18n.T("Ёмкость поменяли на другом устройстве — показываю новую.", "The container was changed on another device — showing the new one.")
	msgContainerSort = i18n.T("В порядке ёмкостей неизвестная или повторённая ёмкость.", "The order names an unknown or repeated container.")
	msgContainerAI   = i18n.T("ИИ не ответил — заполните сами или попробуйте ещё раз.", "The AI didn't answer — fill it in yourself or try again.")
)

func containerKindToDB(k hzv1.ContainerKind) string {
	switch k {
	case hzv1.ContainerKind_CONTAINER_KIND_BOTTLE:
		return "bottle"
	case hzv1.ContainerKind_CONTAINER_KIND_GLASS:
		return "glass"
	case hzv1.ContainerKind_CONTAINER_KIND_MUG:
		return "mug"
	case hzv1.ContainerKind_CONTAINER_KIND_CUP:
		return "cup"
	case hzv1.ContainerKind_CONTAINER_KIND_CAN:
		return "can"
	case hzv1.ContainerKind_CONTAINER_KIND_FLASK:
		return "flask"
	case hzv1.ContainerKind_CONTAINER_KIND_JUG:
		return "jug"
	}
	return "other"
}

func containerKindToProto(s string) hzv1.ContainerKind {
	switch s {
	case "bottle":
		return hzv1.ContainerKind_CONTAINER_KIND_BOTTLE
	case "glass":
		return hzv1.ContainerKind_CONTAINER_KIND_GLASS
	case "mug":
		return hzv1.ContainerKind_CONTAINER_KIND_MUG
	case "cup":
		return hzv1.ContainerKind_CONTAINER_KIND_CUP
	case "can":
		return hzv1.ContainerKind_CONTAINER_KIND_CAN
	case "flask":
		return hzv1.ContainerKind_CONTAINER_KIND_FLASK
	case "jug":
		return hzv1.ContainerKind_CONTAINER_KIND_JUG
	}
	return hzv1.ContainerKind_CONTAINER_KIND_OTHER
}

func rectFromProto(r *hzv1.NormRect) postgres.Rect {
	if r == nil {
		return postgres.Rect{}
	}
	return postgres.Rect{X: round3(float64(r.GetX())), Y: round3(float64(r.GetY())), W: round3(float64(r.GetW())), H: round3(float64(r.GetH()))}
}

// round3 is the grid of crops (photos.Crop.Snapped): a stored crop is the one its thumbnail is rendered with.
func round3(x float64) float64 { return math.Round(x*1e3) / 1e3 }

func rectToProto(r postgres.Rect) *hzv1.NormRect {
	if r.IsZero() {
		return nil
	}
	return &hzv1.NormRect{X: float32(r.X), Y: float32(r.Y), W: float32(r.W), H: float32(r.H)}
}

// containerToProto is a container as the app gets it; ups has the sizes of the reference photos.
func containerToProto(c postgres.Container, ups map[string]postgres.Upload) *hzv1.WaterContainer {
	out := &hzv1.WaterContainer{
		Id: c.ID, Name: c.Name, VolumeMl: int32(c.VolumeML), Kind: containerKindToProto(c.Kind), Crop: rectToProto(c.Crop),
		Features: c.Features, IsDefault: c.IsDefault, Sort: int32(c.Sort), ChangeSeq: c.ChangeSeq,
		CreatedAt: Ts(c.CreatedAt), UpdatedAt: Ts(c.UpdatedAt), Deleted: c.Deleted(),
	}
	if c.PhotoKey != "" {
		p := &hzv1.Photo{Key: c.PhotoKey}
		if u, ok := ups[c.PhotoKey]; ok {
			p.Width, p.Height, p.TakenAt = int32(u.Width), int32(u.Height), Ts(u.TakenAt)
		}
		out.Photo = p
	}
	return out
}

// containersToProto is a list with its reference photos' sizes (one query).
func (s *waterServer) containersToProto(ctx context.Context, userID int64, list []postgres.Container, extra ...postgres.Container) ([]*hzv1.WaterContainer, map[string]postgres.Upload, error) {
	var keys []string
	for _, c := range append(append([]postgres.Container(nil), list...), extra...) {
		if c.PhotoKey != "" {
			keys = append(keys, c.PhotoKey)
		}
	}
	ups, err := s.d.Store.UploadsByKeys(ctx, userID, keys)
	if err != nil {
		return nil, nil, err
	}
	out := make([]*hzv1.WaterContainer, 0, len(list))
	for _, c := range list {
		out = append(out, containerToProto(c, ups))
	}
	return out, ups, nil
}

// containerErr maps the store's container errors.
func containerErr(ctx context.Context, d *Deps, what string, err error) error {
	switch {
	case errors.Is(err, postgres.ErrContainerNotFound):
		return status.Error(codes.NotFound, say(ctx, msgContainerNone))
	case errors.Is(err, postgres.ErrContainerLimit):
		return StatusReason(ctx, codes.ResourceExhausted, hzv1.Reason_REASON_LIMIT, say(ctx, msgContainerMax))
	case errors.Is(err, postgres.ErrContainerStale):
		return StatusReason(ctx, codes.FailedPrecondition, hzv1.Reason_REASON_STALE_VERSION, say(ctx, msgContainerOld))
	case errors.Is(err, postgres.ErrContainerOrder):
		return diaryInvalid(say(ctx, msgContainerSort))
	}
	return diaryStoreErr(ctx, d, what, err)
}

// checkContainerName trims a name and checks 1..40 runes.
func checkContainerName(ctx context.Context, name string) (string, error) {
	name = strings.Join(strings.Fields(name), " ")
	if n := utf8.RuneCountInString(name); n == 0 || n > agent.MaxContainerName {
		return "", diaryInvalid(say(ctx, msgContainerName))
	}
	return name, nil
}

func checkContainerVolume(ctx context.Context, ml int32) error {
	if ml < agent.MinContainerML || ml > agent.MaxContainerML {
		return diaryInvalid(say(ctx, msgContainerVol))
	}
	return nil
}

func checkContainerFeatures(ctx context.Context, f string) (string, error) {
	f = strings.TrimSpace(f)
	if utf8.RuneCountInString(f) > agent.MaxContainerFeatures {
		return "", diaryInvalid(say(ctx, msgContainerFeat))
	}
	return f, nil
}

func checkContainerCrop(ctx context.Context, r postgres.Rect) error {
	if !agent.RectValid(r) {
		return diaryInvalid(say(ctx, msgContainerCrop))
	}
	return nil
}

// checkPhotoKey accepts "" (no photo) or a photo of the caller's own.
func (s *waterServer) checkPhotoKey(ctx context.Context, userID int64, key string) (string, error) {
	key = strings.TrimSpace(key)
	if key == "" {
		return "", nil
	}
	ok, err := s.d.Store.PhotoKeyOwned(ctx, userID, key)
	if err != nil {
		return "", diaryStoreErr(ctx, s.d, "container photo", err)
	}
	if !ok {
		return "", diaryInvalid(say(ctx, msgContainerKey))
	}
	return key, nil
}

func (s *waterServer) ListContainers(ctx context.Context, req *hzv1.ListContainersRequest) (*hzv1.ListContainersResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	if req.GetAfterSeq() > 0 {
		seq, err := s.d.Store.ContainerSeq(ctx, dc.c.UserID)
		if err != nil {
			return nil, containerErr(ctx, s.d, "container seq", err)
		}
		if seq == req.GetAfterSeq() {
			return &hzv1.ListContainersResponse{Seq: seq, Unchanged: true}, nil
		}
	}
	list, seq, err := s.d.Store.Containers(ctx, dc.c.UserID, req.GetIncludeDeleted())
	if err != nil {
		return nil, containerErr(ctx, s.d, "list containers", err)
	}
	out, _, err := s.containersToProto(ctx, dc.c.UserID, list)
	if err != nil {
		return nil, containerErr(ctx, s.d, "list containers: photos", err)
	}
	return &hzv1.ListContainersResponse{Containers: out, Seq: seq}, nil
}

// AnalyzeContainerPhoto is one synchronous vision call over an uploaded photo (ADR-0005 §3.1). Nothing is
// stored; the suggestion goes to the server's log (how well containers are recognised).
func (s *waterServer) AnalyzeContainerPhoto(ctx context.Context, req *hzv1.AnalyzeContainerPhotoRequest) (*hzv1.AnalyzeContainerPhotoResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	if err := requireAIConsent(ctx, dc.c); err != nil {
		return nil, err
	}
	if s.d.Agent == nil || s.d.Drafts == nil {
		return nil, aiUnavailable(ctx)
	}
	key := strings.TrimSpace(req.GetPhotoKey())
	capture := &captureServer{d: s.d}
	img, err := s.d.Drafts.GetPhotoPart(ctx, dc.c.UserID, key, analyzeEdge, photos.Crop{})
	if err != nil {
		return nil, capture.fail(ctx, "analyze container: photo", err)
	}
	existing, _, err := s.d.Store.Containers(ctx, dc.c.UserID, false)
	if err != nil {
		return nil, containerErr(ctx, s.d, "analyze container: list", err)
	}
	release, err := s.d.inlineAI(ctx, dc.c)
	if err != nil {
		return nil, err
	}
	defer release()
	start := time.Now()
	sg, err := s.d.Agent.AnalyzeContainer(ctx, domain.ImageBlob{MimeType: img.Mime, Data: img.Data}, existing)
	if err != nil {
		if ctx.Err() != nil {
			return nil, status.FromContextError(ctx.Err()).Err()
		}
		diaryLog(s.d).WarnContext(ctx, "rpc: analyze container", "user", dc.c.UserID, "err", err, "latency_ms", time.Since(start).Milliseconds())
		return nil, status.Error(codes.Unavailable, say(ctx, msgContainerAI))
	}
	diaryLog(s.d).InfoContext(ctx, "rpc: analyze container", "user", dc.c.UserID, "is_container", sg.IsContainer, "kind", sg.Kind,
		"volume_ml", sg.VolumeML, "volume_confidence", sg.VolumeConfidence, "same_as", sg.SameAs, "latency_ms", time.Since(start).Milliseconds())
	out := &hzv1.ContainerSuggestion{IsContainer: sg.IsContainer, Note: sg.Note}
	if sg.IsContainer {
		out.Name, out.VolumeMl, out.Kind, out.Features = sg.Name, int32(sg.VolumeML), containerKindToProto(sg.Kind), sg.Features
		out.Crop, out.VolumeConfidence, out.VolumeBasis, out.SameAsContainerId = rectToProto(sg.Crop), ConfidenceToProto(sg.VolumeConfidence), sg.VolumeBasis, sg.SameAs
	}
	return &hzv1.AnalyzeContainerPhotoResponse{Suggestion: out}, nil
}

func (s *waterServer) CreateContainer(ctx context.Context, req *hzv1.CreateContainerRequest) (*hzv1.CreateContainerResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	cid := strings.TrimSpace(req.GetClientContainerId())
	if cid == "" || utf8.RuneCountInString(cid) > maxContainerIDLen {
		return nil, diaryInvalid(say(ctx, msgContainerCID))
	}
	name, err := checkContainerName(ctx, req.GetName())
	if err != nil {
		return nil, err
	}
	if err := checkContainerVolume(ctx, req.GetVolumeMl()); err != nil {
		return nil, err
	}
	features, err := checkContainerFeatures(ctx, req.GetFeatures())
	if err != nil {
		return nil, err
	}
	crop := rectFromProto(req.GetCrop())
	if err := checkContainerCrop(ctx, crop); err != nil {
		return nil, err
	}
	key, err := s.checkPhotoKey(ctx, dc.c.UserID, req.GetPhotoKey())
	if err != nil {
		return nil, err
	}
	if key == "" {
		crop = postgres.Rect{}
	}
	c, dup, list, seq, err := s.d.Store.CreateContainer(ctx, dc.c.UserID, postgres.NewContainer{
		ClientContainerID: cid, Name: name, VolumeML: int(req.GetVolumeMl()), Kind: containerKindToDB(req.GetKind()),
		PhotoKey: key, Crop: crop, Features: features, MakeDefault: req.GetMakeDefault(),
	})
	if err != nil {
		return nil, containerErr(ctx, s.d, "create container", err)
	}
	out, ups, err := s.containersToProto(ctx, dc.c.UserID, list, c)
	if err != nil {
		return nil, containerErr(ctx, s.d, "create container: photos", err)
	}
	return &hzv1.CreateContainerResponse{Container: containerToProto(c, ups), Duplicate: dup, Containers: out, Seq: seq}, nil
}

func (s *waterServer) UpdateContainer(ctx context.Context, req *hzv1.UpdateContainerRequest) (*hzv1.UpdateContainerResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	var ch postgres.ContainerChange
	if req.Name != nil {
		name, err := checkContainerName(ctx, req.GetName())
		if err != nil {
			return nil, err
		}
		ch.Name = &name
	}
	if req.VolumeMl != nil {
		if err := checkContainerVolume(ctx, req.GetVolumeMl()); err != nil {
			return nil, err
		}
		v := int(req.GetVolumeMl())
		ch.VolumeML = &v
	}
	if req.Kind != nil {
		k := containerKindToDB(req.GetKind())
		ch.Kind = &k
	}
	if req.PhotoKey != nil {
		key, err := s.checkPhotoKey(ctx, dc.c.UserID, req.GetPhotoKey())
		if err != nil {
			return nil, err
		}
		ch.PhotoKey = &key
	}
	if req.Crop != nil {
		crop := rectFromProto(req.GetCrop())
		if err := checkContainerCrop(ctx, crop); err != nil {
			return nil, err
		}
		ch.Crop = &crop
	}
	if req.Features != nil {
		f, err := checkContainerFeatures(ctx, req.GetFeatures())
		if err != nil {
			return nil, err
		}
		ch.Features = &f
	}
	if req.IsDefault != nil {
		v := req.GetIsDefault()
		ch.IsDefault = &v
	}
	ch.ExpectedSeq = req.GetExpectedSeq()
	// A new photo replaces the old one, which then goes (releasePhoto).
	oldPhoto := ""
	if ch.PhotoKey != nil {
		if cur, err := s.d.Store.LiveContainer(ctx, dc.c.UserID, req.GetContainerId()); err == nil {
			oldPhoto = cur.PhotoKey
		}
	}
	c, list, seq, err := s.d.Store.UpdateContainer(ctx, dc.c.UserID, req.GetContainerId(), ch)
	if err != nil {
		return nil, containerErr(ctx, s.d, "update container", err)
	}
	if oldPhoto != "" && oldPhoto != c.PhotoKey {
		s.releasePhoto(ctx, dc.c.UserID, oldPhoto)
	}
	out, ups, err := s.containersToProto(ctx, dc.c.UserID, list, c)
	if err != nil {
		return nil, containerErr(ctx, s.d, "update container: photos", err)
	}
	return &hzv1.UpdateContainerResponse{Container: containerToProto(c, ups), Containers: out, Seq: seq}, nil
}

func (s *waterServer) DeleteContainer(ctx context.Context, req *hzv1.DeleteContainerRequest) (*hzv1.DeleteContainerResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	oldPhoto := ""
	if cur, err := s.d.Store.LiveContainer(ctx, dc.c.UserID, req.GetContainerId()); err == nil {
		oldPhoto = cur.PhotoKey
	}
	list, seq, err := s.d.Store.DeleteContainer(ctx, dc.c.UserID, req.GetContainerId())
	if err != nil {
		return nil, containerErr(ctx, s.d, "delete container", err)
	}
	s.releasePhoto(ctx, dc.c.UserID, oldPhoto)
	out, _, err := s.containersToProto(ctx, dc.c.UserID, list)
	if err != nil {
		return nil, containerErr(ctx, s.d, "delete container: photos", err)
	}
	return &hzv1.DeleteContainerResponse{Containers: out, Seq: seq}, nil
}

// releasePhoto removes the photo of a deleted container, or the one a new photo replaced, once nothing refers
// to it (Store.ReleaseUpload): best effort, after the write; a failure only goes to the log (the
// object then stays, as every photo did before, until the account is deleted).
func (s *waterServer) releasePhoto(ctx context.Context, userID int64, key string) {
	if key == "" {
		return
	}
	ctx = context.WithoutCancel(ctx)
	purge, err := s.d.Store.ReleaseUpload(ctx, userID, key)
	if err != nil {
		if s.d.Log != nil {
			s.d.Log.WarnContext(ctx, "containers: the old photo is not released", "user", userID, "err", err)
		}
		return
	}
	if !purge || s.d.Objects == nil {
		return
	}
	if err := s.d.Objects.Delete(ctx, key); err != nil && s.d.Log != nil {
		s.d.Log.WarnContext(ctx, "containers: the old photo is not removed from storage — remove it by hand", "user", userID, "key", key, "err", err)
	}
}

func (s *waterServer) ReorderContainers(ctx context.Context, req *hzv1.ReorderContainersRequest) (*hzv1.ReorderContainersResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	if len(req.GetContainerIds()) > postgres.MaxLiveContainers {
		return nil, diaryInvalid(say(ctx, msgContainerSort))
	}
	list, seq, err := s.d.Store.ReorderContainers(ctx, dc.c.UserID, req.GetContainerIds())
	if err != nil {
		return nil, containerErr(ctx, s.d, "reorder containers", err)
	}
	out, _, err := s.containersToProto(ctx, dc.c.UserID, list)
	if err != nil {
		return nil, containerErr(ctx, s.d, "reorder containers: photos", err)
	}
	return &hzv1.ReorderContainersResponse{Containers: out, Seq: seq}, nil
}
