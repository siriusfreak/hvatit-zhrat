package rpc

import (
	"context"
	"errors"
	"log/slog"
	"math"
	"strings"
	"time"
	"unicode/utf8"

	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/types/known/timestamppb"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/views"
)

// diaryServer implements hzv1.DiaryServiceServer: days, saved meals and the Health change feed.
type diaryServer struct {
	hzv1.UnimplementedDiaryServiceServer
	d *Deps
}

func NewDiaryServer(d *Deps) hzv1.DiaryServiceServer { return &diaryServer{d: d} }

// Limits of the diary-side services.
const (
	diaryMaxRangeDays = 400              // ListDays, ListActivities
	diaryMaxPastDays  = 400              // how far back a record may be dated
	diaryFutureSlack  = time.Hour        // how far ahead (a phone clock a little fast)
	changesSettle     = 10 * time.Second // see postgres.ListChanges
	changesDefault    = 200
	changesMax        = 1000
	maxMealItems      = 50
	maxDescriptionLen = 300
)

// --- shared by the diary-side services (profile, diary, water, activity, bank, progress, receipts, recipe) ---

// diaryCall is where every handler of these services starts: the caller, their zone, now in it.
type diaryCall struct {
	ctx context.Context // the call's: its language (internal/i18n)
	c   Caller
	loc *time.Location
	now time.Time
}

func beginDiaryCall(ctx context.Context, d *Deps) (diaryCall, error) {
	c, err := MustCaller(ctx)
	if err != nil {
		return diaryCall{}, err
	}
	loc := LoadLocation(c.Timezone)
	if loc == time.Local { // "Local" is no zone the database knows; the store reads it as UTC too
		loc = time.UTC
	}
	return diaryCall{ctx: ctx, c: c, loc: loc, now: diaryNow(d).In(loc)}, nil
}

func diaryNow(d *Deps) time.Time {
	if d != nil && d.Now != nil {
		return d.Now()
	}
	return time.Now()
}

func diaryLog(d *Deps) *slog.Logger {
	if d != nil && d.Log != nil {
		return d.Log
	}
	return slog.Default()
}

func (dc diaryCall) today() time.Time { return views.Date(dc.now) }

func (dc diaryCall) zone() string { return postgres.ZoneName(dc.loc) }

// bounds are the instants of a civil date in the caller's zone: [00:00, next 00:00).
func (dc diaryCall) bounds(day time.Time) (time.Time, time.Time) {
	return views.DayStart(day, dc.loc), views.DayStart(day.AddDate(0, 0, 1), dc.loc)
}

// dayOf is the caller's calendar day of an instant.
func (dc diaryCall) dayOf(t time.Time) time.Time { return views.Date(t.In(dc.loc)) }

// date reads a LocalDate argument: unset is today; an impossible date is INVALID_ARGUMENT.
func (dc diaryCall) date(d *hzv1.LocalDate) (time.Time, error) {
	if d == nil {
		return dc.today(), nil
	}
	t, ok := DayStart(d, time.UTC)
	if !ok {
		return time.Time{}, diaryInvalid(i18n.Tr(dc.ctx, "Такой даты не бывает.", "That date doesn't exist."))
	}
	return t, nil
}

// span reads a [from, to] range of local dates: defaults to `defaultDays` days up to today, refuses a
// reversed range or one longer than maxDays.
func (dc diaryCall) span(from, to *hzv1.LocalDate, defaultDays, maxDays int) (time.Time, time.Time, error) {
	end := dc.today()
	var err error
	if to != nil {
		if end, err = dc.date(to); err != nil {
			return time.Time{}, time.Time{}, err
		}
	}
	start := end.AddDate(0, 0, -(defaultDays - 1))
	if from != nil {
		if start, err = dc.date(from); err != nil {
			return time.Time{}, time.Time{}, err
		}
	}
	if start.After(end) {
		return time.Time{}, time.Time{}, diaryInvalid(i18n.Tr(dc.ctx, "Начало периода позже конца.", "The period starts after it ends."))
	}
	if views.DaysBetween(start, end)+1 > maxDays {
		return time.Time{}, time.Time{}, diaryInvalid(i18n.Trf(dc.ctx, "Слишком длинный период: не больше %s.", "The period is too long: %s at most.", i18n.From(dc.ctx).Days(maxDays)))
	}
	return start, end, nil
}

