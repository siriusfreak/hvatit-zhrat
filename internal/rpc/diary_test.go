package rpc

import (
	"context"
	"io"
	"log/slog"
	"math/rand/v2"
	"net"
	"os"
	"sync"
	"testing"
	"time"

	"github.com/jackc/pgx/v5/pgxpool"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/credentials/insecure"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"
	"google.golang.org/grpc/test/bufconn"
	"google.golang.org/protobuf/types/known/timestamppb"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// diaryEnv runs the diary-side services over bufconn against a real PostgreSQL
// (FOODBOT_TEST_DATABASE_URL), for one user whose Caller a test interceptor injects in place of the
// auth interceptor. The clock is fixed unless a test moves it.
type diaryEnv struct {
	t     *testing.T
	ctx   context.Context
	store *postgres.Store
	db    *pgxpool.Pool
	deps  *Deps
	loc   *time.Location

	mu     sync.Mutex
	caller Caller
	now    time.Time

	profile  hzv1.ProfileServiceClient
	diary    hzv1.DiaryServiceClient
	water    hzv1.WaterServiceClient
	activity hzv1.ActivityServiceClient
	bank     hzv1.BankServiceClient
	progress hzv1.ProgressServiceClient
	receipts hzv1.ReceiptServiceClient
	recipes  hzv1.RecipeServiceClient

	receiptSrv *receiptServer
}

// diaryTestNow is a Sunday afternoon in Moscow: half of the eating day is gone.
var diaryTestNow = time.Date(2026, 12, 20, 14, 30, 0, 0, time.FixedZone("MSK", 3*3600))

type diaryEnvOptions struct {
	tz        string
	now       time.Time
	receiptAI receiptAI
	recipeAI  recipeAI
}

func startDiaryEnv(t *testing.T, opt diaryEnvOptions) *diaryEnv {
	t.Helper()
	url := os.Getenv("FOODBOT_TEST_DATABASE_URL")
	if url == "" {
		t.Skip("FOODBOT_TEST_DATABASE_URL is not set")
	}
	if opt.tz == "" {
		opt.tz = "Europe/Moscow"
	}
	if opt.now.IsZero() {
		opt.now = diaryTestNow
	}
	ctx := context.Background()
	store, err := postgres.NewStore(ctx, url)
	if err != nil {
		t.Fatalf("store: %v", err)
	}
	db, err := pgxpool.New(ctx, url)
	if err != nil {
		t.Fatalf("pool: %v", err)
	}
	loc, err := time.LoadLocation(opt.tz)
	if err != nil {
		t.Fatal(err)
	}
	e := &diaryEnv{t: t, ctx: ctx, store: store, db: db, loc: loc, now: opt.now}
	e.deps = &Deps{
		Store: store,
		Log:   slog.New(slog.NewTextHandler(io.Discard, nil)),
		Now: func() time.Time {
			e.mu.Lock()
			defer e.mu.Unlock()
			return e.now
		},
	}
	e.caller = Caller{UserID: e.newUser(opt.tz), Timezone: opt.tz, Access: domain.AccessApproved, Consent: true}

	srv := grpc.NewServer(grpc.UnaryInterceptor(func(ctx context.Context, req any, _ *grpc.UnaryServerInfo, h grpc.UnaryHandler) (any, error) {
		e.mu.Lock()
		c := e.caller
		e.mu.Unlock()
		if c.UserID != 0 {
			ctx = WithCaller(ctx, c)
		}
		return h(ctx, req)
	}))
	hzv1.RegisterProfileServiceServer(srv, NewProfileServer(e.deps))
	hzv1.RegisterDiaryServiceServer(srv, NewDiaryServer(e.deps))
	hzv1.RegisterWaterServiceServer(srv, NewWaterServer(e.deps))
	hzv1.RegisterActivityServiceServer(srv, NewActivityServer(e.deps))
	hzv1.RegisterBankServiceServer(srv, NewBankServer(e.deps))
	hzv1.RegisterProgressServiceServer(srv, NewProgressServer(e.deps))
	e.receiptSrv = &receiptServer{d: e.deps, ai: opt.receiptAI}
	hzv1.RegisterReceiptServiceServer(srv, e.receiptSrv)
	hzv1.RegisterRecipeServiceServer(srv, &recipeServer{d: e.deps, ai: opt.recipeAI})

	lis := bufconn.Listen(1 << 20)
	go func() { _ = srv.Serve(lis) }()
	conn, err := grpc.NewClient("passthrough:///bufnet",
		grpc.WithContextDialer(func(ctx context.Context, _ string) (net.Conn, error) { return lis.DialContext(ctx) }),
		grpc.WithTransportCredentials(insecure.NewCredentials()))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		_ = conn.Close()
		srv.Stop()
		e.receiptSrv.bg.Wait() // background enrichment must not outlive the store
		store.Close()
		db.Close()
	})
	e.profile = hzv1.NewProfileServiceClient(conn)
	e.diary = hzv1.NewDiaryServiceClient(conn)
	e.water = hzv1.NewWaterServiceClient(conn)
	e.activity = hzv1.NewActivityServiceClient(conn)
	e.bank = hzv1.NewBankServiceClient(conn)
	e.progress = hzv1.NewProgressServiceClient(conn)
	e.receipts = hzv1.NewReceiptServiceClient(conn)
	e.recipes = hzv1.NewRecipeServiceClient(conn)
	return e
}

