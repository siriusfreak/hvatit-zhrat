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
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// waterServer implements hzv1.WaterServiceServer: glasses, bottles and imports; meals add their own
// water (tea, soup) linked to the meal.
type waterServer struct {
	hzv1.UnimplementedWaterServiceServer
	d *Deps
}

func NewWaterServer(d *Deps) hzv1.WaterServiceServer { return &waterServer{d: d} }

// The bot's /water range.
const (
	minWaterML = 10
	maxWaterML = 5000
)

// waterDay is the water of a calendar day of the caller.
func waterDay(ctx context.Context, d *Deps, dc diaryCall, u postgres.AppUser, day time.Time) (*hzv1.WaterDay, error) {
	from, to := dc.bounds(day)
	list, err := d.Store.WaterBetween(ctx, dc.c.UserID, from, to)
	if err != nil {
		return nil, diaryStoreErr(ctx, d, "water day", err)
	}
	out := &hzv1.WaterDay{Date: protoLocalDate(day), GoalMl: int32(waterGoal(u))}
	for _, w := range list {
		out.Ml += int32(w.ML)
		out.Entries = append(out.Entries, protoWaterEntry(w))
	}
	return out, nil
}

func (s *waterServer) GetWater(ctx context.Context, req *hzv1.GetWaterRequest) (*hzv1.GetWaterResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	day, err := dc.date(req.GetDate())
	if err != nil {
		return nil, err
	}
	u, err := dc.user(ctx, s.d)
	if err != nil {
		return nil, err
	}
	w, err := waterDay(ctx, s.d, dc, u, day)
	if err != nil {
		return nil, err
	}
	return &hzv1.GetWaterResponse{Water: w}, nil
}

// AddWater logs a glass; with an external id it is idempotent per (source, external id), a repeat
// answers with the stored entry and duplicate = true.
func (s *waterServer) AddWater(ctx context.Context, req *hzv1.AddWaterRequest) (*hzv1.AddWaterResponse, error) {
	if ml := req.GetMl(); ml < minWaterML || ml > maxWaterML {
		return nil, diaryInvalid(i18n.Trf(ctx, "Воду записываю от %s до %s за раз.", "I log water from %s to %s at a time.", i18n.From(ctx).Int(minWaterML), i18n.From(ctx).Unit(maxWaterML, "мл", "ml")))
	}
	ext := strings.TrimSpace(req.GetExternalId())
	if utf8.RuneCountInString(ext) > maxExternalIDLen {
		return nil, diaryInvalid(i18n.Tr(ctx, "Слишком длинный внешний идентификатор.", "The external ID is too long."))
	}
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	at, err := dc.instant(req.GetDrunkAt())
	if err != nil {
		return nil, err
	}
	u, err := dc.user(ctx, s.d)
	if err != nil {
		return nil, err
	}
	// ml is what is logged; the container is only its label (ADR-0005 W4): one that is not the caller's live
	// container is left out, and the water logged anyway. So is a share out of 0.05..5 (30 ml typed for a
	// 750 ml bottle): the link stays, the share is «not said».
	from := postgres.WaterFrom{ContainerID: max(req.GetContainerId(), 0), Fraction: req.GetFraction()}
	if f := from.Fraction; math.IsNaN(f) || f < domain.MinPourFraction || f > domain.MaxPourFraction {
		from.Fraction = 0
	}
	e, dup, err := s.d.Store.AddWaterFrom(ctx, dc.c.UserID, int(req.GetMl()), at, dbDataSource(req.GetSource()), ext, from)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "add water", err)
	}
	today, err := waterDay(ctx, s.d, dc, u, dc.today())
	if err != nil {
		return nil, err
	}
	return &hzv1.AddWaterResponse{Entry: protoWaterEntry(e), Water: today, Duplicate: dup}, nil
}

// UndoLastWater removes the newest glass typed in today (never the water of a meal, nor an import).
func (s *waterServer) UndoLastWater(ctx context.Context, _ *hzv1.UndoLastWaterRequest) (*hzv1.UndoLastWaterResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	u, err := dc.user(ctx, s.d)
	if err != nil {
		return nil, err
	}
	from, to := dc.bounds(dc.today())
	e, found, err := s.d.Store.UndoLastGlass(ctx, dc.c.UserID, from, to)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "undo water", err)
	}
	out := &hzv1.UndoLastWaterResponse{}
	if found {
		out.RemovedMl = int32(e.ML)
	}
	if out.Water, err = waterDay(ctx, s.d, dc, u, dc.today()); err != nil {
		return nil, err
	}
	return out, nil
}

// DeleteWater removes one entry and answers with the water of its day.
func (s *waterServer) DeleteWater(ctx context.Context, req *hzv1.DeleteWaterRequest) (*hzv1.DeleteWaterResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	u, err := dc.user(ctx, s.d)
	if err != nil {
		return nil, err
	}
	e, err := s.d.Store.DeleteWaterEntry(ctx, dc.c.UserID, req.GetWaterId())
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "delete water", err)
	}
	w, err := waterDay(ctx, s.d, dc, u, dc.dayOf(e.DrunkAt))
	if err != nil {
		return nil, err
	}
	return &hzv1.DeleteWaterResponse{Water: w}, nil
}
