package postgres

import (
	"context"
	"errors"
	"os"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// Receipts are the one feature whose value lives entirely in a SQL query —
// "did the user buy bread, and which one" — so the queries are exercised
// against a real PostgreSQL. Set FOODBOT_TEST_DATABASE_URL to run it:
//
//	docker run -d --rm --name pg -e POSTGRES_PASSWORD=postgres \
//	    -e POSTGRES_DB=foodbot -p 55432:5432 postgres:16-alpine
//	FOODBOT_TEST_DATABASE_URL=postgres://postgres:postgres@localhost:55432/foodbot?sslmode=disable \
//	    go test ./internal/store/postgres/
func testStore(t *testing.T) (*Store, context.Context) {
	t.Helper()
	url := os.Getenv("FOODBOT_TEST_DATABASE_URL")
	if url == "" {
		t.Skip("FOODBOT_TEST_DATABASE_URL is not set")
	}
	ctx := context.Background()
	s, err := NewStore(ctx, url)
	if err != nil {
		t.Fatalf("NewStore: %v", err)
	}
	t.Cleanup(func() { _ = s.Close() })
	return s, ctx
}

func seedUser(t *testing.T, s *Store, ctx context.Context) int64 {
	t.Helper()
	id := time.Now().UnixNano() % 1_000_000_000
	if _, err := s.pool.Exec(ctx, `INSERT INTO users (tg_user_id, first_name) VALUES ($1,'test')
		ON CONFLICT (tg_user_id) DO NOTHING`, id); err != nil {
		t.Fatalf("seed user: %v", err)
	}
	t.Cleanup(func() {
		_, _ = s.pool.Exec(context.Background(), `DELETE FROM users WHERE tg_user_id = $1`, id)
	})
	return id
}

func sampleReceipt(userID int64, at time.Time) domain.Receipt {
	return domain.Receipt{
		TGUserID:    userID,
		PurchasedAt: at,
		Store:       "Пятёрочка",
		Total:       772.15,
		Currency:    "₽",
		Source:      domain.ReceiptSourcePDF,
		RawText:     "КАССОВЫЙ ЧЕК",
		Items: []domain.ReceiptItem{
			{RawName: "ХЛЕБ ЦЕЛЬНОЗЕРН.ХАР.400Г", Name: "Хлеб цельнозерновой", Category: "хлеб", Quantity: 1, Unit: "шт", PackG: 400, Price: 64.99},
			{RawName: "МОЛОКО ПРОСТОКВАШИНО 3,2% 930МЛ", Name: "Молоко Простоквашино 3,2%", Brand: "Простоквашино", Category: "молочное", Quantity: 2, Unit: "шт", PackG: 930, Price: 219.98},
			{RawName: "ПАКЕТ-МАЙКА", Name: "Пакет", Category: "непищевое", Quantity: 1, Unit: "шт", Price: 7.00, NotFood: true},
			// A line off a German till: the user shops abroad but writes in
			// Russian, so only the category can bridge the two.
			{RawName: "VOLLKORNTOAST", Name: "Тост цельнозерновой", Category: "хлеб", Quantity: 1, Unit: "шт", Price: 0.89},
		},
	}
}

// The whole point of the feature: a vague "хлеба" has to find the concrete
// loaf the user actually bought, including in an inflected form.
func TestReceiptsRoundTripAndSearch(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedUser(t, s, ctx)
	at := time.Now().Add(-26 * time.Hour).Truncate(time.Second)

	id, dup, err := s.InsertReceipt(ctx, sampleReceipt(userID, at))
	if err != nil {
		t.Fatalf("InsertReceipt: %v", err)
	}
	if dup || id == 0 {
		t.Fatalf("first insert: id=%d duplicate=%v", id, dup)
	}

	// Re-sending the same receipt must not double the purchase log.
	id2, dup2, err := s.InsertReceipt(ctx, sampleReceipt(userID, at.Add(30*time.Second)))
	if err != nil {
		t.Fatalf("InsertReceipt (resend): %v", err)
	}
	if !dup2 || id2 != id {
		t.Fatalf("resend: id=%d duplicate=%v, want id=%d duplicate=true", id2, dup2, id)
	}

	// "хлеб" in any form must find BOTH the Russian loaf and the German
	// toast — the latter only via its category.
	for _, q := range []string{"хлеб", "хлеба", "ХЛЕБ"} {
		rows, err := s.FindPurchases(ctx, userID, q, 30, 20)
		if err != nil {
			t.Fatalf("FindPurchases(%q): %v", q, err)
		}
		if len(rows) != 2 {
			t.Fatalf("FindPurchases(%q) = %+v, want the loaf and the toast", q, rows)
		}
		var loaf *PurchaseRow
		for i := range rows {
			if rows[i].PackG == 400 {
				loaf = &rows[i]
			}
			if rows[i].RawName == "VOLLKORNTOAST" && rows[i].Category != "хлеб" {
				t.Errorf("German line came back without its bridging category: %+v", rows[i])
			}
		}
		if loaf == nil {
			t.Fatalf("FindPurchases(%q) lost the 400 g loaf: %+v", q, rows)
		}
		if loaf.Store != "Пятёрочка" || loaf.ReceiptID != id {
			t.Errorf("FindPurchases(%q) lost receipt context: %+v", q, *loaf)
		}
	}

	if rows, err := s.FindPurchases(ctx, userID, "", 30, 20); err != nil || len(rows) != 4 {
		t.Fatalf("empty query should list everything: %d rows, err=%v", len(rows), err)
	}
	if rows, err := s.FindPurchases(ctx, userID, "ананас", 30, 20); err != nil || len(rows) != 0 {
		t.Fatalf("unknown product should find nothing: %d rows, err=%v", len(rows), err)
	}
	// The window is honoured: yesterday's receipt is outside "today only".
	if rows, err := s.FindPurchases(ctx, userID, "хлеб", 1, 20); err != nil || len(rows) != 0 {
		t.Fatalf("days window ignored: %d rows, err=%v", len(rows), err)
	}

	// Another user must never see these lines.
	other := seedUser(t, s, ctx)
	if rows, err := s.FindPurchases(ctx, other, "хлеб", 30, 20); err != nil || len(rows) != 0 {
		t.Fatalf("purchases leaked across users: %d rows, err=%v", len(rows), err)
	}

	list, err := s.RecentReceipts(ctx, userID, 30, 5)
	if err != nil {
		t.Fatalf("RecentReceipts: %v", err)
	}
	if len(list) != 1 || len(list[0].Items) != 4 || list[0].Total != 772.15 {
		t.Fatalf("RecentReceipts = %+v", list)
	}
	if !list[0].Items[2].NotFood {
		t.Error("the plastic bag should have come back flagged as not food")
	}

	// Deleting is how a bad parse is undone — lines must go with it.
	if _, _, err := s.DeleteReceipt(ctx, id, other); !errors.Is(err, ErrReceiptNotFound) {
		t.Fatalf("delete across users: want ErrReceiptNotFound, got %v", err)
	}
	store, n, err := s.DeleteReceipt(ctx, id, userID)
	if err != nil || store != "Пятёрочка" || n != 4 {
		t.Fatalf("DeleteReceipt = (%q, %d, %v)", store, n, err)
	}
	if rows, err := s.FindPurchases(ctx, userID, "хлеб", 30, 20); err != nil || len(rows) != 0 {
		t.Fatalf("receipt items outlived their receipt: %d rows, err=%v", len(rows), err)
	}
	if _, _, err := s.DeleteReceipt(ctx, id, userID); !errors.Is(err, ErrReceiptNotFound) {
		t.Fatalf("second delete: want ErrReceiptNotFound, got %v", err)
	}
}

// A correction is stored as the user's word: scoped to their receipt,
// answerable by reply, and reused for the same printed name next time —
// ahead of any lookup.
func TestReceiptCorrection(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedUser(t, s, ctx)
	id, _, err := s.InsertReceipt(ctx, sampleReceipt(userID, time.Now().Add(-time.Hour)))
	if err != nil {
		t.Fatal(err)
	}
	// An earlier lookup put a verified figure on the bread.
	if err := s.SaveItemNutrition(ctx, id, 1, domain.ReceiptItem{Kcal100g: 250, Protein100g: 8, EnrichSource: "openfoodfacts"}); err != nil {
		t.Fatal(err)
	}

	if err := s.RegisterReceiptMessage(ctx, 77, 1001, id, userID); err != nil {
		t.Fatal(err)
	}
	// The /receipts list is about several receipts at once.
	older, _, err := s.InsertReceipt(ctx, sampleReceipt(userID, time.Now().Add(-48*time.Hour)))
	if err != nil {
		t.Fatal(err)
	}
	if err := s.RegisterReceiptMessage(ctx, 77, 1001, older, userID); err != nil {
		t.Fatal(err)
	}
	if ids, owner, err := s.LookupReceiptsByBotMessage(ctx, 77, 1001); err != nil || len(ids) != 2 || ids[0] != id || ids[1] != older || owner != userID {
		t.Errorf("lookup = %v %d %v, want newest first [%d %d]", ids, owner, err, id, older)
	}
	if _, _, err := s.LookupReceiptsByBotMessage(ctx, 77, 9999); !errors.Is(err, ErrReceiptNotFound) {
		t.Errorf("unknown message: %v", err)
	}

	fix := domain.ReceiptItem{Name: "Хлеб ржаной", Kcal100g: 210, Protein100g: 6.5, Fat100g: 1.2, Carbs100g: 41}
	if err := s.FixReceiptItem(ctx, id, userID+1, 1, fix); !errors.Is(err, ErrReceiptNotFound) {
		t.Errorf("someone else's line was fixed: %v", err)
	}
	if err := s.FixReceiptItem(ctx, id, userID, 1, fix); err != nil {
		t.Fatal(err)
	}
	items, _ := s.ReceiptItemsFor(ctx, id, userID)
	if it := items[0]; it.Name != "Хлеб ржаной" || it.Kcal100g != 210 || it.EnrichSource != domain.SourceUser || !it.Verified() {
		t.Errorf("fixed line: %+v", it)
	}

	known, ok, err := s.KnownNutrition(ctx, userID, items[0].RawName)
	if err != nil || !ok || known.EnrichSource != domain.SourceUser || known.Name != "Хлеб ржаной" {
		t.Errorf("next receipt should take the correction: %+v %v %v", known, ok, err)
	}
}
