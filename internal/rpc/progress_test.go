package rpc

import (
	"slices"
	"strings"
	"testing"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/types/known/timestamppb"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
)

func TestGetReport(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	var md metadata.MD
	_, err := e.progress.GetReport(e.ctx, &hzv1.GetReportRequest{Period: hzv1.Period_PERIOD_WEEK}, grpc.Trailer(&md))
	wantDiaryCode(t, err, codes.FailedPrecondition)
	if diaryReason(md) != "NO_TARGETS" {
		t.Errorf("reason %q", diaryReason(md))
	}
	e.setProfile()
	uid := e.uid()
	e.meal(uid, e.local(3, 13, 0), 2000, 100)
	e.meal(uid, e.local(2, 13, 0), 1900, 100)
	e.meal(uid, e.local(1, 13, 0), 500, 20) // under half the norm: partial
	e.meal(uid, e.local(0, 9, 0), 3000, 20) // today is never in a report
	if _, err := e.activity.LogActivity(e.ctx, &hzv1.LogActivityRequest{Kind: "walk", Amount: &hzv1.ActivityAmount{Minutes: 60},
		DoneAt: timestamppb.New(e.local(2, 18, 0))}); err != nil {
		t.Fatal(err)
	}
	if _, err := e.progress.AddWeight(e.ctx, &hzv1.AddWeightRequest{Kg: 80.4, MeasuredAt: timestamppb.New(e.local(3, 7, 0))}); err != nil {
		t.Fatal(err)
	}
	if _, err := e.progress.AddWeight(e.ctx, &hzv1.AddWeightRequest{Kg: 81, MeasuredAt: timestamppb.New(e.local(30, 7, 0))}); err != nil {
		t.Fatal(err)
	}

	resp, err := e.progress.GetReport(e.ctx, &hzv1.GetReportRequest{Period: hzv1.Period_PERIOD_WEEK})
	if err != nil {
		t.Fatal(err)
	}
	r := resp.GetReport()
	walk := float64(profile.BurnedKcal(diaryKind("walk"), 60, 80))
	maint := profile.Maintenance(domain.Profile{HeightCM: 180, WeightKG: 80, Age: 35, Gender: "m", Goal: "lose", Activity: 1.4})
	wantBalance := (2000 - maint) + (1900 - maint - walk)
	if r.GetDays() != 7 || r.GetLogged() != 3 || r.GetCounted() != 2 || r.GetPartial() != 1 || r.GetMissing() != 4 ||
		r.GetNormKcal() != 2088 || r.GetMaintenanceKcal() != maint || !r.GetHasEstimate() || len(r.GetBars()) != 7 || r.GetWeekly() {
		t.Fatalf("report %+v", r)
	}
	if diff := r.GetBalanceKcal() - wantBalance; diff > 1e-6 || diff < -1e-6 {
		t.Errorf("balance %v, want %v", r.GetBalanceKcal(), wantBalance)
	}
	if r.GetTo().GetDay() != 19 || r.GetFrom().GetDay() != 13 || r.GetBars()[6].GetState() != hzv1.BarState_BAR_STATE_PARTIAL ||
		r.GetBars()[5].GetBurnKcal() != walk {
		t.Errorf("bars %+v", r.GetBars())
	}
	if strings.ContainsAny(r.GetCaption(), "<>") || !strings.Contains(r.GetCaption(), "**Неделя") {
		t.Errorf("caption %q", r.GetCaption())
	}
	if len(resp.GetWeights()) != 1 || resp.GetWeights()[0].GetKg() != 80.4 || resp.GetWeights()[0].GetSource() != hzv1.DataSource_DATA_SOURCE_MANUAL {
		t.Errorf("weights inside the week %+v", resp.GetWeights())
	}
	// Unset is a month.
	month, err := e.progress.GetReport(e.ctx, &hzv1.GetReportRequest{})
	if err != nil || month.GetReport().GetPeriod() != hzv1.Period_PERIOD_MONTH {
		t.Fatalf("month %+v %v", month, err)
	}
	_, err = e.progress.GetReport(e.ctx, &hzv1.GetReportRequest{Period: 99})
	wantDiaryCode(t, err, codes.InvalidArgument)
}

