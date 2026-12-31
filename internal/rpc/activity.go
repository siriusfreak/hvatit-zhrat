package rpc

import (
	"context"
	"errors"
	"math"
	"sort"
	"strings"
	"unicode/utf8"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/views"
)

// activityServer implements hzv1.ActivityServiceServer: workouts that repay the bank's debt (the bot's
// /burn and the agent's log_activity), and workouts imported from Apple Health / Health Connect.
type activityServer struct {
	hzv1.UnimplementedActivityServiceServer
	d *Deps
}

func NewActivityServer(d *Deps) hzv1.ActivityServiceServer { return &activityServer{d: d} }

const (
	maxImportWorkouts = 200
	maxExternalIDLen  = 200
	// What one imported workout can plausibly be: beyond it the record is broken or a multi-day tour.
	maxWorkoutActiveKcal = 20000
	maxWorkoutKm         = 1000
)

func (s *activityServer) ListActivityKinds(ctx context.Context, _ *hzv1.ListActivityKindsRequest) (*hzv1.ListActivityKindsResponse, error) {
	out := &hzv1.ListActivityKindsResponse{}
	for _, a := range profile.Activities() {
		unit := hzv1.ActivityUnit_ACTIVITY_UNIT_TIME
		switch a.Unit() {
		case profile.UnitDistance:
			unit = hzv1.ActivityUnit_ACTIVITY_UNIT_DISTANCE
		case profile.UnitFloors:
			unit = hzv1.ActivityUnit_ACTIVITY_UNIT_FLOORS
		}
		out.Kinds = append(out.Kinds, &hzv1.ActivityKind{
			Kind: a.Kind, Name: activityName(ctx, a), Emoji: a.Emoji, Met: a.MET, SpeedKmh: a.SpeedKmh, Unit: unit,
			Title: activityTitle(ctx, a), SupportsIncline: views.SupportsIncline(a.Kind),
		})
	}
	return out, nil
}

// resolveActivity reads kind, amount, speed and incline; a refusal is INVALID_ARGUMENT with its reason.
func resolveActivity(ctx context.Context, kind string, a *hzv1.ActivityAmount, speed, incline float64, allowEmpty bool) (profile.Activity, int, error) {
	act, minutes, err := views.ResolveActivity(views.ActivityInput{
		Kind:           kind,
		Amount:         views.Amount{Minutes: int(a.GetMinutes()), Km: a.GetKm(), Floors: int(a.GetFloors())},
		SpeedKmh:       speed,
		InclinePercent: incline,
	}, allowEmpty)
	var refusal *views.ActivityError
	switch {
	case errors.Is(err, views.ErrUnknownActivity):
		return act, 0, diaryInvalid(i18n.Tr(ctx, "Не знаю такую активность — выберите из списка.", "I don't know that activity — pick one from the list."))
	case errors.As(err, &refusal):
		return act, 0, diaryInvalid(pickEn(ctx, refusal.Msg, refusal.En))
	case err != nil:
		return act, 0, diaryInvalid(err.Error())
	}
	return act, minutes, nil
}

// activityUser is the caller with the body weight the maths needs.
func activityUser(ctx context.Context, d *Deps, dc diaryCall) (postgres.AppUser, error) {
	u, err := dc.user(ctx, d)
	if err != nil {
		return postgres.AppUser{}, err
	}
	if u.Profile.WeightKG <= 0 {
		return postgres.AppUser{}, diaryNoWeight(ctx)
	}
	return u, nil
}

func protoAmount(a views.Amount) *hzv1.ActivityAmount {
	return &hzv1.ActivityAmount{Minutes: int32(a.Minutes), Km: a.Km, Floors: int32(a.Floors)}
}

func (s *activityServer) QuoteActivity(ctx context.Context, req *hzv1.QuoteActivityRequest) (*hzv1.QuoteActivityResponse, error) {
	act, minutes, err := resolveActivity(ctx, req.GetKind(), req.GetAmount(), req.GetSpeedKmh(), req.GetInclinePercent(), true)
	if err != nil {
		return nil, err
	}
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	u, err := activityUser(ctx, s.d, dc)
	if err != nil {
		return nil, err
	}
	debt, _, err := currentDebt(ctx, s.d, dc)
	if err != nil {
		return nil, err
	}
	q := views.Quote(act, minutes, u.Profile.WeightKG, debt)
	return &hzv1.QuoteActivityResponse{
		Minutes: int32(q.Minutes), Kcal: int32(q.Kcal), DebtKcal: int32(q.DebtKcal),
		WouldRepayKcal: int32(q.WouldRepayKcal), ToClearDebt: protoAmount(q.ToClearDebt), Title: activityTitle(ctx, act),
	}, nil
}