// newUser creates a user (an app-style negative id far from the sequence) and removes everything of
// theirs afterwards, the tables without a foreign key included.
func (e *diaryEnv) newUser(tz string) int64 {
	e.t.Helper()
	id := -(9_000_000_000_000 + rand.Int64N(1_000_000_000_000))
	if err := e.store.UpsertUser(e.ctx, domain.User{TGUserID: id, FirstName: "test", Timezone: tz}); err != nil {
		e.t.Fatal(err)
	}
	e.t.Cleanup(func() {
		for _, q := range []string{
			`DELETE FROM day_adjustments WHERE tg_user_id = $1`,
			`DELETE FROM water_entries WHERE tg_user_id = $1`,
			`DELETE FROM sync_tombstones WHERE tg_user_id = $1`,
			`DELETE FROM users WHERE tg_user_id = $1`,
		} {
			_, _ = e.db.Exec(context.Background(), q, id)
		}
	})
	return id
}

func (e *diaryEnv) uid() int64 { return e.caller.UserID }

func (e *diaryEnv) setNow(t time.Time) {
	e.mu.Lock()
	e.now = t
	e.mu.Unlock()
}

func (e *diaryEnv) setCaller(f func(*Caller)) {
	e.mu.Lock()
	f(&e.caller)
	e.mu.Unlock()
}

// local is a wall-clock time of the user's zone, days relative to the env's today.
func (e *diaryEnv) local(daysAgo, hh, mm int) time.Time {
	n := e.now.In(e.loc)
	return time.Date(n.Year(), n.Month(), n.Day()-daysAgo, hh, mm, 0, 0, e.loc)
}

func (e *diaryEnv) today() time.Time {
	n := e.now.In(e.loc)
	return time.Date(n.Year(), n.Month(), n.Day(), 0, 0, 0, 0, time.UTC)
}

func (e *diaryEnv) meal(userID int64, at time.Time, kcal, protein float64) int64 {
	e.t.Helper()
	m := domain.MealEntry{TGUserID: userID, EatenAt: at, Description: "Тестовое блюдо", Source: domain.SourceText,
		Confidence: domain.ConfidenceMedium,
		Items:      []domain.MealItem{{Name: "блюдо", Grams: 300, Kcal: kcal, ProteinG: protein, FatG: 10, CarbsG: 30, FiberG: 3, Source: domain.ItemSourceModel}}}
	m.SumTotals()
	id, err := e.store.InsertMeal(e.ctx, m)
	if err != nil {
		e.t.Fatal(err)
	}
	return id
}

// setProfile gives the user the notes' example profile: 2088 kcal, P 144 / F 63 / C 237, 80 kg.
func (e *diaryEnv) setProfile() {
	e.t.Helper()
	if _, err := e.profile.UpdateProfile(e.ctx, &hzv1.UpdateProfileRequest{Profile: diaryExampleProfile()}); err != nil {
		e.t.Fatal(err)
	}
}

func wantDiaryCode(t *testing.T, err error, code codes.Code) {
	t.Helper()
	if status.Code(err) != code {
		t.Fatalf("want %v, got %v", code, err)
	}
}

func diaryReason(md metadata.MD) string {
	if v := md.Get("hz-reason"); len(v) > 0 {
		return v[0]
	}
	return ""
}

func diaryDate(t time.Time) *hzv1.LocalDate {
	return &hzv1.LocalDate{Year: int32(t.Year()), Month: int32(t.Month()), Day: int32(t.Day())}
}

func TestDiaryRequiresACaller(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	e.setCaller(func(c *Caller) { c.UserID = 0 })
	_, err := e.diary.GetDay(e.ctx, &hzv1.GetDayRequest{})
	wantDiaryCode(t, err, codes.Unauthenticated)
}

