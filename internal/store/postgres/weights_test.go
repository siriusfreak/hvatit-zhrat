package postgres

import (
	"errors"
	"testing"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
)

func TestWeights(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Moscow")
	base := time.Date(2026, 12, 20, 7, 0, 0, 0, time.UTC)

	w1, ins, err := s.AddWeight(ctx, userID, WeightEntry{MeasuredAt: base, Kg: 81.24})
	if err != nil || !ins || w1.Kg != 81.2 || w1.Source != "manual" {
		t.Fatalf("manual weight %+v %v", w1, err)
	}
	hk, ins, err := s.AddWeight(ctx, userID, WeightEntry{MeasuredAt: base.Add(48 * time.Hour), Kg: 80.6, Source: "apple_health", ExternalID: "HK-1"})
	if err != nil || !ins {
		t.Fatal(err)
	}
	dup, ins, err := s.AddWeight(ctx, userID, WeightEntry{MeasuredAt: base.Add(72 * time.Hour), Kg: 70, Source: "apple_health", ExternalID: "HK-1"})
	if err != nil || ins || dup.ID != hk.ID || dup.Kg != 80.6 {
		t.Fatalf("repeat sample %+v %v %v", dup, ins, err)
	}
	list, err := s.WeightsBetween(ctx, userID, base, base.Add(49*time.Hour))
	if err != nil || len(list) != 2 || list[0].ID != w1.ID || list[1].ID != hk.ID {
		t.Errorf("weights %+v %v", list, err)
	}
	if last, ok, err := s.LatestWeight(ctx, userID); err != nil || !ok || last.ID != hk.ID {
		t.Errorf("latest %+v %v %v", last, ok, err)
	}
	empty := seedAppUser(t, s, ctx, "Europe/Moscow")
	if _, ok, err := s.LatestWeight(ctx, empty); err != nil || ok {
		t.Errorf("no weighings: %v %v", ok, err)
	}
}

// A new weight moves the targets exactly as the wizard would compute them — when there is a whole
// profile; manual targets of an incomplete profile stay.
func TestSetProfileWeight(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Moscow")
	p := domain.Profile{HeightCM: 180, WeightKG: 80, Age: 35, Gender: "m", Goal: "lose", Activity: 1.4}
	if err := s.SetProfile(ctx, userID, p, profile.Compute(p)); err != nil {
		t.Fatal(err)
	}
	res, err := s.SetProfileWeight(ctx, userID, 78.04, profile.Compute)
	if err != nil {
		t.Fatal(err)
	}
	want := p
	want.WeightKG = 78
	if res.WeightKG != 78 || !res.TargetsChanged || res.Targets != profile.Compute(want) {
		t.Errorf("result %+v, want targets %+v", res, profile.Compute(want))
	}
	u, _ := s.GetAppUser(ctx, userID)
	if u.Profile.WeightKG != 78 || u.Targets != profile.Compute(want) {
		t.Errorf("stored %+v %+v", u.Profile, u.Targets)
	}
	// The same weight again changes nothing.
	if res, err := s.SetProfileWeight(ctx, userID, 78, profile.Compute); err != nil || res.TargetsChanged {
		t.Errorf("same weight: %+v %v", res, err)
	}

	manual := seedAppUser(t, s, ctx, "Europe/Moscow")
	tg := domain.DailyTargets{Kcal: 2200, ProteinG: 150, FatG: 70, CarbsG: 250}
	if err := s.SetTargets(ctx, manual, tg); err != nil {
		t.Fatal(err)
	}
	res, err = s.SetProfileWeight(ctx, manual, 90, profile.Compute)
	if err != nil || res.TargetsChanged || res.Targets != tg || res.WeightKG != 90 {
		t.Errorf("incomplete profile: %+v %v", res, err)
	}
	if _, err := s.SetProfileWeight(ctx, -999999999, 80, profile.Compute); !errors.Is(err, ErrUserNotFound) {
		t.Errorf("unknown user: %v", err)
	}
}

