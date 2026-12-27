package postgres

import (
	"errors"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

func TestAppReceipts(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Moscow")
	other := seedAppUser(t, s, ctx, "Europe/Moscow")
	now := time.Now().Truncate(time.Second)

	// The watcher records what InsertReceipt did, also when it was called deep inside something else.
	wctx, inserts := WatchReceiptInserts(ctx)
	r := sampleReceipt(userID, now.Add(-time.Hour))
	r.ImageKeys = []string{"meals/1/a.jpg"}
	id, dup, err := s.InsertReceipt(wctx, r)
	if err != nil || dup {
		t.Fatal(err)
	}
	again, dup, err := s.InsertReceipt(wctx, r)
	if err != nil || !dup || again != id {
		t.Fatalf("re-send %d %v %v", again, dup, err)
	}
	if got := inserts(); len(got) != 2 || got[0] != (ReceiptInsert{ID: id}) || got[1] != (ReceiptInsert{ID: id, Duplicate: true}) {
		t.Errorf("watched %+v", got)
	}
	if _, _, err := s.InsertReceipt(ctx, sampleReceipt(userID, now.Add(-48*time.Hour))); err != nil { // unwatched
		t.Fatal(err)
	}
	if got := inserts(); len(got) != 2 {
		t.Errorf("an unwatched context must not be recorded: %+v", got)
	}

	got, err := s.GetReceipt(ctx, id, userID)
	if err != nil {
		t.Fatal(err)
	}
	if got.Store != r.Store || got.Total != r.Total || len(got.Items) != len(r.Items) || got.Items[0].LineNo != 1 ||
		len(got.ImageKeys) != 1 || got.Source != domain.ReceiptSourcePDF {
		t.Errorf("receipt %+v", got)
	}
	if _, err := s.GetReceipt(ctx, id, other); !errors.Is(err, ErrReceiptNotFound) {
		t.Errorf("foreign receipt: %v", err)
	}

	list, err := s.ReceiptsSince(ctx, userID, now.Add(-24*time.Hour), 10)
	if err != nil || len(list) != 1 || list[0].ID != id || len(list[0].Items) == 0 {
		t.Errorf("since a day ago %+v %v", list, err)
	}
	if list, _ := s.ReceiptsSince(ctx, userID, now.Add(-72*time.Hour), 10); len(list) != 2 || !list[0].PurchasedAt.After(list[1].PurchasedAt) {
		t.Errorf("newest first: %+v", list)
	}

	if ok, err := s.ReceiptsOwned(ctx, userID, []int64{id, id}); err != nil || !ok {
		t.Errorf("own %v %v", ok, err)
	}
	if ok, err := s.ReceiptsOwned(ctx, other, []int64{id}); err != nil || ok {
		t.Errorf("foreign %v %v", ok, err)
	}
	if err := s.SetReceiptSource(ctx, id, userID, domain.ReceiptSourceText); err != nil {
		t.Fatal(err)
	}
	if got, _ := s.GetReceipt(ctx, id, userID); got.Source != domain.ReceiptSourceText {
		t.Errorf("source %q", got.Source)
	}
	if err := s.SetReceiptSource(ctx, id, other, domain.ReceiptSourceText); !errors.Is(err, ErrReceiptNotFound) {
		t.Errorf("foreign source change: %v", err)
	}
}
