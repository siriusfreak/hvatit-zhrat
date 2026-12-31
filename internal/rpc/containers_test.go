package rpc

import (
	"fmt"
	"strings"
	"testing"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/proto"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
)

func TestContainerService(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	e.setProfile()
	uid := e.uid()
	if _, err := e.db.Exec(e.ctx, `INSERT INTO uploads (tg_user_id, client_photo_id, sha256, object_key, mime) VALUES ($1, 'cp', 's', 'meals/x/green.jpg', 'image/jpeg')`, uid); err != nil {
		t.Fatal(err)
	}

	list, err := e.water.ListContainers(e.ctx, &hzv1.ListContainersRequest{})
	if err != nil || len(list.GetContainers()) != 0 || list.GetSeq() != 0 {
		t.Fatalf("empty %+v %v", list, err)
	}
	create := &hzv1.CreateContainerRequest{ClientContainerId: "uuid-green", Name: "  Зелёная   бутылка ", VolumeMl: 750,
		Kind: hzv1.ContainerKind_CONTAINER_KIND_BOTTLE, PhotoKey: "meals/x/green.jpg", Crop: &hzv1.NormRect{X: 0.3, Y: 0.1, W: 0.4, H: 0.8},
		Features: "матовая сталь, бамбуковая крышка"}
	green, err := e.water.CreateContainer(e.ctx, create)
	if err != nil {
		t.Fatal(err)
	}
	c := green.GetContainer()
	if green.GetDuplicate() || c.GetName() != "Зелёная бутылка" || !c.GetIsDefault() || c.GetPhoto().GetKey() != "meals/x/green.jpg" ||
		c.GetCrop().GetW() != 0.4 || len(green.GetContainers()) != 1 || green.GetSeq() != c.GetChangeSeq() {
		t.Fatalf("create %+v", green)
	}
	again, err := e.water.CreateContainer(e.ctx, create)
	if err != nil || !again.GetDuplicate() || again.GetContainer().GetId() != c.GetId() {
		t.Fatalf("repeat %+v %v", again, err)
	}

	// The list answers «unchanged» to its own seq.
	if same, err := e.water.ListContainers(e.ctx, &hzv1.ListContainersRequest{AfterSeq: green.GetSeq()}); err != nil || !same.GetUnchanged() || len(same.GetContainers()) != 0 {
		t.Fatalf("unchanged %+v %v", same, err)
	}

	for name, bad := range map[string]*hzv1.CreateContainerRequest{
		"no client id":   {Name: "Стакан", VolumeMl: 250},
		"empty name":     {ClientContainerId: "b1", Name: "  ", VolumeMl: 250},
		"long name":      {ClientContainerId: "b2", Name: "Очень длинное название ёмкости для воды, длиннее сорока", VolumeMl: 250},
		"small":          {ClientContainerId: "b3", Name: "Стакан", VolumeMl: 20},
		"large":          {ClientContainerId: "b4", Name: "Канистра", VolumeMl: 5001},
		"foreign photo":  {ClientContainerId: "b5", Name: "Стакан", VolumeMl: 250, PhotoKey: "meals/other/x.jpg"},
		"crop outside":   {ClientContainerId: "b6", Name: "Стакан", VolumeMl: 250, PhotoKey: "meals/x/green.jpg", Crop: &hzv1.NormRect{X: 0.8, W: 0.5, H: 1}},
		"features > 400": {ClientContainerId: "b7", Name: "Стакан", VolumeMl: 250, Features: strings.Repeat("я", 401)},
	} {
		_, err := e.water.CreateContainer(e.ctx, bad)
		if status.Code(err) != codes.InvalidArgument {
			t.Errorf("%s: %v", name, err)
		}
	}
	jug, err := e.water.CreateContainer(e.ctx, &hzv1.CreateContainerRequest{ClientContainerId: "uuid-jug", Name: "Канистра", VolumeMl: 5000})
	if err != nil || jug.GetContainer().GetKind() != hzv1.ContainerKind_CONTAINER_KIND_OTHER || jug.GetContainer().GetIsDefault() {
		t.Fatalf("5 l jug %+v %v", jug, err)
	}

	// Update: a stale seq is FAILED_PRECONDITION + STALE_VERSION.
	var trailer metadata.MD
	_, err = e.water.UpdateContainer(e.ctx, &hzv1.UpdateContainerRequest{ContainerId: c.GetId(), Name: proto.String("Новое"), ExpectedSeq: c.GetChangeSeq() + 999}, grpc.Trailer(&trailer))
	wantDiaryCode(t, err, codes.FailedPrecondition)
	if diaryReason(trailer) != "STALE_VERSION" {
		t.Errorf("stale reason %q", diaryReason(trailer))
	}
	upd, err := e.water.UpdateContainer(e.ctx, &hzv1.UpdateContainerRequest{ContainerId: c.GetId(), VolumeMl: proto.Int32(700), PhotoKey: proto.String(""),
		ExpectedSeq: green.GetContainer().GetChangeSeq()})
	if err != nil || upd.GetContainer().GetVolumeMl() != 700 || upd.GetContainer().GetName() != "Зелёная бутылка" || upd.GetContainer().GetPhoto() != nil ||
		upd.GetContainer().GetCrop() != nil {
		t.Fatalf("update %+v %v", upd, err)
	}

	// Water from it: ml is what is logged, the container its label.
	add, err := e.water.AddWater(e.ctx, &hzv1.AddWaterRequest{Ml: 350, ContainerId: c.GetId(), Fraction: 0.5})
	if err != nil || add.GetEntry().GetContainerId() != c.GetId() || add.GetEntry().GetContainerName() != "Зелёная бутылка" ||
		add.GetEntry().GetFraction() != 0.5 || add.GetWater().GetMl() != 350 {
		t.Fatalf("add from container %+v %v", add, err)
	}
	// A share out of 0.05..5 (30 ml typed for a 750 ml bottle) is dropped: the water and its container stay.
	small, err := e.water.AddWater(e.ctx, &hzv1.AddWaterRequest{Ml: 30, ContainerId: c.GetId(), Fraction: 0.04})
	if err != nil || small.GetEntry().GetContainerId() != c.GetId() || small.GetEntry().GetFraction() != 0 || small.GetEntry().GetMl() != 30 {
		t.Fatalf("fraction 0.04: %+v %v", small, err)
	}
	if big, err := e.water.AddWater(e.ctx, &hzv1.AddWaterRequest{Ml: 350, ContainerId: c.GetId(), Fraction: 9}); err != nil || big.GetEntry().GetFraction() != 0 {
		t.Errorf("fraction 9: %+v %v", big, err)
	}
	day, err := e.water.GetWater(e.ctx, &hzv1.GetWaterRequest{})
	if err != nil || len(day.GetWater().GetEntries()) != 3 || day.GetWater().GetEntries()[0].GetContainerName() != "Зелёная бутылка" {
		t.Fatalf("day %+v %v", day, err)
	}

	// Someone else's container: NOT_FOUND to write, and only no link for water.
	other := e.newUser("Europe/Moscow")
	e.setCaller(func(cl *Caller) { cl.UserID = other })
	_, err = e.water.DeleteContainer(e.ctx, &hzv1.DeleteContainerRequest{ContainerId: c.GetId()})
	wantDiaryCode(t, err, codes.NotFound)
	foreign, err := e.water.AddWater(e.ctx, &hzv1.AddWaterRequest{Ml: 250, ContainerId: c.GetId(), Fraction: 1})
	if err != nil || foreign.GetEntry().GetContainerId() != 0 || foreign.GetEntry().GetMl() != 250 {
		t.Fatalf("foreign container %+v %v", foreign, err)
	}
	e.setCaller(func(cl *Caller) { cl.UserID = uid })

	// Reorder and delete answer with the list; the default passes on.
	ro, err := e.water.ReorderContainers(e.ctx, &hzv1.ReorderContainersRequest{ContainerIds: []int64{jug.GetContainer().GetId()}})
	if err != nil || len(ro.GetContainers()) != 2 || ro.GetContainers()[0].GetId() != jug.GetContainer().GetId() {
		t.Fatalf("reorder %+v %v", ro, err)
	}
	_, err = e.water.ReorderContainers(e.ctx, &hzv1.ReorderContainersRequest{ContainerIds: []int64{999999999}})
	wantDiaryCode(t, err, codes.InvalidArgument)
	del, err := e.water.DeleteContainer(e.ctx, &hzv1.DeleteContainerRequest{ContainerId: c.GetId()})
	if err != nil || len(del.GetContainers()) != 1 || !del.GetContainers()[0].GetIsDefault() {
		t.Fatalf("delete %+v %v", del, err)
	}
	withDeleted, err := e.water.ListContainers(e.ctx, &hzv1.ListContainersRequest{IncludeDeleted: true})
	if err != nil || len(withDeleted.GetContainers()) != 2 || !withDeleted.GetContainers()[1].GetDeleted() {
		t.Fatalf("with deleted %+v %v", withDeleted, err)
	}
	day, _ = e.water.GetWater(e.ctx, &hzv1.GetWaterRequest{})
	if day.GetWater().GetEntries()[0].GetContainerName() != "Зелёная бутылка" {
		t.Errorf("a deleted container keeps its name on the water: %+v", day)
	}

	// The photo analysis needs the AI consent, and an AI.
	e.setCaller(func(cl *Caller) { cl.Consent = false })
	trailer = nil
	_, err = e.water.AnalyzeContainerPhoto(e.ctx, &hzv1.AnalyzeContainerPhotoRequest{PhotoKey: "meals/x/green.jpg"}, grpc.Trailer(&trailer))
	wantDiaryCode(t, err, codes.FailedPrecondition)
	if diaryReason(trailer) != "CONSENT_REQUIRED" {
		t.Errorf("consent reason %q", diaryReason(trailer))
	}
	e.setCaller(func(cl *Caller) { cl.Consent = true })
	_, err = e.water.AnalyzeContainerPhoto(e.ctx, &hzv1.AnalyzeContainerPhotoRequest{PhotoKey: "meals/x/green.jpg"})
	wantDiaryCode(t, err, codes.Unavailable)
}

func TestContainerLimitReason(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	for i := 0; i < 30; i++ {
		if _, err := e.water.CreateContainer(e.ctx, &hzv1.CreateContainerRequest{ClientContainerId: fmt.Sprintf("u%d", i), Name: "Стакан", VolumeMl: 250}); err != nil {
			t.Fatal(err)
		}
	}
	var trailer metadata.MD
	_, err := e.water.CreateContainer(e.ctx, &hzv1.CreateContainerRequest{ClientContainerId: "u-31", Name: "Стакан", VolumeMl: 250}, grpc.Trailer(&trailer))
	wantDiaryCode(t, err, codes.ResourceExhausted)
	if diaryReason(trailer) != "LIMIT" {
		t.Errorf("limit reason %q", diaryReason(trailer))
	}
	if st, _ := status.FromError(err); st.Message() != "Ёмкостей уже 30 — удалите ненужную." {
		t.Errorf("message %q", st.Message())
	}
}
