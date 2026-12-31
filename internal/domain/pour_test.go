package domain_test

import (
	"testing"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// Water from a container (ADR-0005 §4.2): what the golden vectors cannot hold, the draft's Water.
func TestPourWaterOnly(t *testing.T) {
	e := domain.MealEntry{Description: "Вода · Зелёная бутылка · 750 мл", Confidence: domain.ConfidenceHigh, WaterML: 750,
		Items: []domain.MealItem{{Name: "Вода · Зелёная бутылка", Grams: 750, Key: "i1"}},
		Water: &domain.MealWater{ContainerID: 12, Name: "Зелёная бутылка", Fraction: 1, WaterOnly: true}}
	half, err := domain.ApplyPatch(e, domain.Patch{Ops: []domain.PatchOp{{Op: domain.OpPour, ContainerID: 12, Fraction: 0.5, WaterML: 375}}})
	if err != nil || half.WaterML != 375 || half.Items[0].Grams != 375 || half.Water.Fraction != 0.5 || half.Water.Name != "Зелёная бутылка" ||
		!half.Water.WaterOnly || half.TotalKcal != 0 {
		t.Fatalf("half %+v %+v %v", half, half.Water, err)
	}
	if e.Water.Fraction != 1 || e.Items[0].Grams != 750 {
		t.Fatal("the input changed")
	}
	other, err := domain.ApplyPatch(e, domain.Patch{Ops: []domain.PatchOp{{Op: domain.OpPour, ContainerID: 13, Fraction: 1, WaterML: 300, Text: "Синий стакан"}}})
	if err != nil || other.Water.ContainerID != 13 || other.Water.Name != "Синий стакан" || other.Items[0].Grams != 300 {
		t.Fatalf("another container %+v %v", other.Water, err)
	}
	// set_water_ml keeps the container, drops the share; water is all there is, so not below 10 ml.
	typed, err := domain.ApplyPatch(e, domain.Patch{Ops: []domain.PatchOp{{Op: domain.OpWater, WaterML: 600}}})
	if err != nil || typed.Water.Fraction != 0 || typed.Water.ContainerID != 12 || typed.Items[0].Grams != 600 {
		t.Fatalf("typed %+v %v", typed.Water, err)
	}
	if _, err := domain.ApplyPatch(e, domain.Patch{Ops: []domain.PatchOp{{Op: domain.OpWater, WaterML: 0}}}); err == nil {
		t.Fatal("0 ml of water-only")
	}
	for _, bad := range []domain.PatchOp{
		{Op: domain.OpPour, ContainerID: 12, Fraction: 0.5},              // no ml: resolved by the caller
		{Op: domain.OpPour, ContainerID: 12, Fraction: 9, WaterML: 6750}, // past 5 and past 5000 ml
		{Op: domain.OpPour, ContainerID: -1, WaterML: 300},
	} {
		if _, err := domain.ApplyPatch(e, domain.Patch{Ops: []domain.PatchOp{bad}}); err == nil {
			t.Errorf("%+v applied", bad)
		}
	}

	// A meal without water gets it from a container, its items untouched.
	lunch := domain.MealEntry{Description: "Обед", Items: []domain.MealItem{{Name: "Суп", Grams: 300, Kcal: 150, Key: "i1"}}}
	with, err := domain.ApplyPatch(lunch, domain.Patch{Ops: []domain.PatchOp{{Op: domain.OpPour, ContainerID: 13, Fraction: 1, WaterML: 300}}})
	if err != nil || with.WaterML != 300 || with.Water == nil || with.Water.WaterOnly || with.Items[0].Grams != 300 || with.TotalKcal != 150 {
		t.Fatalf("meal water %+v %v", with, err)
	}
	if _, err := domain.CheckModelPatch(lunch, domain.Patch{Ops: []domain.PatchOp{{Op: domain.OpPour, ContainerID: 13, WaterML: 300}}}, false); err != nil {
		t.Fatalf("the model's pour: %v", err)
	}
}

func TestPourML(t *testing.T) {
	for _, c := range []struct {
		vol  int
		f    float64
		want int
	}{{750, 1, 750}, {750, 0.5, 375}, {333, 0.5, 167}, {300, 0.05, 15}, {30, 0.05, 10}, {3000, 5, 5000}, {750, 0, 0}, {750, 6, 0}, {0, 1, 0}} {
		if got := domain.PourML(c.vol, c.f); got != c.want {
			t.Errorf("PourML(%d, %v) = %d, want %d", c.vol, c.f, got, c.want)
		}
	}
}
