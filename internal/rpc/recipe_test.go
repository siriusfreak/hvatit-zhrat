package rpc

import (
	"context"
	"strings"
	"sync"
	"testing"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

type fakeRecipeAI struct {
	mu     sync.Mutex
	turns  [][]agent.RecipeTurn
	answer string
}

func (f *fakeRecipeAI) RunRecipe(_ context.Context, turns []agent.RecipeTurn) (string, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.turns = append(f.turns, turns)
	return f.answer, nil
}

func (f *fakeRecipeAI) last() []agent.RecipeTurn {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.turns[len(f.turns)-1]
}

func TestRecipeService(t *testing.T) {
	ai := &fakeRecipeAI{answer: `<h4>Ужин ~19:00 — Курица с рисом</h4><ul><li>Курица — 150 г</li></ul><p><b>~450 ккал</b> · Б 40</p>`}
	// The purchases are looked up against the database's clock: the env runs on the real one.
	e := startDiaryEnv(t, diaryEnvOptions{now: time.Now(), recipeAI: ai})

	ctxResp, err := e.recipes.GetRecipeContext(e.ctx, &hzv1.GetRecipeContextRequest{})
	if err != nil || ctxResp.GetTargetsSet() || ctxResp.GetRemaining().GetKcal() != 0 || len(ctxResp.GetPurchases()) != 0 {
		t.Fatalf("no targets yet: %+v %v", ctxResp, err)
	}
	var md metadata.MD
	_, err = e.recipes.SuggestRecipe(e.ctx, &hzv1.SuggestRecipeRequest{Pantry: "курица"}, grpc.Trailer(&md))
	wantDiaryCode(t, err, codes.FailedPrecondition)
	if diaryReason(md) != "NO_TARGETS" {
		t.Errorf("reason %q", diaryReason(md))
	}
	md = metadata.MD{}
	_, err = e.recipes.SuggestRecipe(e.ctx, &hzv1.SuggestRecipeRequest{UsePurchases: true}, grpc.Trailer(&md))
	wantDiaryCode(t, err, codes.FailedPrecondition)

	e.setProfile()
	uid := e.uid()
	// Breakfast at the start of today: early enough to be before now whatever the hour.
	start := time.Date(e.now.In(e.loc).Year(), e.now.In(e.loc).Month(), e.now.In(e.loc).Day(), 0, 1, 0, 0, e.loc)
	e.meal(uid, start, 1200, 60)
	if err := e.store.AddDayAdjustmentOn(e.ctx, uid, e.today(), -100, "carry:test"); err != nil {
		t.Fatal(err)
	}
	if _, _, err := e.store.InsertReceipt(e.ctx, domain.Receipt{TGUserID: uid, PurchasedAt: time.Now().Add(-time.Hour), Store: "Пятёрочка",
		Total: 100, Source: domain.ReceiptSourceText, Items: []domain.ReceiptItem{
			{RawName: "ХЛЕБ", Name: "Хлеб цельнозерновой"}, {RawName: "ПАКЕТ", Name: "Пакет", NotFood: true}, {RawName: "ГРЕЧКА", Name: "Гречка"},
		}}); err != nil {
		t.Fatal(err)
	}

	ctxResp, err = e.recipes.GetRecipeContext(e.ctx, &hzv1.GetRecipeContextRequest{})
	if err != nil {
		t.Fatal(err)
	}
	// 2088 − 100 − 1200; protein 144 − 60; fibre 29 − 3.
	if r := ctxResp.GetRemaining(); !ctxResp.GetTargetsSet() || r.GetKcal() != 788 || r.GetProteinG() != 84 || r.GetFiberG() != 26 {
		t.Errorf("remaining %+v", r)
	}
	if p := ctxResp.GetPurchases(); len(p) != 2 || p[0] != "Хлеб цельнозерновой" || p[1] != "Гречка" {
		t.Errorf("purchases %v", p)
	}

	resp, err := e.recipes.SuggestRecipe(e.ctx, &hzv1.SuggestRecipeRequest{Pantry: "курица, рис"})
	if err != nil {
		t.Fatal(err)
	}
	if resp.GetText() != "**Ужин ~19:00 — Курица с рисом**\n\n• Курица — 150 г\n\n**~450 ккал** · Б 40" || resp.GetRemaining().GetKcal() != 788 {
		t.Errorf("suggestion %q %+v", resp.GetText(), resp.GetRemaining())
	}
	turns := ai.last()
	if len(turns) != 1 || !strings.Contains(turns[0].Text, "Остаток на сегодня: 788 ккал") || !strings.Contains(turns[0].Text, "курица, рис") ||
		!strings.Contains(turns[0].Text, "Недавно куплено по чекам: Хлеб цельнозерновой, Гречка") || !strings.Contains(turns[0].Text, "Тестовое блюдо") {
		t.Errorf("prompt %q", turns[0].Text)
	}

	// From what was bought: the purchases become the pantry.
	if _, err := e.recipes.SuggestRecipe(e.ctx, &hzv1.SuggestRecipeRequest{UsePurchases: true}); err != nil {
		t.Fatal(err)
	}
	if turns := ai.last(); !strings.Contains(turns[0].Text, "Из чего готовить (со слов пользователя): Хлеб цельнозерновой, Гречка") {
		t.Errorf("pantry from purchases %q", turns[0].Text)
	}
	// A follow-up continues the conversation statelessly; without the previous text it is a wish.
	if _, err := e.recipes.SuggestRecipe(e.ctx, &hzv1.SuggestRecipeRequest{Pantry: "курица", FollowUp: "без духовки", Previous: "Курица в духовке"}); err != nil {
		t.Fatal(err)
	}
	if turns := ai.last(); len(turns) != 3 || turns[1].Role != "model" || turns[1].Text != "Курица в духовке" || turns[2].Text != "без духовки" {
		t.Errorf("follow-up turns %+v", turns)
	}
	if _, err := e.recipes.SuggestRecipe(e.ctx, &hzv1.SuggestRecipeRequest{FollowUp: "без духовки"}); err != nil {
		t.Fatal(err)
	}
	if turns := ai.last(); len(turns) != 1 || !strings.Contains(turns[0].Text, "Пожелание пользователя: без духовки") {
		t.Errorf("wish %+v", turns)
	}

	// The norm eaten up: no recipe, a gentle no.
	e.meal(uid, start.Add(time.Minute), 900, 10)
	_, err = e.recipes.SuggestRecipe(e.ctx, &hzv1.SuggestRecipeRequest{Pantry: "курица"})
	wantDiaryCode(t, err, codes.FailedPrecondition)

	e.setCaller(func(c *Caller) { c.Consent = false })
	md = metadata.MD{}
	_, err = e.recipes.SuggestRecipe(e.ctx, &hzv1.SuggestRecipeRequest{Pantry: "курица"}, grpc.Trailer(&md))
	wantDiaryCode(t, err, codes.FailedPrecondition)
	if diaryReason(md) != "CONSENT_REQUIRED" {
		t.Errorf("reason %q", diaryReason(md))
	}
	_, err = e.recipes.SuggestRecipe(e.ctx, &hzv1.SuggestRecipeRequest{Pantry: strings.Repeat("я", 2001)})
	wantDiaryCode(t, err, codes.InvalidArgument)
}
