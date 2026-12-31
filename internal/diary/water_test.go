package diary

import (
	"context"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/photos"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// A water-only draft (ADR-0005): «выпил бутылку» with a default container is a draft of one zero-kcal item,
// a pour by its share is resolved from the container, the view names the container as it is now, and
// confirming writes a water entry and no meal.
func TestWaterOnlyDraft(t *testing.T) {
	e := newEnv(t, nil)
	ctx := context.Background()
	user := e.user("Europe/Berlin")
	e.run()
	green, _, _, _, err := e.store.CreateContainer(ctx, user, postgres.NewContainer{ClientContainerID: "g", Name: "Зелёная бутылка", VolumeML: 750, Kind: "bottle"})
	if err != nil {
		t.Fatal(err)
	}
	glass, _, _, _, err := e.store.CreateContainer(ctx, user, postgres.NewContainer{ClientContainerID: "s", Name: "Синий стакан", VolumeML: 300, Kind: "glass"})
	if err != nil {
		t.Fatal(err)
	}

	v, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: "выпил бутылку"})
	if err != nil {
		t.Fatal(err)
	}
	ready := e.waitStatus(user, v.ID, postgres.DraftReady)
	en := ready.Entry
	if en == nil || en.Water == nil || !en.Water.WaterOnly || en.WaterML != 750 || en.Water.ContainerID != green.ID ||
		len(en.Items) != 1 || en.Items[0].Grams != 750 || en.TotalKcal != 0 || en.Description != "Вода · Зелёная бутылка · 750\u00a0мл" {
		t.Fatalf("water draft %+v water %+v", en, en.Water)
	}
	if !ready.Confident {
		t.Error("a bottle the person named is confident")
	}

	// The app's pour names the container and its share; the server knows the volume.
	ctx = i18n.WithLang(ctx, i18n.EN)
	half, _, err := e.svc.ApplyPatch(ctx, user, v.ID, ready.Version, "op-1", PatchRef{Custom: &domain.Patch{Ops: []domain.PatchOp{
		{Op: domain.OpPour, ContainerID: glass.ID, Fraction: 2}}}})
	if err != nil {
		t.Fatal(err)
	}
	en = half.Entry
	if en.WaterML != 600 || en.Water.ContainerID != glass.ID || en.Water.Name != "Синий стакан" || en.Water.Fraction != 2 ||
		en.Items[0].Grams != 600 || en.Items[0].Name != "Water · Синий стакан" || en.Description != "Water · Синий стакан · 600\u00a0ml" {
		t.Fatalf("two glasses %+v %+v", en, en.Water)
	}
	if _, _, err := e.svc.ApplyPatch(ctx, user, v.ID, half.Version, "op-2", PatchRef{Custom: &domain.Patch{Ops: []domain.PatchOp{
		{Op: domain.OpPour, ContainerID: 999999999, Fraction: 1}}}}); KindOf(err) != KindInvalid {
		t.Fatalf("unknown container: %v", err)
	}

	// A rename shows in the draft.
	name := "Стакан Икеа"
	if _, _, _, err := e.store.UpdateContainer(ctx, user, glass.ID, postgres.ContainerChange{Name: &name}); err != nil {
		t.Fatal(err)
	}
	cur, err := e.svc.GetDraft(ctx, user, v.ID)
	if err != nil || cur.Entry.Water.Name != name {
		t.Fatalf("renamed %+v %v", cur.Entry.Water, err)
	}

	c, err := e.svc.ConfirmDraft(ctx, user, v.ID, cur.Version, time.Time{})
	if err != nil {
		t.Fatal(err)
	}
	if len(c.Meals) != 0 || len(c.Water) != 1 || c.Water[0].ML != 600 || c.Water[0].ContainerID != glass.ID || c.Water[0].Fraction != 2 ||
		c.Water[0].ContainerName != name || len(c.Draft.WaterIDs) != 1 || len(c.Draft.MealIDs) != 0 {
		t.Fatalf("confirmed %+v", c)
	}
	var meals int
	_ = e.conn.QueryRow(ctx, `SELECT COUNT(*) FROM meal_entries WHERE tg_user_id = $1`, user).Scan(&meals)
	if meals != 0 {
		t.Errorf("a water draft wrote %d meals", meals)
	}
	// A repeat of the confirmation answers the same water.
	again, err := e.svc.ConfirmDraft(ctx, user, v.ID, cur.Version, time.Time{})
	if err != nil || len(again.Water) != 1 || again.Water[0].ID != c.Water[0].ID {
		t.Fatalf("repeat %+v %v", again, err)
	}
}