// The newest weighing becomes the profile weight only when the caller has just recorded it: a call that
// recorded nothing, or a sample older than a weighing on record, leaves a weight set since alone.
func TestApplyLatestWeight(t *testing.T) {
	s, ctx := testStore(t)
	userID := seedAppUser(t, s, ctx, "Europe/Moscow")
	p := domain.Profile{HeightCM: 180, WeightKG: 80, Age: 35, Gender: "m", Goal: "lose", Activity: 1.4}
	if err := s.SetProfile(ctx, userID, p, profile.Compute(p)); err != nil {
		t.Fatal(err)
	}
	base := time.Now().Add(-10 * 24 * time.Hour).Truncate(time.Second)

	// Nothing on record yet.
	if pw, applied, err := s.ApplyLatestWeight(ctx, userID, []int64{1}, true, profile.Compute); err != nil || applied || pw.WeightKG != 80 {
		t.Fatalf("no weighings: %+v %v %v", pw, applied, err)
	}
	old, _, err := s.AddWeight(ctx, userID, WeightEntry{MeasuredAt: base, Kg: 82, Source: "apple_health", ExternalID: "HK-OLD"})
	if err != nil {
		t.Fatal(err)
	}
	pw, applied, err := s.ApplyLatestWeight(ctx, userID, []int64{old.ID}, true, profile.Compute)
	want := p
	want.WeightKG = 82
	if err != nil || !applied || pw.WeightKG != 82 || !pw.TargetsChanged || pw.Targets != profile.Compute(want) {
		t.Fatalf("newest sample: %+v %v %v", pw, applied, err)
	}

	// A newer weighing typed in, then a late sample measured before it: the sample is history only.
	typed, _, err := s.AddWeight(ctx, userID, WeightEntry{MeasuredAt: base.Add(5 * 24 * time.Hour), Kg: 79})
	if err != nil {
		t.Fatal(err)
	}
	if pw, applied, err := s.ApplyLatestWeight(ctx, userID, []int64{typed.ID}, false, profile.Compute); err != nil || !applied || pw.WeightKG != 79 {
		t.Fatalf("typed in: %+v %v %v", pw, applied, err)
	}
	late, _, err := s.AddWeight(ctx, userID, WeightEntry{MeasuredAt: base.Add(4 * 24 * time.Hour), Kg: 81, Source: "apple_health", ExternalID: "HK-LATE"})
	if err != nil {
		t.Fatal(err)
	}
	if pw, applied, err := s.ApplyLatestWeight(ctx, userID, []int64{late.ID}, true, profile.Compute); err != nil || applied || pw.WeightKG != 79 {
		t.Errorf("late sample: %+v %v %v", pw, applied, err)
	}
	// Nothing new recorded: the newest on record is not the caller's.
	if pw, applied, err := s.ApplyLatestWeight(ctx, userID, nil, true, profile.Compute); err != nil || applied || pw.WeightKG != 79 {
		t.Errorf("empty call: %+v %v %v", pw, applied, err)
	}

	// onlyIfChanged leaves a weight within 0.05 kg alone, targets included; without it they are recomputed.
	tg := domain.DailyTargets{Kcal: 1900, ProteinG: 140, FatG: 60, CarbsG: 200}
	if err := s.SetTargets(ctx, userID, tg); err != nil {
		t.Fatal(err)
	}
	same, _, err := s.AddWeight(ctx, userID, WeightEntry{MeasuredAt: base.Add(6 * 24 * time.Hour), Kg: 79.04, Source: "apple_health", ExternalID: "HK-SAME"})
	if err != nil {
		t.Fatal(err)
	}
	if pw, applied, err := s.ApplyLatestWeight(ctx, userID, []int64{same.ID}, true, profile.Compute); err != nil || applied || pw.Targets != tg {
		t.Errorf("unchanged weight: %+v %v %v", pw, applied, err)
	}
	want.WeightKG = 79
	if pw, applied, err := s.ApplyLatestWeight(ctx, userID, []int64{same.ID}, false, profile.Compute); err != nil || !applied ||
		pw.Targets != profile.Compute(want) {
		t.Errorf("forced: %+v %v %v", pw, applied, err)
	}
	if _, _, err := s.ApplyLatestWeight(ctx, -999999999, []int64{1}, true, profile.Compute); !errors.Is(err, ErrUserNotFound) {
		t.Errorf("unknown user: %v", err)
	}
}