// instant reads an optional timestamp argument: unset is now; more than an hour ahead or older than
// diaryMaxPastDays is INVALID_ARGUMENT.
func (dc diaryCall) instant(ts *timestamppb.Timestamp) (time.Time, error) {
	if ts == nil {
		return dc.now, nil
	}
	if err := ts.CheckValid(); err != nil {
		return time.Time{}, diaryInvalid(i18n.Tr(dc.ctx, "Неверное время.", "Invalid time."))
	}
	t := ts.AsTime()
	if t.After(dc.now.Add(diaryFutureSlack)) {
		return time.Time{}, diaryInvalid(i18n.Tr(dc.ctx, "Это время ещё не наступило.", "That time hasn't come yet."))
	}
	if t.Before(dc.now.AddDate(0, 0, -diaryMaxPastDays)) {
		return time.Time{}, diaryInvalid(i18n.Tr(dc.ctx, "Слишком давно: записи старше года с небольшим не принимаю.", "Too long ago: I don't take entries older than about a year."))
	}
	return t.In(dc.loc), nil
}

func (dc diaryCall) user(ctx context.Context, d *Deps) (postgres.AppUser, error) {
	u, err := d.Store.GetAppUser(ctx, dc.c.UserID)
	if err != nil {
		return postgres.AppUser{}, diaryStoreErr(ctx, d, "load user", err)
	}
	return u, nil
}

func diaryInvalid(msg string) error { return status.Error(codes.InvalidArgument, msg) }

func diaryNoTargets(ctx context.Context) error {
	return StatusReason(ctx, codes.FailedPrecondition, hzv1.Reason_REASON_NO_TARGETS,
		i18n.Tr(ctx, "Сначала задайте дневную норму в профиле — без неё не с чем сравнивать.", "Set your daily target in the profile first — without it there's nothing to compare against."))
}

func diaryNoWeight(ctx context.Context) error {
	return StatusReason(ctx, codes.FailedPrecondition, hzv1.Reason_REASON_NO_WEIGHT,
		i18n.Tr(ctx, "Для расчёта нужен вес — весь расход считается от массы тела. Укажите его в профиле.", "The estimate needs your weight — all burn is calculated from body mass. Add it in the profile."))
}

// diaryStoreErr maps the store's not-found errors to NOT_FOUND with a Russian message; anything else is
// logged and becomes INTERNAL.
func diaryStoreErr(ctx context.Context, d *Deps, what string, err error) error {
	switch {
	case errors.Is(err, postgres.ErrMealNotFound):
		return status.Error(codes.NotFound, i18n.Tr(ctx, "Такого приёма пищи нет — возможно, его уже удалили.", "There's no such meal — it may have been deleted already."))
	case errors.Is(err, postgres.ErrWaterNotFound):
		return status.Error(codes.NotFound, i18n.Tr(ctx, "Такой записи воды нет — возможно, её уже удалили.", "There's no such water entry — it may have been deleted already."))
	case errors.Is(err, postgres.ErrActivityNotFound):
		return status.Error(codes.NotFound, i18n.Tr(ctx, "Такой тренировки нет — возможно, её уже удалили.", "There's no such workout — it may have been deleted already."))
	case errors.Is(err, postgres.ErrReceiptNotFound):
		return status.Error(codes.NotFound, i18n.Tr(ctx, "Такого чека нет — возможно, его уже удалили.", "There's no such receipt — it may have been deleted already."))
	case errors.Is(err, context.Canceled), errors.Is(err, context.DeadlineExceeded):
		return status.FromContextError(err).Err()
	}
	return d.Internal(ctx, what, err)
}

func protoLocalDate(day time.Time) *hzv1.LocalDate {
	return &hzv1.LocalDate{Year: int32(day.Year()), Month: int32(day.Month()), Day: int32(day.Day())}
}

func protoLight(l views.Light) hzv1.Light {
	switch l {
	case views.LightGreen:
		return hzv1.Light_LIGHT_GREEN
	case views.LightYellow:
		return hzv1.Light_LIGHT_YELLOW
	case views.LightRed:
		return hzv1.Light_LIGHT_RED
	}
	return hzv1.Light_LIGHT_NONE
}

