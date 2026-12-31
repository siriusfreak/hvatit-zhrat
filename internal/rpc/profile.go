package rpc

import (
	"context"
	"errors"
	"math"
	"time"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/views"
)

// profileServer implements hzv1.ProfileServiceServer: the body profile and the daily targets computed
// from it (Mifflin–St Jeor × activity × goal, internal/profile), or set by hand.
type profileServer struct {
	hzv1.UnimplementedProfileServiceServer
	d *Deps
}

func NewProfileServer(d *Deps) hzv1.ProfileServiceServer { return &profileServer{d: d} }

func protoSex(g string) hzv1.Sex {
	switch g {
	case "m":
		return hzv1.Sex_SEX_MALE
	case "f":
		return hzv1.Sex_SEX_FEMALE
	}
	return hzv1.Sex_SEX_UNSPECIFIED
}

func protoGoal(g string) hzv1.Goal {
	switch g {
	case "lose_mild":
		return hzv1.Goal_GOAL_LOSE_MILD
	case "lose":
		return hzv1.Goal_GOAL_LOSE
	case "lose_hard":
		return hzv1.Goal_GOAL_LOSE_HARD
	case "maintain":
		return hzv1.Goal_GOAL_MAINTAIN
	case "gain":
		return hzv1.Goal_GOAL_GAIN
	}
	return hzv1.Goal_GOAL_UNSPECIFIED
}

// profileFromProto maps the API profile onto the stored one; unknown enums become "" (refused later).
func profileFromProto(p *hzv1.Profile) domain.Profile {
	out := domain.Profile{
		HeightCM: int(p.GetHeightCm()),
		WeightKG: p.GetWeightKg(),
		Age:      int(p.GetAge()),
		Activity: p.GetActivityPal(),
	}
	switch p.GetSex() {
	case hzv1.Sex_SEX_MALE:
		out.Gender = "m"
	case hzv1.Sex_SEX_FEMALE:
		out.Gender = "f"
	}
	switch p.GetGoal() {
	case hzv1.Goal_GOAL_LOSE_MILD:
		out.Goal = "lose_mild"
	case hzv1.Goal_GOAL_LOSE:
		out.Goal = "lose"
	case hzv1.Goal_GOAL_LOSE_HARD:
		out.Goal = "lose_hard"
	case hzv1.Goal_GOAL_MAINTAIN:
		out.Goal = "maintain"
	case hzv1.Goal_GOAL_GAIN:
		out.Goal = "gain"
	}
	return views.NormalizeProfile(out)
}

func protoDailyTargets(t domain.DailyTargets) *hzv1.DailyTargets {
	return &hzv1.DailyTargets{Kcal: int32(t.Kcal), ProteinG: int32(t.ProteinG), FatG: int32(t.FatG), CarbsG: int32(t.CarbsG)}
}

func protoDerived(d views.Derived) *hzv1.DerivedTargets {
	return &hzv1.DerivedTargets{
		Targets: protoDailyTargets(d.Targets), BmrKcal: int32(d.BMR), TdeeKcal: int32(d.TDEE),
		FiberGoalG: int32(d.FiberGoalG), WaterGoalMl: int32(d.WaterGoalML), Explanation: d.Explanation,
	}
}

// protoProfileView is the profile screen: what is stored, the targets in force, and — for a complete
// profile — what it gives (which differs from the targets after SetManualTargets).
func protoProfileView(u postgres.AppUser) *hzv1.ProfileView {
	p := u.Profile
	set := p.IsSet()
	activity := p.Activity
	if set {
		activity = views.ActivityOrDefault(activity) // rows from before the activity question
	}
	out := &hzv1.ProfileView{
		Profile: &hzv1.Profile{
			HeightCm: int32(p.HeightCM), WeightKg: p.WeightKG, Age: int32(p.Age), Sex: protoSex(p.Gender),
			Goal: protoGoal(p.Goal), ActivityPal: activity, WeightFromHealth: u.WeightFromHealth,
		},
		ProfileSet: set,
		Targets:    protoDailyTargets(u.Targets),
		TargetsSet: u.Targets.IsSet(),
		Timezone:   u.Timezone,
		Derived:    &hzv1.DerivedTargets{},
	}
	if set {
		out.Derived = protoDerived(views.DeriveTargets(p))
	}
	return out
}

