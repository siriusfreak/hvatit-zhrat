package rpc

import (
	"math"
	"strings"
	"testing"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/types/known/timestamppb"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
)

func TestActivityKindsAndQuote(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	kinds, err := e.activity.ListActivityKinds(e.ctx, &hzv1.ListActivityKindsRequest{})
	if err != nil || len(kinds.GetKinds()) != len(profile.Activities()) {
		t.Fatalf("kinds %+v %v", kinds, err)
	}
	units := map[string]hzv1.ActivityUnit{}
	for _, k := range kinds.GetKinds() {
		units[k.GetKind()] = k.GetUnit()
		if (k.GetKind() == "walk" || k.GetKind() == "run") != k.GetSupportsIncline() && k.GetKind() != "walk_fast" {
			t.Errorf("%s supports incline: %v", k.GetKind(), k.GetSupportsIncline())
		}
	}
	if units["walk"] != hzv1.ActivityUnit_ACTIVITY_UNIT_DISTANCE || units["stairs"] != hzv1.ActivityUnit_ACTIVITY_UNIT_FLOORS ||
		units["strength"] != hzv1.ActivityUnit_ACTIVITY_UNIT_TIME {
		t.Errorf("units %v", units)
	}

	// No weight, no honest numbers.
	var md metadata.MD
	_, err = e.activity.QuoteActivity(e.ctx, &hzv1.QuoteActivityRequest{Kind: "walk", Amount: &hzv1.ActivityAmount{Minutes: 30}}, grpc.Trailer(&md))
	wantDiaryCode(t, err, codes.FailedPrecondition)
	if diaryReason(md) != "NO_WEIGHT" {
		t.Errorf("reason %q", diaryReason(md))
	}

	e.setProfile()
	if err := e.store.AddDayAdjustmentOn(e.ctx, e.uid(), e.today(), -300, "carry:x"); err != nil {
		t.Fatal(err)
	}
	if err := e.store.AddDayAdjustmentOn(e.ctx, e.uid(), e.today().AddDate(0, 0, 1), -200, "carry:x"); err != nil {
		t.Fatal(err)
	}
	q, err := e.activity.QuoteActivity(e.ctx, &hzv1.QuoteActivityRequest{Kind: "walk_fast", Amount: &hzv1.ActivityAmount{Minutes: 60}})
	if err != nil {
		t.Fatal(err)
	}
	walkFast, _ := profile.ActivityByKind("walk_fast")
	if q.GetKcal() != 286 || q.GetDebtKcal() != 500 || q.GetWouldRepayKcal() != 286 || q.GetTitle() != walkFast.Title() ||
		q.GetToClearDebt().GetMinutes() != int32(profile.MinutesFor(walkFast, 500, 80)) || q.GetToClearDebt().GetKm() == 0 {
		t.Errorf("quote %+v", q)
	}
	// Before the amount is picked: what clears the debt.
	empty, err := e.activity.QuoteActivity(e.ctx, &hzv1.QuoteActivityRequest{Kind: "stairs"})
	if err != nil || empty.GetKcal() != 0 || empty.GetToClearDebt().GetFloors() == 0 {
		t.Errorf("empty quote %+v %v", empty, err)
	}
	// The treadmill: speed and incline re-rate the walk.
	hill, err := e.activity.QuoteActivity(e.ctx, &hzv1.QuoteActivityRequest{Kind: "walk", Amount: &hzv1.ActivityAmount{Minutes: 30}, SpeedKmh: 5, InclinePercent: 15})
	if err != nil || !strings.Contains(hill.GetTitle(), "уклон 15 %") || hill.GetKcal() <= 2*int32(profile.BurnedKcal(diaryKind("walk"), 30, 80)) {
		t.Errorf("uphill %+v %v", hill, err)
	}
	for _, bad := range []*hzv1.QuoteActivityRequest{
		{Kind: "yoga", Amount: &hzv1.ActivityAmount{Minutes: 30}},
		{Kind: "bike", Amount: &hzv1.ActivityAmount{Minutes: 30}, InclinePercent: 5},
		{Kind: "strength", Amount: &hzv1.ActivityAmount{Km: 5}},
		{Kind: "walk", Amount: &hzv1.ActivityAmount{Minutes: 601}},
	} {
		_, err := e.activity.QuoteActivity(e.ctx, bad)
		wantDiaryCode(t, err, codes.InvalidArgument)
	}
}

