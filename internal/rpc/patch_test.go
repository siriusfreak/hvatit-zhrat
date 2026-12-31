package rpc

import (
	"context"
	"errors"
	"testing"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/types/known/timestamppb"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/nutrition/openfoodfacts"
)

func (e *captureEnv) waitDraft(ctx context.Context, id int64, what string, ok func(*hzv1.Draft) bool) *hzv1.Draft {
	e.t.Helper()
	deadline := time.Now().Add(15 * time.Second)
	for time.Now().Before(deadline) {
		g, err := e.client.GetDraft(ctx, &hzv1.GetDraftRequest{DraftId: id})
		if err != nil {
			e.t.Fatal(err)
		}
		if ok(g.GetDraft()) {
			return g.GetDraft()
		}
		time.Sleep(30 * time.Millisecond)
	}
	e.t.Fatalf("draft %d never %s", id, what)
	return nil
}

func isReady(d *hzv1.Draft) bool { return d.GetStatus() == hzv1.DraftStatus_DRAFT_STATUS_READY }

// ADR-0004 over the wire: chips with their corrections, instant and free of the AI quota; edits by hand;
// undo; the reasons of the errors.
func TestCaptureInstantEdits(t *testing.T) {
	e := startCaptureEnv(t)
	q := newAIQuota(nil)
	q.burst, q.refill = 1, time.Hour
	e.deps.quota = q
	ctx, _ := e.person(true)

	sub, err := e.client.SubmitText(ctx, &hzv1.SubmitTextRequest{Text: "плов"})
	if err != nil {
		t.Fatal(err)
	}
	ready := e.waitDraft(ctx, sub.GetDraft().GetId(), "ready", isReady)
	p := ready.GetProposal()
	if p.GetItems()[0].GetKey() != "i1" || len(ready.GetRefinementPatches()) != 2 {
		t.Fatalf("proposal keys and chips: %+v %+v", p.GetItems(), ready.GetRefinementPatches())
	}
	r0, r1 := ready.GetRefinementPatches()[0], ready.GetRefinementPatches()[1]
	if r0.GetId() != "r0" || r0.GetLabel() != "Порция больше" || r0.GetOps()[0].GetScale().GetFactor() != 1.5 ||
		r0.GetTotals().GetKcal() != p.GetTotals().GetKcal()*1.5 || r1.GetId() != "" || r1.GetLabel() != "Без соуса" {
		t.Fatalf("chips: %+v / %+v", r0, r1)
	}

	// The old call on an instant chip: READY at once, no quota (the only run went to SubmitText).
	inst, err := e.client.ApplyRefinement(ctx, &hzv1.ApplyRefinementRequest{DraftId: ready.GetId(), Version: ready.GetVersion(), Index: 0})
	if err != nil {
		t.Fatalf("instant refinement: %v", err)
	}
	d := inst.GetDraft()
	if !isReady(d) || d.GetVersion() != ready.GetVersion()+1 || !d.GetCanUndo() || len(d.GetRefinements()) != 1 || len(d.GetRefinementPatches()) != 1 {
		t.Fatalf("after the chip: %+v", d)
	}
	// An edit by hand.
	edit, err := e.client.ApplyDraftPatch(ctx, &hzv1.ApplyDraftPatchRequest{DraftId: d.GetId(), Version: d.GetVersion(), ClientOpId: "op-1",
		Which: &hzv1.ApplyDraftPatchRequest_Patch{Patch: &hzv1.DraftPatch{Ops: []*hzv1.PatchOp{
			{Op: &hzv1.PatchOp_SetGrams{SetGrams: &hzv1.ItemGrams{Key: "i1", Grams: 200}}},
			{Op: &hzv1.PatchOp_AddItem{AddItem: &hzv1.MealItem{Name: "Чай", Grams: 250, Macros: &hzv1.Macros{Kcal: 2}}}},
			{Op: &hzv1.PatchOp_SetWaterMl{SetWaterMl: 250}},
			{Op: &hzv1.PatchOp_SetEatenAt{SetEatenAt: timestamppb.New(time.Now().Add(-time.Hour))}},
		}}}})
	if err != nil {
		t.Fatalf("edit by hand: %v", err)
	}
	m := edit.GetDraft().GetProposal()
	if len(m.GetItems()) != 2 || m.GetItems()[0].GetGrams() != 200 || m.GetItems()[1].GetKey() != "i2" ||
		m.GetItems()[1].GetSource() != hzv1.ItemSource_ITEM_SOURCE_USER || m.GetWaterMl() != 250 || edit.GetDuplicate() {
		t.Fatalf("edited: %+v", m)
	}
	dup, err := e.client.ApplyDraftPatch(ctx, &hzv1.ApplyDraftPatchRequest{DraftId: d.GetId(), Version: d.GetVersion(), ClientOpId: "op-1",
		Which: &hzv1.ApplyDraftPatchRequest_PatchId{PatchId: "r0"}})
	if err != nil || !dup.GetDuplicate() || dup.GetDraft().GetVersion() != edit.GetDraft().GetVersion() {
		t.Fatalf("repeat: %v %+v", err, dup)
	}

	var md metadata.MD
	_, err = e.client.ApplyDraftPatch(ctx, &hzv1.ApplyDraftPatchRequest{DraftId: d.GetId(), Version: d.GetVersion(), ClientOpId: "op-2",
		Which: &hzv1.ApplyDraftPatchRequest_PatchId{PatchId: "r0"}}, grpc.Trailer(&md))
	if status.Code(err) != codes.FailedPrecondition || captureReason(md) != "STALE_VERSION" {
		t.Fatalf("stale: %v %q", err, captureReason(md))
	}
	_, err = e.client.ApplyDraftPatch(ctx, &hzv1.ApplyDraftPatchRequest{DraftId: d.GetId(), Version: edit.GetDraft().GetVersion(), ClientOpId: "op-3"})
	captureCode(t, "no patch", err, codes.InvalidArgument)
	_, err = e.client.ApplyDraftPatch(ctx, &hzv1.ApplyDraftPatchRequest{DraftId: d.GetId(), Version: edit.GetDraft().GetVersion(), ClientOpId: "op-4",
		Which: &hzv1.ApplyDraftPatchRequest_Patch{Patch: &hzv1.DraftPatch{Ops: []*hzv1.PatchOp{{}}}}})
	captureCode(t, "an op this server does not know", err, codes.InvalidArgument)
	_, err = e.client.ApplyDraftPatch(ctx, &hzv1.ApplyDraftPatchRequest{DraftId: d.GetId(), Version: edit.GetDraft().GetVersion(), ClientOpId: "op-5",
		Which: &hzv1.ApplyDraftPatchRequest_Patch{Patch: &hzv1.DraftPatch{Ops: []*hzv1.PatchOp{{Op: &hzv1.PatchOp_SetGrams{SetGrams: &hzv1.ItemGrams{Key: "i1", Grams: 9000}}}}}}})
	captureCode(t, "too many grams", err, codes.InvalidArgument)

	undo, err := e.client.UndoDraftPatch(ctx, &hzv1.UndoDraftPatchRequest{DraftId: d.GetId(), Version: edit.GetDraft().GetVersion(), ClientOpId: "u-1"})
	if err != nil || len(undo.GetDraft().GetProposal().GetItems()) != 1 || undo.GetDraft().GetCanUndo() {
		t.Fatalf("undo: %v %+v", err, undo.GetDraft().GetProposal())
	}
	md = nil
	_, err = e.client.UndoDraftPatch(ctx, &hzv1.UndoDraftPatchRequest{DraftId: d.GetId(), Version: undo.GetDraft().GetVersion(), ClientOpId: "u-2"}, grpc.Trailer(&md))
	if status.Code(err) != codes.FailedPrecondition || captureReason(md) != "NOTHING_TO_UNDO" {
		t.Fatalf("nothing to undo: %v %q", err, captureReason(md))
	}

	// The chip in words goes to the AI: that one costs a run, and the quota is spent.
	md = nil
	_, err = e.client.ApplyRefinement(ctx, &hzv1.ApplyRefinementRequest{DraftId: d.GetId(), Version: undo.GetDraft().GetVersion(), Index: 0}, grpc.Trailer(&md))
	if status.Code(err) != codes.ResourceExhausted || captureReason(md) != "LIMIT" {
		t.Fatalf("a chip in words past the quota: %v %q", err, captureReason(md))
	}
	if g, _ := e.client.GetDraft(ctx, &hzv1.GetDraftRequest{DraftId: d.GetId()}); g.GetDraft().GetVersion() != undo.GetDraft().GetVersion() {
		t.Error("a call stopped by the quota changed the draft")
	}
}