// protoDataSource maps the source column of water, workouts and weights.
func protoDataSource(s string) hzv1.DataSource {
	switch s {
	case "apple_health":
		return hzv1.DataSource_DATA_SOURCE_APPLE_HEALTH
	case "health_connect":
		return hzv1.DataSource_DATA_SOURCE_HEALTH_CONNECT
	case "telegram":
		return hzv1.DataSource_DATA_SOURCE_TELEGRAM
	}
	return hzv1.DataSource_DATA_SOURCE_MANUAL
}

// dbDataSource is the column value of a source; UNSPECIFIED is a manual entry.
func dbDataSource(s hzv1.DataSource) string {
	switch s {
	case hzv1.DataSource_DATA_SOURCE_APPLE_HEALTH:
		return "apple_health"
	case hzv1.DataSource_DATA_SOURCE_HEALTH_CONNECT:
		return "health_connect"
	case hzv1.DataSource_DATA_SOURCE_TELEGRAM:
		return "telegram"
	}
	return "manual"
}

func isHealthSource(s hzv1.DataSource) bool {
	return s == hzv1.DataSource_DATA_SOURCE_APPLE_HEALTH || s == hzv1.DataSource_DATA_SOURCE_HEALTH_CONNECT
}

// isHealthDBSource is isHealthSource for a source column value.
func isHealthDBSource(s string) bool { return isHealthSource(protoDataSource(s)) }

func protoWaterEntry(w postgres.WaterEntry) *hzv1.WaterEntry {
	return &hzv1.WaterEntry{
		Id: w.ID, DrunkAt: Ts(w.DrunkAt), Ml: int32(w.ML), MealId: w.MealID,
		Source: protoDataSource(w.Source), ChangeSeq: w.ChangeSeq,
		ContainerId: w.ContainerID, ContainerName: w.ContainerName, Fraction: w.Fraction,
	}
}

func protoActivityEntry(e postgres.ActivityEntry) *hzv1.ActivityEntry {
	return &hzv1.ActivityEntry{
		Id: e.ID, DoneAt: Ts(e.DoneAt), Kind: e.Kind, Title: e.Title, Minutes: int32(e.Minutes),
		Kcal: int32(e.Kcal), CreditedKcal: int32(e.CreditedKcal), Source: protoDataSource(e.Source),
		ExternalId: e.ExternalID, Km: e.Km,
	}
}

// protoMeal is MealToProto with what the uploads know about the photos (size, capture time).
func protoMeal(m domain.MealEntry, loc *time.Location, photos map[string]postgres.PhotoInfo) *hzv1.Meal {
	times := make(map[string]time.Time, len(photos))
	for k, p := range photos {
		if !p.TakenAt.IsZero() {
			times[k] = p.TakenAt
		}
	}
	out := MealToProto(m, loc, times)
	for _, ph := range out.Photos {
		if p, ok := photos[ph.Key]; ok {
			ph.Width, ph.Height = int32(p.Width), int32(p.Height)
		}
	}
	return out
}

// mealPhotos loads the upload records of the photos of meals (none for Telegram photos).
func mealPhotos(ctx context.Context, d *Deps, userID int64, meals ...domain.MealEntry) (map[string]postgres.PhotoInfo, error) {
	var keys []string
	for _, m := range meals {
		keys = append(keys, m.ImageKeys...)
	}
	return d.Store.PhotoInfos(ctx, userID, keys)
}

// round1 rounds a sum of NUMERIC(…,1) columns back to one decimal (float addition drifts).
func round1(x float64) float64 { return math.Round(x*10) / 10 }

// LoadDay builds the API's Day for a calendar day of the caller (also for CaptureService's
// ConfirmDraftResponse): meals, water, workouts, steps, the targets with the bank's correction, what
// is left and the lights — the bot's /today for any day.
func LoadDay(ctx context.Context, d *Deps, c Caller, day time.Time) (*hzv1.Day, error) {
	dc, err := beginDiaryCall(WithCaller(ctx, c), d)
	if err != nil {
		return nil, err
	}
	u, err := dc.user(ctx, d)
	if err != nil {
		return nil, err
	}
	return loadDay(ctx, d, dc, u, views.Date(day))
}

