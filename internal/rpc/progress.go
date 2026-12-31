package rpc

import (
	"context"
	"math"
	"strings"
	"time"
	"unicode/utf8"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/progress"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/views"
)

// progressServer implements hzv1.ProgressServiceServer: the bot's charts (calories against the norm,
// the weight the energy balance implies) with the real weight from the health store or typed in.
type progressServer struct {
	hzv1.UnimplementedProgressServiceServer
	d *Deps
}

func NewProgressServer(d *Deps) hzv1.ProgressServiceServer { return &progressServer{d: d} }

const (
	maxWeightSamples = 500
	maxWeightSpan    = 3660 // days of ListWeights
	maxDailySteps    = 200000
	maxDailyActive   = 20000
)

func progressPeriod(p hzv1.Period) (progress.Period, bool) {
	switch p {
	case hzv1.Period_PERIOD_WEEK:
		return progress.Week, true
	case hzv1.Period_PERIOD_TWO_WEEKS:
		return progress.TwoWeeks, true
	case hzv1.Period_PERIOD_THREE_WEEKS:
		return progress.ThreeWeeks, true
	case hzv1.Period_PERIOD_UNSPECIFIED, hzv1.Period_PERIOD_MONTH:
		return progress.Month, true
	case hzv1.Period_PERIOD_TWO_MONTHS:
		return progress.TwoMonths, true
	case hzv1.Period_PERIOD_QUARTER:
		return progress.ThreeMonths, true
	case hzv1.Period_PERIOD_HALF_YEAR:
		return progress.HalfYear, true
	case hzv1.Period_PERIOD_YEAR:
		return progress.Year, true
	}
	return "", false
}

func protoBarState(s progress.State) hzv1.BarState {
	switch s {
	case progress.Counted:
		return hzv1.BarState_BAR_STATE_COUNTED
	case progress.Partial:
		return hzv1.BarState_BAR_STATE_PARTIAL
	}
	return hzv1.BarState_BAR_STATE_EMPTY
}

func protoWeightPoint(w postgres.WeightEntry) *hzv1.WeightPoint {
	return &hzv1.WeightPoint{Id: w.ID, MeasuredAt: Ts(w.MeasuredAt), Kg: w.Kg, Source: protoDataSource(w.Source)}
}

func protoWeights(list []postgres.WeightEntry) []*hzv1.WeightPoint {
	out := make([]*hzv1.WeightPoint, 0, len(list))
	for _, w := range list {
		out = append(out, protoWeightPoint(w))
	}
	return out
}

// GetReport is the bot's /progress for a period, plus the real weighings inside it.
func (s *progressServer) GetReport(ctx context.Context, req *hzv1.GetReportRequest) (*hzv1.GetReportResponse, error) {
	period, ok := progressPeriod(req.GetPeriod())
	if !ok {
		return nil, diaryInvalid(i18n.Tr(ctx, "Неизвестный период.", "Unknown period."))
	}
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	u, err := dc.user(ctx, s.d)
	if err != nil {
		return nil, err
	}
	if !u.Targets.IsSet() {
		return nil, diaryNoTargets(ctx)
	}
	from, to := views.ReportRange(period, dc.today())
	totals, err := s.d.Store.DailyTotalsRange(ctx, dc.c.UserID, dc.zone(), from, to)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "report totals", err)
	}
	days := make([]progress.Day, len(totals))
	for i, t := range totals {
		days[i] = progress.Day{Date: t.Day, Entries: t.Entries, Kcal: t.Kcal, BurnKcal: t.BurnKcal}
	}
	r := views.Report(period, days, u.User)
	if r.Days > 0 { // leading empty days are trimmed in the longer views
		from, to = views.Date(r.From), views.Date(r.To)
	}
	start, _ := dc.bounds(from)
	_, end := dc.bounds(to)
	weights, err := s.d.Store.WeightsBetween(ctx, dc.c.UserID, start, end)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "report weights", err)
	}

	rep := &hzv1.Report{
		Period: req.GetPeriod(), From: protoLocalDate(from), To: protoLocalDate(to),
		NormKcal: r.Norm, MaintenanceKcal: r.Maintenance, ActivityPal: r.Activity,
		Days: int32(r.Days), Logged: int32(r.Logged), Counted: int32(r.Counted), Partial: int32(r.Partial),
		Missing: int32(r.Missing), AvgKcal: r.AvgKcal, BurnKcal: r.Burn, BalanceKcal: r.Balance,
		KgChange: r.KgChange, KgSpread: r.KgSpread, HasEstimate: r.HasEstimate(),
		Caption: views.ReportCaption(r), Weekly: period.Weekly(),
	}
	if rep.Period == hzv1.Period_PERIOD_UNSPECIFIED {
		rep.Period = hzv1.Period_PERIOD_MONTH
	}
	for _, b := range r.Bars {
		rep.Bars = append(rep.Bars, &hzv1.Bar{
			From: protoLocalDate(views.Date(b.From)), To: protoLocalDate(views.Date(b.To)), Kcal: b.Kcal,
			State: protoBarState(b.State), CountedDays: int32(b.Counted), BurnKcal: b.Burn, CumKg: b.CumKg,
		})
	}
	return &hzv1.GetReportResponse{Report: rep, Weights: protoWeights(weights)}, nil
}