// Edits by hand on a water-only draft (ADR-0005 §4.2): the item's grams are the water; food added to it makes it
// a meal with that water, never dropped.
func TestWaterOnlyDraftEdits(t *testing.T) {
	e := newEnv(t, nil)
	ctx := context.Background()
	user := e.user("Europe/Berlin")
	e.run()
	green, _, _, _, err := e.store.CreateContainer(ctx, user, postgres.NewContainer{ClientContainerID: "g", Name: "Зелёная бутылка", VolumeML: 750, Kind: "bottle"})
	if err != nil {
		t.Fatal(err)
	}
	v, _, err := e.svc.SubmitText(ctx, user, TextInput{Text: "выпил бутылку"})
	if err != nil {
		t.Fatal(err)
	}
	ready := e.waitStatus(user, v.ID, postgres.DraftReady)
	key := ready.Entry.Items[0].Key

	less, _, err := e.svc.ApplyPatch(ctx, user, v.ID, ready.Version, "op-1", PatchRef{Custom: &domain.Patch{Ops: []domain.PatchOp{
		{Op: domain.OpSetGrams, Key: key, Grams: 500}}}})
	if err != nil {
		t.Fatal(err)
	}
	if en := less.Entry; en.WaterML != 500 || !en.Water.WaterOnly || en.Items[0].Grams != 500 || en.Water.Fraction != 0 ||
		en.Description != "Вода · Зелёная бутылка · 500\u00a0мл" {
		t.Fatalf("grams of the water %+v %+v", en, en.Water)
	}

	cookie := domain.MealItem{Name: "Печенье", Grams: 30, Kcal: 135, ProteinG: 2, FatG: 6, CarbsG: 19}
	meal, _, err := e.svc.ApplyPatch(ctx, user, v.ID, less.Version, "op-2", PatchRef{Custom: &domain.Patch{Ops: []domain.PatchOp{
		{Op: domain.OpAdd, Item: &cookie}}}})
	if err != nil {
		t.Fatal(err)
	}
	en := meal.Entry
	if len(en.Items) != 1 || en.Items[0].Name != "Печенье" || en.TotalKcal != 135 || en.WaterML != 500 || en.Water == nil ||
		en.Water.WaterOnly || en.Water.ContainerID != green.ID || en.Description != "Печенье" {
		t.Fatalf("food added %+v %+v", en, en.Water)
	}
	c, err := e.svc.ConfirmDraft(ctx, user, v.ID, meal.Version, time.Time{})
	if err != nil {
		t.Fatal(err)
	}
	if len(c.Meals) != 1 || c.Meals[0].TotalKcal != 135 {
		t.Fatalf("confirmed %+v", c)
	}
	var ml int
	var container int64
	if err := e.conn.QueryRow(ctx, `SELECT ml, COALESCE(container_id, 0) FROM water_entries WHERE tg_user_id = $1`, user).Scan(&ml, &container); err != nil ||
		ml != 500 || container != green.ID {
		t.Fatalf("the meal's water %d ml from %d: %v", ml, container, err)
	}
}

// Water from photos the app found by itself is never confident (ADR-0005 §3.2).
func TestAutoWaterNeverConfident(t *testing.T) {
	d := &postgres.Draft{Origin: OriginAuto, Entry: &domain.MealEntry{Confidence: domain.ConfidenceHigh, Water: &domain.MealWater{WaterOnly: true}}}
	if confidentProposal(d) {
		t.Error("auto water is confident")
	}
	d.Origin = OriginText
	if !confidentProposal(d) {
		t.Error("typed water is not confident")
	}
	d.Entry.Water = nil
	d.Origin = OriginAuto
	if !confidentProposal(d) {
		t.Error("auto food lost its confidence")
	}
}

func TestPhotoPartCrop(t *testing.T) {
	e := newEnv(t, nil)
	ctx := context.Background()
	user := e.user("Europe/Berlin")
	key := e.photo(user, time.Now())
	img, err := e.svc.GetPhotoPart(ctx, user, key, 0, photos.Crop{X: 0.5, Y: 0, W: 0.5, H: 0.5})
	if err != nil || img.Width != 16 || img.Height != 12 || img.Mime != "image/jpeg" {
		t.Fatalf("crop %dx%d %v", img.Width, img.Height, err)
	}
	full, err := e.svc.GetPhotoPart(ctx, user, key, 0, photos.Crop{X: 0.5, W: 0.9, H: 1}) // outside: the whole photo
	if err != nil || full.Width != 32 || full.Height != 24 {
		t.Fatalf("invalid crop %dx%d %v", full.Width, full.Height, err)
	}
	if _, err := e.svc.GetPhotoPart(ctx, e.user("Europe/Berlin"), key, 0, photos.Crop{W: 0.5, H: 0.5}); err == nil {
		t.Error("someone else's photo")
	}
}

// The fake agent's «выпил стакан» (self-hosted servers without AI): a container of that kind only, never the
// default bottle for a glass.
func TestFakeContainerByKind(t *testing.T) {
	bottle := postgres.Container{ID: 1, Name: "Зелёная бутылка", VolumeML: 750, Kind: "bottle", IsDefault: true}
	if _, ok := fakeContainer([]postgres.Container{bottle}, "выпил стакан воды"); ok {
		t.Error("a glass became the default bottle")
	}
	if c, ok := fakeContainer([]postgres.Container{bottle}, "выпил бутылку"); !ok || c.ID != 1 {
		t.Errorf("a bottle: %+v %v", c, ok)
	}
	glass := postgres.Container{ID: 2, Name: "Синий стакан", VolumeML: 300, Kind: "glass"}
	if c, ok := fakeContainer([]postgres.Container{bottle, glass}, "стакан"); !ok || c.ID != 2 {
		t.Errorf("the only glass: %+v %v", c, ok)
	}
	other := postgres.Container{ID: 3, Name: "Высокий стакан", VolumeML: 400, Kind: "glass"}
	if _, ok := fakeContainer([]postgres.Container{bottle, glass, other}, "стакан"); ok {
		t.Error("two glasses, none the default: no guess")
	}
}
