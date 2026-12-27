package rpc

import (
	"strings"
	"testing"

	"google.golang.org/grpc/codes"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
)

// exampleProfile is the notes' example: male, 180 cm, 80 kg, 35 years, ×1.4, «похудеть».
func diaryExampleProfile() *hzv1.Profile {
	return &hzv1.Profile{HeightCm: 180, WeightKg: 80, Age: 35, Sex: hzv1.Sex_SEX_MALE, Goal: hzv1.Goal_GOAL_LOSE, ActivityPal: 1.4}
}

func TestProfileService(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})

	fresh, err := e.profile.GetProfile(e.ctx, &hzv1.GetProfileRequest{})
	if err != nil {
		t.Fatal(err)
	}
	if v := fresh.GetView(); v.GetProfileSet() || v.GetTargetsSet() || v.GetTimezone() != "Europe/Moscow" || v.GetDerived().GetBmrKcal() != 0 {
		t.Errorf("fresh %+v", v)
	}

	// The wizard's numbers: BMR 1755, TDEE 2457, 2088 kcal, P 144 / F 63 / C 237.
	p := diaryExampleProfile()
	p.WeightFromHealth = true
	up, err := e.profile.UpdateProfile(e.ctx, &hzv1.UpdateProfileRequest{Profile: p})
	if err != nil {
		t.Fatal(err)
	}
	v := up.GetView()
	tg := v.GetTargets()
	if !v.GetProfileSet() || !v.GetTargetsSet() || tg.GetKcal() != 2088 || tg.GetProteinG() != 144 || tg.GetFatG() != 63 || tg.GetCarbsG() != 237 {
		t.Errorf("targets %+v", v)
	}
	d := v.GetDerived()
	if d.GetBmrKcal() != 1755 || d.GetTdeeKcal() != 2457 || d.GetFiberGoalG() != 29 || d.GetWaterGoalMl() != 2600 ||
		!strings.Contains(d.GetExplanation(), "Миффлин") || !v.GetProfile().GetWeightFromHealth() || v.GetProfile().GetSex() != hzv1.Sex_SEX_MALE {
		t.Errorf("derived %+v profile %+v", d, v.GetProfile())
	}

	// Pure: the preview saves nothing.
	prev, err := e.profile.PreviewTargets(e.ctx, &hzv1.PreviewTargetsRequest{Profile: &hzv1.Profile{
		HeightCm: 165, WeightKg: 61.5, Age: 42, Sex: hzv1.Sex_SEX_FEMALE, Goal: hzv1.Goal_GOAL_MAINTAIN, ActivityPal: 1.55}})
	if err != nil || prev.GetDerived().GetTargets().GetKcal() == 2088 {
		t.Fatalf("preview %+v %v", prev, err)
	}
	if again, _ := e.profile.GetProfile(e.ctx, &hzv1.GetProfileRequest{}); again.GetView().GetTargets().GetKcal() != 2088 {
		t.Error("PreviewTargets must not save")
	}

	// Manual targets win until the next profile edit; the derived ones stay what the profile gives.
	man, err := e.profile.SetManualTargets(e.ctx, &hzv1.SetManualTargetsRequest{Targets: &hzv1.DailyTargets{Kcal: 2200, ProteinG: 150, FatG: 70, CarbsG: 250}})
	if err != nil || man.GetView().GetTargets().GetKcal() != 2200 || man.GetView().GetDerived().GetTargets().GetKcal() != 2088 {
		t.Errorf("manual %+v %v", man, err)
	}

	for _, bad := range []*hzv1.Profile{
		{HeightCm: 99, WeightKg: 80, Age: 35, Sex: hzv1.Sex_SEX_MALE, Goal: hzv1.Goal_GOAL_LOSE, ActivityPal: 1.4},
		{HeightCm: 180, WeightKg: 301, Age: 35, Sex: hzv1.Sex_SEX_MALE, Goal: hzv1.Goal_GOAL_LOSE, ActivityPal: 1.4},
		{HeightCm: 180, WeightKg: 80, Age: 35, Goal: hzv1.Goal_GOAL_LOSE, ActivityPal: 1.4},
		{HeightCm: 180, WeightKg: 80, Age: 35, Sex: hzv1.Sex_SEX_MALE, ActivityPal: 1.4},
		{HeightCm: 180, WeightKg: 80, Age: 35, Sex: hzv1.Sex_SEX_MALE, Goal: hzv1.Goal_GOAL_LOSE, ActivityPal: 3},
		nil,
	} {
		_, err := e.profile.UpdateProfile(e.ctx, &hzv1.UpdateProfileRequest{Profile: bad})
		wantDiaryCode(t, err, codes.InvalidArgument)
		_, err = e.profile.PreviewTargets(e.ctx, &hzv1.PreviewTargetsRequest{Profile: bad})
		wantDiaryCode(t, err, codes.InvalidArgument)
	}
	_, err = e.profile.SetManualTargets(e.ctx, &hzv1.SetManualTargetsRequest{Targets: &hzv1.DailyTargets{}})
	wantDiaryCode(t, err, codes.InvalidArgument)
}
