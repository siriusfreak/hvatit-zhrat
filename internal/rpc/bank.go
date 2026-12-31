package rpc

import (
	"context"
	"errors"

	"google.golang.org/grpc/codes"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/views"
)

// bankServer implements hzv1.BankServiceServer: carry-overs, the forward schedule of corrections, debt
// repaid by movement and re-spreading (the bot's /carryover and /bank).
type bankServer struct {
	hzv1.UnimplementedBankServiceServer
	d *Deps
}

func NewBankServer(d *Deps) hzv1.BankServiceServer { return &bankServer{d: d} }

// planCarry computes yesterday's carry-over for the caller (views.PlanCarry over the store's yesterday).
func planCarry(ctx context.Context, d *Deps, dc diaryCall, u postgres.AppUser) (views.CarryPlan, error) {
	yesterday := dc.today().AddDate(0, 0, -1)
	in := views.CarryInput{Yesterday: yesterday, BaseKcal: u.Targets.Kcal}
	if u.Targets.IsSet() {
		done, err := d.Store.AdjustmentReasonExists(ctx, dc.c.UserID, views.CarryReason(yesterday))
		if err != nil {
			return views.CarryPlan{}, diaryStoreErr(ctx, d, "carry reason", err)
		}
		rows, err := d.Store.DayRows(ctx, dc.c.UserID, dc.zone(), yesterday, yesterday)
		if err != nil {
			return views.CarryPlan{}, diaryStoreErr(ctx, d, "yesterday", err)
		}
		in.AlreadyCarried = done
		if len(rows) == 1 {
			in.Entries, in.EatenKcal, in.AdjustmentKcal = rows[0].Entries, round1(rows[0].Kcal), rows[0].DeltaKcal
		}
	}
	return views.PlanCarry(in), nil
}

func protoCarryPlan(p views.CarryPlan) *hzv1.CarryPlan {
	out := &hzv1.CarryPlan{
		SourceDate:     protoLocalDate(p.SourceDate),
		AmountKcal:     int32(p.Signed()),
		Deficit:        p.Deficit,
		CappedFromKcal: int32(p.CappedFrom),
		EatenKcal:      int32(p.EatenKcal),
		TargetKcal:     int32(p.TargetKcal),
	}
	switch p.Skip {
	case views.CarrySkipNoTargets:
		out.Skip = hzv1.CarrySkip_CARRY_SKIP_NO_TARGETS
	case views.CarrySkipAlreadyCarried:
		out.Skip = hzv1.CarrySkip_CARRY_SKIP_ALREADY_CARRIED
	case views.CarrySkipNoEntries:
		out.Skip = hzv1.CarrySkip_CARRY_SKIP_NO_ENTRIES
	case views.CarrySkipIncompleteDay:
		out.Skip = hzv1.CarrySkip_CARRY_SKIP_INCOMPLETE_DAY
	case views.CarrySkipWithinTolerance:
		out.Skip = hzv1.CarrySkip_CARRY_SKIP_WITHIN_TOLERANCE
	}
	return out
}

// bankHorizon is the span the bank looks at: an explicit one, or 14 days and further when a longer
// spread reaches beyond them (views.BankHorizonFor).
func bankHorizon(ctx context.Context, d *Deps, dc diaryCall, explicit int) (int, error) {
	if explicit > 0 {
		return explicit, nil
	}
	_, _, furthest, err := d.Store.BankBalance(ctx, dc.c.UserID, dc.today())
	if err != nil {
		return 0, diaryStoreErr(ctx, d, "bank balance", err)
	}
	return views.BankHorizonFor(dc.today(), furthest), nil
}

// bankAdjustments are the corrections of [today, today+horizon) as views sees them.
func bankAdjustments(ctx context.Context, d *Deps, dc diaryCall, horizon int) ([]views.Adjustment, error) {
	rows, err := d.Store.AdjustmentsFrom(ctx, dc.c.UserID, dc.today(), horizon)
	if err != nil {
		return nil, diaryStoreErr(ctx, d, "bank adjustments", err)
	}
	out := make([]views.Adjustment, 0, len(rows))
	for _, r := range rows {
		out = append(out, views.Adjustment{Day: r.Day, DeltaKcal: r.DeltaKcal, Entries: r.Entries, Reasons: r.Reasons})
	}
	return out, nil
}

// currentDebt is the debt standing now over the bank's horizon, and that horizon.
func currentDebt(ctx context.Context, d *Deps, dc diaryCall) (debt, horizon int, err error) {
	if horizon, err = bankHorizon(ctx, d, dc, 0); err != nil {
		return 0, 0, err
	}
	adj, err := bankAdjustments(ctx, d, dc, horizon)
	if err != nil {
		return 0, 0, err
	}
	return views.Debt(adj), horizon, nil
}