func diaryKind(kind string) profile.Activity {
	a, ok := profile.ActivityByKind(kind)
	if !ok {
		panic(kind)
	}
	return a
}

// A logged workout repays the debt standing now; deleting it gives that back.
func TestLogAndDeleteActivity(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	e.setProfile()
	if err := e.store.AddDayAdjustmentOn(e.ctx, e.uid(), e.today(), -300, "carry:x"); err != nil {
		t.Fatal(err)
	}
	if err := e.store.AddDayAdjustmentOn(e.ctx, e.uid(), e.today().AddDate(0, 0, 1), -200, "carry:x"); err != nil {
		t.Fatal(err)
	}
	logged, err := e.activity.LogActivity(e.ctx, &hzv1.LogActivityRequest{Kind: "walk_fast", Amount: &hzv1.ActivityAmount{Km: 6.5}})
	if err != nil {
		t.Fatal(err)
	}
	if logged.GetEarnedKcal() != 286 || logged.GetRepaidKcal() != 286 || logged.GetDebtLeftKcal() != 214 ||
		logged.GetEntry().GetMinutes() != 60 || logged.GetEntry().GetKm() != 6.5 || logged.GetEntry().GetCreditedKcal() != 286 ||
		!strings.Contains(strings.ReplaceAll(logged.GetMessage(), "\u00a0", " "), "Осталось долга 214") {
		t.Errorf("logged %+v", logged)
	}
	// Three days ago: into the journal, not against today's debt.
	old, err := e.activity.LogActivity(e.ctx, &hzv1.LogActivityRequest{Kind: "bike", Amount: &hzv1.ActivityAmount{Minutes: 45},
		DoneAt: timestamppb.New(e.local(3, 18, 0))})
	if err != nil || old.GetRepaidKcal() != 0 || old.GetDebtLeftKcal() != 214 || !strings.Contains(old.GetMessage(), "не засчитываю") {
		t.Errorf("old workout %+v %v", old, err)
	}
	list, err := e.activity.ListActivities(e.ctx, &hzv1.ListActivitiesRequest{})
	if err != nil || len(list.GetEntries()) != 2 || list.GetEntries()[0].GetId() != logged.GetEntry().GetId() {
		t.Fatalf("list %+v %v", list, err)
	}

	del, err := e.activity.DeleteActivity(e.ctx, &hzv1.DeleteActivityRequest{ActivityId: logged.GetEntry().GetId()})
	if err != nil || del.GetDebtKcal() != 500 {
		t.Errorf("delete %+v %v", del, err)
	}
	_, err = e.activity.DeleteActivity(e.ctx, &hzv1.DeleteActivityRequest{ActivityId: logged.GetEntry().GetId()})
	wantDiaryCode(t, err, codes.NotFound)

	_, err = e.activity.LogActivity(e.ctx, &hzv1.LogActivityRequest{Kind: "walk", Amount: &hzv1.ActivityAmount{Minutes: 30},
		DoneAt: timestamppb.New(e.now.Add(3 * time.Hour))})
	wantDiaryCode(t, err, codes.InvalidArgument)
}