// A photo taken by hand joins the open draft of the same meal; the person splits it off again.
func TestCaptureJoinAndDetach(t *testing.T) {
	e := startCaptureEnv(t)
	ctx, _ := e.person(true)
	lunch := time.Now().Add(-2 * time.Hour)
	p1, p2 := e.upload(ctx, lunch), e.upload(ctx, lunch.Add(25*time.Minute))
	first, err := e.client.SubmitPhotoGroup(ctx, &hzv1.SubmitPhotoGroupRequest{ClientGroupId: "c1", PhotoKeys: []string{p1.GetKey()},
		Origin: hzv1.DraftOrigin_DRAFT_ORIGIN_CAMERA, JoinNearby: true})
	if err != nil || first.GetJoined() {
		t.Fatalf("first: %v %+v", err, first)
	}
	e.waitDraft(ctx, first.GetDraft().GetId(), "ready", isReady)
	j, err := e.client.SubmitPhotoGroup(ctx, &hzv1.SubmitPhotoGroupRequest{ClientGroupId: "c2", PhotoKeys: []string{p2.GetKey()},
		Origin: hzv1.DraftOrigin_DRAFT_ORIGIN_CAMERA, JoinNearby: true})
	if err != nil || !j.GetJoined() || j.GetJoinedMealId() != 0 || j.GetDraft().GetId() != first.GetDraft().GetId() ||
		len(j.GetDraft().GetJoins()) != 1 || j.GetDraft().GetJoins()[0].GetClientGroupId() != "c2" ||
		j.GetDraft().GetJoins()[0].GetOrigin() != hzv1.DraftOrigin_DRAFT_ORIGIN_CAMERA || len(j.GetDraft().GetPhotos()) != 2 {
		t.Fatalf("join: %v %+v", err, j)
	}
	again, err := e.client.SubmitPhotoGroup(ctx, &hzv1.SubmitPhotoGroupRequest{ClientGroupId: "c2", PhotoKeys: []string{p2.GetKey()}, JoinNearby: true})
	if err != nil || !again.GetDuplicate() || !again.GetJoined() || again.GetDraft().GetId() != first.GetDraft().GetId() {
		t.Fatalf("repeat: %v %+v", err, again)
	}
	det, err := e.client.DetachDraftPhotos(ctx, &hzv1.DetachDraftPhotosRequest{DraftId: first.GetDraft().GetId(), JoinId: "c2", ClientGroupId: "c3"})
	if err != nil {
		t.Fatal(err)
	}
	if len(det.GetDraft().GetPhotos()) != 1 || len(det.GetDraft().GetJoins()) != 0 || det.GetDetached().GetClientGroupId() != "c3" ||
		len(det.GetDetached().GetPhotos()) != 1 || det.GetDetached().GetPhotos()[0].GetKey() != p2.GetKey() {
		t.Fatalf("detach: %+v", det)
	}
	_, err = e.client.DetachDraftPhotos(ctx, &hzv1.DetachDraftPhotosRequest{DraftId: first.GetDraft().GetId(), JoinId: "nope", ClientGroupId: "c4"})
	captureCode(t, "an unknown join", err, codes.InvalidArgument)
}