// Today as the bot's /today shows it, plus what the app needs around it.
func TestGetDay(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	e.setProfile()
	uid := e.uid()

	breakfast := e.meal(uid, e.local(0, 9, 0), 650, 30)
	e.meal(uid, e.local(0, 13, 0), 700, 25)
	if _, err := e.store.AddWaterAt(e.ctx, uid, 200, e.local(0, 9, 0), breakfast); err != nil { // the tea
		t.Fatal(err)
	}
	if _, _, err := e.store.AddWaterEntry(e.ctx, uid, 500, e.local(0, 11, 0), "manual", ""); err != nil {
		t.Fatal(err)
	}
	if err := e.store.AddDayAdjustmentOn(e.ctx, uid, e.today(), -200, "carry:test"); err != nil {
		t.Fatal(err)
	}
	if _, _, err := e.store.RecordActivity(e.ctx, uid, postgres.ActivityEntry{DoneAt: e.local(0, 8, 0), Kind: "walk", Title: "Ходьба", Minutes: 30, Kcal: 90}, nil); err != nil {
		t.Fatal(err)
	}
	if err := e.store.UpsertDailyActivity(e.ctx, uid, []postgres.DailyActivity{{Day: e.today(), Source: "apple_health", Steps: 8123, ActiveKcal: 410}}); err != nil {
		t.Fatal(err)
	}
	// Yesterday: 2 entries, 2 600 kcal against 2 088 — a surplus of 512 to carry.
	e.meal(uid, e.local(1, 9, 0), 1300, 50)
	e.meal(uid, e.local(1, 19, 0), 1300, 50)
	// Late last night and just after midnight today: Moscow's midnight splits them.
	e.meal(uid, e.local(1, 23, 59), 0.5, 0)
	for _, st := range []string{"ready", "needs_answer", "queued"} {
		if _, err := e.db.Exec(e.ctx, `INSERT INTO meal_drafts (tg_user_id, origin, status) VALUES ($1, 'auto', $2)`, uid, st); err != nil {
			t.Fatal(err)
		}
	}

	resp, err := e.diary.GetDay(e.ctx, &hzv1.GetDayRequest{})
	if err != nil {
		t.Fatal(err)
	}
	d := resp.GetDay()
	if !d.GetIsToday() || d.GetDate().GetDay() != 20 || len(d.GetMeals()) != 2 || d.GetMeals()[0].GetId() != breakfast {
		t.Fatalf("day %+v", d)
	}
	if d.GetTotals().GetKcal() != 1350 || d.GetTotals().GetProteinG() != 55 || d.GetMeals()[0].GetWaterMl() != 200 ||
		d.GetMeals()[0].GetMealType() != hzv1.MealType_MEAL_TYPE_BREAKFAST || d.GetMeals()[1].GetMealType() != hzv1.MealType_MEAL_TYPE_LUNCH {
		t.Errorf("meals %+v / %+v", d.GetTotals(), d.GetMeals())
	}
	tg := d.GetTargets()
	if tg.GetBaseKcal() != 2088 || tg.GetAdjustmentKcal() != -200 || tg.GetEffectiveKcal() != 1888 || tg.GetFiberG() != 29 || tg.GetWaterMl() != 2600 {
		t.Errorf("targets %+v", tg)
	}
	if d.GetRemainingKcal() != 538 || d.GetWaterMl() != 700 || len(d.GetWater()) != 2 || d.GetDayProgress() != 0.5 {
		t.Errorf("remaining %v water %d/%d progress %v", d.GetRemainingKcal(), d.GetWaterMl(), len(d.GetWater()), d.GetDayProgress())
	}
	// 1350/1888 green; protein 55/72 = 0.76 yellow; fat 20/63 green; carbs 60/237 green; fibre 6/14.5 = 0.41 red;
	// water 700/1300 = 0.54 red.
	l := d.GetLights()
	if l.GetKcal() != hzv1.Light_LIGHT_GREEN || l.GetProtein() != hzv1.Light_LIGHT_YELLOW || l.GetFat() != hzv1.Light_LIGHT_GREEN ||
		l.GetCarbs() != hzv1.Light_LIGHT_GREEN || l.GetFiber() != hzv1.Light_LIGHT_RED || l.GetWater() != hzv1.Light_LIGHT_RED {
		t.Errorf("lights %+v", l)
	}
	if d.GetSteps() != 8123 || d.GetActiveKcal() != 410 || len(d.GetActivities()) != 1 || d.GetActivities()[0].GetKind() != "walk" {
		t.Errorf("movement %d %d %+v", d.GetSteps(), d.GetActiveKcal(), d.GetActivities())
	}
	co := resp.GetCarryOffer()
	if co == nil || co.GetAmountKcal() != 513 || co.GetDeficit() || co.GetEatenKcal() != 2601 || co.GetTargetKcal() != 2088 ||
		co.GetSkip() != hzv1.CarrySkip_CARRY_SKIP_UNSPECIFIED || co.GetSourceDate().GetDay() != 19 {
		t.Errorf("carry offer %+v", co)
	}
	if resp.GetOpenDrafts() != 2 {
		t.Errorf("open drafts %d", resp.GetOpenDrafts())
	}

	// Yesterday: not today, no offer, the whole day expected.
	y, err := e.diary.GetDay(e.ctx, &hzv1.GetDayRequest{Date: diaryDate(e.today().AddDate(0, 0, -1))})
	if err != nil {
		t.Fatal(err)
	}
	if y.GetDay().GetIsToday() || y.GetCarryOffer() != nil || y.GetDay().GetDayProgress() != 1 || len(y.GetDay().GetMeals()) != 3 {
		t.Errorf("yesterday %+v", y)
	}

	_, err = e.diary.GetDay(e.ctx, &hzv1.GetDayRequest{Date: &hzv1.LocalDate{Year: 2026, Month: 2, Day: 30}})
	wantDiaryCode(t, err, codes.InvalidArgument)
}

