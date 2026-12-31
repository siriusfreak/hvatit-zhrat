package rpc

import (
	"context"
	"fmt"
	"math"
	"strings"
	"time"
	"unicode/utf8"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/nutrition/openfoodfacts"
)

// FoodSearcher finds packaged products by name (Open Food Facts).
type FoodSearcher interface {
	Search(ctx context.Context, query string, pageSize int) ([]openfoodfacts.Product, error)
}

// Limits of SearchFoods (ADR-0004 §4.4).
const (
	foodsDefault     = 20
	foodsMax         = 50
	foodsQueryRunes  = 80
	foodsHistoryDays = 180 // how far back the person's own items are searched
	foodsTopDays     = 60  // an empty query: the most used of these days
	foodsOFFMinRunes = 3
	foodsOFFTimeout  = 3 * time.Second
	foodsOFFCount    = 5
)

var monthsShortRU = [...]string{"янв", "фев", "мар", "апр", "мая", "июн", "июл", "авг", "сен", "окт", "ноя", "дек"}

// SearchFoods is the products to add to a meal or a draft by hand: the person's history, then their
// purchases with known figures, then Open Food Facts. No AI, no quota.
func (s *diaryServer) SearchFoods(ctx context.Context, req *hzv1.SearchFoodsRequest) (*hzv1.SearchFoodsResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	limit := int(req.GetLimit())
	if limit <= 0 {
		limit = foodsDefault
	}
	limit = min(limit, foodsMax)
	q := strings.TrimSpace(req.GetQuery())
	if r := []rune(q); len(r) > foodsQueryRunes {
		q = string(r[:foodsQueryRunes])
	}
	lang := i18n.From(ctx)
	out := &hzv1.SearchFoodsResponse{}
	seen := map[string]bool{}
	add := func(f *hzv1.FoodSuggestion) bool {
		key := strings.ToLower(strings.TrimSpace(f.Name))
		if key == "" || seen[key] || len(out.Foods) >= limit {
			return false
		}
		seen[key] = true
		out.Foods = append(out.Foods, f)
		return true
	}

	days := foodsHistoryDays
	if q == "" {
		days = foodsTopDays
	}
	hist, err := s.d.Store.SearchHistoryFoods(ctx, dc.c.UserID, q, days, limit)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "search foods: history", err)
	}
	for _, h := range hist {
		g := round1(h.LastGrams)
		add(&hzv1.FoodSuggestion{
			Name:     h.Name,
			Per_100G: MacrosOf(round1(h.Kcal100), round1(h.Protein100), round1(h.Fat100), round1(h.Carbs100), round1(h.Fib100)),
			Grams:    g,
			Source:   hzv1.FoodSource_FOOD_SOURCE_HISTORY,
			Uses:     int32(h.Uses),
			LastUsed: Ts(h.LastUsed),
			Detail: lang.Count(h.Uses, "раз", "раза", "раз", "time", "times") + " · " +
				lang.Pick("последний ", "last ") + num1(g) + lang.Pick(" г", " g"),
		})
	}
	if q == "" {
		return out, nil
	}

	purchases, err := s.d.Store.FindPurchases(ctx, dc.c.UserID, q, foodsHistoryDays, foodsMax)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "search foods: purchases", err)
	}
	for _, p := range purchases {
		if p.NotFood || p.Kcal100g <= 0 {
			continue
		}
		g := p.PackG
		if g <= 0 || g > 5000 {
			g = 100
		}
		name := p.Name
		if name == "" {
			name = p.RawName
		}
		when := p.PurchasedAt.In(dc.loc)
		date := fmt.Sprintf("%d %s", when.Day(), lang.Pick(monthsShortRU[when.Month()-1], when.Month().String()[:3]))
		detail := date
		if p.Store != "" {
			detail = p.Store + ", " + date
		}
		add(&hzv1.FoodSuggestion{
			Name:     name,
			Brand:    p.Brand,
			Per_100G: MacrosOf(p.Kcal100g, p.Protein100g, p.Fat100g, p.Carbs100g, p.Fiber100g),
			Grams:    round1(g),
			Source:   hzv1.FoodSource_FOOD_SOURCE_PURCHASE,
			LastUsed: Ts(p.PurchasedAt),
			Detail:   detail,
		})
	}

	if s.d.Foods == nil || len(out.Foods) >= limit || utf8.RuneCountInString(q) < foodsOFFMinRunes {
		return out, nil
	}
	octx, cancel := context.WithTimeout(ctx, foodsOFFTimeout)
	defer cancel()
	products, err := s.d.Foods.Search(octx, q, foodsOFFCount)
	if err != nil {
		diaryLog(s.d).InfoContext(ctx, "rpc: search foods: open food facts", "err", err)
		return out, nil
	}
	for _, p := range products {
		if p.Kcal100g <= 0 {
			continue
		}
		detail := "Open Food Facts"
		if p.Quantity != "" {
			detail = p.Quantity + " · " + detail
		}
		add(&hzv1.FoodSuggestion{
			Name:     p.Name,
			Brand:    p.Brand,
			Per_100G: MacrosOf(p.Kcal100g, p.Protein100, p.Fat100, p.Carbs100, p.Fiber100),
			Grams:    100,
			Source:   hzv1.FoodSource_FOOD_SOURCE_OPENFOODFACTS,
			Detail:   detail,
		})
	}
	return out, nil
}

func num1(x float64) string {
	if x == math.Trunc(x) {
		return fmt.Sprintf("%.0f", x)
	}
	return fmt.Sprintf("%.1f", x)
}