func TestWeightsAndTargets(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	e.setProfile() // 80 kg, typed in at e.now: a weighing too
	t0 := e.now
	weightKg := func() float64 {
		v, err := e.profile.GetProfile(e.ctx, &hzv1.GetProfileRequest{})
		if err != nil {
			t.Fatal(err)
		}
		return v.GetView().GetProfile().GetWeightKg()
	}
	kcalFor := func(kg float64) int32 {
		return int32(profile.Compute(domain.Profile{HeightCM: 180, WeightKG: kg, Age: 35, Gender: "m", Goal: "lose", Activity: 1.4}).Kcal)
	}

	// update_profile: the newest weighing becomes the profile weight, and the targets follow it.
	e.setNow(t0.Add(time.Hour))
	if _, err := e.progress.AddWeight(e.ctx, &hzv1.AddWeightRequest{Kg: 78, UpdateProfile: true}); err != nil {
		t.Fatal(err)
	}
	v, _ := e.profile.GetProfile(e.ctx, &hzv1.GetProfileRequest{})
	if v.GetView().GetProfile().GetWeightKg() != 78 || v.GetView().GetTargets().GetKcal() != kcalFor(78) {
		t.Errorf("profile after the weighing %+v", v.GetView())
	}
	// A weighing dated back behind a newer one goes into the history only.
	if _, err := e.progress.AddWeight(e.ctx, &hzv1.AddWeightRequest{Kg: 85, UpdateProfile: true,
		MeasuredAt: timestamppb.New(t0.AddDate(0, 0, -20))}); err != nil {
		t.Fatal(err)
	}
	if kg := weightKg(); kg != 78 {
		t.Errorf("a back-dated weighing became the profile weight: %v", kg)
	}

	e.setNow(t0.Add(3 * time.Hour))
	apple := hzv1.DataSource_DATA_SOURCE_APPLE_HEALTH
	samples := []*hzv1.WeightSample{
		{ExternalId: "HK-1", MeasuredAt: timestamppb.New(e.now.Add(-48 * time.Hour)), Kg: 77.9, Source: apple},
		{ExternalId: "HK-2", MeasuredAt: timestamppb.New(e.now.Add(-30 * time.Minute)), Kg: 77.4, Source: apple},
		{ExternalId: "HK-KID", MeasuredAt: timestamppb.New(e.now.Add(-time.Hour)), Kg: 18, Source: apple}, // skipped
	}
	// Without weight_from_health the profile stays.
	r, err := e.progress.ReportWeights(e.ctx, &hzv1.ReportWeightsRequest{Samples: samples})
	if err != nil || r.GetAccepted() != 2 || r.GetDuplicates() != 0 || r.GetProfileWeightKg() != 78 || r.GetTargetsChanged() {
		t.Fatalf("report %+v %v", r, err)
	}
	// Switching it on takes the newest weighing, a Health one.
	p := diaryExampleProfile()
	p.WeightKg, p.WeightFromHealth = 78, true
	up, err := e.profile.UpdateProfile(e.ctx, &hzv1.UpdateProfileRequest{Profile: p})
	if err != nil || up.GetView().GetProfile().GetWeightKg() != 77.4 || up.GetView().GetTargets().GetKcal() != kcalFor(77.4) {
		t.Fatalf("weight from health switched on %+v %v", up.GetView(), err)
	}
	// A repeat changes nothing.
	r, err = e.progress.ReportWeights(e.ctx, &hzv1.ReportWeightsRequest{Samples: samples})
	if err != nil || r.GetAccepted() != 0 || r.GetDuplicates() != 2 || r.GetProfileWeightKg() != 77.4 || r.GetTargetsChanged() {
		t.Fatalf("repeat %+v %v", r, err)
	}

	// A weight typed into the profile is not undone by the next sync — an empty one, or one bringing a
	// sample measured before the edit.
	p.WeightKg = 79
	if _, err := e.profile.UpdateProfile(e.ctx, &hzv1.UpdateProfileRequest{Profile: p}); err != nil {
		t.Fatal(err)
	}
	r, err = e.progress.ReportWeights(e.ctx, &hzv1.ReportWeightsRequest{})
	if err != nil || r.GetProfileWeightKg() != 79 || r.GetTargetsChanged() {
		t.Errorf("empty sync %+v %v", r, err)
	}
	r, err = e.progress.ReportWeights(e.ctx, &hzv1.ReportWeightsRequest{Samples: []*hzv1.WeightSample{
		{ExternalId: "HK-LATE", MeasuredAt: timestamppb.New(e.now.Add(-10 * time.Minute)), Kg: 82, Source: apple}}})
	if err != nil || r.GetAccepted() != 1 || r.GetProfileWeightKg() != 79 || r.GetTargetsChanged() || weightKg() != 79 {
		t.Errorf("late sample %+v %v", r, err)
	}
	// A weighing after the edit is the weight again.
	e.setNow(t0.Add(5 * time.Hour))
	r, err = e.progress.ReportWeights(e.ctx, &hzv1.ReportWeightsRequest{Samples: []*hzv1.WeightSample{
		{ExternalId: "HK-NEW", MeasuredAt: timestamppb.New(e.now.Add(-5 * time.Minute)), Kg: 76.8, Source: apple}}})
	if err != nil || r.GetProfileWeightKg() != 76.8 || !r.GetTargetsChanged() {
		t.Errorf("new sample %+v %v", r, err)
	}
	if v, _ := e.profile.GetProfile(e.ctx, &hzv1.GetProfileRequest{}); v.GetView().GetTargets().GetKcal() != kcalFor(76.8) {
		t.Errorf("targets did not follow the weight: %+v", v.GetView().GetTargets())
	}

	// The history, oldest first: the profile's own weighings included.
	list, err := e.progress.ListWeights(e.ctx, &hzv1.ListWeightsRequest{})
	var kgs []float64
	for _, w := range list.GetWeights() {
		kgs = append(kgs, w.GetKg())
	}
	if want := []float64{85, 77.9, 80, 78, 77.4, 82, 79, 76.8}; err != nil || !slices.Equal(kgs, want) {
		t.Errorf("weights %v, want %v (%v)", kgs, want, err)
	}
	for _, bad := range []*hzv1.ReportWeightsRequest{
		{Samples: []*hzv1.WeightSample{{ExternalId: "x", MeasuredAt: timestamppb.New(e.now), Kg: 80, Source: hzv1.DataSource_DATA_SOURCE_MANUAL}}},
		{Samples: []*hzv1.WeightSample{{MeasuredAt: timestamppb.New(e.now), Kg: 80, Source: apple}}},
		{Samples: []*hzv1.WeightSample{{ExternalId: "x", Kg: 80, Source: apple}}},
	} {
		_, err := e.progress.ReportWeights(e.ctx, bad)
		wantDiaryCode(t, err, codes.InvalidArgument)
	}
	_, err = e.progress.AddWeight(e.ctx, &hzv1.AddWeightRequest{Kg: 29})
	wantDiaryCode(t, err, codes.InvalidArgument)
	if st, _ := status.FromError(err); st.Message() != "Вес — от 30 до 300\u00a0кг." {
		t.Errorf("message %q", st.Message())
	}
}