func (s *activityServer) LogActivity(ctx context.Context, req *hzv1.LogActivityRequest) (*hzv1.LogActivityResponse, error) {
	act, minutes, err := resolveActivity(ctx, req.GetKind(), req.GetAmount(), req.GetSpeedKmh(), req.GetInclinePercent(), false)
	if err != nil {
		return nil, err
	}
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	doneAt, err := dc.instant(req.GetDoneAt())
	if err != nil {
		return nil, err
	}
	u, err := activityUser(ctx, s.d, dc)
	if err != nil {
		return nil, err
	}
	earned := profile.BurnedKcal(act, minutes, u.Profile.WeightKG)
	if earned <= 0 {
		return nil, diaryInvalid(i18n.Tr(ctx, "Слишком мало, чтобы что-то записать.", "Too little to log anything."))
	}
	debt, horizon, err := currentDebt(ctx, s.d, dc)
	if err != nil {
		return nil, err
	}
	km := req.GetAmount().GetKm()
	if req.GetAmount().GetMinutes() > 0 || km <= 0 {
		km = profile.DistanceKm(act, minutes)
	}
	// A workout pays the debt standing now only when it is recent (since yesterday, as the bot credits
	// pending ones); an older one is the journal only — it still counts in the weight estimate.
	recent := !doneAt.Before(views.RepayWindowStart(dc.now))
	var repay *postgres.Repay
	if recent && debt > 0 {
		repay = &postgres.Repay{Today: dc.today(), Horizon: horizon}
	}
	e, _, err := s.d.Store.RecordActivity(ctx, dc.c.UserID, postgres.ActivityEntry{
		DoneAt: doneAt, Kind: act.Kind, Title: activityTitle(ctx, act), Minutes: minutes, Kcal: earned,
		Source: "manual", Km: math.Round(km*100) / 100,
	}, repay)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "log activity", err)
	}
	msg := activityMessage(ctx, earned, e.CreditedKcal, debt)
	if !recent && debt > 0 {
		msg = i18n.Trf(ctx, "Записал %s движения. Тренировка раньше вчерашнего дня, поэтому в долг не засчитываю, но в расчёт веса она войдёт.", "Logged %s of activity. The workout is older than yesterday, so it doesn't count toward the debt, but it does count toward your weight estimate.",
			i18n.From(ctx).Unit(earned, "ккал", "kcal"))
	}
	return &hzv1.LogActivityResponse{
		Entry: protoActivityEntry(e), EarnedKcal: int32(earned), RepaidKcal: int32(e.CreditedKcal),
		DebtLeftKcal: int32(max(debt-e.CreditedKcal, 0)), Message: msg,
	}, nil
}

func (s *activityServer) ListActivities(ctx context.Context, req *hzv1.ListActivitiesRequest) (*hzv1.ListActivitiesResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	from, to, err := dc.span(req.GetFrom(), req.GetTo(), 30, diaryMaxRangeDays)
	if err != nil {
		return nil, err
	}
	start, _ := dc.bounds(from)
	_, end := dc.bounds(to)
	list, err := s.d.Store.ActivitiesBetween(ctx, dc.c.UserID, start, end)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "list activities", err)
	}
	out := &hzv1.ListActivitiesResponse{Entries: make([]*hzv1.ActivityEntry, 0, len(list))}
	for _, e := range list {
		out.Entries = append(out.Entries, protoActivityEntry(e))
	}
	return out, nil
}

func (s *activityServer) DeleteActivity(ctx context.Context, req *hzv1.DeleteActivityRequest) (*hzv1.DeleteActivityResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	if _, _, err := s.d.Store.DeleteActivity(ctx, dc.c.UserID, req.GetActivityId()); err != nil {
		return nil, diaryStoreErr(ctx, s.d, "delete activity", err)
	}
	debt, _, err := currentDebt(ctx, s.d, dc)
	if err != nil {
		return nil, err
	}
	return &hzv1.DeleteActivityResponse{DebtKcal: int32(debt)}, nil
}