// Workouts from Apple Health: measured energy ×0.85, MET maths without it, the older one paying
// first, never more than the debt, and a repeat changes nothing.
func TestImportWorkouts(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	e.setProfile()
	if err := e.store.AddDayAdjustmentOn(e.ctx, e.uid(), e.today(), -500, "carry:x"); err != nil {
		t.Fatal(err)
	}
	apple := hzv1.DataSource_DATA_SOURCE_APPLE_HEALTH
	ws := []*hzv1.HealthWorkout{
		{ExternalId: "HK-RUN", Start: timestamppb.New(e.now.Add(-2 * time.Hour)), End: timestamppb.New(e.now.Add(-90 * time.Minute)),
			ActivityType: "HKWorkoutActivityTypeRunning", ActiveKcal: 312.5, DistanceKm: 5.1, Source: apple},
		{ExternalId: "HK-BIKE", Start: timestamppb.New(e.now.Add(-5 * time.Hour)), End: timestamppb.New(e.now.Add(-4 * time.Hour)),
			ActivityType: "cycling", DistanceKm: 20, Source: apple},
		{ExternalId: "HK-YOGA", Start: timestamppb.New(e.now.Add(-26 * time.Hour)), End: timestamppb.New(e.now.Add(-25 * time.Hour)),
			ActivityType: "yoga", Title: "Утренняя йога", Source: apple},
		{ExternalId: "HK-FUTURE", Start: timestamppb.New(e.now.Add(5 * time.Hour)), End: timestamppb.New(e.now.Add(6 * time.Hour)),
			ActivityType: "running", ActiveKcal: 100, Source: apple},
	}
	resp, err := e.activity.ImportWorkouts(e.ctx, &hzv1.ImportWorkoutsRequest{Workouts: ws})
	if err != nil {
		t.Fatal(err)
	}
	bike := int32(profile.BurnedKcal(diaryKind("bike"), 60, 80)) // 414: the older workout pays first
	if resp.GetImported() != 3 || resp.GetDuplicates() != 0 || resp.GetRepaidKcal() != 500 || resp.GetDebtLeftKcal() != 0 || bike != 414 {
		t.Fatalf("import %+v (bike %d)", resp, bike)
	}
	list, err := e.activity.ListActivities(e.ctx, &hzv1.ListActivitiesRequest{})
	if err != nil {
		t.Fatal(err)
	}
	byExt := map[string]*hzv1.ActivityEntry{}
	for _, a := range list.GetEntries() {
		byExt[a.GetExternalId()] = a
	}
	run, bk, yoga := byExt["HK-RUN"], byExt["HK-BIKE"], byExt["HK-YOGA"]
	if run.GetKcal() != 266 || run.GetCreditedKcal() != 86 || run.GetMinutes() != 30 || run.GetKind() != "run" || run.GetKm() != 5.1 ||
		run.GetSource() != apple || run.GetTitle() != "Бег" {
		t.Errorf("run %+v", run)
	}
	if bk.GetKcal() != 414 || bk.GetCreditedKcal() != 414 || bk.GetKind() != "bike" {
		t.Errorf("bike %+v", bk)
	}
	if yoga.GetKcal() != 0 || yoga.GetKind() != "other" || yoga.GetTitle() != "Утренняя йога" {
		t.Errorf("yoga %+v", yoga)
	}
	again, err := e.activity.ImportWorkouts(e.ctx, &hzv1.ImportWorkoutsRequest{Workouts: ws})
	if err != nil || again.GetImported() != 0 || again.GetDuplicates() != 3 || again.GetRepaidKcal() != 0 {
		t.Errorf("repeat %+v %v", again, err)
	}

	// Only a malformed batch is refused; the app would send it again on every sync.
	for _, bad := range [][]*hzv1.HealthWorkout{
		{{ExternalId: "x", Start: timestamppb.New(e.now), Source: hzv1.DataSource_DATA_SOURCE_MANUAL}},
		{{Start: timestamppb.New(e.now), Source: apple}},
		{{ExternalId: "x", Source: apple}},
		make([]*hzv1.HealthWorkout, 201),
	} {
		_, err := e.activity.ImportWorkouts(e.ctx, &hzv1.ImportWorkoutsRequest{Workouts: bad})
		wantDiaryCode(t, err, codes.InvalidArgument)
	}
	_, err = e.activity.ImportWorkouts(e.ctx, &hzv1.ImportWorkoutsRequest{Workouts: make([]*hzv1.HealthWorkout, 201)})
	if st, _ := status.FromError(err); !strings.Contains(st.Message(), "200 тренировок") {
		t.Errorf("message %q", st.Message())
	}
}

