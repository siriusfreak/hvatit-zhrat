package postgres

import (
	"errors"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

func TestUploads(t *testing.T) {
	s, ctx := draftStore(t)
	user, other := draftUser(t, s, ctx), draftUser(t, s, ctx)
	taken := time.Date(2026, 12, 26, 13, 5, 0, 0, time.UTC)
	u := Upload{UserID: user, ClientPhotoID: "c1", SHA256: "aa", ObjectKey: "meals/1/aa.jpg", Mime: "image/jpeg",
		Width: 640, Height: 480, TakenAt: taken, Origin: "auto", Hint: "food", Labels: "food:0.9"}
	row, inserted, err := s.UploadInsert(ctx, u)
	if err != nil || !inserted || row.ID == 0 || !row.TakenAt.Equal(taken) || row.Labels != "food:0.9" {
		t.Fatalf("insert: %+v %v %v", row, inserted, err)
	}
	// The same client id again (a race of two retries): the existing row, not an error.
	dup := u
	dup.ObjectKey = "meals/1/other.jpg"
	again, inserted, err := s.UploadInsert(ctx, dup)
	if err != nil || inserted || again.ID != row.ID || again.ObjectKey != u.ObjectKey {
		t.Fatalf("conflict: %+v %v %v", again, inserted, err)
	}
	// The same bytes under another id share the object.
	second := u
	second.ClientPhotoID, second.TakenAt = "c2", time.Time{}
	if _, _, err := s.UploadInsert(ctx, second); err != nil {
		t.Fatal(err)
	}
	if got, err := s.UploadBySHA(ctx, user, "aa"); err != nil || got.ID != row.ID {
		t.Fatalf("by sha: %+v %v", got, err)
	}
	if _, err := s.UploadByClientID(ctx, other, "c1"); !errors.Is(err, ErrUploadNotFound) {
		t.Fatalf("another user's id: %v", err)
	}
	byKey, err := s.UploadsByKeys(ctx, user, []string{u.ObjectKey, "meals/1/none.jpg"})
	if err != nil || len(byKey) != 1 || byKey[u.ObjectKey].ID != row.ID || !byKey[u.ObjectKey].TakenAt.Equal(taken) {
		t.Fatalf("by keys (one row per key, the first): %+v %v", byKey, err)
	}

	// Sent first without its capture time, then again with it: the time is known.
	late := Upload{UserID: user, ClientPhotoID: "n1", SHA256: "bb", ObjectKey: "meals/1/bb.jpg", Mime: "image/jpeg", Width: 10, Height: 10}
	if _, _, err := s.UploadInsert(ctx, late); err != nil {
		t.Fatal(err)
	}
	late.ClientPhotoID, late.TakenAt = "n2", taken
	if _, _, err := s.UploadInsert(ctx, late); err != nil {
		t.Fatal(err)
	}
	if got, err := s.UploadsByKeys(ctx, user, []string{late.ObjectKey}); err != nil || !got[late.ObjectKey].TakenAt.Equal(taken) {
		t.Fatalf("a later upload with the capture time must win: %+v %v", got, err)
	}
	// The same bytes sent again for a later capture (both rows know their time): the group submitted now means
	// the newest upload, so it is dated by it.
	again2 := late
	again2.ClientPhotoID, again2.TakenAt = "n3", taken.Add(3*time.Hour)
	if _, _, err := s.UploadInsert(ctx, again2); err != nil {
		t.Fatal(err)
	}
	if got, err := s.UploadsByKeys(ctx, user, []string{late.ObjectKey}); err != nil || !got[late.ObjectKey].TakenAt.Equal(again2.TakenAt) {
		t.Fatalf("the newest upload with a time dates the key: %+v %v", got, err)
	}

	owned := func(uid int64, key string) bool {
		t.Helper()
		ok, err := s.PhotoKeyOwned(ctx, uid, key)
		if err != nil {
			t.Fatal(err)
		}
		return ok
	}
	if !owned(user, u.ObjectKey) || owned(other, u.ObjectKey) {
		t.Error("ownership through uploads")
	}
	meal := domain.MealEntry{TGUserID: other, EatenAt: time.Now(), Description: "Борщ", Source: domain.SourcePhoto,
		Items: []domain.MealItem{{Name: "Борщ", Grams: 300, Kcal: 210}}, ImageKeys: []string{"meals/42/tg.jpg"}}
	if _, err := s.InsertMeal(ctx, meal); err != nil {
		t.Fatal(err)
	}
	if _, _, err := s.InsertReceipt(ctx, domain.Receipt{TGUserID: other, PurchasedAt: time.Now(), Source: domain.ReceiptSourcePhoto,
		ImageKeys: []string{"meals/42/receipt.jpg"}, Items: []domain.ReceiptItem{{RawName: "BROT", Name: "Хлеб"}}}); err != nil {
		t.Fatal(err)
	}
	if !owned(other, "meals/42/tg.jpg") || !owned(other, "meals/42/receipt.jpg") || owned(user, "meals/42/tg.jpg") {
		t.Error("ownership through meals and receipts")
	}
}