func loadDay(ctx context.Context, d *Deps, dc diaryCall, u postgres.AppUser, day time.Time) (*hzv1.Day, error) {
	uid := dc.c.UserID
	from, to := dc.bounds(day)
	meals, err := d.Store.MealsBetween(ctx, uid, from, to)
	if err != nil {
		return nil, diaryStoreErr(ctx, d, "day meals", err)
	}
	water, err := d.Store.WaterBetween(ctx, uid, from, to)
	if err != nil {
		return nil, diaryStoreErr(ctx, d, "day water", err)
	}
	acts, err := d.Store.ActivitiesBetween(ctx, uid, from, to)
	if err != nil {
		return nil, diaryStoreErr(ctx, d, "day activities", err)
	}
	adj, err := d.Store.AdjustmentOn(ctx, uid, day)
	if err != nil {
		return nil, diaryStoreErr(ctx, d, "day adjustment", err)
	}
	steps, activeKcal, err := d.Store.DailyActivityOn(ctx, uid, day)
	if err != nil {
		return nil, diaryStoreErr(ctx, d, "day steps", err)
	}
	photos, err := mealPhotos(ctx, d, uid, meals...)
	if err != nil {
		return nil, diaryStoreErr(ctx, d, "day photos", err)
	}

	var tot views.Totals
	out := &hzv1.Day{Date: protoLocalDate(day), Steps: int32(steps), ActiveKcal: int32(activeKcal)}
	for _, m := range meals {
		tot.Kcal += m.TotalKcal
		tot.ProteinG += m.TotalProteinG
		tot.FatG += m.TotalFatG
		tot.CarbsG += m.TotalCarbsG
		tot.FiberG += m.TotalFiberG
		out.Meals = append(out.Meals, protoMeal(m, dc.loc, photos))
	}
	tot = views.Totals{Kcal: round1(tot.Kcal), ProteinG: round1(tot.ProteinG), FatG: round1(tot.FatG),
		CarbsG: round1(tot.CarbsG), FiberG: round1(tot.FiberG)}
	waterML := 0
	for _, w := range water {
		waterML += w.ML
		out.Water = append(out.Water, protoWaterEntry(w))
	}
	for i := len(acts) - 1; i >= 0; i-- { // the day's timeline reads oldest first
		out.Activities = append(out.Activities, protoActivityEntry(acts[i]))
	}

	v := views.Day(views.DayInput{
		Day: day, Now: dc.now, Targets: u.Targets, AdjustmentKcal: adj, WeightKG: u.Profile.WeightKG,
		Totals: tot, Entries: len(meals), WaterML: waterML,
	})
	out.TargetsSet = v.TargetsSet
	out.Totals = MacrosOf(tot.Kcal, tot.ProteinG, tot.FatG, tot.CarbsG, tot.FiberG)
	out.Targets = &hzv1.DayTargets{
		BaseKcal: int32(v.Targets.BaseKcal), AdjustmentKcal: int32(v.Targets.AdjustmentKcal),
		EffectiveKcal: int32(v.Targets.EffectiveKcal), ProteinG: int32(v.Targets.ProteinG),
		FatG: int32(v.Targets.FatG), CarbsG: int32(v.Targets.CarbsG), FiberG: int32(v.Targets.FiberG),
		WaterMl: int32(v.Targets.WaterML),
	}
	out.RemainingKcal = round1(v.RemainingKcal)
	out.WaterMl = int32(waterML)
	out.Lights = &hzv1.DayLights{
		Kcal: protoLight(v.Lights.Kcal), Protein: protoLight(v.Lights.Protein), Fat: protoLight(v.Lights.Fat),
		Carbs: protoLight(v.Lights.Carbs), Fiber: protoLight(v.Lights.Fiber), Water: protoLight(v.Lights.Water),
	}
	out.DayProgress = v.Progress
	out.IsToday = v.IsToday
	return out, nil
}

// --- DiaryService ---

func (s *diaryServer) GetDay(ctx context.Context, req *hzv1.GetDayRequest) (*hzv1.GetDayResponse, error) {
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
	out, err := loadDay(ctx, s.d, dc, u, day)
	if err != nil {
		return nil, err
	}
	resp := &hzv1.GetDayResponse{Day: out}
	if out.IsToday && u.Targets.IsSet() {
		plan, err := planCarry(ctx, s.d, dc, u)
		if err != nil {
			return nil, err
		}
		if plan.Possible() {
			resp.CarryOffer = protoCarryPlan(plan)
		}
	}
	n, err := s.d.Store.OpenDraftCount(ctx, dc.c.UserID)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "open drafts", err)
	}
	resp.OpenDrafts = int32(n)
	return resp, nil
}