// creditPending puts workouts since yesterday that came before the debt against it (the bot runs this
// on /bank and after a surplus is carried).
func creditPending(ctx context.Context, d *Deps, dc diaryCall, horizon int) ([]*hzv1.ActivityEntry, error) {
	paid, err := d.Store.CreditPendingActivityOn(ctx, dc.c.UserID, dc.today(), views.RepayWindowStart(dc.now), horizon)
	if err != nil {
		return nil, diaryStoreErr(ctx, d, "credit pending activity", err)
	}
	out := make([]*hzv1.ActivityEntry, 0, len(paid))
	for _, e := range paid {
		out = append(out, protoActivityEntry(e)) // CreditedKcal = what this call credited
	}
	return out, nil
}

// loadBank builds the bank view over horizon days, with yesterday's carry when it can still be applied.
func loadBank(ctx context.Context, d *Deps, dc diaryCall, u postgres.AppUser, horizon int) (*hzv1.Bank, error) {
	adj, err := bankAdjustments(ctx, d, dc, horizon)
	if err != nil {
		return nil, err
	}
	today := dc.today()
	rows, err := d.Store.DayRows(ctx, dc.c.UserID, dc.zone(), today, today)
	if err != nil {
		return nil, diaryStoreErr(ctx, d, "today", err)
	}
	var eaten float64
	if len(rows) == 1 {
		eaten = round1(rows[0].Kcal)
	}
	v := views.Bank(today, u.Targets.Kcal, adj, eaten, u.Profile.WeightKG)
	out := &hzv1.Bank{
		TodayEatenKcal:     int32(v.TodayEatenKcal),
		TodayEffectiveKcal: int32(v.TodayEffectiveKcal),
		TodayLeftKcal:      int32(v.TodayLeftKcal),
		TotalKcal:          int32(v.TotalKcal),
		DebtKcal:           int32(v.DebtKcal),
	}
	for _, bd := range v.Days {
		out.Days = append(out.Days, &hzv1.BankDay{
			Date: protoLocalDate(bd.Day), BaseKcal: int32(bd.BaseKcal), DeltaKcal: int32(bd.DeltaKcal),
			EffectiveKcal: int32(bd.EffectiveKcal), Entries: int32(bd.Entries), Reasons: bd.Reasons,
		})
	}
	for _, e := range v.BurnEquivalents {
		out.BurnEquivalents = append(out.BurnEquivalents, &hzv1.BurnEquivalent{
			Kind: e.Kind, Title: e.Title, Minutes: int32(e.Minutes), Km: e.Km, Floors: int32(e.Floors), Display: e.Display,
		})
	}
	plan, err := planCarry(ctx, d, dc, u)
	if err != nil {
		return nil, err
	}
	if plan.Possible() {
		out.PendingCarry = protoCarryPlan(plan)
	}
	return out, nil
}

// bankCall starts a bank handler: the caller with targets set (the bank means nothing without them).
func bankCall(ctx context.Context, d *Deps) (diaryCall, postgres.AppUser, error) {
	dc, err := beginDiaryCall(ctx, d)
	if err != nil {
		return diaryCall{}, postgres.AppUser{}, err
	}
	u, err := dc.user(ctx, d)
	if err != nil {
		return diaryCall{}, postgres.AppUser{}, err
	}
	if !u.Targets.IsSet() {
		return diaryCall{}, postgres.AppUser{}, diaryNoTargets(ctx)
	}
	return dc, u, nil
}

func (s *bankServer) GetBank(ctx context.Context, req *hzv1.GetBankRequest) (*hzv1.GetBankResponse, error) {
	if h := req.GetHorizonDays(); h < 0 || h > views.BankMaxHorizon {
		return nil, diaryInvalid(i18n.Tr(ctx, "Горизонт банка — от 1 до 60 дней (0 — по умолчанию).", "The bank's horizon is 1 to 60 days (0 = the default)."))
	}
	dc, u, err := bankCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	horizon, err := bankHorizon(ctx, s.d, dc, int(req.GetHorizonDays()))
	if err != nil {
		return nil, err
	}
	// Catch up first: a workout that came before the debt pays into it.
	credited, err := creditPending(ctx, s.d, dc, horizon)
	if err != nil {
		return nil, err
	}
	bank, err := loadBank(ctx, s.d, dc, u, horizon)
	if err != nil {
		return nil, err
	}
	bank.CreditedNow = credited
	return &hzv1.GetBankResponse{Bank: bank}, nil
}

func (s *bankServer) PreviewCarry(ctx context.Context, _ *hzv1.PreviewCarryRequest) (*hzv1.PreviewCarryResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	u, err := dc.user(ctx, s.d)
	if err != nil {
		return nil, err
	}
	plan, err := planCarry(ctx, s.d, dc, u)
	if err != nil {
		return nil, err
	}
	return &hzv1.PreviewCarryResponse{Plan: protoCarryPlan(plan)}, nil
}

