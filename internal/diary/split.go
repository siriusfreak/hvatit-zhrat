package diary

import (
	"fmt"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// SplitMeal spreads one meal evenly over n days starting on its own date: the
// bot's splitMeal (internal/bot/split.go) — every item's grams and macros
// divided by n, "(k/n)" after the description, the water divided too — with
// two fixes: fibre is divided as well (the bot kept it whole in every
// portion), and the days are counted in the user's zone, so a portion keeps
// its wall-clock time across a DST change.
func SplitMeal(m domain.MealEntry, n int, loc *time.Location) []domain.MealEntry {
	if n < 2 {
		return []domain.MealEntry{m}
	}
	if loc == nil {
		loc = time.UTC
	}
	out := make([]domain.MealEntry, 0, n)
	f := 1 / float64(n)
	start := m.EatenAt.In(loc)
	for k := 0; k < n; k++ {
		p := m
		p.ID = 0
		p.BotMessageID = 0
		p.Description = fmt.Sprintf("%s (%d/%d)", m.Description, k+1, n)
		p.EatenAt = start.AddDate(0, 0, k)
		p.WaterML = m.WaterML / n
		p.ImageKeys = append([]string(nil), m.ImageKeys...)
		p.Items = make([]domain.MealItem, len(m.Items))
		for i, it := range m.Items {
			it.Grams *= f
			it.Kcal *= f
			it.ProteinG *= f
			it.FatG *= f
			it.CarbsG *= f
			it.FiberG *= f
			p.Items[i] = it
		}
		if len(p.Items) > 0 {
			p.SumTotals()
		} else {
			p.TotalKcal, p.TotalProteinG, p.TotalFatG, p.TotalCarbsG, p.TotalFiberG =
				m.TotalKcal*f, m.TotalProteinG*f, m.TotalFatG*f, m.TotalCarbsG*f, m.TotalFiberG*f
		}
		out = append(out, p)
	}
	return out
}
