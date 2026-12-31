package rpc

import (
	"context"
	"strings"
	"time"
	"unicode/utf8"

	"google.golang.org/grpc/codes"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/views"
)

// recipeServer implements hzv1.RecipeServiceServer: «что приготовить» on what is left of today's norm,
// from what was bought (the bot's 🍳 Рецепт).
type recipeServer struct {
	hzv1.UnimplementedRecipeServiceServer
	d  *Deps
	ai recipeAI // nil without an agent
}

// recipeAI is what the recipe service needs of the agent; *agent.Nutritionist in production.
type recipeAI interface {
	RunRecipe(ctx context.Context, turns []agent.RecipeTurn) (string, error)
}

var _ recipeAI = (*agent.Nutritionist)(nil)

func NewRecipeServer(d *Deps) hzv1.RecipeServiceServer {
	s := &recipeServer{d: d}
	if d != nil && d.Agent != nil {
		s.ai = d.Agent
	}
	return s
}

const (
	recipeTimeout     = 2 * time.Minute // the bot's
	maxPantryLen      = 2000
	maxFollowUpLen    = 1000
	maxPreviousRecipe = 20000
)

// recipeBudget is today's remainder and what the caller ate today.
type recipeBudget struct {
	remaining views.Remaining
	eaten     []string
}

func loadRecipeBudget(ctx context.Context, d *Deps, dc diaryCall, u postgres.AppUser) (recipeBudget, error) {
	from, to := dc.bounds(dc.today())
	meals, err := d.Store.MealsBetween(ctx, dc.c.UserID, from, to)
	if err != nil {
		return recipeBudget{}, diaryStoreErr(ctx, d, "recipe meals", err)
	}
	adj, err := d.Store.AdjustmentOn(ctx, dc.c.UserID, dc.today())
	if err != nil {
		return recipeBudget{}, diaryStoreErr(ctx, d, "recipe adjustment", err)
	}
	var tot views.Totals
	var b recipeBudget
	for _, m := range meals {
		tot.Kcal += m.TotalKcal
		tot.ProteinG += m.TotalProteinG
		tot.FatG += m.TotalFatG
		tot.CarbsG += m.TotalCarbsG
		tot.FiberG += m.TotalFiberG
		b.eaten = append(b.eaten, m.Description)
	}
	tot = views.Totals{Kcal: round1(tot.Kcal), ProteinG: round1(tot.ProteinG), FatG: round1(tot.FatG),
		CarbsG: round1(tot.CarbsG), FiberG: round1(tot.FiberG)}
	b.remaining = views.RemainingOf(u.Targets, adj, tot)
	return b, nil
}

// recentPurchases are the edible names bought in the last week (≤ 20, newest first).
func recentPurchases(ctx context.Context, d *Deps, userID int64) ([]string, error) {
	rows, err := d.Store.FindPurchases(ctx, userID, "", views.RecipePurchaseDays, 30)
	if err != nil {
		return nil, diaryStoreErr(ctx, d, "recipe purchases", err)
	}
	lines := make([]views.Purchase, len(rows))
	for i, r := range rows {
		lines[i] = views.Purchase{Name: r.Name, NotFood: r.NotFood}
	}
	return views.RecentPurchaseNames(lines, views.RecipePurchaseMax), nil
}

func protoRemaining(r views.Remaining) *hzv1.Macros {
	return MacrosOf(float64(r.Kcal), float64(r.ProteinG), float64(r.FatG), float64(r.CarbsG), float64(r.FiberG))
}

func (s *recipeServer) GetRecipeContext(ctx context.Context, _ *hzv1.GetRecipeContextRequest) (*hzv1.GetRecipeContextResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	u, err := dc.user(ctx, s.d)
	if err != nil {
		return nil, err
	}
	out := &hzv1.GetRecipeContextResponse{TargetsSet: u.Targets.IsSet(), Remaining: &hzv1.Macros{}}
	if out.TargetsSet {
		b, err := loadRecipeBudget(ctx, s.d, dc, u)
		if err != nil {
			return nil, err
		}
		out.Remaining = protoRemaining(b.remaining)
	}
	if out.Purchases, err = recentPurchases(ctx, s.d, dc.c.UserID); err != nil {
		return nil, err
	}
	return out, nil
}