func TestListDays(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	e.setProfile()
	uid := e.uid()
	e.meal(uid, e.local(2, 12, 0), 2300, 100)
	e.meal(uid, e.local(0, 12, 0), 500, 20)
	if err := e.store.AddDayAdjustmentOn(e.ctx, uid, e.today().AddDate(0, 0, -2), -100, "carry:x"); err != nil {
		t.Fatal(err)
	}
	if _, _, err := e.store.AddWaterEntry(e.ctx, uid, 300, e.local(1, 10, 0), "manual", ""); err != nil {
		t.Fatal(err)
	}
	resp, err := e.diary.ListDays(e.ctx, &hzv1.ListDaysRequest{From: diaryDate(e.today().AddDate(0, 0, -6)), To: diaryDate(e.today())})
	if err != nil {
		t.Fatal(err)
	}
	days := resp.GetDays()
	if len(days) != 7 {
		t.Fatalf("seven days, empty ones included: %d", len(days))
	}
	twoAgo, yesterday, today := days[4], days[5], days[6]
	// 2300 against 2088 − 100 = 1988: 1.157, red.
	if twoAgo.GetEntries() != 1 || twoAgo.GetEffectiveKcal() != 1988 || twoAgo.GetKcalLight() != hzv1.Light_LIGHT_RED {
		t.Errorf("two days ago %+v", twoAgo)
	}
	if yesterday.GetEntries() != 0 || yesterday.GetWaterMl() != 300 || yesterday.GetKcalLight() != hzv1.Light_LIGHT_NONE || yesterday.GetEffectiveKcal() != 2088 {
		t.Errorf("yesterday %+v", yesterday)
	}
	if today.GetTotals().GetKcal() != 500 || today.GetKcalLight() != hzv1.Light_LIGHT_GREEN || days[0].GetDate().GetDay() != 14 {
		t.Errorf("today %+v first %+v", today, days[0])
	}

	for _, bad := range []*hzv1.ListDaysRequest{
		{To: diaryDate(e.today())},
		{From: diaryDate(e.today()), To: diaryDate(e.today().AddDate(0, 0, -1))},
		{From: diaryDate(e.today().AddDate(0, 0, -400)), To: diaryDate(e.today())},
	} {
		_, err := e.diary.ListDays(e.ctx, bad)
		wantDiaryCode(t, err, codes.InvalidArgument)
	}
}