func (s *diaryServer) ListDays(ctx context.Context, req *hzv1.ListDaysRequest) (*hzv1.ListDaysResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	if req.GetFrom() == nil || req.GetTo() == nil {
		return nil, diaryInvalid(i18n.Tr(ctx, "Укажите начало и конец периода.", "Give the start and end of the period."))
	}
	from, to, err := dc.span(req.GetFrom(), req.GetTo(), 1, diaryMaxRangeDays)
	if err != nil {
		return nil, err
	}
	u, err := dc.user(ctx, s.d)
	if err != nil {
		return nil, err
	}
	rows, err := s.d.Store.DayRows(ctx, dc.c.UserID, dc.zone(), from, to)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "list days", err)
	}
	set := u.Targets.IsSet()
	out := &hzv1.ListDaysResponse{Days: make([]*hzv1.DaySummary, 0, len(rows))}
	for _, r := range rows {
		eff := 0
		if set {
			eff = u.Targets.Kcal + r.DeltaKcal
		}
		out.Days = append(out.Days, &hzv1.DaySummary{
			Date:          protoLocalDate(r.Day),
			Totals:        MacrosOf(round1(r.Kcal), round1(r.ProteinG), round1(r.FatG), round1(r.CarbsG), round1(r.FiberG)),
			EffectiveKcal: int32(eff),
			Entries:       int32(r.Entries),
			KcalLight:     protoLight(views.SummaryKcalLight(r.Kcal, r.Entries, eff, set)),
			WaterMl:       int32(r.WaterML),
		})
	}
	return out, nil
}

func (s *diaryServer) GetMeal(ctx context.Context, req *hzv1.GetMealRequest) (*hzv1.GetMealResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	m, err := s.d.Store.GetAppMeal(ctx, dc.c.UserID, req.GetMealId())
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "get meal", err)
	}
	return &hzv1.GetMealResponse{Meal: s.meal(ctx, dc, m)}, nil
}

// meal converts a meal with its photos; a failure to read the uploads only loses the photo sizes.
func (s *diaryServer) meal(ctx context.Context, dc diaryCall, m domain.MealEntry) *hzv1.Meal {
	photos, err := mealPhotos(ctx, s.d, dc.c.UserID, m)
	if err != nil {
		diaryLog(s.d).WarnContext(ctx, "rpc: meal photos", "meal", m.ID, "err", err)
	}
	return protoMeal(m, dc.loc, photos)
}

func (s *diaryServer) UpdateMeal(ctx context.Context, req *hzv1.UpdateMealRequest) (*hzv1.UpdateMealResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	var edit postgres.MealEdit
	if desc := strings.TrimSpace(req.GetDescription()); desc != "" {
		if utf8.RuneCountInString(desc) > maxDescriptionLen {
			return nil, diaryInvalid(i18n.Tr(ctx, "Слишком длинное описание: не больше 300 символов.", "The description is too long: 300 characters at most."))
		}
		edit.Description = &desc
	}
	if req.GetEatenAt() != nil {
		at, err := dc.instant(req.GetEatenAt())
		if err != nil {
			return nil, err
		}
		edit.EatenAt = &at
	}
	if req.GetItemsSet() && len(req.GetItems()) == 0 {
		return nil, diaryInvalid(i18n.Tr(ctx, "Пустой приём не сохранить — если его не было, удалите запись.", "An empty meal can't be saved — if it didn't happen, delete the entry."))
	}
	if len(req.GetItems()) > 0 {
		items, err := mealItemsFromProto(ctx, req.GetItems())
		if err != nil {
			return nil, err
		}
		edit.Items = items
	}
	var m domain.MealEntry
	if edit.Description == nil && edit.EatenAt == nil && edit.Items == nil {
		m, err = s.d.Store.GetAppMeal(ctx, dc.c.UserID, req.GetMealId())
	} else {
		m, err = s.d.Store.EditMeal(ctx, dc.c.UserID, req.GetMealId(), edit)
	}
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "update meal", err)
	}
	return &hzv1.UpdateMealResponse{Meal: s.meal(ctx, dc, m)}, nil
}