func (s *progressServer) ListWeights(ctx context.Context, req *hzv1.ListWeightsRequest) (*hzv1.ListWeightsResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	from, to, err := dc.span(req.GetFrom(), req.GetTo(), 90, maxWeightSpan)
	if err != nil {
		return nil, err
	}
	start, _ := dc.bounds(from)
	_, end := dc.bounds(to)
	list, err := s.d.Store.WeightsBetween(ctx, dc.c.UserID, start, end)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "list weights", err)
	}
	return &hzv1.ListWeightsResponse{Weights: protoWeights(list)}, nil
}

func validWeight(kg float64) bool {
	return !math.IsNaN(kg) && kg >= views.MinWeightKG && kg <= views.MaxWeightKG
}

// recomputeTargets is the bot's wizard after a weight edit.
func recomputeTargets(p domain.Profile) domain.DailyTargets { return views.DeriveTargets(p).Targets }

// weightRangeMsg is the refusal of a weight outside the wizard's range.
func weightRangeMsg(ctx context.Context) string {
	l := i18n.From(ctx)
	return i18n.Trf(ctx, "Вес — от %s до %s.", "Weight is %s to %s.", l.Int(int(views.MinWeightKG)), l.Unit(int(views.MaxWeightKG), "кг", "kg"))
}

// AddWeight records a weighing typed in; with update_profile it also becomes the profile weight and
// the targets are recomputed from it — when it is the newest weighing on record: a weighing dated back
// behind a newer one goes into the history only.
func (s *progressServer) AddWeight(ctx context.Context, req *hzv1.AddWeightRequest) (*hzv1.AddWeightResponse, error) {
	if !validWeight(req.GetKg()) {
		return nil, diaryInvalid(weightRangeMsg(ctx))
	}
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	at, err := dc.instant(req.GetMeasuredAt())
	if err != nil {
		return nil, err
	}
	w, _, err := s.d.Store.AddWeight(ctx, dc.c.UserID, postgres.WeightEntry{MeasuredAt: at, Kg: req.GetKg(), Source: "manual"})
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "add weight", err)
	}
	if req.GetUpdateProfile() {
		if _, _, err := s.d.Store.ApplyLatestWeight(ctx, dc.c.UserID, []int64{w.ID}, false, recomputeTargets); err != nil {
			return nil, diaryStoreErr(ctx, s.d, "profile weight", err)
		}
	}
	return &hzv1.AddWeightResponse{Weight: protoWeightPoint(w)}, nil
}