// checkedProfile reads and validates a profile argument.
func checkedProfile(ctx context.Context, p *hzv1.Profile) (domain.Profile, error) {
	if p == nil {
		return domain.Profile{}, diaryInvalid(i18n.Tr(ctx, "Заполните профиль: рост, вес, возраст, пол, активность и цель.", "Fill in the profile: height, weight, age, sex, activity and goal."))
	}
	prof := profileFromProto(p)
	var perr *views.ProfileError
	if err := views.ValidateProfile(prof); errors.As(err, &perr) {
		return domain.Profile{}, diaryInvalid(pickEn(ctx, perr.Msg, perr.En))
	} else if err != nil {
		return domain.Profile{}, diaryInvalid(err.Error())
	}
	return prof, nil
}

func (s *profileServer) view(ctx context.Context, dc diaryCall) (*hzv1.ProfileView, error) {
	u, err := dc.user(ctx, s.d)
	if err != nil {
		return nil, err
	}
	return protoProfileView(u), nil
}

func (s *profileServer) GetProfile(ctx context.Context, _ *hzv1.GetProfileRequest) (*hzv1.GetProfileResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	v, err := s.view(ctx, dc)
	if err != nil {
		return nil, err
	}
	return &hzv1.GetProfileResponse{View: v}, nil
}

// UpdateProfile saves the profile with the targets it gives, as the bot's wizard does: a later edit
// replaces manual targets. A new weight is also a weighing typed in now (the history shows it, and a
// Health sample measured earlier does not override it). Switching weight_from_health on takes the
// newest weighing as the weight when it comes from the health store.
func (s *profileServer) UpdateProfile(ctx context.Context, req *hzv1.UpdateProfileRequest) (*hzv1.UpdateProfileResponse, error) {
	p, err := checkedProfile(ctx, req.GetProfile())
	if err != nil {
		return nil, err
	}
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	u, err := dc.user(ctx, s.d)
	if err != nil {
		return nil, err
	}
	fromHealth := req.GetProfile().GetWeightFromHealth()
	var weighedAt time.Time
	switch {
	case math.Abs(p.WeightKG-u.Profile.WeightKG) >= 0.05:
		weighedAt = dc.now
	case fromHealth && !u.WeightFromHealth:
		latest, ok, err := s.d.Store.LatestWeight(ctx, dc.c.UserID)
		if err != nil {
			return nil, diaryStoreErr(ctx, s.d, "latest weight", err)
		}
		if ok && isHealthDBSource(latest.Source) {
			p.WeightKG = latest.Kg
		}
	}
	t := views.DeriveTargets(p).Targets
	if err := s.d.Store.SaveProfile(ctx, dc.c.UserID, p, t, fromHealth, weighedAt); err != nil {
		return nil, diaryStoreErr(ctx, s.d, "save profile", err)
	}
	v, err := s.view(ctx, dc)
	if err != nil {
		return nil, err
	}
	return &hzv1.UpdateProfileResponse{View: v}, nil
}

func (s *profileServer) PreviewTargets(ctx context.Context, req *hzv1.PreviewTargetsRequest) (*hzv1.PreviewTargetsResponse, error) {
	if _, err := MustCaller(ctx); err != nil {
		return nil, err
	}
	p, err := checkedProfile(ctx, req.GetProfile())
	if err != nil {
		return nil, err
	}
	return &hzv1.PreviewTargetsResponse{Derived: protoDerived(views.DeriveTargets(p))}, nil
}

// SetManualTargets is the bot's `/profile 2200 150 70 250`.
func (s *profileServer) SetManualTargets(ctx context.Context, req *hzv1.SetManualTargetsRequest) (*hzv1.SetManualTargetsResponse, error) {
	t := domain.DailyTargets{
		Kcal: int(req.GetTargets().GetKcal()), ProteinG: int(req.GetTargets().GetProteinG()),
		FatG: int(req.GetTargets().GetFatG()), CarbsG: int(req.GetTargets().GetCarbsG()),
	}
	var perr *views.ProfileError
	if err := views.ValidateManualTargets(t); errors.As(err, &perr) {
		return nil, diaryInvalid(pickEn(ctx, perr.Msg, perr.En))
	}
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	if err := s.d.Store.SetTargets(ctx, dc.c.UserID, t); err != nil {
		return nil, diaryStoreErr(ctx, s.d, "set targets", err)
	}
	v, err := s.view(ctx, dc)
	if err != nil {
		return nil, err
	}
	return &hzv1.SetManualTargetsResponse{View: v}, nil
}
