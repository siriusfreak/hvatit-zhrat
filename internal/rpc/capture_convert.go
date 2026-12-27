package rpc

import (
	"time"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/diary"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// Conversions of CaptureService (drafts, photos) between internal/diary and the API.

// draftToProto is the API's view of a draft. The proposal is a Meal with id 0 whose eaten_at is the
// first photo's capture time unless the person named another; photos carry their sizes and times.
func draftToProto(v diary.View, loc *time.Location) *hzv1.Draft {
	out := &hzv1.Draft{
		Id:            v.ID,
		Version:       int32(v.Version),
		Origin:        originToProto(v.Origin),
		Status:        draftStatusToProto(v.Status),
		StatusLine:    v.StatusLine,
		CreatedAt:     Ts(v.CreatedAt),
		UpdatedAt:     Ts(v.UpdatedAt),
		CapturedFrom:  Ts(v.CapturedFrom),
		CapturedTo:    Ts(v.CapturedTo),
		Caption:       v.Caption,
		ClientGroupId: v.ClientGroupID,
		Refinements:   append([]string(nil), v.Refinements...),
		SplitDays:     int32(v.SplitDays),
		AgentText:     v.AgentText,
		Confident:     v.Confident,
		EditMealId:    v.EditMealID,
		Error:         v.Error,
		MealIds:       append([]int64(nil), v.MealIDs...),
		Hint:          hintToProto(v.Hint),
	}
	for _, p := range v.Photos {
		out.Photos = append(out.Photos, &hzv1.Photo{Key: p.Key, Width: int32(p.Width), Height: int32(p.Height), TakenAt: Ts(p.TakenAt)})
	}
	if v.Entry != nil {
		m := *v.Entry
		m.ID = 0
		out.Proposal = draftMealToProto(m, loc, v.PhotoDims)
	}
	if v.Question != nil {
		q := &hzv1.DraftQuestion{Text: v.Question.Text, Options: append([]string(nil), v.Question.Options...), DefaultOption: -1}
		// The agent lists the option the proposal was computed from first (propose_meal_entry's
		// question_options): with a proposal on screen that option is preselected, without one nothing is.
		if out.Proposal != nil && len(q.Options) > 0 {
			q.DefaultOption = 0
		}
		out.Question = q
	}
	if v.Receipt != nil {
		out.Receipt = ReceiptToProto(*v.Receipt)
		fillPhotoDims(out.Receipt.Photos, v.PhotoDims)
	}
	if v.EditBefore != nil {
		out.EditBefore = draftMealToProto(*v.EditBefore, loc, v.PhotoDims)
	}
	for _, t := range v.Thread {
		out.Thread = append(out.Thread, &hzv1.DraftTurn{Role: t.Role, Text: t.Text, At: Ts(t.At)})
	}
	return out
}

// draftMealToProto is MealToProto with the photo sizes and capture times the draft knows.
func draftMealToProto(m domain.MealEntry, loc *time.Location, dims map[string]diary.PhotoInfo) *hzv1.Meal {
	times := make(map[string]time.Time, len(dims))
	for k, p := range dims {
		if !p.TakenAt.IsZero() {
			times[k] = p.TakenAt
		}
	}
	out := MealToProto(m, loc, times)
	fillPhotoDims(out.Photos, dims)
	return out
}

func fillPhotoDims(photos []*hzv1.Photo, dims map[string]diary.PhotoInfo) {
	for _, ph := range photos {
		p, ok := dims[ph.Key]
		if !ok {
			continue
		}
		ph.Width, ph.Height = int32(p.Width), int32(p.Height)
		if ph.TakenAt == nil {
			ph.TakenAt = Ts(p.TakenAt)
		}
	}
}

// uploadDims turns upload rows into the photo infos the converters take.
func uploadDims(ups map[string]postgres.Upload) map[string]diary.PhotoInfo {
	out := make(map[string]diary.PhotoInfo, len(ups))
	for k, u := range ups {
		out[k] = diary.PhotoInfo{Key: k, TakenAt: u.TakenAt, Width: u.Width, Height: u.Height}
	}
	return out
}

func originToDB(o hzv1.DraftOrigin) string {
	switch o {
	case hzv1.DraftOrigin_DRAFT_ORIGIN_AUTO:
		return diary.OriginAuto
	case hzv1.DraftOrigin_DRAFT_ORIGIN_CAMERA:
		return diary.OriginCamera
	case hzv1.DraftOrigin_DRAFT_ORIGIN_GALLERY:
		return diary.OriginGallery
	case hzv1.DraftOrigin_DRAFT_ORIGIN_SHARE:
		return diary.OriginShare
	case hzv1.DraftOrigin_DRAFT_ORIGIN_TEXT:
		return diary.OriginText
	case hzv1.DraftOrigin_DRAFT_ORIGIN_VOICE:
		return diary.OriginVoice
	case hzv1.DraftOrigin_DRAFT_ORIGIN_EDIT:
		return diary.OriginEdit
	}
	return ""
}

func originToProto(s string) hzv1.DraftOrigin {
	switch s {
	case diary.OriginAuto:
		return hzv1.DraftOrigin_DRAFT_ORIGIN_AUTO
	case diary.OriginCamera:
		return hzv1.DraftOrigin_DRAFT_ORIGIN_CAMERA
	case diary.OriginGallery:
		return hzv1.DraftOrigin_DRAFT_ORIGIN_GALLERY
	case diary.OriginShare:
		return hzv1.DraftOrigin_DRAFT_ORIGIN_SHARE
	case diary.OriginText:
		return hzv1.DraftOrigin_DRAFT_ORIGIN_TEXT
	case diary.OriginVoice:
		return hzv1.DraftOrigin_DRAFT_ORIGIN_VOICE
	case diary.OriginEdit:
		return hzv1.DraftOrigin_DRAFT_ORIGIN_EDIT
	}
	return hzv1.DraftOrigin_DRAFT_ORIGIN_UNSPECIFIED
}

func draftStatusToProto(s string) hzv1.DraftStatus {
	switch s {
	case postgres.DraftQueued:
		return hzv1.DraftStatus_DRAFT_STATUS_QUEUED
	case postgres.DraftProcessing:
		return hzv1.DraftStatus_DRAFT_STATUS_PROCESSING
	case postgres.DraftReady:
		return hzv1.DraftStatus_DRAFT_STATUS_READY
	case postgres.DraftNeedsAnswer:
		return hzv1.DraftStatus_DRAFT_STATUS_NEEDS_ANSWER
	case postgres.DraftReceipt:
		return hzv1.DraftStatus_DRAFT_STATUS_RECEIPT
	case postgres.DraftNotFood:
		return hzv1.DraftStatus_DRAFT_STATUS_NOT_FOOD
	case postgres.DraftFailed:
		return hzv1.DraftStatus_DRAFT_STATUS_FAILED
	case postgres.DraftConfirmed:
		return hzv1.DraftStatus_DRAFT_STATUS_CONFIRMED
	case postgres.DraftRejected:
		return hzv1.DraftStatus_DRAFT_STATUS_REJECTED
	}
	return hzv1.DraftStatus_DRAFT_STATUS_UNSPECIFIED
}

func hintToDB(h hzv1.PhotoHint) string {
	switch h {
	case hzv1.PhotoHint_PHOTO_HINT_FOOD:
		return "food"
	case hzv1.PhotoHint_PHOTO_HINT_RECEIPT:
		return "receipt"
	case hzv1.PhotoHint_PHOTO_HINT_SCALE:
		return "scale"
	}
	return ""
}

func hintToProto(s string) hzv1.PhotoHint {
	switch s {
	case "food":
		return hzv1.PhotoHint_PHOTO_HINT_FOOD
	case "receipt":
		return hzv1.PhotoHint_PHOTO_HINT_RECEIPT
	case "scale":
		return hzv1.PhotoHint_PHOTO_HINT_SCALE
	}
	return hzv1.PhotoHint_PHOTO_HINT_UNSPECIFIED
}

func rejectReasonToDB(r hzv1.RejectReason) string {
	switch r {
	case hzv1.RejectReason_REJECT_REASON_NOT_FOOD:
		return "not_food"
	case hzv1.RejectReason_REJECT_REASON_DUPLICATE:
		return "duplicate"
	case hzv1.RejectReason_REJECT_REASON_NOT_MINE:
		return "not_mine"
	case hzv1.RejectReason_REJECT_REASON_OTHER:
		return "other"
	}
	return ""
}