func TestMealsThroughTheAPI(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	uid := e.uid()
	other := e.newUser("Europe/Moscow")
	mine := e.meal(uid, e.local(0, 9, 0), 400, 20)
	foreign := e.meal(other, e.local(0, 9, 0), 400, 20)

	got, err := e.diary.GetMeal(e.ctx, &hzv1.GetMealRequest{MealId: mine})
	if err != nil || got.GetMeal().GetChangeSeq() == 0 || got.GetMeal().GetUpdatedAt() == nil {
		t.Fatalf("get %+v %v", got, err)
	}
	_, err = e.diary.GetMeal(e.ctx, &hzv1.GetMealRequest{MealId: foreign})
	wantDiaryCode(t, err, codes.NotFound)

	// Items replace the old ones and the totals follow them.
	up, err := e.diary.UpdateMeal(e.ctx, &hzv1.UpdateMealRequest{
		MealId: mine, Description: "Сырники со сметаной", EatenAt: timestamppb.New(e.local(0, 10, 15)),
		Items: []*hzv1.MealItem{
			{Name: "сырники", Grams: 150, Macros: &hzv1.Macros{Kcal: 330, ProteinG: 24, FatG: 14, CarbsG: 27, FiberG: 1}},
			{Name: "сметана 15%", Grams: 30, Macros: &hzv1.Macros{Kcal: 49, ProteinG: 1, FatG: 4.5, CarbsG: 1}},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	m := up.GetMeal()
	if m.GetDescription() != "Сырники со сметаной" || m.GetTotals().GetKcal() != 379 || m.GetTotals().GetFatG() != 18.5 ||
		len(m.GetItems()) != 2 || m.GetItems()[0].GetSource() != hzv1.ItemSource_ITEM_SOURCE_USER || m.GetChangeSeq() <= got.GetMeal().GetChangeSeq() {
		t.Errorf("updated %+v", m)
	}
	for _, bad := range []*hzv1.UpdateMealRequest{
		{MealId: mine, ItemsSet: true},
		{MealId: mine, EatenAt: timestamppb.New(e.now.Add(3 * time.Hour))},
		{MealId: mine, Items: []*hzv1.MealItem{{Name: " ", Grams: 10}}},
		{MealId: mine, Items: []*hzv1.MealItem{{Name: "x", Macros: &hzv1.Macros{Kcal: -5}}}},
	} {
		_, err := e.diary.UpdateMeal(e.ctx, bad)
		wantDiaryCode(t, err, codes.InvalidArgument)
	}
	_, err = e.diary.UpdateMeal(e.ctx, &hzv1.UpdateMealRequest{MealId: foreign, Description: "чужое"})
	wantDiaryCode(t, err, codes.NotFound)

	// Undo takes the latest eaten_at; a second undo of an empty diary answers with nothing.
	later := e.meal(uid, e.local(0, 13, 0), 600, 30)
	undo, err := e.diary.UndoLastMeal(e.ctx, &hzv1.UndoLastMealRequest{})
	if err != nil || undo.GetDeleted().GetId() != later {
		t.Fatalf("undo %+v %v", undo, err)
	}
	del, err := e.diary.DeleteMeal(e.ctx, &hzv1.DeleteMealRequest{MealId: mine})
	if err != nil || del.GetDeleted().GetDescription() != "Сырники со сметаной" {
		t.Fatalf("delete %+v %v", del, err)
	}
	_, err = e.diary.DeleteMeal(e.ctx, &hzv1.DeleteMealRequest{MealId: mine})
	wantDiaryCode(t, err, codes.NotFound)
	if empty, err := e.diary.UndoLastMeal(e.ctx, &hzv1.UndoLastMealRequest{}); err != nil || empty.GetDeleted() != nil {
		t.Errorf("empty undo %+v %v", empty, err)
	}
}

func TestListChangesThroughTheAPI(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{now: time.Now()})
	uid := e.uid()
	mealID := e.meal(uid, e.local(0, 9, 0), 400, 20)
	if _, err := e.water.AddWater(e.ctx, &hzv1.AddWaterRequest{Ml: 250}); err != nil {
		t.Fatal(err)
	}
	first, err := e.diary.ListChanges(e.ctx, &hzv1.ListChangesRequest{})
	if err != nil {
		t.Fatal(err)
	}
	if len(first.GetMeals()) != 1 || first.GetMeals()[0].GetMeal().GetId() != mealID || len(first.GetWater()) != 1 ||
		first.GetWater()[0].GetEntry().GetMl() != 250 || first.GetHasMore() {
		t.Fatalf("changes %+v", first)
	}
	// Just written: delivered now, and again next time (the cursor waits for late commits beneath them).
	if first.GetNextSeq() != 0 {
		t.Errorf("fresh changes must not move the cursor yet: %d", first.GetNextSeq())
	}
	if _, err := e.diary.DeleteMeal(e.ctx, &hzv1.DeleteMealRequest{MealId: mealID}); err != nil {
		t.Fatal(err)
	}
	after, err := e.diary.ListChanges(e.ctx, &hzv1.ListChangesRequest{AfterSeq: first.GetMeals()[0].GetSeq()})
	if err != nil || len(after.GetMeals()) != 1 || !after.GetMeals()[0].GetDeleted() || after.GetMeals()[0].GetMeal() != nil {
		t.Errorf("tombstone %+v %v", after, err)
	}
	_, err = e.diary.ListChanges(e.ctx, &hzv1.ListChangesRequest{Limit: 1001})
	wantDiaryCode(t, err, codes.InvalidArgument)
}