// ReportWeights stores body-mass samples of a health store, once per (source, external id). With
// weight_from_health a sample this call stored becomes the profile weight, and the targets follow it,
// when it is the newest weighing on record: a repeat, a late sample older than a weighing typed in, or
// an empty call leave the profile alone. A sample outside 30–300 kg is skipped (a child weighed on the
// same scales, a typo in the store).
func (s *progressServer) ReportWeights(ctx context.Context, req *hzv1.ReportWeightsRequest) (*hzv1.ReportWeightsResponse, error) {
	samples := req.GetSamples()
	if len(samples) > maxWeightSamples {
		return nil, diaryInvalid(i18n.Trf(ctx, "Не больше %s взвешиваний за раз.", "No more than %s weigh-ins at once.", i18n.From(ctx).Int(maxWeightSamples)))
	}
	for _, w := range samples {
		switch {
		case strings.TrimSpace(w.GetExternalId()) == "" || utf8.RuneCountInString(w.GetExternalId()) > maxExternalIDLen:
			return nil, diaryInvalid(i18n.Tr(ctx, "У каждого взвешивания нужен его идентификатор из Здоровья.", "Every weigh-in needs its ID from Health."))
		case !isHealthSource(w.GetSource()):
			return nil, diaryInvalid(i18n.Tr(ctx, "Взвешивания импортируются только из Apple Health или Health Connect.", "Weigh-ins are imported only from Apple Health or Health Connect."))
		case w.GetMeasuredAt() == nil || w.GetMeasuredAt().CheckValid() != nil:
			return nil, diaryInvalid(i18n.Tr(ctx, "У каждого взвешивания нужно время.", "Every weigh-in needs a time."))
		}
	}
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	out := &hzv1.ReportWeightsResponse{}
	var stored []int64
	for _, w := range samples {
		at := w.GetMeasuredAt().AsTime()
		if !validWeight(w.GetKg()) || at.After(dc.now.Add(diaryFutureSlack)) {
			diaryLog(s.d).WarnContext(ctx, "rpc: weight sample skipped", "user", dc.c.UserID, "kg", w.GetKg(), "at", at)
			continue
		}
		saved, inserted, err := s.d.Store.AddWeight(ctx, dc.c.UserID, postgres.WeightEntry{
			MeasuredAt: at, Kg: w.GetKg(), Source: dbDataSource(w.GetSource()), ExternalID: strings.TrimSpace(w.GetExternalId()),
		})
		if err != nil {
			return nil, diaryStoreErr(ctx, s.d, "report weight", err)
		}
		if inserted {
			out.Accepted++
			stored = append(stored, saved.ID)
		} else {
			out.Duplicates++
		}
	}
	u, err := dc.user(ctx, s.d)
	if err != nil {
		return nil, err
	}
	out.ProfileWeightKg = u.Profile.WeightKG
	if !u.WeightFromHealth || len(stored) == 0 {
		return out, nil
	}
	pw, _, err := s.d.Store.ApplyLatestWeight(ctx, dc.c.UserID, stored, true, recomputeTargets)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "profile weight", err)
	}
	out.ProfileWeightKg, out.TargetsChanged = pw.WeightKG, pw.TargetsChanged
	return out, nil
}

// ReportDailyActivity overwrites steps and active energy per (date, source); shown only. A day the
// server cannot take (later than the caller's today — the phone's zone ahead of the profile's — older
// than diaryMaxPastDays, or with impossible figures) is skipped and logged, so one bad day does not
// hold back the others on every sync; only a malformed batch is refused.
func (s *progressServer) ReportDailyActivity(ctx context.Context, req *hzv1.ReportDailyActivityRequest) (*hzv1.ReportDailyActivityResponse, error) {
	if len(req.GetDays()) > diaryMaxRangeDays {
		return nil, diaryInvalid(i18n.Trf(ctx, "Не больше %s за раз.", "No more than %s at once.", i18n.From(ctx).Days(diaryMaxRangeDays)))
	}
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	days := make([]postgres.DailyActivity, 0, len(req.GetDays()))
	for _, a := range req.GetDays() {
		if a.GetDate() == nil {
			return nil, diaryInvalid(i18n.Tr(ctx, "У каждого дня нужна дата.", "Every day needs a date."))
		}
		day, err := dc.date(a.GetDate())
		if err != nil {
			return nil, err
		}
		switch {
		case day.After(dc.today()) || day.Before(dc.today().AddDate(0, 0, -diaryMaxPastDays)):
			diaryLog(s.d).WarnContext(ctx, "rpc: daily activity of a day out of range skipped", "user", dc.c.UserID,
				"day", day.Format(time.DateOnly), "today", dc.today().Format(time.DateOnly))
			continue
		case a.GetSteps() < 0 || a.GetSteps() > maxDailySteps || a.GetActiveKcal() < 0 || a.GetActiveKcal() > maxDailyActive:
			diaryLog(s.d).WarnContext(ctx, "rpc: implausible daily activity skipped", "user", dc.c.UserID,
				"day", day.Format(time.DateOnly), "steps", a.GetSteps(), "active_kcal", a.GetActiveKcal())
			continue
		}
		days = append(days, postgres.DailyActivity{
			Day: day, Source: dbDataSource(a.GetSource()), Steps: int(a.GetSteps()), ActiveKcal: int(a.GetActiveKcal()),
		})
	}
	if err := s.d.Store.UpsertDailyActivity(ctx, dc.c.UserID, days); err != nil {
		return nil, diaryStoreErr(ctx, s.d, "daily activity", err)
	}
	return &hzv1.ReportDailyActivityResponse{}, nil
}