func TestReportDailyActivity(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	apple := hzv1.DataSource_DATA_SOURCE_APPLE_HEALTH
	if _, err := e.progress.ReportDailyActivity(e.ctx, &hzv1.ReportDailyActivityRequest{Days: []*hzv1.DailyActivity{
		{Date: diaryDate(e.today()), Steps: 8123, ActiveKcal: 410, Source: apple},
		{Date: diaryDate(e.today().AddDate(0, 0, -1)), Steps: 12000, ActiveKcal: 600, Source: apple},
	}}); err != nil {
		t.Fatal(err)
	}
	day, err := e.diary.GetDay(e.ctx, &hzv1.GetDayRequest{})
	if err != nil || day.GetDay().GetSteps() != 8123 || day.GetDay().GetActiveKcal() != 410 {
		t.Errorf("day %+v %v", day.GetDay(), err)
	}
	// A day the server cannot take is skipped, the rest of the batch goes in: tomorrow (the phone's zone
	// ahead of the profile's), impossible figures.
	if _, err := e.progress.ReportDailyActivity(e.ctx, &hzv1.ReportDailyActivityRequest{Days: []*hzv1.DailyActivity{
		{Date: diaryDate(e.today().AddDate(0, 0, 1)), Steps: 1, Source: apple},
		{Date: diaryDate(e.today().AddDate(0, 0, -2)), Steps: -1, Source: apple},
		{Date: diaryDate(e.today().AddDate(0, 0, -3)), Steps: 300000, Source: apple},
		{Date: diaryDate(e.today()), Steps: 9000, ActiveKcal: 450, Source: apple},
	}}); err != nil {
		t.Fatal(err)
	}
	day, err = e.diary.GetDay(e.ctx, &hzv1.GetDayRequest{})
	if err != nil || day.GetDay().GetSteps() != 9000 || day.GetDay().GetActiveKcal() != 450 {
		t.Errorf("day %+v %v", day.GetDay(), err)
	}
	var stored int
	if err := e.db.QueryRow(e.ctx, `SELECT COUNT(*) FROM daily_activity WHERE tg_user_id = $1`, e.uid()).Scan(&stored); err != nil || stored != 2 {
		t.Errorf("stored days %d, want today and yesterday (%v)", stored, err)
	}
	// A malformed batch is refused.
	_, err = e.progress.ReportDailyActivity(e.ctx, &hzv1.ReportDailyActivityRequest{Days: []*hzv1.DailyActivity{{Steps: 1, Source: apple}}})
	wantDiaryCode(t, err, codes.InvalidArgument)
}
