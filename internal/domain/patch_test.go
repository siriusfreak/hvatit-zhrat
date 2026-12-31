package domain_test

import (
	"encoding/json"
	"errors"
	"math"
	"os"
	"testing"

	"google.golang.org/protobuf/encoding/protojson"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/rpc"
)

// The golden vectors of ADR-0004 patches: app/crates/hz-core/src/patch.rs reads the same file, so the
// optimistic result in the app is the server's to the digit. meal and want are protojson Meal, patch is
// protojson DraftPatch; error is the PatchError code. water_only: the proposal is a water-only draft's (ADR-0005,
// Draft.water.water_only, no container: the Rust side knows only the flag); want_water_only is the flag after.
type goldenCase struct {
	Name          string          `json:"name"`
	Meal          json.RawMessage `json:"meal"`
	Patch         json.RawMessage `json:"patch"`
	Want          json.RawMessage `json:"want"`
	Error         string          `json:"error"`
	WaterOnly     bool            `json:"water_only"`
	WantWaterOnly *bool           `json:"want_water_only"`
}

func mealOf(t *testing.T, raw json.RawMessage) domain.MealEntry {
	t.Helper()
	var m hzv1.Meal
	if err := protojson.Unmarshal(raw, &m); err != nil {
		t.Fatalf("meal: %v", err)
	}
	e := domain.MealEntry{
		EatenAt:     m.GetEatenAt().AsTime(),
		Description: m.GetDescription(),
		Confidence:  rpc.ConfidenceFromProto(m.GetConfidence()),
		WaterML:     int(m.GetWaterMl()),
		NextKey:     int(m.GetNextItemKey()),
	}
	for _, it := range m.GetItems() {
		item := rpc.PatchItemFromProto(it)
		if it.GetSource() == hzv1.ItemSource_ITEM_SOURCE_UNSPECIFIED {
			item.Source = ""
		}
		e.Items = append(e.Items, item)
	}
	e.SumTotals()
	if tt := m.GetTotals(); tt != nil {
		e.TotalKcal, e.TotalProteinG, e.TotalFatG, e.TotalCarbsG, e.TotalFiberG = tt.GetKcal(), tt.GetProteinG(), tt.GetFatG(), tt.GetCarbsG(), tt.GetFiberG()
	}
	return e
}

func near(a, b float64) bool { return math.Abs(a-b) < 1e-9 }

func TestPatchGolden(t *testing.T) {
	raw, err := os.ReadFile("testdata/patches.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []goldenCase
	if err := json.Unmarshal(raw, &cases); err != nil {
		t.Fatal(err)
	}
	if len(cases) < 20 {
		t.Fatalf("only %d cases", len(cases))
	}
	for _, c := range cases {
		t.Run(c.Name, func(t *testing.T) {
			meal := mealOf(t, c.Meal)
			if c.WaterOnly {
				meal.Water = &domain.MealWater{WaterOnly: true}
			}
			var pp hzv1.DraftPatch
			if err := protojson.Unmarshal(c.Patch, &pp); err != nil {
				t.Fatalf("patch: %v", err)
			}
			patch, ok := rpc.PatchFromProto(&pp)
			if !ok {
				t.Fatal("patch has an empty op")
			}
			got, err := domain.ApplyPatch(meal, patch)
			if c.Error != "" {
				var pe *domain.PatchError
				if !errors.As(err, &pe) || pe.Code != c.Error {
					t.Fatalf("err = %v, want %s", err, c.Error)
				}
				return
			}
			if err != nil {
				t.Fatalf("ApplyPatch: %v", err)
			}
			want := mealOf(t, c.Want)
			if gotWO := got.Water != nil && got.Water.WaterOnly; c.WaterOnly && (c.WantWaterOnly == nil || gotWO != *c.WantWaterOnly) {
				t.Fatalf("water_only after: got %v, want %v", gotWO, c.WantWaterOnly)
			}
			if !got.EatenAt.Equal(want.EatenAt) || got.Description != want.Description || got.Confidence != want.Confidence || got.WaterML != want.WaterML {
				t.Fatalf("meal fields: got %v %q %s %d, want %v %q %s %d", got.EatenAt, got.Description, got.Confidence, got.WaterML,
					want.EatenAt, want.Description, want.Confidence, want.WaterML)
			}
			if got.NextKey != want.NextKey {
				t.Fatalf("next key: got %d, want %d", got.NextKey, want.NextKey)
			}
			if len(got.Items) != len(want.Items) {
				t.Fatalf("items: got %d, want %d", len(got.Items), len(want.Items))
			}
			for i := range got.Items {
				g, w := got.Items[i], want.Items[i]
				if g.Name != w.Name || g.Key != w.Key || g.Source != w.Source || !near(g.Grams, w.Grams) || !near(g.Kcal, w.Kcal) ||
					!near(g.ProteinG, w.ProteinG) || !near(g.FatG, w.FatG) || !near(g.CarbsG, w.CarbsG) || !near(g.FiberG, w.FiberG) {
					t.Fatalf("item %d: got %+v, want %+v", i, g, w)
				}
			}
			if !near(got.TotalKcal, want.TotalKcal) || !near(got.TotalProteinG, want.TotalProteinG) || !near(got.TotalFatG, want.TotalFatG) ||
				!near(got.TotalCarbsG, want.TotalCarbsG) || !near(got.TotalFiberG, want.TotalFiberG) {
				t.Fatalf("totals: got %v/%v/%v/%v/%v, want %v/%v/%v/%v/%v", got.TotalKcal, got.TotalProteinG, got.TotalFatG, got.TotalCarbsG, got.TotalFiberG,
					want.TotalKcal, want.TotalProteinG, want.TotalFatG, want.TotalCarbsG, want.TotalFiberG)
			}
			// The input is never changed.
			if again := mealOf(t, c.Meal); len(again.Items) != len(meal.Items) || (len(meal.Items) > 0 && meal.Items[0] != again.Items[0]) {
				t.Fatal("ApplyPatch changed its input")
			}
		})
	}
}

func TestEnsureItemKeys(t *testing.T) {
	e := domain.MealEntry{Items: []domain.MealItem{{Name: "a"}, {Name: "b", Key: "i5"}, {Name: "c", Key: "i5"}, {Name: "d", Key: "x"}}}
	domain.EnsureItemKeys(&e)
	got := []string{e.Items[0].Key, e.Items[1].Key, e.Items[2].Key, e.Items[3].Key}
	want := []string{"i6", "i5", "i7", "x"}
	for i := range got {
		if got[i] != want[i] {
			t.Fatalf("keys = %v, want %v", got, want)
		}
	}
	plain := domain.MealEntry{Items: []domain.MealItem{{Name: "a"}, {Name: "b"}}}
	domain.EnsureItemKeys(&plain)
	if plain.Items[0].Key != "i1" || plain.Items[1].Key != "i2" {
		t.Fatalf("plain keys = %s %s", plain.Items[0].Key, plain.Items[1].Key)
	}
}