// SuggestRecipe asks the reasoning model for meals that fit what is left of today's norm — from the
// pantry, or from the week's purchases — and answers in plain text with **bold** marks.
func (s *recipeServer) SuggestRecipe(ctx context.Context, req *hzv1.SuggestRecipeRequest) (*hzv1.SuggestRecipeResponse, error) {
	pantry := strings.TrimSpace(req.GetPantry())
	followUp := strings.TrimSpace(req.GetFollowUp())
	previous := strings.TrimSpace(req.GetPrevious())
	switch {
	case utf8.RuneCountInString(pantry) > maxPantryLen:
		return nil, diaryInvalid(i18n.Trf(ctx, "Слишком длинный список продуктов: не больше %s символов.", "The product list is too long: %s characters at most.", i18n.From(ctx).Int(maxPantryLen)))
	case utf8.RuneCountInString(followUp) > maxFollowUpLen:
		return nil, diaryInvalid(i18n.Trf(ctx, "Слишком длинное уточнение: не больше %s символов.", "The follow-up is too long: %s characters at most.", i18n.From(ctx).Int(maxFollowUpLen)))
	case utf8.RuneCountInString(previous) > maxPreviousRecipe:
		return nil, diaryInvalid(i18n.Tr(ctx, "Предыдущий рецепт слишком длинный.", "The previous recipe is too long."))
	}
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	if err := requireAIConsent(ctx, dc.c); err != nil {
		return nil, err
	}
	if s.ai == nil {
		return nil, aiUnavailable(ctx)
	}
	u, err := dc.user(ctx, s.d)
	if err != nil {
		return nil, err
	}
	if !u.Targets.IsSet() {
		return nil, diaryNoTargets(ctx)
	}
	release, err := s.d.inlineAI(ctx, dc.c)
	if err != nil {
		return nil, err
	}
	defer release()
	b, err := loadRecipeBudget(ctx, s.d, dc, u)
	if err != nil {
		return nil, err
	}
	if b.remaining.Kcal <= 0 {
		msg := i18n.Tr(ctx, "Дневная норма на сегодня уже исчерпана — на сегодня лучше остановиться 🙂", "Today's target is already used up — better to stop for today 🙂")
		if b.remaining.Kcal < 0 {
			msg = i18n.Trf(ctx, "Дневная норма на сегодня уже исчерпана (перебор %s) — на сегодня лучше остановиться 🙂", "Today's target is already used up (%s over) — better to stop for today 🙂",
				i18n.From(ctx).Unit(-b.remaining.Kcal, "ккал", "kcal"))
		}
		return nil, StatusReason(ctx, codes.FailedPrecondition, hzv1.Reason_REASON_UNSPECIFIED, msg)
	}
	purchases, err := recentPurchases(ctx, s.d, dc.c.UserID)
	if err != nil {
		return nil, err
	}
	if pantry == "" && req.GetUsePurchases() {
		if len(purchases) == 0 {
			return nil, StatusReason(ctx, codes.FailedPrecondition, hzv1.Reason_REASON_UNSPECIFIED,
				i18n.Tr(ctx, "В чеках за неделю ничего съедобного не нашёл — напишите, что есть дома.", "Found nothing edible in this week's receipts — write what you have at home."))
		}
		pantry = strings.Join(purchases, ", ")
	}
	prompt := agent.BuildRecipePrompt(agent.RecipeInput{
		RemainingKcal:    b.remaining.Kcal,
		RemainingProtein: b.remaining.ProteinG,
		RemainingFat:     b.remaining.FatG,
		RemainingCarbs:   b.remaining.CarbsG,
		RemainingFiber:   b.remaining.FiberG,
		EatenToday:       b.eaten,
		Now:              dc.now,
		Pantry:           pantry,
		Purchases:        purchases,
	})
	turns := []agent.RecipeTurn{{Role: "user", Text: prompt}}
	switch {
	case followUp != "" && previous != "":
		// The conversation goes on statelessly: the opening with today's fresh budget, the previous
		// answer, the reply to it.
		turns = append(turns, agent.RecipeTurn{Role: "model", Text: previous}, agent.RecipeTurn{Role: "user", Text: followUp})
	case followUp != "":
		turns[0].Text += i18n.Tr(ctx, "\nПожелание пользователя: ", "\nThe person's wish: ") + followUp
	}
	rctx, cancel := context.WithTimeout(ctx, recipeTimeout)
	defer cancel()
	text, err := s.ai.RunRecipe(rctx, turns)
	if err != nil {
		return nil, aiError(ctx, s.d, "recipe", err)
	}
	return &hzv1.SuggestRecipeResponse{Text: views.PlainText(text), Remaining: protoRemaining(b.remaining)}, nil
}
