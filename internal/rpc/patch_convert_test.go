package rpc

import (
	"context"
	"testing"
	"time"

	"google.golang.org/grpc/metadata"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/diary"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// A chip that pours water from a container (ADR-0005 §8): an app that names revision 3 gets set_water, an older
// one (no hz-api) set_water_ml of the same amount, which it can apply; both get the chip's id, so the server
// applies the stored pour either way.
func TestPourChipsForOldAndNewApps(t *testing.T) {
	m := domain.MealEntry{Description: "Вода · Зелёная бутылка · 750 мл", Confidence: domain.ConfidenceHigh, EatenAt: time.Now(), WaterML: 750,
		Items: []domain.MealItem{{Name: "Вода · Зелёная бутылка", Grams: 750, Key: "i1"}},
		Water: &domain.MealWater{ContainerID: 12, Name: "Зелёная бутылка", Fraction: 1, WaterOnly: true}}
	v := diary.View{Draft: postgres.Draft{ID: 9, Status: postgres.DraftReady, Entry: &m,
		Refinements: []string{"Половина · 375 мл"},
		RefinementPatches: []domain.Patch{{ID: "r0", Label: "Половина · 375 мл",
			Ops: []domain.PatchOp{{Op: domain.OpPour, ContainerID: 12, Fraction: 0.5, WaterML: 375, Text: "Зелёная бутылка"}}}}}}

	chip := func(ctx context.Context) *hzv1.DraftPatch {
		t.Helper()
		d := draftToProto(ctx, v, time.UTC)
		if len(d.GetRefinementPatches()) != 1 {
			t.Fatalf("chips %v", d.GetRefinementPatches())
		}
		return d.GetRefinementPatches()[0]
	}

	old := chip(context.Background())
	if old.GetId() != "r0" || len(old.GetOps()) != 1 || old.GetOps()[0].GetSetWaterMl() != 375 || old.GetOps()[0].GetSetWater() != nil {
		t.Fatalf("an old app's chip %v", old)
	}
	if old.GetTotals().GetKcal() != 0 {
		t.Fatalf("an old app's totals %v", old.GetTotals())
	}
	// What the old app sends back (the id) still applies the pour with its container.
	p, ok := PatchFromProto(old)
	if !ok {
		t.Fatal("an old app's chip does not read back")
	}
	after, err := domain.ApplyPatch(m, p)
	if err != nil || after.WaterML != 375 || after.Items[0].Grams != 375 {
		t.Fatalf("an old app's chip applied: %+v %v", after, err)
	}

	for _, rev := range []string{"3", "4"} {
		ctx := metadata.NewIncomingContext(context.Background(), metadata.Pairs(apiRevisionKey, rev))
		got := chip(ctx)
		w := got.GetOps()[0].GetSetWater()
		if got.GetId() != "r0" || w == nil || w.GetContainerId() != 12 || w.GetFraction() != 0.5 || w.GetMl() != 375 {
			t.Fatalf("revision %s: chip %v", rev, got)
		}
	}
	if knowsPours(metadata.NewIncomingContext(context.Background(), metadata.Pairs(apiRevisionKey, "2"))) {
		t.Fatal("revision 2 knows pours")
	}
	if knowsPours(metadata.NewIncomingContext(context.Background(), metadata.Pairs(apiRevisionKey, "x"))) {
		t.Fatal("a garbled revision knows pours")
	}
}