type fakeFoods struct {
	products []openfoodfacts.Product
	err      error
	calls    int
}

func (f *fakeFoods) Search(_ context.Context, _ string, _ int) ([]openfoodfacts.Product, error) {
	f.calls++
	return f.products, f.err
}

func TestSearchFoods(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	foods := &fakeFoods{products: []openfoodfacts.Product{
		{Name: "Skyr Natur", Brand: "Arla", Quantity: "450 g", Kcal100g: 63, Protein100: 11},
		{Name: "блюдо", Kcal100g: 1}, // the person's own one wins
		{Name: "No figures"},
	}}
	e.deps.Foods = foods
	uid := e.uid()
	e.meal(uid, e.local(0, 9, 0), 450, 30)
	e.meal(uid, e.local(1, 9, 0), 300, 20)

	top, err := e.diary.SearchFoods(e.ctx, &hzv1.SearchFoodsRequest{})
	if err != nil {
		t.Fatal(err)
	}
	if len(top.GetFoods()) != 1 || foods.calls != 0 {
		t.Fatalf("frequent: %+v (OFF calls %d)", top.GetFoods(), foods.calls)
	}
	f := top.GetFoods()[0]
	if f.GetName() != "блюдо" || f.GetSource() != hzv1.FoodSource_FOOD_SOURCE_HISTORY || f.GetUses() != 2 || f.GetGrams() != 300 ||
		f.GetPer_100G().GetKcal() != 150 || f.GetDetail() != "2\u00a0раза · последний 300 г" {
		t.Fatalf("history item: %+v", f)
	}
	got, err := e.diary.SearchFoods(e.ctx, &hzv1.SearchFoodsRequest{Query: "блю"})
	if err != nil || len(got.GetFoods()) != 2 || got.GetFoods()[1].GetSource() != hzv1.FoodSource_FOOD_SOURCE_OPENFOODFACTS ||
		got.GetFoods()[1].GetName() != "Skyr Natur" || got.GetFoods()[1].GetDetail() != "450 g · Open Food Facts" || got.GetFoods()[1].GetGrams() != 100 {
		t.Fatalf("with OFF: %v %+v", err, got.GetFoods())
	}
	// Short queries never reach OFF; its failure is no error.
	calls := foods.calls
	if _, err := e.diary.SearchFoods(e.ctx, &hzv1.SearchFoodsRequest{Query: "бл"}); err != nil || foods.calls != calls {
		t.Fatalf("short query: %v calls %d", err, foods.calls)
	}
	foods.err = errors.New("down")
	if got, err := e.diary.SearchFoods(e.ctx, &hzv1.SearchFoodsRequest{Query: "блюдо", Limit: 500}); err != nil || len(got.GetFoods()) != 1 {
		t.Fatalf("OFF down: %v %+v", err, got.GetFoods())
	}
}