// One impossible workout in a batch (a multi-day tour as one session, a broken record) is skipped, and
// the others are stored; an impossible distance is dropped and the workout kept.
func TestImportWorkoutsSkipsImpossibleOnes(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	e.setProfile()
	apple := hzv1.DataSource_DATA_SOURCE_APPLE_HEALTH
	at := func(h time.Duration) *timestamppb.Timestamp { return timestamppb.New(e.now.Add(h)) }
	resp, err := e.activity.ImportWorkouts(e.ctx, &hzv1.ImportWorkoutsRequest{Workouts: []*hzv1.HealthWorkout{
		{ExternalId: "HK-RUN", Start: at(-3 * time.Hour), End: at(-150 * time.Minute), ActivityType: "running", ActiveKcal: 300, DistanceKm: 5, Source: apple},
		{ExternalId: "HK-TOUR", Start: at(-60 * time.Hour), End: at(-2 * time.Hour), ActivityType: "cycling", ActiveKcal: 21000, DistanceKm: 1200, Source: apple},
		{ExternalId: "HK-NAN", Start: at(-5 * time.Hour), End: at(-4 * time.Hour), ActivityType: "cycling", ActiveKcal: math.NaN(), Source: apple},
		{ExternalId: "HK-GPS", Start: at(-7 * time.Hour), End: at(-6 * time.Hour), ActivityType: "walking", ActiveKcal: 200, DistanceKm: 5000, Source: apple},
	}})
	if err != nil || resp.GetImported() != 2 || resp.GetDuplicates() != 0 {
		t.Fatalf("import %+v %v", resp, err)
	}
	list, err := e.activity.ListActivities(e.ctx, &hzv1.ListActivitiesRequest{})
	if err != nil || len(list.GetEntries()) != 2 {
		t.Fatalf("list %+v %v", list, err)
	}
	byExt := map[string]*hzv1.ActivityEntry{}
	for _, a := range list.GetEntries() {
		byExt[a.GetExternalId()] = a
	}
	if byExt["HK-RUN"].GetKm() != 5 || byExt["HK-GPS"].GetKm() != 0 || byExt["HK-GPS"].GetKcal() != 170 {
		t.Errorf("stored %+v", byExt)
	}
}

// A workout from Health deleted in the app stays deleted: the next sync re-reads the last days of the
// store and sends it again, and it neither comes back nor pays the debt a second time.
func TestDeletedHealthWorkoutStaysDeleted(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	e.setProfile()
	if err := e.store.AddDayAdjustmentOn(e.ctx, e.uid(), e.today(), -400, "carry:x"); err != nil {
		t.Fatal(err)
	}
	ws := []*hzv1.HealthWorkout{{ExternalId: "HK-RUN-1", Start: timestamppb.New(e.now.Add(-2 * time.Hour)),
		End: timestamppb.New(e.now.Add(-90 * time.Minute)), ActivityType: "running", ActiveKcal: 300, DistanceKm: 5,
		Source: hzv1.DataSource_DATA_SOURCE_APPLE_HEALTH}}
	first, err := e.activity.ImportWorkouts(e.ctx, &hzv1.ImportWorkoutsRequest{Workouts: ws})
	if err != nil || first.GetImported() != 1 || first.GetRepaidKcal() != 255 || first.GetDebtLeftKcal() != 145 {
		t.Fatalf("import %+v %v", first, err)
	}
	list, _ := e.activity.ListActivities(e.ctx, &hzv1.ListActivitiesRequest{})
	if len(list.GetEntries()) != 1 {
		t.Fatalf("list %+v", list)
	}
	del, err := e.activity.DeleteActivity(e.ctx, &hzv1.DeleteActivityRequest{ActivityId: list.GetEntries()[0].GetId()})
	if err != nil || del.GetDebtKcal() != 400 {
		t.Fatalf("delete %+v %v", del, err)
	}
	again, err := e.activity.ImportWorkouts(e.ctx, &hzv1.ImportWorkoutsRequest{Workouts: ws})
	if err != nil || again.GetImported() != 0 || again.GetDuplicates() != 1 || again.GetRepaidKcal() != 0 || again.GetDebtLeftKcal() != 400 {
		t.Errorf("re-import %+v %v", again, err)
	}
	if list, _ := e.activity.ListActivities(e.ctx, &hzv1.ListActivitiesRequest{}); len(list.GetEntries()) != 0 {
		t.Errorf("the deleted workout is back: %+v", list)
	}
	if day, _ := e.diary.GetDay(e.ctx, &hzv1.GetDayRequest{}); len(day.GetDay().GetActivities()) != 0 {
		t.Errorf("the day shows it: %+v", day.GetDay().GetActivities())
	}
	_, err = e.activity.DeleteActivity(e.ctx, &hzv1.DeleteActivityRequest{ActivityId: list.GetEntries()[0].GetId()})
	wantDiaryCode(t, err, codes.NotFound)
}
