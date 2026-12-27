package postgres

import (
	"context"
	"errors"
	"net/url"
	"os"
	"slices"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// draftStore is a store on a database of the draft tests' own: DraftClaim takes the next draft of
// ANY user, so drafts other packages' tests leave in the shared database must not be in reach.
func draftStore(t *testing.T) (*Store, context.Context) {
	t.Helper()
	base := os.Getenv("FOODBOT_TEST_DATABASE_URL")
	if base == "" {
		t.Skip("FOODBOT_TEST_DATABASE_URL is not set")
	}
	ctx := context.Background()
	conn, err := pgx.Connect(ctx, base)
	if err != nil {
		t.Fatalf("connect: %v", err)
	}
	if _, err := conn.Exec(ctx, "CREATE DATABASE foodbot_drafts_test"); err != nil {
		var pe *pgconn.PgError
		if !errors.As(err, &pe) || (pe.Code != "42P04" && pe.Code != "23505") {
			t.Fatalf("create database: %v", err)
		}
	}
	_ = conn.Close(ctx)
	u, err := url.Parse(base)
	if err != nil {
		t.Fatal(err)
	}
	u.Path = "/foodbot_drafts_test"
	s, err := NewStore(ctx, u.String())
	if err != nil {
		t.Fatalf("NewStore: %v", err)
	}
	t.Cleanup(func() { _ = s.Close() })
	return s, ctx
}

var draftUserSeq atomic.Int64

func init() { draftUserSeq.Store(time.Now().UnixNano() % 1_000_000) }

func draftUser(t *testing.T, s *Store, ctx context.Context) int64 {
	t.Helper()
	id := -(5_000_000_000 + draftUserSeq.Add(1))
	if _, err := s.pool.Exec(ctx, `INSERT INTO users (tg_user_id, first_name, access) VALUES ($1, 'drafts', 'approved')`, id); err != nil {
		t.Fatalf("seed user: %v", err)
	}
	t.Cleanup(func() {
		ctx := context.Background()
		_, _ = s.pool.Exec(ctx, `DELETE FROM water_entries WHERE tg_user_id = $1`, id)
		_, _ = s.pool.Exec(ctx, `DELETE FROM receipt_items WHERE tg_user_id = $1`, id)
		_, _ = s.pool.Exec(ctx, `DELETE FROM users WHERE tg_user_id = $1`, id)
	})
	return id
}

func newTextDraft(user int64, text string) NewDraft {
	return NewDraft{UserID: user, Origin: "text", Caption: text, StatusLine: "В очереди…",
		Inputs: []DraftInput{{Kind: "text", Text: text, At: time.Now()}}}
}

func TestDraftRoundTripAndIdempotency(t *testing.T) {
	s, ctx := draftStore(t)
	user := draftUser(t, s, ctx)
	taken := time.Date(2026, 12, 26, 13, 5, 0, 0, time.UTC)
	nd := NewDraft{
		UserID: user, ClientGroupID: "grp", Origin: "auto", Hint: "food",
		Inputs:       []DraftInput{{Kind: "photos", Text: "обед", ImageKeys: []string{"k1", "k2"}, At: taken}},
		ImageKeys:    []string{"k1", "k2"},
		PhotoTimes:   []time.Time{taken, {}},
		CapturedFrom: taken, CapturedTo: taken, Timezone: "Europe/Moscow", Caption: "обед",
		Thread: []DraftTurn{{Role: "user", Text: "обед", At: taken}},
	}
	d, existing, err := s.DraftInsert(ctx, nd)
	if err != nil || existing {
		t.Fatalf("insert: %v existing=%v", err, existing)
	}
	if d.Status != DraftQueued || d.Version != 1 || d.ClientGroupID != "grp" || !d.CapturedFrom.Equal(taken) ||
		len(d.PhotoTimes) != 2 || !d.PhotoTimes[0].Equal(taken) || !d.PhotoTimes[1].IsZero() || d.Entry != nil || d.Question != nil {
		t.Fatalf("inserted: %+v", d)
	}
	again, existing, err := s.DraftInsert(ctx, nd)
	if err != nil || !existing || again.ID != d.ID {
		t.Fatalf("repeated group id: %v existing=%v id=%d", err, existing, again.ID)
	}
	if got, err := s.DraftByClientGroup(ctx, user, "grp"); err != nil || got.ID != d.ID {
		t.Fatalf("by group: %v", err)
	}
	if _, err := s.DraftGet(ctx, user+1, d.ID); !errors.Is(err, ErrDraftNotFound) {
		t.Fatalf("someone else's draft: %v", err)
	}
	if _, _, err := s.DraftInsert(ctx, newTextDraft(-999_999_999_999, "x")); !errors.Is(err, ErrUserNotFound) {
		t.Fatalf("insert for a missing user: %v", err)
	}

	// A mutation writes every column back, bumps the version once.
	eaten := taken.Add(-5 * time.Minute)
	out, written, err := s.DraftMutate(ctx, user, d.ID, func(_ *DraftTx, d *Draft) error {
		d.Status = DraftReady
		d.Entry = &domain.MealEntry{TGUserID: user, EatenAt: eaten, Description: "Борщ", Confidence: domain.ConfidenceHigh, WaterML: 200,
			Items: []domain.MealItem{{Name: "Борщ", Grams: 300, Kcal: 210, FiberG: 3}}, ImageKeys: []string{"k1", "k2"}}
		d.Question = &DraftQuestion{Text: "Со сметаной?", Options: []string{"Да", "Нет"}}
		d.Refinements = []string{"Порция больше"}
		d.Confident, d.ReadyAt, d.VisionNotes = true, time.Now(), "Фото 0: борщ"
		d.Inputs[0].Done, d.Inputs[0].Described = true, true
		return nil
	})
	if err != nil || !written || out.Version != 2 {
		t.Fatalf("mutate: %v written=%v v%d", err, written, out.Version)
	}
	got, _ := s.DraftGet(ctx, user, d.ID)
	if got.Entry == nil || !got.Entry.EatenAt.Equal(eaten) || got.Entry.WaterML != 200 || got.Entry.Items[0].FiberG != 3 ||
		got.Question == nil || got.Question.Options[1] != "Нет" || !got.Inputs[0].Done || !got.Inputs[0].Described ||
		got.VisionNotes != "Фото 0: борщ" || got.ReadyAt.IsZero() || !slices.Equal(got.Refinements, []string{"Порция больше"}) {
		t.Fatalf("read back: %+v", got)
	}
	// A question taken away is SQL NULL, not JSON null (auto-confirm filters on it).
	if _, _, err := s.DraftMutate(ctx, user, d.ID, func(_ *DraftTx, d *Draft) error { d.Question = nil; return nil }); err != nil {
		t.Fatal(err)
	}
	var isNull bool
	_ = s.pool.QueryRow(ctx, `SELECT question IS NULL FROM meal_drafts WHERE id = $1`, d.ID).Scan(&isNull)
	if !isNull {
		t.Error("a cleared question must be SQL NULL")
	}
	// Unchanged: no write, no version bump.
	same, written, err := s.DraftMutate(ctx, user, d.ID, func(*DraftTx, *Draft) error { return ErrDraftUnchanged })
	if err != nil || written || same.Version != 3 {
		t.Fatalf("unchanged: %v written=%v v%d", err, written, same.Version)
	}
}

func TestDraftDailyLimit(t *testing.T) {
	s, ctx := draftStore(t)
	user := draftUser(t, s, ctx)
	auto := func() NewDraft {
		nd := newTextDraft(user, "x")
		nd.Origin, nd.DailyLimit = "auto", 2
		return nd
	}
	for i := 0; i < 2; i++ {
		if _, _, err := s.DraftInsert(ctx, auto()); err != nil {
			t.Fatal(err)
		}
	}
	if _, _, err := s.DraftInsert(ctx, auto()); !errors.Is(err, ErrDraftLimit) {
		t.Fatalf("third: %v", err)
	}
	// Other origins do not count, and yesterday's do not either.
	if _, _, err := s.DraftInsert(ctx, newTextDraft(user, "y")); err != nil {
		t.Fatal(err)
	}
	if _, err := s.pool.Exec(ctx, `UPDATE meal_drafts SET created_at = NOW() - INTERVAL '25 hours' WHERE tg_user_id = $1 AND origin = 'auto'`, user); err != nil {
		t.Fatal(err)
	}
	if _, _, err := s.DraftInsert(ctx, auto()); err != nil {
		t.Fatalf("after a day: %v", err)
	}
}

// Concurrent workers never take the same draft, never two drafts of one person, and a person's drafts
// come in order.
func TestDraftClaimConcurrency(t *testing.T) {
	s, ctx := draftStore(t)
	users := []int64{draftUser(t, s, ctx), draftUser(t, s, ctx), draftUser(t, s, ctx)}
	want := map[int64][]int64{}
	for i := 0; i < 4; i++ {
		for _, u := range users {
			d, _, err := s.DraftInsert(ctx, newTextDraft(u, "x"))
			if err != nil {
				t.Fatal(err)
			}
			want[u] = append(want[u], d.ID)
		}
	}
	var mu sync.Mutex
	got := map[int64][]int64{}
	for round := 0; round < 4; round++ {
		var wg sync.WaitGroup
		claimed := make(chan Draft, 8)
		for w := 0; w < 6; w++ {
			wg.Add(1)
			go func() {
				defer wg.Done()
				d, ok, err := s.DraftClaim(ctx, "w", "")
				if err != nil {
					t.Errorf("claim: %v", err)
					return
				}
				if ok {
					claimed <- d
				}
			}()
		}
		wg.Wait()
		close(claimed)
		perUser := map[int64]int{}
		for d := range claimed {
			if !slices.Contains(users, d.UserID) {
				continue // not one of ours
			}
			perUser[d.UserID]++
			mu.Lock()
			got[d.UserID] = append(got[d.UserID], d.ID)
			mu.Unlock()
			if d.Status != DraftProcessing || d.Attempts != 1 || d.Worker != "w" || d.Version != 2 {
				t.Errorf("claimed row: %+v", d)
			}
		}
		for u, n := range perUser {
			if n > 1 {
				t.Fatalf("round %d: %d drafts of user %d claimed at once", round, n, u)
			}
		}
		// Finish this round's drafts so the next ones become claimable.
		if _, err := s.pool.Exec(ctx, `UPDATE meal_drafts SET status = 'ready' WHERE status = 'processing' AND tg_user_id = ANY($1)`, users); err != nil {
			t.Fatal(err)
		}
	}
	for _, u := range users {
		if !slices.Equal(got[u], want[u]) {
			t.Errorf("user %d: claimed %v, want in order %v", u, got[u], want[u])
		}
	}
}

func TestDraftStaleAndAutoConfirmQueries(t *testing.T) {
	s, ctx := draftStore(t)
	user := draftUser(t, s, ctx)
	a, _, _ := s.DraftInsert(ctx, newTextDraft(user, "a"))
	b, _, _ := s.DraftInsert(ctx, newTextDraft(user, "b"))
	if _, err := s.pool.Exec(ctx, `UPDATE meal_drafts SET status = 'processing', worker = 'gone', claimed_at = NOW() - INTERVAL '20 minutes',
		attempts = CASE WHEN id = $1 THEN 1 ELSE 3 END WHERE id = ANY($2)`, a.ID, []int64{a.ID, b.ID}); err != nil {
		t.Fatal(err)
	}
	refs, err := s.DraftRequeueStale(ctx, 15*time.Minute, 3, "сдался", "повторяю")
	if err != nil {
		t.Fatal(err)
	}
	status := map[int64]string{}
	for _, r := range refs {
		status[r.ID] = r.Status
	}
	if status[a.ID] != DraftQueued || status[b.ID] != DraftFailed {
		t.Fatalf("stale: %+v", refs)
	}
	ga, _ := s.DraftGet(ctx, user, a.ID)
	gb, _ := s.DraftGet(ctx, user, b.ID)
	if ga.Worker != "" || !ga.ClaimedAt.IsZero() || ga.StatusLine != "повторяю" || gb.Error != "сдался" {
		t.Errorf("rows: %+v / %+v", ga, gb)
	}

	// Auto-confirm: only confident ready drafts without a question, past the user's hours.
	if _, err := s.pool.Exec(ctx, `UPDATE users SET auto_confirm_hours = 1, ai_consent_at = NOW() WHERE tg_user_id = $1`, user); err != nil {
		t.Fatal(err)
	}
	c, _, _ := s.DraftInsert(ctx, newTextDraft(user, "c"))
	// An edit whose meal was deleted: edit_meal_id turned NULL, it is still an edit.
	nd := newTextDraft(user, "правка")
	nd.Origin = "edit"
	ed, _, _ := s.DraftInsert(ctx, nd)
	for _, id := range []int64{a.ID, c.ID, ed.ID} {
		if _, _, err := s.DraftMutate(ctx, user, id, func(_ *DraftTx, d *Draft) error {
			d.Status, d.Confident, d.ReadyAt = DraftReady, true, time.Now().Add(-2*time.Hour)
			d.Entry = &domain.MealEntry{Description: d.Caption, EatenAt: time.Now()}
			if d.ID == c.ID {
				d.Question = &DraftQuestion{Text: "?"}
			}
			return nil
		}); err != nil {
			t.Fatal(err)
		}
	}
	cands, err := s.DraftAutoConfirmCandidates(ctx, 10)
	if err != nil {
		t.Fatal(err)
	}
	var ids []int64
	for _, r := range cands {
		if r.UserID == user {
			ids = append(ids, r.ID)
		}
	}
	if !slices.Equal(ids, []int64{a.ID}) {
		t.Fatalf("candidates %v, want only %d", ids, a.ID)
	}

	// Security regression: the server confirmed drafts of a blocked owner on its own. A block, a return
	// to pending or a withdrawn consent takes the owner's drafts out of the automatic mode.
	for _, change := range []string{
		`UPDATE users SET access = 'blocked' WHERE tg_user_id = $1`,
		`UPDATE users SET access = 'pending' WHERE tg_user_id = $1`,
		`UPDATE users SET access = 'approved', ai_consent_at = NULL WHERE tg_user_id = $1`,
	} {
		if _, err := s.pool.Exec(ctx, change, user); err != nil {
			t.Fatal(err)
		}
		cands, err := s.DraftAutoConfirmCandidates(ctx, 100)
		if err != nil {
			t.Fatal(err)
		}
		for _, r := range cands {
			if r.UserID == user {
				t.Fatalf("after %q the draft %d is still a candidate", change, r.ID)
			}
		}
	}
}

// Everything a confirmation writes commits with the draft or not at all.
func TestDraftTxIsAtomic(t *testing.T) {
	s, ctx := draftStore(t)
	user := draftUser(t, s, ctx)
	d, _, _ := s.DraftInsert(ctx, newTextDraft(user, "суп"))
	receiptID, _, err := s.InsertReceipt(ctx, domain.Receipt{TGUserID: user, PurchasedAt: time.Now(), Total: 5, Source: domain.ReceiptSourceText,
		Items: []domain.ReceiptItem{{RawName: "SUPPE", Name: "Суп"}}})
	if err != nil {
		t.Fatal(err)
	}
	meal := domain.MealEntry{TGUserID: user, EatenAt: time.Now(), Description: "Суп", Source: domain.SourceText,
		Items: []domain.MealItem{{Name: "Суп", Grams: 300, Kcal: 120}}}
	meal.SumTotals()

	boom := errors.New("boom")
	_, _, err = s.DraftMutate(ctx, user, d.ID, func(tx *DraftTx, d *Draft) error {
		id, err := tx.InsertMeal(meal)
		if err != nil {
			return err
		}
		if _, err := tx.AddWaterAt(user, 240, meal.EatenAt, id); err != nil {
			return err
		}
		if _, err := tx.DeleteReceipt(receiptID, user); err != nil {
			return err
		}
		return boom
	})
	if !errors.Is(err, boom) {
		t.Fatalf("mutate: %v", err)
	}
	var meals, water, receipts int
	_ = s.pool.QueryRow(ctx, `SELECT COUNT(*) FROM meal_entries WHERE tg_user_id = $1`, user).Scan(&meals)
	_ = s.pool.QueryRow(ctx, `SELECT COUNT(*) FROM water_entries WHERE tg_user_id = $1`, user).Scan(&water)
	_ = s.pool.QueryRow(ctx, `SELECT COUNT(*) FROM receipts WHERE tg_user_id = $1`, user).Scan(&receipts)
	if meals != 0 || water != 0 || receipts != 1 {
		t.Fatalf("a failed transaction left meals=%d water=%d receipts=%d", meals, water, receipts)
	}

	out, _, err := s.DraftMutate(ctx, user, d.ID, func(tx *DraftTx, d *Draft) error {
		id, err := tx.InsertMeal(meal)
		if err != nil {
			return err
		}
		if _, err := tx.AddWaterAt(user, 240, meal.EatenAt, id); err != nil {
			return err
		}
		if err := tx.AppendThreadTurn(id, "user", "(подтверждено в приложении)", nil); err != nil {
			return err
		}
		meal.ID = id
		meal.Description = "Суп-пюре"
		if err := tx.UpdateMeal(meal); err != nil {
			return err
		}
		if err := tx.UpdateMeal(domain.MealEntry{ID: id + 999, TGUserID: user}); !errors.Is(err, ErrMealNotFound) {
			return errors.New("an update of a missing meal must be ErrMealNotFound")
		}
		if err := tx.UpdateMeal(domain.MealEntry{ID: id + 999, TGUserID: user, ChangeSeq: 5}); !errors.Is(err, ErrMealNotFound) {
			return errors.New("a versioned update of a missing meal must be ErrMealNotFound")
		}
		d.Status, d.MealIDs = DraftConfirmed, []int64{id}
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
	ms, err := s.DraftMeals(ctx, user, out.MealIDs)
	if err != nil || len(ms) != 1 || ms[out.MealIDs[0]].Description != "Суп-пюре" || ms[out.MealIDs[0]].WaterML != 240 || ms[out.MealIDs[0]].ChangeSeq == 0 {
		t.Fatalf("committed meal: %+v %v", ms, err)
	}
	rs, err := s.DraftReceipts(ctx, user, []int64{receiptID})
	if err != nil || len(rs) != 1 || len(rs[receiptID].Items) != 1 || rs[receiptID].Items[0].Name != "Суп" {
		t.Fatalf("receipts: %+v %v", rs, err)
	}
	if rs, _ := s.DraftReceipts(ctx, user+1, []int64{receiptID}); len(rs) != 0 {
		t.Error("someone else's receipt was returned")
	}
}

func TestDraftListAndOpenCount(t *testing.T) {
	s, ctx := draftStore(t)
	user := draftUser(t, s, ctx)
	old := time.Now().Add(-48 * time.Hour)
	nd := newTextDraft(user, "старый")
	nd.CapturedFrom = old
	first, _, _ := s.DraftInsert(ctx, nd)
	second, _, _ := s.DraftInsert(ctx, newTextDraft(user, "новый"))
	gone, _, _ := s.DraftInsert(ctx, newTextDraft(user, "отклонён"))
	for id, st := range map[int64]string{first.ID: DraftReady, second.ID: DraftFailed, gone.ID: DraftRejected} {
		st := st
		if _, _, err := s.DraftMutate(ctx, user, id, func(_ *DraftTx, d *Draft) error { d.Status = st; return nil }); err != nil {
			t.Fatal(err)
		}
	}
	open, err := s.DraftList(ctx, user, false, 10)
	if err != nil || len(open) != 2 || open[0].ID != second.ID || open[1].ID != first.ID {
		t.Fatalf("open list (newest capture first): %v %d", err, len(open))
	}
	all, _ := s.DraftList(ctx, user, true, 10)
	if len(all) != 3 {
		t.Errorf("all: %d", len(all))
	}
	if n, err := s.DraftOpenCount(ctx, user); err != nil || n != 2 {
		t.Errorf("open count: %d %v", n, err)
	}
}

// An edit is saved only over the version of the meal it was prepared from.
func TestDraftTxUpdateMealChecksTheVersion(t *testing.T) {
	s, ctx := draftStore(t)
	user := draftUser(t, s, ctx)
	d, _, err := s.DraftInsert(ctx, newTextDraft(user, "правка"))
	if err != nil {
		t.Fatal(err)
	}
	meal := domain.MealEntry{TGUserID: user, EatenAt: time.Now(), Description: "Сельдь", Source: domain.SourceText,
		Items: []domain.MealItem{{Name: "Сельдь", Grams: 190, Kcal: 456}}}
	meal.SumTotals()
	id, err := s.InsertMeal(ctx, meal)
	if err != nil {
		t.Fatal(err)
	}
	before, err := s.DraftMeals(ctx, user, []int64{id})
	if err != nil || before[id].ChangeSeq == 0 {
		t.Fatalf("meal version: %+v %v", before, err)
	}
	// Written meanwhile (the bot, the diary screen).
	other := before[id]
	other.Description = "Сельдь под шубой"
	if err := s.UpdateMeal(ctx, other); err != nil {
		t.Fatal(err)
	}
	edit := before[id] // prepared from the old version
	edit.Description = "Индейка"
	_, written, err := s.DraftMutate(ctx, user, d.ID, func(tx *DraftTx, _ *Draft) error { return tx.UpdateMeal(edit) })
	if !errors.Is(err, ErrMealChanged) || written {
		t.Fatalf("an edit over a changed meal: written=%v %v", written, err)
	}
	if got, _ := s.GetMeal(ctx, id, user); got.Description != "Сельдь под шубой" {
		t.Fatalf("the change made meanwhile was undone: %q", got.Description)
	}
	// Prepared from the current version, it goes through.
	now, err := s.DraftMeals(ctx, user, []int64{id})
	if err != nil {
		t.Fatal(err)
	}
	edit.ChangeSeq = now[id].ChangeSeq
	if _, _, err := s.DraftMutate(ctx, user, d.ID, func(tx *DraftTx, _ *Draft) error { return tx.UpdateMeal(edit) }); err != nil {
		t.Fatalf("an edit of the current version: %v", err)
	}
	if got, _ := s.GetMeal(ctx, id, user); got.Description != "Индейка" {
		t.Fatalf("edit not saved: %q", got.Description)
	}
}

func TestDraftOwnerAndClosedSince(t *testing.T) {
	s, ctx := draftStore(t)
	user := draftUser(t, s, ctx)
	o, err := s.DraftOwnerOf(ctx, user)
	if err != nil || o.Access != domain.AccessApproved || o.Consent || o.Timezone == "" {
		t.Fatalf("owner without consent: %+v %v", o, err)
	}
	if err := s.SetConsent(ctx, user, true, time.Now(), "test-ai"); err != nil {
		t.Fatal(err)
	}
	if o, err := s.DraftOwnerOf(ctx, user); err != nil || !o.Consent {
		t.Fatalf("owner with consent: %+v %v", o, err)
	}
	if _, err := s.DraftOwnerOf(ctx, user+1_000_000_000_000); !errors.Is(err, ErrUserNotFound) {
		t.Fatalf("unknown owner: %v", err)
	}

	since := time.Now().Add(-time.Minute)
	a, _, _ := s.DraftInsert(ctx, newTextDraft(user, "подтверждён"))
	b, _, _ := s.DraftInsert(ctx, newTextDraft(user, "отклонён"))
	open, _, _ := s.DraftInsert(ctx, newTextDraft(user, "в очереди"))
	for id, st := range map[int64]string{a.ID: DraftConfirmed, b.ID: DraftRejected} {
		st := st
		if _, _, err := s.DraftMutate(ctx, user, id, func(_ *DraftTx, d *Draft) error { d.Status = st; return nil }); err != nil {
			t.Fatal(err)
		}
	}
	closed, err := s.DraftListClosedSince(ctx, user, since, 10)
	if err != nil {
		t.Fatal(err)
	}
	var ids []int64
	for _, d := range closed {
		ids = append(ids, d.ID)
	}
	slices.Sort(ids)
	if !slices.Equal(ids, []int64{a.ID, b.ID}) || slices.Contains(ids, open.ID) {
		t.Fatalf("closed since: %v, want %d and %d", ids, a.ID, b.ID)
	}
	if later, err := s.DraftListClosedSince(ctx, user, time.Now().Add(time.Hour), 10); err != nil || len(later) != 0 {
		t.Fatalf("closed since a later time: %d %v", len(later), err)
	}
}

// Security regression (medium): DraftClaim sorted a person's whole queue again for every queued row
// (10 000 queued drafts: 14-24 s per claim, both workers stuck, everyone else's drafts waiting). Each
// person's next draft is now found once per claim.
func TestDraftClaimScalesWithTheQueue(t *testing.T) {
	s, ctx := draftStore(t)
	flood, other := draftUser(t, s, ctx), draftUser(t, s, ctx)
	t.Cleanup(func() {
		_, _ = s.pool.Exec(context.Background(), `DELETE FROM meal_drafts WHERE tg_user_id = ANY($1)`, []int64{flood, other})
	})
	if _, err := s.pool.Exec(ctx, `
		INSERT INTO meal_drafts (tg_user_id, origin, status, inputs)
		SELECT $1, CASE WHEN g % 2 = 0 THEN 'auto' ELSE 'text' END, 'queued', '[{"kind":"text","text":"x"}]'::jsonb
		FROM generate_series(1, 5000) g`, flood); err != nil {
		t.Fatal(err)
	}
	mine, _, err := s.DraftInsert(ctx, newTextDraft(other, "суп"))
	if err != nil {
		t.Fatal(err)
	}
	seen := map[int64]bool{}
	start := time.Now()
	for range 4 {
		d, ok, err := s.DraftClaim(ctx, "w", "")
		if err != nil || !ok {
			t.Fatalf("claim: %v %v", ok, err)
		}
		if d.UserID == flood || d.UserID == other {
			seen[d.UserID] = true
		}
		if seen[flood] && seen[other] {
			break
		}
	}
	if took := time.Since(start); took > 2*time.Second {
		t.Fatalf("claims over a queue of 5000 took %v", took)
	}
	if !seen[other] {
		t.Fatalf("the other person's draft %d waited behind the flood", mine.ID)
	}
}

// A person's queue and day are bounded for every origin, not only the app's own finds.
func TestDraftInsertQueueAndDayLimits(t *testing.T) {
	s, ctx := draftStore(t)
	user := draftUser(t, s, ctx)
	nd := newTextDraft(user, "x")
	nd.QueueLimit, nd.AllDailyLimit = 2, 3
	for i := range 2 {
		if _, _, err := s.DraftInsert(ctx, nd); err != nil {
			t.Fatalf("draft %d: %v", i+1, err)
		}
	}
	if _, _, err := s.DraftInsert(ctx, nd); !errors.Is(err, ErrDraftQueueFull) {
		t.Fatalf("a third queued draft: %v", err)
	}
	if _, err := s.pool.Exec(ctx, `UPDATE meal_drafts SET status = 'ready' WHERE tg_user_id = $1`, user); err != nil {
		t.Fatal(err)
	}
	if _, _, err := s.DraftInsert(ctx, nd); err != nil {
		t.Fatalf("the queue is free again: %v", err)
	}
	if _, err := s.pool.Exec(ctx, `UPDATE meal_drafts SET status = 'ready' WHERE tg_user_id = $1`, user); err != nil {
		t.Fatal(err)
	}
	if _, _, err := s.DraftInsert(ctx, nd); !errors.Is(err, ErrDraftDayLimit) {
		t.Fatalf("a fourth draft of the day: %v", err)
	}
}