// ImportWorkouts records workouts read from a health store, once per (source, external id) — a workout
// deleted in the app stays deleted. Measured active energy is credited ×0.85, otherwise the MET maths
// of the mapped kind; a recent workout pays the debt standing now, and never more than it. Only a
// malformed batch is refused (the app keeps its cursor and would send it again on every sync); a
// workout that cannot be told apart from noise (no duration and no energy), one from the future and one
// with impossible energy are skipped and logged, an impossible distance is dropped.
func (s *activityServer) ImportWorkouts(ctx context.Context, req *hzv1.ImportWorkoutsRequest) (*hzv1.ImportWorkoutsResponse, error) {
	ws := req.GetWorkouts()
	if len(ws) > maxImportWorkouts {
		return nil, diaryInvalid(i18n.Trf(ctx, "Не больше %s тренировок за раз.", "No more than %s workouts at once.", i18n.From(ctx).Int(maxImportWorkouts)))
	}
	for _, w := range ws {
		switch {
		case strings.TrimSpace(w.GetExternalId()) == "" || utf8.RuneCountInString(w.GetExternalId()) > maxExternalIDLen:
			return nil, diaryInvalid(i18n.Tr(ctx, "У каждой тренировки нужен её идентификатор из Здоровья.", "Every workout needs its ID from Health."))
		case !isHealthSource(w.GetSource()):
			return nil, diaryInvalid(i18n.Tr(ctx, "Тренировки импортируются только из Apple Health или Health Connect.", "Workouts are imported only from Apple Health or Health Connect."))
		case w.GetStart() == nil || w.GetStart().CheckValid() != nil:
			return nil, diaryInvalid(i18n.Tr(ctx, "У каждой тренировки нужно время начала.", "Every workout needs a start time."))
		}
	}
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	u, err := dc.user(ctx, s.d)
	if err != nil {
		return nil, err
	}
	horizon, err := bankHorizon(ctx, s.d, dc, 0)
	if err != nil {
		return nil, err
	}
	// Oldest first, so the earlier workout pays first, as if they had been logged as they happened.
	sorted := append([]*hzv1.HealthWorkout(nil), ws...)
	sort.SliceStable(sorted, func(i, j int) bool { return sorted[i].GetStart().AsTime().Before(sorted[j].GetStart().AsTime()) })

	windowStart := views.RepayWindowStart(dc.now)
	out := &hzv1.ImportWorkoutsResponse{}
	for _, w := range sorted {
		start := w.GetStart().AsTime().In(dc.loc)
		if start.After(dc.now.Add(diaryFutureSlack)) {
			diaryLog(s.d).WarnContext(ctx, "rpc: workout from the future skipped", "user", dc.c.UserID, "start", start)
			continue
		}
		if a := w.GetActiveKcal(); math.IsNaN(a) || a < 0 || a > maxWorkoutActiveKcal {
			// A multi-day tour recorded as one session, or a broken record: no credit can be told from it.
			diaryLog(s.d).WarnContext(ctx, "rpc: workout with impossible energy skipped", "user", dc.c.UserID,
				"external_id", w.GetExternalId(), "active_kcal", a)
			continue
		}
		km := w.GetDistanceKm()
		if math.IsNaN(km) || km < 0 || km > maxWorkoutKm {
			diaryLog(s.d).WarnContext(ctx, "rpc: impossible workout distance dropped", "user", dc.c.UserID,
				"external_id", w.GetExternalId(), "km", km)
			km = 0
		}
		minutes := 0
		if end := w.GetEnd(); end != nil && end.CheckValid() == nil && end.AsTime().After(start) {
			minutes = int(math.Round(end.AsTime().Sub(start).Minutes()))
		}
		minutes = min(minutes, views.MaxWorkoutMinutes)
		kind := views.WorkoutKind(w.GetActivityType())
		kcal := views.WorkoutCredit(w.GetActiveKcal(), kind, minutes, u.Profile.WeightKG)
		if minutes == 0 && kcal == 0 {
			continue
		}
		var repay *postgres.Repay
		if !start.Before(windowStart) {
			repay = &postgres.Repay{Today: dc.today(), Horizon: horizon}
		}
		stored := kind
		if stored == "" {
			stored = "other"
		}
		e, inserted, err := s.d.Store.RecordActivity(ctx, dc.c.UserID, postgres.ActivityEntry{
			DoneAt: start, Kind: stored, Title: workoutTitle(ctx, w.GetTitle(), kind), Minutes: minutes, Kcal: kcal,
			Source: dbDataSource(w.GetSource()), ExternalID: strings.TrimSpace(w.GetExternalId()),
			Km: math.Round(km*100) / 100,
		}, repay)
		if err != nil {
			return nil, diaryStoreErr(ctx, s.d, "import workout", err)
		}
		if !inserted {
			out.Duplicates++
			continue
		}
		out.Imported++
		out.RepaidKcal += int32(e.CreditedKcal)
	}
	debt, _, err := currentDebt(ctx, s.d, dc)
	if err != nil {
		return nil, err
	}
	out.DebtLeftKcal = int32(debt)
	return out, nil
}