func (s *bankServer) ApplyCarry(ctx context.Context, req *hzv1.ApplyCarryRequest) (*hzv1.ApplyCarryResponse, error) {
	days := int(req.GetSpreadDays())
	if days == 0 {
		days = views.CarryDefaultDays
	}
	if days < 1 || days > views.CarryMaxDays {
		return nil, diaryInvalid(i18n.Tr(ctx, "Разнести можно на 1–14 дней.", "It can be spread over 1–14 days."))
	}
	dc, u, err := bankCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	plan, err := planCarry(ctx, s.d, dc, u)
	if err != nil {
		return nil, err
	}
	switch {
	case plan.Skip == views.CarrySkipAlreadyCarried:
		return nil, StatusReason(ctx, codes.FailedPrecondition, hzv1.Reason_REASON_ALREADY_DONE, plan.SkipMessageIn(i18n.From(ctx)))
	case !plan.Possible():
		return nil, StatusReason(ctx, codes.FailedPrecondition, hzv1.Reason_REASON_UNSPECIFIED, plan.SkipMessageIn(i18n.From(ctx)))
	}
	today := dc.today()
	var rows []postgres.DayDelta
	for _, r := range views.CarryRows(plan, days) {
		rows = append(rows, postgres.DayDelta{Day: today.AddDate(0, 0, r.Offset), DeltaKcal: r.Delta})
	}
	if err := s.d.Store.ApplyCarry(ctx, dc.c.UserID, plan.Reason, rows); errors.Is(err, postgres.ErrAlreadyCarried) {
		return nil, StatusReason(ctx, codes.FailedPrecondition, hzv1.Reason_REASON_ALREADY_DONE, i18n.Tr(ctx, "Вчерашний баланс уже перенесён.", "Yesterday's balance has already been carried over."))
	} else if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "apply carry", err)
	}
	horizon, err := bankHorizon(ctx, s.d, dc, 0)
	if err != nil {
		return nil, err
	}
	resp := &hzv1.ApplyCarryResponse{Plan: protoCarryPlan(plan)}
	// A surplus creates a debt — and a workout logged before it existed should pay into it now.
	if !plan.Deficit {
		if resp.Credited, err = creditPending(ctx, s.d, dc, horizon); err != nil {
			return nil, err
		}
	}
	perDay := views.CarryPerDay(plan.Amount, days)
	if plan.Deficit {
		perDay = -perDay
	}
	resp.PerDayKcal = int32(perDay)
	adj, err := s.d.Store.AdjustmentOn(ctx, dc.c.UserID, today)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "today adjustment", err)
	}
	resp.TodayEffectiveKcal = int32(u.Targets.Kcal + adj)
	if resp.Bank, err = loadBank(ctx, s.d, dc, u, horizon); err != nil {
		return nil, err
	}
	return resp, nil
}

func (s *bankServer) PreviewSpread(ctx context.Context, _ *hzv1.PreviewSpreadRequest) (*hzv1.PreviewSpreadResponse, error) {
	dc, _, err := bankCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	total, days, _, err := s.d.Store.BankBalance(ctx, dc.c.UserID, dc.today())
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "bank balance", err)
	}
	out := &hzv1.PreviewSpreadResponse{TotalKcal: int32(total), AdjustedDays: int32(days)}
	for _, o := range views.SpreadOptions(total) {
		out.Options = append(out.Options, &hzv1.SpreadOption{Days: int32(o.Days), PerDayKcal: int32(o.PerDayKcal)})
	}
	return out, nil
}

func (s *bankServer) SpreadBank(ctx context.Context, req *hzv1.SpreadBankRequest) (*hzv1.SpreadBankResponse, error) {
	days := int(req.GetDays())
	if days < 1 || days > views.SpreadMaxDays {
		return nil, diaryInvalid(i18n.Tr(ctx, "Разложить банк можно на 1–14 дней.", "The bank can be spread over 1–14 days."))
	}
	dc, u, err := bankCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	total, err := s.d.Store.SpreadBankFrom(ctx, dc.c.UserID, dc.today(), days, "spread:"+dc.now.Format("2006-01-02T15:04"))
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "spread bank", err)
	}
	horizon, err := bankHorizon(ctx, s.d, dc, 0)
	if err != nil {
		return nil, err
	}
	bank, err := loadBank(ctx, s.d, dc, u, horizon)
	if err != nil {
		return nil, err
	}
	return &hzv1.SpreadBankResponse{TotalKcal: int32(total), PerDayKcal: int32(views.EvenSharePreview(total, days)), Bank: bank}, nil
}
