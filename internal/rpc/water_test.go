package rpc

import (
	"testing"
	"time"

	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/types/known/timestamppb"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
)

func TestWaterService(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	e.setProfile()
	uid := e.uid()

	add, err := e.water.AddWater(e.ctx, &hzv1.AddWaterRequest{Ml: 250})
	if err != nil {
		t.Fatal(err)
	}
	if add.GetDuplicate() || add.GetEntry().GetSource() != hzv1.DataSource_DATA_SOURCE_MANUAL || add.GetWater().GetMl() != 250 ||
		add.GetWater().GetGoalMl() != 2600 || !add.GetEntry().GetDrunkAt().AsTime().Equal(e.now) {
		t.Errorf("add %+v", add)
	}
	// An import is idempotent by (source, external id).
	imp := &hzv1.AddWaterRequest{Ml: 330, DrunkAt: timestamppb.New(e.local(0, 8, 0)), Source: hzv1.DataSource_DATA_SOURCE_APPLE_HEALTH, ExternalId: "HK-W-9"}
	first, err := e.water.AddWater(e.ctx, imp)
	if err != nil || first.GetDuplicate() {
		t.Fatal(err)
	}
	again, err := e.water.AddWater(e.ctx, imp)
	if err != nil || !again.GetDuplicate() || again.GetEntry().GetId() != first.GetEntry().GetId() || again.GetWater().GetMl() != 580 {
		t.Errorf("repeat %+v %v", again, err)
	}
	// The soup's water is part of the day but no glass to undo.
	mealID := e.meal(uid, e.local(0, 13, 0), 300, 10)
	if _, err := e.store.AddWaterAt(e.ctx, uid, 240, e.local(0, 13, 0), mealID); err != nil {
		t.Fatal(err)
	}
	day, err := e.water.GetWater(e.ctx, &hzv1.GetWaterRequest{})
	if err != nil || day.GetWater().GetMl() != 820 || len(day.GetWater().GetEntries()) != 3 {
		t.Fatalf("day %+v %v", day, err)
	}
	undo, err := e.water.UndoLastWater(e.ctx, &hzv1.UndoLastWaterRequest{})
	if err != nil || undo.GetRemovedMl() != 250 || undo.GetWater().GetMl() != 570 {
		t.Errorf("undo %+v %v", undo, err)
	}
	if none, err := e.water.UndoLastWater(e.ctx, &hzv1.UndoLastWaterRequest{}); err != nil || none.GetRemovedMl() != 0 {
		t.Errorf("nothing typed in to undo: %+v %v", none, err)
	}

	// Deleting answers with the water of that entry's day.
	y, err := e.water.AddWater(e.ctx, &hzv1.AddWaterRequest{Ml: 500, DrunkAt: timestamppb.New(e.local(1, 20, 0))})
	if err != nil {
		t.Fatal(err)
	}
	del, err := e.water.DeleteWater(e.ctx, &hzv1.DeleteWaterRequest{WaterId: y.GetEntry().GetId()})
	if err != nil || del.GetWater().GetDate().GetDay() != 19 || del.GetWater().GetMl() != 0 {
		t.Errorf("delete %+v %v", del, err)
	}
	other := e.newUser("Europe/Moscow")
	foreign, _, err := e.store.AddWaterEntry(e.ctx, other, 100, e.now, "manual", "")
	if err != nil {
		t.Fatal(err)
	}
	_, err = e.water.DeleteWater(e.ctx, &hzv1.DeleteWaterRequest{WaterId: foreign.ID})
	wantDiaryCode(t, err, codes.NotFound)

	for _, bad := range []*hzv1.AddWaterRequest{
		{Ml: 5}, {Ml: 5001},
		{Ml: 250, DrunkAt: timestamppb.New(e.now.Add(2 * time.Hour))},
		{Ml: 250, DrunkAt: timestamppb.New(e.now.AddDate(-2, 0, 0))},
	} {
		_, err := e.water.AddWater(e.ctx, bad)
		wantDiaryCode(t, err, codes.InvalidArgument)
	}
	_, err = e.water.AddWater(e.ctx, &hzv1.AddWaterRequest{Ml: 5001})
	if st, _ := status.FromError(err); st.Message() != "Воду записываю от 10 до 5\u202f000\u00a0мл за раз." {
		t.Errorf("message %q", st.Message())
	}
}
