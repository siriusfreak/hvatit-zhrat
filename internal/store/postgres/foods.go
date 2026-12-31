package postgres

import (
	"context"
	"fmt"
	"strings"
	"time"

	"github.com/jackc/pgx/v5"
)

// HistoryFood is one product of the person's own saved meals (DiaryService.SearchFoods, ADR-0004 §4.4):
// its name as last written, nutrition per 100 g from the last time it had a mass, that mass, and how often.
type HistoryFood struct {
	Name                                          string
	Kcal100, Protein100, Fat100, Carbs100, Fib100 float64
	LastGrams                                     float64
	Uses                                          int
	LastUsed                                      time.Time
}

// SearchHistoryFoods finds items of the user's meals of the last `days` days whose name contains every word
// of query (any order, any case); an empty query takes everything. Most used first, then the latest.
func (s *Store) SearchHistoryFoods(ctx context.Context, userID int64, query string, days, limit int) ([]HistoryFood, error) {
	if limit <= 0 {
		limit = 20
	}
	words := strings.Fields(strings.ToLower(query))
	if len(words) > 6 {
		words = words[:6]
	}
	for i, w := range words {
		// ILIKE patterns: the person's % and _ are plain characters.
		w = strings.NewReplacer(`\`, `\\`, `%`, `\%`, `_`, `\_`).Replace(w)
		words[i] = "%" + w + "%"
	}
	rows, err := s.pool.Query(ctx, `
		WITH items AS (
			SELECT m.id, m.eaten_at, btrim(it->>'name') AS name,
			       COALESCE((it->>'grams')::float8, 0) AS grams, COALESCE((it->>'kcal')::float8, 0) AS kcal,
			       COALESCE((it->>'protein_g')::float8, 0) AS p, COALESCE((it->>'fat_g')::float8, 0) AS f,
			       COALESCE((it->>'carbs_g')::float8, 0) AS c, COALESCE((it->>'fiber_g')::float8, 0) AS fi
			FROM meal_entries m, jsonb_array_elements(CASE WHEN jsonb_typeof(m.items) = 'array' THEN m.items ELSE '[]'::jsonb END) it
			WHERE m.tg_user_id = $1 AND m.eaten_at >= NOW() - make_interval(days => $2)
		), named AS (
			SELECT *, lower(name) AS norm FROM items
			WHERE name <> '' AND (cardinality($3::text[]) = 0 OR lower(name) LIKE ALL ($3::text[]))
		), last AS (
			SELECT DISTINCT ON (norm) norm, name, grams, kcal, p, f, c, fi
			FROM named WHERE grams > 0
			ORDER BY norm, eaten_at DESC, id DESC
		)
		SELECT l.name, l.grams, l.kcal, l.p, l.f, l.c, l.fi, s.uses, s.last_used
		FROM last l JOIN (
			SELECT norm, COUNT(DISTINCT id) AS uses, MAX(eaten_at) AS last_used FROM named GROUP BY norm
		) s USING (norm)
		ORDER BY s.uses DESC, s.last_used DESC, l.name
		LIMIT $4`, userID, days, words, limit)
	if err != nil {
		return nil, fmt.Errorf("search history foods: %w", err)
	}
	return pgx.CollectRows(rows, func(r pgx.CollectableRow) (HistoryFood, error) {
		var h HistoryFood
		var g, k, p, f, c, fi float64
		if err := r.Scan(&h.Name, &g, &k, &p, &f, &c, &fi, &h.Uses, &h.LastUsed); err != nil {
			return h, err
		}
		per := 100 / g
		h.LastGrams = g
		h.Kcal100, h.Protein100, h.Fat100, h.Carbs100, h.Fib100 = k*per, p*per, f*per, c*per, fi*per
		return h, nil
	})
}
