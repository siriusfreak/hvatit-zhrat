package diary

import (
	"context"
	"errors"
	"sort"
	"strings"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/speech/whisper"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// Draft origins (meal_drafts.origin).
const (
	OriginAuto    = "auto"
	OriginCamera  = "camera"
	OriginGallery = "gallery"
	OriginShare   = "share"
	OriginText    = "text"
	OriginVoice   = "voice"
	OriginEdit    = "edit"
)

// Input kinds (meal_drafts.inputs[].kind).
const (
	inputPhotos = "photos"
	inputText   = "text"
	inputEdit   = "edit"
	inputAmend  = "amend"
	inputAnswer = "answer"
	inputRefine = "refine"
	inputReject = "reject"
)

const (
	maxCaptionRunes = 1000
	maxTextRunes    = 2000
	maxGroupIDLen   = 128
)

// PhotoGroup is one meal's photos sent by the app.
type PhotoGroup struct {
	ClientGroupID string   // idempotency key; "" = none
	Keys          []string // keys from UploadPhoto, any order
	Caption       string
	Origin        string // auto | camera | gallery | share ("" = gallery)
	Hint          string // food | receipt | scale | ""
	Timezone      string // the caller's zone (users.timezone)
}

// SubmitPhotoGroup creates a queued draft from 1..MaxPhotos uploaded photos,
// ordered by capture time. The same client group id returns the draft it
// created with duplicate=true. Groups the app found by itself count against
// AutoDraftsPerDay.
func (s *Service) SubmitPhotoGroup(ctx context.Context, userID int64, g PhotoGroup) (View, bool, error) {
	cgid := clipRunes(strings.TrimSpace(g.ClientGroupID), maxGroupIDLen)
	if v, ok, err := s.existingGroup(ctx, userID, cgid); ok || err != nil {
		return v, ok, err
	}
	origin := g.Origin
	if origin == "" {
		origin = OriginGallery
	}
	switch origin {
	case OriginAuto, OriginCamera, OriginGallery, OriginShare:
	default:
		return View{}, false, fail(KindInvalid, msgBadOrigin)
	}
	keys := uniqueKeys(g.Keys)
	if len(keys) == 0 || len(keys) > s.opts.MaxPhotos {
		return View{}, false, failf(KindInvalid, msgPhotoCount, s.opts.MaxPhotos)
	}
	keys, times, err := s.ownedPhotos(ctx, userID, keys)
	if err != nil {
		return View{}, false, err
	}
	from, to := timeRange(times)
	now := s.now()
	caption := clipRunes(strings.TrimSpace(g.Caption), maxCaptionRunes)
	nd := postgres.NewDraft{
		UserID:        userID,
		ClientGroupID: cgid,
		Origin:        origin,
		Hint:          clipRunes(g.Hint, 32),
		Inputs:        []postgres.DraftInput{{Kind: inputPhotos, Text: caption, ImageKeys: keys, At: now}},
		ImageKeys:     keys,
		PhotoTimes:    times,
		CapturedFrom:  from,
		CapturedTo:    to,
		Timezone:      g.Timezone,
		Caption:       caption,
		StatusLine:    lineQueued,
	}
	if caption != "" {
		nd.Thread = []postgres.DraftTurn{{Role: "user", Text: caption, At: now}}
	}
	if origin == OriginAuto {
		nd.DailyLimit = s.opts.AutoDraftsPerDay
	}
	return s.insert(ctx, nd)
}

// TextInput is a meal described in words (typed or transcribed).
type TextInput struct {
	Text          string
	EatenAt       time.Time // zero = when it was sent (the AI may still read a time from the text)
	ClientGroupID string
	Timezone      string
	Origin        string // text | voice ("" = text)
}

// SubmitText creates a queued draft from a description.
func (s *Service) SubmitText(ctx context.Context, userID int64, in TextInput) (View, bool, error) {
	cgid := clipRunes(strings.TrimSpace(in.ClientGroupID), maxGroupIDLen)
	if v, ok, err := s.existingGroup(ctx, userID, cgid); ok || err != nil {
		return v, ok, err
	}
	text := clipRunes(strings.TrimSpace(in.Text), maxTextRunes)
	if text == "" {
		return View{}, false, fail(KindInvalid, msgEmptyText)
	}
	if err := s.checkEatenAt(in.EatenAt); err != nil {
		return View{}, false, err
	}
	origin := in.Origin
	if origin != OriginVoice {
		origin = OriginText
	}
	now := s.now()
	return s.insert(ctx, postgres.NewDraft{
		UserID:        userID,
		ClientGroupID: cgid,
		Origin:        origin,
		Inputs:        []postgres.DraftInput{{Kind: inputText, Text: text, At: now}},
		CapturedFrom:  in.EatenAt,
		CapturedTo:    in.EatenAt,
		Timezone:      in.Timezone,
		Caption:       text,
		Thread:        []postgres.DraftTurn{{Role: "user", Text: text, At: now}},
		StatusLine:    lineQueued,
	})
}

// VoiceInput is a recorded description.
type VoiceInput struct {
	Audio         []byte
	Mime          string
	ClientGroupID string
	Timezone      string
}

// SubmitVoice transcribes the recording and submits the transcript as a
// text draft; the transcript is also the draft's caption. A repeated client
// group id returns the existing draft without transcribing again.
func (s *Service) SubmitVoice(ctx context.Context, userID int64, in VoiceInput) (View, string, error) {
	cgid := clipRunes(strings.TrimSpace(in.ClientGroupID), maxGroupIDLen)
	if v, ok, err := s.existingGroup(ctx, userID, cgid); ok || err != nil {
		return v, v.Caption, err
	}
	text, err := s.Transcribe(ctx, userID, in.Audio, in.Mime)
	if err != nil {
		return View{}, "", err
	}
	v, _, err := s.SubmitText(ctx, userID, TextInput{Text: text, ClientGroupID: cgid, Timezone: in.Timezone, Origin: OriginVoice})
	return v, text, err
}

// Transcribe turns a recording of the user into text (whisper): one of theirs at a time and VoiceAtOnce in
// all, waiting for a turn as long as ctx allows; the three minutes of a transcription start with the turn.
func (s *Service) Transcribe(ctx context.Context, userID int64, audio []byte, mime string) (string, error) {
	if s.transcriber == nil {
		return "", fail(KindUnavailable, msgVoiceOff)
	}
	if len(audio) == 0 {
		return "", fail(KindInvalid, msgEmptyAudio)
	}
	if len(audio) > whisper.MaxBytes {
		return "", fail(KindTooLarge, msgAudioTooBig)
	}
	done, err := s.voiceTurn(ctx, userID)
	if err != nil {
		return "", err
	}
	defer done()
	tctx, cancel := context.WithTimeout(ctx, 3*time.Minute)
	defer cancel()
	text, err := s.transcriber.Transcribe(tctx, audio, audioFilename(mime))
	if err != nil {
		if ctx.Err() != nil {
			return "", ctx.Err()
		}
		// whisper.Client reports an empty result as this exact text.
		if strings.Contains(err.Error(), "не распознана речь") {
			return "", fail(KindInvalid, msgNoSpeech)
		}
		s.log.Warn("transcription failed", "bytes", len(audio), "mime", mime, "err", err)
		return "", failCause(KindUnavailable, err, msgSTTFailed)
	}
	text = strings.TrimSpace(text)
	if text == "" {
		return "", fail(KindInvalid, msgNoSpeech)
	}
	return text, nil
}

// voiceTurn waits for the user's turn, then for one of all; done gives both back.
func (s *Service) voiceTurn(ctx context.Context, userID int64) (done func(), err error) {
	s.voiceMu.Lock()
	t := s.voiceUsers[userID]
	if t == nil {
		t = &userTurn{ch: make(chan struct{}, 1)}
		s.voiceUsers[userID] = t
	}
	t.refs++
	s.voiceMu.Unlock()
	leave := func() {
		s.voiceMu.Lock()
		if t.refs--; t.refs == 0 {
			delete(s.voiceUsers, userID)
		}
		s.voiceMu.Unlock()
	}
	select {
	case t.ch <- struct{}{}:
	case <-ctx.Done():
		leave()
		return nil, ctx.Err()
	}
	select {
	case s.voiceTurns <- struct{}{}:
	case <-ctx.Done():
		<-t.ch
		leave()
		return nil, ctx.Err()
	}
	return func() {
		<-s.voiceTurns
		<-t.ch
		leave()
	}, nil
}

// audioFilename gives whisper the extension it picks the decoder by.
func audioFilename(mime string) string {
	m := strings.ToLower(strings.TrimSpace(mime))
	if i := strings.IndexByte(m, ';'); i >= 0 {
		m = strings.TrimSpace(m[:i])
	}
	switch m {
	case "audio/ogg", "audio/opus", "audio/x-opus+ogg":
		return "voice.ogg"
	case "audio/wav", "audio/x-wav", "audio/wave":
		return "voice.wav"
	case "audio/mpeg", "audio/mp3":
		return "voice.mp3"
	case "audio/webm":
		return "voice.webm"
	case "video/mp4", "audio/mp4a-latm":
		return "voice.mp4"
	case "audio/flac":
		return "voice.flac"
	}
	return "voice.m4a" // audio/mp4, audio/m4a, audio/aac and unknown: the phones' default
}

// EditMealWithText makes an EDIT draft for a saved meal: the AI prepares the
// change with the meal's photos at hand, confirming it updates the meal.
func (s *Service) EditMealWithText(ctx context.Context, userID, mealID int64, text, tz string) (View, error) {
	text = clipRunes(strings.TrimSpace(text), maxTextRunes)
	if text == "" {
		return View{}, fail(KindInvalid, msgEmptyText)
	}
	meal, err := s.store.GetMeal(ctx, mealID, userID)
	if errors.Is(err, postgres.ErrMealNotFound) {
		return View{}, fail(KindNotFound, msgMealNotFound)
	}
	if err != nil {
		return View{}, err
	}
	keys := uniqueKeys(meal.ImageKeys)
	ups, err := s.store.UploadsByKeys(ctx, userID, keys)
	if err != nil {
		return View{}, err
	}
	times := make([]time.Time, len(keys))
	for i, k := range keys {
		times[i] = ups[k].TakenAt
	}
	now := s.now()
	v, _, err := s.insert(ctx, postgres.NewDraft{
		UserID:       userID,
		Origin:       OriginEdit,
		Inputs:       []postgres.DraftInput{{Kind: inputEdit, Text: text, ImageKeys: keys, At: now}},
		ImageKeys:    keys,
		PhotoTimes:   times,
		CapturedFrom: meal.EatenAt,
		CapturedTo:   meal.EatenAt,
		Timezone:     tz,
		Caption:      text,
		EditMealID:   meal.ID,
		Thread:       []postgres.DraftTurn{{Role: "user", Text: text, At: now}},
		StatusLine:   lineQueued,
	})
	return v, err
}

func (s *Service) insert(ctx context.Context, nd postgres.NewDraft) (View, bool, error) {
	nd.AllDailyLimit, nd.QueueLimit = s.opts.DraftsPerDay, s.opts.QueuedPerUser
	d, existing, err := s.store.DraftInsert(ctx, nd)
	switch {
	case errors.Is(err, postgres.ErrDraftLimit):
		return View{}, false, failf(KindLimit, msgLimit, nd.DailyLimit)
	case errors.Is(err, postgres.ErrDraftDayLimit):
		return View{}, false, failf(KindLimit, msgDayLimit, nd.AllDailyLimit)
	case errors.Is(err, postgres.ErrDraftQueueFull):
		return View{}, false, failf(KindLimit, msgQueueFull, nd.QueueLimit)
	case err != nil:
		return View{}, false, err
	}
	if !existing {
		s.kick()
		s.changed(d.UserID, d.ID)
	}
	v, err := s.view(ctx, d)
	return v, existing, err
}

// existingGroup returns the draft the client group id already created.
func (s *Service) existingGroup(ctx context.Context, userID int64, cgid string) (View, bool, error) {
	if cgid == "" {
		return View{}, false, nil
	}
	d, err := s.store.DraftByClientGroup(ctx, userID, cgid)
	if errors.Is(err, postgres.ErrDraftNotFound) {
		return View{}, false, nil
	}
	if err != nil {
		return View{}, false, err
	}
	v, err := s.view(ctx, d)
	return v, err == nil, err
}

// ownedPhotos checks that every key is one of the user's uploads and returns
// the keys ordered by capture time (unknown times last, otherwise as sent),
// with their times.
func (s *Service) ownedPhotos(ctx context.Context, userID int64, keys []string) ([]string, []time.Time, error) {
	ups, err := s.store.UploadsByKeys(ctx, userID, keys)
	if err != nil {
		return nil, nil, err
	}
	for _, k := range keys {
		if _, ok := ups[k]; !ok {
			return nil, nil, fail(KindNotFound, msgPhotoNotFound)
		}
	}
	times := make([]time.Time, len(keys))
	for i, k := range keys {
		times[i] = ups[k].TakenAt
	}
	keys, times = sortByTime(keys, times)
	return keys, times, nil
}

// sortByTime orders photos by capture time; unknown times keep their order
// after the known ones.
func sortByTime(keys []string, times []time.Time) ([]string, []time.Time) {
	idx := make([]int, len(keys))
	for i := range idx {
		idx[i] = i
	}
	sort.SliceStable(idx, func(a, b int) bool {
		ta, tb := times[idx[a]], times[idx[b]]
		switch {
		case ta.IsZero():
			return false
		case tb.IsZero():
			return true
		}
		return ta.Before(tb)
	})
	k2 := make([]string, len(keys))
	t2 := make([]time.Time, len(keys))
	for i, j := range idx {
		k2[i], t2[i] = keys[j], times[j]
	}
	return k2, t2
}

func timeRange(times []time.Time) (from, to time.Time) {
	for _, t := range times {
		if t.IsZero() {
			continue
		}
		if from.IsZero() || t.Before(from) {
			from = t
		}
		if to.IsZero() || t.After(to) {
			to = t
		}
	}
	return from, to
}

// checkEatenAt refuses a meal time in the future or more than a year back.
func (s *Service) checkEatenAt(t time.Time) error {
	if t.IsZero() {
		return nil
	}
	now := s.now()
	if t.After(now.Add(time.Hour)) {
		return fail(KindInvalid, msgFuture)
	}
	if t.Before(now.AddDate(-1, 0, 0)) {
		return fail(KindInvalid, msgTooOld)
	}
	return nil
}

func uniqueKeys(keys []string) []string {
	seen := make(map[string]bool, len(keys))
	out := make([]string, 0, len(keys))
	for _, k := range keys {
		k = strings.TrimSpace(k)
		if k == "" || seen[k] {
			continue
		}
		seen[k] = true
		out = append(out, k)
	}
	return out
}

func clipRunes(s string, n int) string {
	if r := []rune(s); len(r) > n {
		return string(r[:n])
	}
	return s
}
