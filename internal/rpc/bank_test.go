package rpc

import (
	"testing"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
)

// The bot's carry-over and bank, end to end: yesterday's surplus, a workout logged before the debt that
// pays into it once the carry creates one, the schedule, the repeat refused, the re-spread.
func TestBankService(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	var md metadata.MD
	_, err := e.bank.GetBank(e.ctx, &hzv1.GetBankRequest{}, grpc.Trailer(&md))
	wantDiaryCode(t, err, codes.FailedPrecondition)
	if diaryReason(md) != "NO_TARGETS" {
		t.Errorf("reason %q", diaryReason(md))
	}

	e.setProfile()
	uid := e.uid()
	e.meal(uid, e.local(1, 9, 0), 1300, 50)
	e.meal(uid, e.local(1, 19, 0), 1300, 50) // 2600 against 2088: a surplus of 512

	prev, err := e.bank.PreviewCarry(e.ctx, &hzv1.PreviewCarryRequest{})
	if err != nil {
		t.Fatal(err)
	}
	if p := prev.GetPlan(); p.GetAmountKcal() != 512 || p.GetDeficit() || p.GetSkip() != hzv1.CarrySkip_CARRY_SKIP_UNSPECIFIED || p.GetSourceDate().GetDay() != 19 {
		t.Fatalf("plan %+v", p)
	}

	// This morning's workout: no debt yet, so the journal only.
	strength, err := e.activity.LogActivity(e.ctx, &hzv1.LogActivityRequest{Kind: "strength", Amount: &hzv1.ActivityAmount{Minutes: 46}})
	if err != nil || strength.GetRepaidKcal() != 0 {
		t.Fatalf("workout %+v %v", strength, err)
	}
	earned := int32(profile.BurnedKcal(diaryKind("strength"), 46, 80)) // 219

	applied, err := e.bank.ApplyCarry(e.ctx, &hzv1.ApplyCarryRequest{SpreadDays: 3})
	if err != nil {
		t.Fatal(err)
	}
	// 512 over 3 days: −171, −171, −170; the workout pays 171 today and the rest tomorrow.
	if applied.GetPerDayKcal() != 171 || len(applied.GetCredited()) != 1 || applied.GetCredited()[0].GetCreditedKcal() != earned ||
		applied.GetTodayEffectiveKcal() != 2088 {
		t.Errorf("applied %+v", applied)
	}
	b := applied.GetBank()
	if len(b.GetDays()) != 3 || b.GetDays()[0].GetDeltaKcal() != 0 || b.GetDays()[1].GetDeltaKcal() != -171+(earned-171) ||
		b.GetDays()[2].GetDeltaKcal() != -170 || b.GetDebtKcal() != 512-earned || b.GetTotalKcal() != -(512-earned) {
		t.Errorf("bank after carry %+v", b)
	}
	if b.GetPendingCarry() != nil {
		t.Error("the carried day is no longer pending")
	}

	md = metadata.MD{}
	_, err = e.bank.ApplyCarry(e.ctx, &hzv1.ApplyCarryRequest{}, grpc.Trailer(&md))
	wantDiaryCode(t, err, codes.FailedPrecondition)
	if diaryReason(md) != "ALREADY_DONE" {
		t.Errorf("repeat reason %q", diaryReason(md))
	}
	if p, _ := e.bank.PreviewCarry(e.ctx, &hzv1.PreviewCarryRequest{}); p.GetPlan().GetSkip() != hzv1.CarrySkip_CARRY_SKIP_ALREADY_CARRIED {
		t.Errorf("preview after %+v", p)
	}

	bank, err := e.bank.GetBank(e.ctx, &hzv1.GetBankRequest{})
	if err != nil {
		t.Fatal(err)
	}
	if bb := bank.GetBank(); bb.GetDebtKcal() != 293 || len(bb.GetBurnEquivalents()) != len(profile.Activities()) ||
		len(bb.GetCreditedNow()) != 0 || bb.GetTodayEffectiveKcal() != 2088 || bb.GetTodayLeftKcal() != 2088 {
		t.Errorf("bank %+v", bb)
	}

	spread, err := e.bank.PreviewSpread(e.ctx, &hzv1.PreviewSpreadRequest{})
	if err != nil || spread.GetTotalKcal() != -293 || spread.GetAdjustedDays() != 2 || len(spread.GetOptions()) != 5 ||
		spread.GetOptions()[0].GetPerDayKcal() != -98 {
		t.Errorf("preview spread %+v %v", spread, err)
	}
	done, err := e.bank.SpreadBank(e.ctx, &hzv1.SpreadBankRequest{Days: 5})
	if err != nil {
		t.Fatal(err)
	}
	if done.GetTotalKcal() != -293 || done.GetPerDayKcal() != -59 || len(done.GetBank().GetDays()) != 5 ||
		done.GetBank().GetDays()[0].GetDeltaKcal() != -59 || done.GetBank().GetDays()[4].GetDeltaKcal() != -58 {
		t.Errorf("spread %+v", done)
	}
	for _, days := range []int32{0, 15} {
		_, err := e.bank.SpreadBank(e.ctx, &hzv1.SpreadBankRequest{Days: days})
		wantDiaryCode(t, err, codes.InvalidArgument)
	}
	_, err = e.bank.ApplyCarry(e.ctx, &hzv1.ApplyCarryRequest{SpreadDays: 15})
	wantDiaryCode(t, err, codes.InvalidArgument)
	_, err = e.bank.GetBank(e.ctx, &hzv1.GetBankRequest{HorizonDays: 61})
	wantDiaryCode(t, err, codes.InvalidArgument)
}

// A deficit is banked raising the next days, capped at a quarter of the norm; one entry is not a day.
func TestCarryDeficit(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	e.setProfile()
	uid := e.uid()
	e.meal(uid, e.local(1, 13, 0), 600, 30)

	var md metadata.MD
	_, err := e.bank.ApplyCarry(e.ctx, &hzv1.ApplyCarryRequest{}, grpc.Trailer(&md))
	wantDiaryCode(t, err, codes.FailedPrecondition)
	if p, _ := e.bank.PreviewCarry(e.ctx, &hzv1.PreviewCarryRequest{}); p.GetPlan().GetSkip() != hzv1.CarrySkip_CARRY_SKIP_INCOMPLETE_DAY {
		t.Errorf("one entry: %+v", p)
	}

	e.meal(uid, e.local(1, 19, 0), 300, 30) // 900 against 2088: −1188, capped at 522
	p, err := e.bank.PreviewCarry(e.ctx, &hzv1.PreviewCarryRequest{})
	if err != nil || p.GetPlan().GetAmountKcal() != -522 || !p.GetPlan().GetDeficit() || p.GetPlan().GetCappedFromKcal() != 1188 {
		t.Fatalf("deficit %+v %v", p, err)
	}
	applied, err := e.bank.ApplyCarry(e.ctx, &hzv1.ApplyCarryRequest{SpreadDays: 2})
	if err != nil || applied.GetPerDayKcal() != -261 || applied.GetTodayEffectiveKcal() != 2088+261 || applied.GetBank().GetDebtKcal() != 0 ||
		applied.GetBank().GetTotalKcal() != 522 {
		t.Errorf("applied %+v %v", applied, err)
	}
}
