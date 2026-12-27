package rpc

import (
	"context"
	"testing"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
)

// The bucket: a burst, then one run back every refill; accounts are apart.
func TestAIQuotaBucket(t *testing.T) {
	now := time.Date(2026, 12, 26, 12, 0, 0, 0, time.UTC)
	q := newAIQuota(func() time.Time { return now })
	q.burst, q.refill = 3, time.Minute
	for i := range 3 {
		if !q.take(1) {
			t.Fatalf("run %d of the burst refused", i+1)
		}
	}
	if q.take(1) {
		t.Fatal("past the burst")
	}
	if !q.take(2) {
		t.Fatal("another account has its own bucket")
	}
	now = now.Add(time.Minute)
	if !q.take(1) || q.take(1) {
		t.Fatal("one run back per refill")
	}
	now = now.Add(time.Hour)
	for range 3 {
		if !q.take(1) {
			t.Fatal("refilled to the burst")
		}
	}
	if q.take(1) {
		t.Fatal("never above the burst")
	}
}

// Inline model calls: two of an account at once (more are refused), aiInlineAtOnce in all (more wait).
func TestAIQuotaInlineTurns(t *testing.T) {
	q := newAIQuota(nil)
	r1, err := q.inlineTurn(context.Background(), 7)
	if err != nil {
		t.Fatal(err)
	}
	r2, err := q.inlineTurn(context.Background(), 7)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := q.inlineTurn(context.Background(), 7); status.Code(err) != codes.ResourceExhausted {
		t.Fatalf("a third inline call of one account: %v", err)
	}
	r3, _ := q.inlineTurn(context.Background(), 8)
	r4, _ := q.inlineTurn(context.Background(), 9)
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	if _, err := q.inlineTurn(ctx, 10); status.Code(err) != codes.DeadlineExceeded {
		t.Fatalf("a fifth inline call in all waits for a turn: %v", err)
	}
	for _, r := range []func(){r1, r2, r3, r4} {
		r()
	}
	if len(q.running) != 0 {
		t.Fatalf("turns left: %v", q.running)
	}
}

// Security regression (medium): nothing bounded the model runs of an account (3000 texts in six seconds,
// each a Claude turn on the key the household's other agents share). Every call that starts a run takes
// one from the account's bucket; an empty bucket is RESOURCE_EXHAUSTED + LIMIT. Uploading a photo is no run.
func TestCaptureSpendsTheAIQuota(t *testing.T) {
	e := startCaptureEnv(t)
	q := newAIQuota(nil)
	q.burst, q.refill = 2, time.Hour
	e.deps.quota = q
	ctx, _ := e.person(true)
	for i := range 2 {
		if _, err := e.client.SubmitText(ctx, &hzv1.SubmitTextRequest{Text: "суп"}); err != nil {
			t.Fatalf("run %d: %v", i+1, err)
		}
	}
	var trailer metadata.MD
	_, err := e.client.SubmitText(ctx, &hzv1.SubmitTextRequest{Text: "ещё суп"}, grpc.Trailer(&trailer))
	if status.Code(err) != codes.ResourceExhausted || captureReason(trailer) != "LIMIT" {
		t.Fatalf("past the quota: %v %q", err, captureReason(trailer))
	}
	if _, err := e.client.UploadPhoto(ctx, &hzv1.UploadPhotoRequest{ClientPhotoId: "p1", Data: captureJPEG(t, 32, 32)}); err != nil {
		t.Fatalf("an upload is no model run: %v", err)
	}
	// Transcription spends from the same bucket (the whisper GPU is the cluster's).
	trailer = nil
	_, err = e.client.Transcribe(ctx, &hzv1.TranscribeRequest{Audio: []byte("ogg"), Mime: "audio/ogg"}, grpc.Trailer(&trailer))
	if status.Code(err) != codes.ResourceExhausted || captureReason(trailer) != "LIMIT" {
		t.Fatalf("a transcription past the quota: %v %q", err, captureReason(trailer))
	}
}
