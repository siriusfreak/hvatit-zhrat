package postgres

import (
	"errors"
	"fmt"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

func newContainer(cid, name string, ml int) NewContainer {
	return NewContainer{ClientContainerID: cid, Name: name, VolumeML: ml, Kind: "bottle"}
}

func TestContainers(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Berlin")
	other := seedAppUser(t, s, ctx, "Europe/Berlin")

	if list, seq, err := s.Containers(ctx, userID, false); err != nil || len(list) != 0 || seq != 0 {
		t.Fatalf("empty list %v %d %v", list, seq, err)
	}
	green, dup, list, seq, err := s.CreateContainer(ctx, userID, NewContainer{ClientContainerID: "c-green", Name: "Зелёная бутылка",
		VolumeML: 750, Kind: "bottle", PhotoKey: "meals/1/g.jpg", Crop: Rect{X: 0.3, Y: 0.1, W: 0.4, H: 0.8}, Features: "матовая сталь"})
	if err != nil || dup || !green.IsDefault || green.Sort != 0 || len(list) != 1 || seq != green.ChangeSeq || green.Crop.W != 0.4 {
		t.Fatalf("first container %+v %v %v %d %v", green, dup, list, seq, err)
	}
	// A repeat of the client id changes nothing and answers with the row.
	again, dup, _, seq2, err := s.CreateContainer(ctx, userID, newContainer("c-green", "Другое имя", 500))
	if err != nil || !dup || again.ID != green.ID || again.Name != "Зелёная бутылка" || seq2 != seq {
		t.Fatalf("repeat %+v %v %d %v", again, dup, seq2, err)
	}
	glass, _, _, _, err := s.CreateContainer(ctx, userID, NewContainer{ClientContainerID: "c-glass", Name: "Синий стакан", VolumeML: 300, Kind: "glass"})
	if err != nil || glass.IsDefault || glass.Sort != 1 {
		t.Fatalf("second container %+v %v", glass, err)
	}
	mug, _, list, _, err := s.CreateContainer(ctx, userID, NewContainer{ClientContainerID: "c-mug", Name: "Кружка", VolumeML: 350, Kind: "mug", MakeDefault: true})
	if err != nil || !mug.IsDefault || len(list) != 3 || list[0].IsDefault || list[2].ID != mug.ID {
		t.Fatalf("make default %+v %+v %v", mug, list, err)
	}

	// Update: only the fields given; the expected seq is checked.
	name := "Зелёная бутылка Stanley"
	if _, _, _, err := s.UpdateContainer(ctx, userID, green.ID, ContainerChange{Name: &name, ExpectedSeq: green.ChangeSeq + 1000}); !errors.Is(err, ErrContainerStale) {
		t.Fatalf("stale update: %v", err)
	}
	cur, err := s.LiveContainer(ctx, userID, green.ID)
	if err != nil {
		t.Fatal(err)
	}
	yes := true
	upd, list, seq3, err := s.UpdateContainer(ctx, userID, green.ID, ContainerChange{Name: &name, IsDefault: &yes, ExpectedSeq: cur.ChangeSeq})
	if err != nil || upd.Name != name || upd.VolumeML != 750 || !upd.IsDefault || upd.ChangeSeq <= cur.ChangeSeq || seq3 < upd.ChangeSeq {
		t.Fatalf("update %+v %d %v", upd, seq3, err)
	}
	defaults := 0
	for _, c := range list {
		if c.IsDefault {
			defaults++
		}
	}
	if defaults != 1 {
		t.Fatalf("one default: %+v", list)
	}
	// Removing the photo drops its crop.
	empty := ""
	if upd, _, _, err = s.UpdateContainer(ctx, userID, green.ID, ContainerChange{PhotoKey: &empty}); err != nil || upd.PhotoKey != "" || !upd.Crop.IsZero() {
		t.Fatalf("remove photo %+v %v", upd, err)
	}
	if _, _, _, err := s.UpdateContainer(ctx, other, green.ID, ContainerChange{Name: &name}); !errors.Is(err, ErrContainerNotFound) {
		t.Fatalf("foreign update: %v", err)
	}

	// Reorder: named first, the rest after in their old order.
	list, _, err = s.ReorderContainers(ctx, userID, []int64{mug.ID})
	if err != nil || len(list) != 3 || list[0].ID != mug.ID || list[1].ID != green.ID || list[2].ID != glass.ID || list[0].Sort != 0 || list[2].Sort != 2 {
		t.Fatalf("reorder %+v %v", list, err)
	}
	if _, _, err := s.ReorderContainers(ctx, userID, []int64{mug.ID, mug.ID}); !errors.Is(err, ErrContainerOrder) {
		t.Fatalf("repeated id: %v", err)
	}
	if _, _, err := s.ReorderContainers(ctx, other, []int64{mug.ID}); !errors.Is(err, ErrContainerOrder) {
		t.Fatalf("foreign id: %v", err)
	}

	// Water from a container: linked when it is the person's live one, named by its current name.
	at := time.Now().Add(-time.Hour)
	w, _, err := s.AddWaterFrom(ctx, userID, 375, at, "manual", "", WaterFrom{ContainerID: green.ID, Fraction: 0.5})
	if err != nil || w.ContainerID != green.ID || w.ContainerName != name || w.Fraction != 0.5 {
		t.Fatalf("water from container %+v %v", w, err)
	}
	foreign, _, err := s.AddWaterFrom(ctx, other, 300, at, "manual", "", WaterFrom{ContainerID: glass.ID, Fraction: 1})
	if err != nil || foreign.ContainerID != 0 || foreign.Fraction != 0 || foreign.ML != 300 {
		t.Fatalf("someone else's container is left out %+v %v", foreign, err)
	}

	// Delete: soft, the default passes on, the water keeps its name; a repeat answers the same.
	seqBefore, _ := s.ContainerSeq(ctx, userID)
	list, seqDel, err := s.DeleteContainer(ctx, userID, green.ID)
	if err != nil || len(list) != 2 || seqDel <= seqBefore || !list[0].IsDefault || list[0].ID != mug.ID {
		t.Fatalf("delete %+v %d %v", list, seqDel, err)
	}
	if _, again, err := s.DeleteContainer(ctx, userID, green.ID); err != nil || again != seqDel {
		t.Fatalf("delete again %d %v", again, err)
	}
	if _, _, err := s.DeleteContainer(ctx, other, mug.ID); !errors.Is(err, ErrContainerNotFound) {
		t.Fatalf("foreign delete: %v", err)
	}
	if _, err := s.LiveContainer(ctx, userID, green.ID); !errors.Is(err, ErrContainerNotFound) {
		t.Fatalf("deleted is not live: %v", err)
	}
	all, _, err := s.Containers(ctx, userID, true)
	if err != nil || len(all) != 3 || !all[2].Deleted() || all[2].ID != green.ID {
		t.Fatalf("with deleted %+v %v", all, err)
	}
	ws, err := s.WaterByIDs(ctx, userID, []int64{w.ID})
	if err != nil || len(ws) != 1 || ws[0].ContainerName != name {
		t.Fatalf("water keeps the name %+v %v", ws, err)
	}
	if _, _, err := s.AddWaterFrom(ctx, userID, 750, at, "manual", "", WaterFrom{ContainerID: green.ID, Fraction: 1}); err != nil {
		t.Fatal(err)
	}
	if got, _ := s.WaterByIDs(ctx, userID, []int64{w.ID}); got[0].ContainerID != green.ID {
		t.Fatal("the old entry keeps its link")
	}
}

func TestContainerLimit(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Berlin")
	for i := 0; i < MaxLiveContainers; i++ {
		if _, _, _, _, err := s.CreateContainer(ctx, userID, newContainer(fmt.Sprintf("c%d", i), "Стакан", 250)); err != nil {
			t.Fatal(err)
		}
	}
	if _, _, _, _, err := s.CreateContainer(ctx, userID, newContainer("c-over", "Стакан", 250)); !errors.Is(err, ErrContainerLimit) {
		t.Fatalf("31st: %v", err)
	}
	// A repeat of an existing one is still answered.
	if _, dup, _, _, err := s.CreateContainer(ctx, userID, newContainer("c0", "Стакан", 250)); err != nil || !dup {
		t.Fatalf("repeat at the limit %v %v", dup, err)
	}
	list, _, _ := s.Containers(ctx, userID, false)
	if _, _, err := s.DeleteContainer(ctx, userID, list[0].ID); err != nil {
		t.Fatal(err)
	}
	if _, _, _, _, err := s.CreateContainer(ctx, userID, newContainer("c-over", "Стакан", 250)); err != nil {
		t.Fatalf("after a delete: %v", err)
	}
}

func TestMergeMovesContainers(t *testing.T) {
	s, ctx := testStore(t)
	into := seedUser(t, s, ctx)
	t.Cleanup(func() { cleanupUser(s, into) })
	from := appUser(t, s, ctx, domain.AccessPending)
	now := time.Now()

	tgBottle, _, _, _, err := s.CreateContainer(ctx, into, newContainer("same-uuid", "Бутылка из бота", 500))
	if err != nil {
		t.Fatal(err)
	}
	appBottle, _, _, _, err := s.CreateContainer(ctx, from.UserID, newContainer("same-uuid", "Зелёная бутылка", 750))
	if err != nil {
		t.Fatal(err)
	}
	appGlass, _, _, _, err := s.CreateContainer(ctx, from.UserID, newContainer("glass-uuid", "Стакан", 300))
	if err != nil {
		t.Fatal(err)
	}
	if _, _, err := s.AddWaterFrom(ctx, from.UserID, 750, now, "manual", "", WaterFrom{ContainerID: appBottle.ID, Fraction: 1}); err != nil {
		t.Fatal(err)
	}
	hash := codeHash(uniq("merge-containers"))
	if err := s.InsertLinkCode(ctx, into, hash, now, now.Add(15*time.Minute), 3); err != nil {
		t.Fatal(err)
	}
	if err := s.MergeUsers(ctx, MergeParams{From: from.UserID, Into: into, Sub: from.Sub, CodeHash: hash, Now: now}); err != nil {
		t.Fatalf("merge: %v", err)
	}
	list, _, err := s.Containers(ctx, into, false)
	if err != nil || len(list) != 3 {
		t.Fatalf("moved %+v %v", list, err)
	}
	if list[0].ID != tgBottle.ID || !list[0].IsDefault || list[1].ID != appBottle.ID || list[1].IsDefault || list[2].ID != appGlass.ID {
		t.Fatalf("the Telegram side first and its default wins: %+v", list)
	}
	if list[1].ClientContainerID != "same-uuid-moved" {
		t.Fatalf("collision renamed: %q", list[1].ClientContainerID)
	}

	// Deleting the account takes the containers along.
	if _, err := s.DeleteUserData(ctx, into); err != nil {
		t.Fatalf("delete: %v", err)
	}
	var n int
	if err := s.pool.QueryRow(ctx, `SELECT COUNT(*) FROM water_containers WHERE tg_user_id = $1`, into).Scan(&n); err != nil || n != 0 {
		t.Fatalf("containers left: %d %v", n, err)
	}
}

// A deleted container's photo, or one a new photo replaced, is released: its uploads row goes and the object may
// be removed, unless a meal (or another container) still has it.
func TestReleaseUpload(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Berlin")
	for _, k := range []string{"c/1/green.jpg", "c/1/new.jpg", "c/1/shared.jpg"} {
		mustExec(t, s, ctx, `INSERT INTO uploads (tg_user_id, client_photo_id, sha256, object_key, mime) VALUES ($1, $2, $2, $2, 'image/jpeg')`, userID, k)
	}
	green, _, _, _, err := s.CreateContainer(ctx, userID, NewContainer{ClientContainerID: "g", Name: "Зелёная бутылка", VolumeML: 750,
		Kind: "bottle", PhotoKey: "c/1/green.jpg", Features: "наклейка с котом"})
	if err != nil {
		t.Fatal(err)
	}
	if purge, err := s.ReleaseUpload(ctx, userID, "c/1/green.jpg"); err != nil || purge {
		t.Fatalf("a photo in use: %v %v", purge, err)
	}
	newKey := "c/1/new.jpg"
	if _, _, _, err := s.UpdateContainer(ctx, userID, green.ID, ContainerChange{PhotoKey: &newKey}); err != nil {
		t.Fatal(err)
	}
	if purge, err := s.ReleaseUpload(ctx, userID, "c/1/green.jpg"); err != nil || !purge {
		t.Fatalf("the replaced photo: %v %v", purge, err)
	}
	if ok, _ := s.PhotoKeyOwned(ctx, userID, "c/1/green.jpg"); ok {
		t.Error("the replaced photo is still the person's")
	}

	// Deleting clears the photo and the features; the name stays.
	if _, _, err := s.DeleteContainer(ctx, userID, green.ID); err != nil {
		t.Fatal(err)
	}
	all, _, err := s.Containers(ctx, userID, true)
	if err != nil || len(all) != 1 || all[0].PhotoKey != "" || all[0].Features != "" || all[0].Name != "Зелёная бутылка" {
		t.Fatalf("deleted %+v %v", all, err)
	}
	if purge, err := s.ReleaseUpload(ctx, userID, newKey); err != nil || !purge {
		t.Fatalf("the deleted container's photo: %v %v", purge, err)
	}

	// A photo a meal also has stays.
	mug, _, _, _, err := s.CreateContainer(ctx, userID, NewContainer{ClientContainerID: "m", Name: "Кружка", VolumeML: 300, Kind: "mug", PhotoKey: "c/1/shared.jpg"})
	if err != nil {
		t.Fatal(err)
	}
	mustExec(t, s, ctx, `INSERT INTO meal_entries (tg_user_id, eaten_at, description, total_kcal, total_protein_g, total_fat_g, total_carbs_g,
		source, items, image_keys) VALUES ($1, NOW(), 'Чай', 2, 0, 0, 0, 'photo', '[]', '["c/1/shared.jpg"]'::jsonb)`, userID)
	if _, _, err := s.DeleteContainer(ctx, userID, mug.ID); err != nil {
		t.Fatal(err)
	}
	if purge, err := s.ReleaseUpload(ctx, userID, "c/1/shared.jpg"); err != nil || purge {
		t.Fatalf("a meal's photo: %v %v", purge, err)
	}
	if ok, _ := s.PhotoKeyOwned(ctx, userID, "c/1/shared.jpg"); !ok {
		t.Error("the meal's photo lost its upload")
	}
}