// mealItemsFromProto checks items edited on the meal screen: a name, and amounts a plate can hold.
func mealItemsFromProto(ctx context.Context, in []*hzv1.MealItem) ([]domain.MealItem, error) {
	if len(in) > maxMealItems {
		return nil, diaryInvalid(i18n.Tr(ctx, "Слишком много позиций в одном приёме: не больше 50.", "Too many items in one meal: 50 at most."))
	}
	out := make([]domain.MealItem, 0, len(in))
	for _, p := range in {
		it := MealItemFromProto(p)
		if it.Name == "" {
			return nil, diaryInvalid(i18n.Tr(ctx, "У каждой позиции должно быть название.", "Every item needs a name."))
		}
		if utf8.RuneCountInString(it.Name) > 120 {
			return nil, diaryInvalid(i18n.Tr(ctx, "Слишком длинное название позиции: не больше 120 символов.", "The item's name is too long: 120 characters at most."))
		}
		for _, v := range []float64{it.Grams, it.Kcal, it.ProteinG, it.FatG, it.CarbsG, it.FiberG} {
			if math.IsNaN(v) || math.IsInf(v, 0) || v < 0 {
				return nil, diaryInvalid(i18n.Tr(ctx, "Граммы и КБЖУ не бывают отрицательными.", "Grams, calories and macros can't be negative."))
			}
		}
		if it.Grams > 5000 || it.Kcal > 10000 || it.ProteinG > 1000 || it.FatG > 1000 || it.CarbsG > 1000 || it.FiberG > 500 {
			return nil, diaryInvalid(i18n.Tr(ctx, "Слишком большие числа для одной позиции — проверьте граммы и калории.", "The numbers are too big for one item — check the grams and calories."))
		}
		out = append(out, it)
	}
	return out, nil
}

func (s *diaryServer) DeleteMeal(ctx context.Context, req *hzv1.DeleteMealRequest) (*hzv1.DeleteMealResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	m, err := s.d.Store.DeleteAppMeal(ctx, dc.c.UserID, req.GetMealId())
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "delete meal", err)
	}
	return &hzv1.DeleteMealResponse{Deleted: s.meal(ctx, dc, m)}, nil
}

func (s *diaryServer) UndoLastMeal(ctx context.Context, _ *hzv1.UndoLastMealRequest) (*hzv1.UndoLastMealResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	m, err := s.d.Store.UndoLastAppMeal(ctx, dc.c.UserID)
	if errors.Is(err, postgres.ErrNoMealsToUndo) {
		return &hzv1.UndoLastMealResponse{}, nil
	}
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "undo last meal", err)
	}
	return &hzv1.UndoLastMealResponse{Deleted: s.meal(ctx, dc, m)}, nil
}

func (s *diaryServer) ListChanges(ctx context.Context, req *hzv1.ListChangesRequest) (*hzv1.ListChangesResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	limit := int(req.GetLimit())
	switch {
	case limit < 0 || req.GetAfterSeq() < 0:
		return nil, diaryInvalid(i18n.Tr(ctx, "after_seq и limit не бывают отрицательными.", "after_seq and limit can't be negative."))
	case limit == 0:
		limit = changesDefault
	case limit > changesMax:
		return nil, diaryInvalid(i18n.Trf(ctx, "Не больше %s изменений за раз.", "No more than %s changes at once.", i18n.From(ctx).Int(changesMax)))
	}
	ch, err := s.d.Store.ListChanges(ctx, dc.c.UserID, req.GetAfterSeq(), limit, changesSettle)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "list changes", err)
	}
	var meals []domain.MealEntry
	for _, c := range ch.Meals {
		if c.Meal != nil {
			meals = append(meals, *c.Meal)
		}
	}
	photos, err := mealPhotos(ctx, s.d, dc.c.UserID, meals...)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "change photos", err)
	}
	out := &hzv1.ListChangesResponse{NextSeq: ch.NextSeq, HasMore: ch.HasMore}
	for _, c := range ch.Meals {
		mc := &hzv1.MealChange{Seq: c.Seq, MealId: c.MealID, Deleted: c.Deleted}
		if c.Meal != nil {
			mc.Meal = protoMeal(*c.Meal, dc.loc, photos)
		}
		out.Meals = append(out.Meals, mc)
	}
	for _, c := range ch.Water {
		wc := &hzv1.WaterChange{Seq: c.Seq, WaterId: c.WaterID, Deleted: c.Deleted}
		if c.Entry != nil {
			wc.Entry = protoWaterEntry(*c.Entry)
		}
		out.Water = append(out.Water, wc)
	}
	return out, nil
}

// waterGoal is the profile's water goal (2 l without a weight).
func waterGoal(u postgres.AppUser) int { return profile.WaterGoalML(u.Profile.WeightKG) }
