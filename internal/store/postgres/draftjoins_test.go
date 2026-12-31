package postgres

import (
	"errors"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// The ADR-0004 columns round-trip, the undo snapshot goes NULL when cleared, a group that joined another
// draft finds it, and a draft made inside a mutation is there with it or not at all.
func TestDraftPatchColumnsAndGroupAliases(t *testing.T) {
	s, ctx := draftStore(t)
	user := draftUser(t, s, ctx)
	d, _, err := s.DraftInsert(ctx, NewDraft{UserID: user, ClientGroupID: "own", Origin: "camera", StatusLine: "q",
		Inputs: []DraftInput{{Kind: "photos", ImageKeys: []string{"a"}, At: time.Now()}}, ImageKeys: []string{"a"},
		Joins: []DraftJoin{{ClientGroupID: "j0", Keys: []string{"a"}, Origin: "camera", At: time.Now()}}})
	if err != nil || len(d.Joins) != 1 || d.Joins[0].ClientGroupID != "j0" {
		t.Fatalf("insert with joins: %v %+v", err, d.Joins)
	}
	scale := domain.Patch{ID: "r0", Label: "Больше", Ops: []domain.PatchOp{{Op: domain.OpScale, Factor: 1.5}}}
	at := time.Date(2026, 12, 20, 12, 0, 0, 0, time.UTC)
	out, _, err := s.DraftMutate(ctx, user, d.ID, func(tx *DraftTx, d *Draft) error {
		d.Status = DraftReady
		d.Entry = &domain.MealEntry{Description: "x", Items: []domain.MealItem{{Name: "a", Grams: 10, Kcal: 10, Key: "i1"}}}
		d.Refinements = []string{"Больше", "Иначе"}
		d.RefinementPatches = []domain.Patch{scale, {Label: "Иначе"}}
		d.Question = &DraftQuestion{Text: "?", Options: []string{"a", "b"}, OptionPatches: []domain.Patch{{ID: "q0"}, {ID: "q1", Ops: []domain.PatchOp{{Op: domain.OpEatenAt, EatenAt: at}}}}}
		d.Undo = &DraftUndo{Status: DraftReady, ThreadLen: 1, ToVersion: d.Version + 1, ReadyAt: at}
		d.LastOpID = "op"
		d.Joins = append(d.Joins, DraftJoin{ClientGroupID: "j1", Keys: []string{"b"}, Origin: "share", Caption: "чай", At: at})
		return tx.SetGroupAlias(user, "j1", d.ID)
	})
	if err != nil {
		t.Fatal(err)
	}
	got, _ := s.DraftGet(ctx, user, d.ID)
	if len(got.RefinementPatches) != 2 || got.RefinementPatches[0].Ops[0].Factor != 1.5 || got.RefinementPatches[1].Usable() ||
		got.Question.OptionPatches[1].Ops[0].EatenAt != at || got.Undo == nil || !got.Undo.ReadyAt.Equal(at) || !got.CanUndo() ||
		got.LastOpID != "op" || len(got.Joins) != 2 || got.Joins[1].Caption != "чай" || got.Entry.Items[0].Key != "i1" || got.Version != out.Version {
		t.Fatalf("read back: %+v", got)
	}
	for _, cgid := range []string{"own", "j1"} {
		if byGroup, err := s.DraftByClientGroup(ctx, user, cgid); err != nil || byGroup.ID != d.ID {
			t.Fatalf("by group %s: %v", cgid, err)
		}
	}
	if _, err := s.DraftByClientGroup(ctx, user+1, "j1"); !errors.Is(err, ErrDraftNotFound) {
		t.Fatalf("someone else's alias: %v", err)
	}
	// The same group id as a new draft's is the joined draft, not a second one.
	if again, existing, err := s.DraftInsert(ctx, NewDraft{UserID: user, ClientGroupID: "j1", Origin: "camera"}); err != nil || !existing || again.ID != d.ID {
		t.Fatalf("insert over an alias: %v existing=%v", err, existing)
	}

	// A draft made in a mutation that then fails is not there; the alias moves with a successful one.
	boom := errors.New("boom")
	_, _, err = s.DraftMutate(ctx, user, d.ID, func(tx *DraftTx, d *Draft) error {
		if _, _, err := tx.InsertDraft(NewDraft{UserID: user, ClientGroupID: "split", Origin: "share", StatusLine: "q"}); err != nil {
			return err
		}
		return boom
	})
	if !errors.Is(err, boom) {
		t.Fatal(err)
	}
	if _, err := s.DraftByClientGroup(ctx, user, "split"); !errors.Is(err, ErrDraftNotFound) {
		t.Fatalf("a rolled back draft: %v", err)
	}
	var split Draft
	if _, _, err := s.DraftMutate(ctx, user, d.ID, func(tx *DraftTx, d *Draft) error {
		nd, existing, err := tx.InsertDraft(NewDraft{UserID: user, ClientGroupID: "split", Origin: "share", StatusLine: "q"})
		if err != nil || existing {
			return errors.Join(err, errors.New("existing"))
		}
		split = nd
		d.Undo = nil
		return tx.SetGroupAlias(user, "j1", nd.ID)
	}); err != nil {
		t.Fatal(err)
	}
	if byGroup, err := s.DraftByClientGroup(ctx, user, "j1"); err != nil || byGroup.ID != split.ID {
		t.Fatalf("alias moved: %v", err)
	}
	var undoNull bool
	_ = s.pool.QueryRow(ctx, `SELECT undo IS NULL FROM meal_drafts WHERE id = $1`, d.ID).Scan(&undoNull)
	if !undoNull {
		t.Error("a cleared undo must be SQL NULL")
	}

	// Candidates: open drafts that are not receipts, of this user only.
	cands, err := s.DraftJoinCandidates(ctx, user, time.Now().Add(-time.Hour))
	if err != nil || len(cands) != 2 {
		t.Fatalf("candidates: %v %d", err, len(cands))
	}
}

func TestSearchHistoryFoodsAndMealsNear(t *testing.T) {
	s, ctx := draftStore(t)
	user := draftUser(t, s, ctx)
	now := time.Now().Truncate(time.Second)
	meals := []domain.MealEntry{
		{EatenAt: now.Add(-48 * time.Hour), Items: []domain.MealItem{{Name: "Творог 5%", Grams: 200, Kcal: 242, ProteinG: 34}, {Name: "Хлеб ржаной", Grams: 40, Kcal: 80}}},
		{EatenAt: now.Add(-24 * time.Hour), Items: []domain.MealItem{{Name: "творог 5% ", Grams: 150, Kcal: 180, ProteinG: 25.5}}},
		{EatenAt: now.Add(-2 * time.Hour), Items: []domain.MealItem{{Name: "Соус", Grams: 0, Kcal: 40}, {Name: "100%_сок", Grams: 200, Kcal: 90}}},
		{EatenAt: now.Add(-200 * 24 * time.Hour), Items: []domain.MealItem{{Name: "Творог старый", Grams: 100, Kcal: 100}}},
	}
	var ids []int64
	for _, m := range meals {
		m.TGUserID, m.Description, m.Source, m.Confidence = user, "x", domain.SourceText, domain.ConfidenceMedium
		m.SumTotals()
		id, err := s.InsertMeal(ctx, m)
		if err != nil {
			t.Fatal(err)
		}
		ids = append(ids, id)
	}
	got, err := s.SearchHistoryFoods(ctx, user, "ТВОРОГ", 180, 10)
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 1 || got[0].Name != "творог 5%" || got[0].Uses != 2 || got[0].LastGrams != 150 || got[0].Kcal100 != 120 || got[0].Protein100 != 17 {
		t.Fatalf("творог: %+v", got)
	}
	if got, _ := s.SearchHistoryFoods(ctx, user, "5% творог", 180, 10); len(got) != 1 {
		t.Errorf("words in any order: %+v", got)
	}
	if got, _ := s.SearchHistoryFoods(ctx, user, "_", 180, 10); len(got) != 1 || got[0].Name != "100%_сок" {
		t.Errorf("_ is a plain character: %+v", got)
	}
	top, err := s.SearchHistoryFoods(ctx, user, "", 60, 10)
	if err != nil || len(top) != 3 || top[0].Name != "творог 5%" {
		t.Fatalf("top (no mass: «Соус» left out): %v %+v", err, top)
	}

	near, err := s.MealsNear(ctx, user, now.Add(-3*time.Hour), now.Add(-90*time.Minute))
	if err != nil || len(near) != 1 || near[0].ID != ids[2] {
		t.Fatalf("meals near: %v %+v", err, near)
	}
}
