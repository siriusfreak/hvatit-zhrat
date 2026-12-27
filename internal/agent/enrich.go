package agent

import (
	"context"
	"encoding/json"
	"fmt"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode"

	adkmodel "google.golang.org/adk/model"
	"google.golang.org/genai"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/web/tavily"
)

// Enrichment attaches per-100 g nutrition — and a real product identity — to
// a receipt the moment it lands, so that "кусок хлеба" later resolves to the
// actual loaf with actual numbers.
//
// The first version searched databases with the till's abbreviation as
// printed ("KPur.H.Hin.Schnitz") and found almost nothing: on a 25-line
// Kaufland receipt one product came from Open Food Facts and the model
// guessed the other 24, some of them off by a factor of two. The work is now
// done the way a person would do it:
//
//  1. decode — work out what each line actually IS: brand, full product
//     name, a readable Russian name, the right category. One model call for
//     the whole receipt, with the shop as context ("K." means K-Classic only
//     at Kaufland). This alone fixes the names.
//  2. what we already know — the same line on an earlier receipt, if its
//     figures were VERIFIED (a guess is never reused as a fact).
//  3. Open Food Facts, searched with the DECODED name, and accepted only if
//     the brand matches — otherwise it is just "some similar product".
//  4. the web (fddb, kaloriendb and the like are thorough for German
//     products): search per product, then one model call that extracts the
//     printed per-100 g values, refusing to guess.
//  5. a textbook estimate, last, and labelled as such.
//
// Nothing here is on the user's critical path: it runs after the receipt
// card has already been sent.

// EnrichResult is the tally the bot reports back to the user.
type EnrichResult struct {
	Edible      int // lines worth enriching
	FromCache   int
	FromOFF     int
	FromSimilar int // the same product from other makers, median
	FromWeb     int
	FromModel   int
	Failed      int
	Renamed     int // lines whose name the decode pass improved
	Kept        int // refresh only: earlier real figures kept over a weaker new result
}

// Verified is how many lines carry figures from a real product record.
func (r EnrichResult) Verified() int { return r.FromCache + r.FromOFF + r.FromSimilar + r.FromWeb }

const (
	// decodeChunk keeps each decode call short: one call over 26 lines took
	// minutes even on a fast model's budget, and a slow call is a dead call
	// inside a background job with a deadline.
	decodeChunk     = 12
	enrichParallel  = 4
	offCallLimit    = 15 * time.Second
	webCallLimit    = 20 * time.Second
	webResultsPerQ  = 5
	webSnippetRunes = 500
	// Anything outside this band is a mismatched product, not food data.
	minKcal100 = 1.0
	maxKcal100 = 900.0
	// A found value further than this factor from the textbook figure for
	// the same product is a different product. The first live run matched
	// "Ehrm.Protein Pudd." to a 381 kcal protein snack (a pudding is ~80)
	// and clementines to 226 kcal; legitimate surprises — Almighurt Mousse
	// at 124 against a guessed 230 — stay well inside.
	plausibleFactor = 2.2
	// An UNBRANDED line is held much closer to the textbook. A carrot is a
	// carrot: its textbook value is better than whichever "Möhren" record a
	// search ranks first, which on the real receipt was carrot salad at 65
	// kcal against a carrot's ~40. Branded products legitimately differ
	// from the textbook; generic ones mostly don't.
	genericFactor = 1.4
	// A value read off a cited product page is held only to a sanity bound.
	// The anchor is the model's textbook GUESS, and for specific products it
	// is the one that is wrong: on production it put Kikkoman Teriyaki BBQ
	// with honey at 80 (the page says 208) and a light Rhön spritzer at 55
	// (the page says 19) — and the tighter window threw both pages away.
	// What it still catches is an absurd mismatch, a pudding read as 381.
	webFactor = 4.0
)

// EnrichReceipt fills in identity and nutrition for one saved receipt and
// writes both back. Lines that only ever got a textbook estimate are tried
// again, so re-running it on an old receipt upgrades it.
func (n *Nutritionist) EnrichReceipt(ctx context.Context, receiptID, userID int64) (EnrichResult, error) {
	return n.enrichReceipt(ctx, receiptID, userID, false)
}

// RefreshReceipt re-checks EVERY food line with the current pipeline,
// including ones already matched — they may have been matched by older,
// weaker rules. It never downgrades: a line that had real product figures
// keeps them unless the new pass also finds real ones. A search that
// happens to fail this time must not turn a found product into a guess.
func (n *Nutritionist) RefreshReceipt(ctx context.Context, receiptID, userID int64) (EnrichResult, error) {
	return n.enrichReceipt(ctx, receiptID, userID, true)
}

func (n *Nutritionist) enrichReceipt(ctx context.Context, receiptID, userID int64, refresh bool) (EnrichResult, error) {
	items, err := n.store.ReceiptItemsFor(ctx, receiptID, userID)
	if err != nil {
		return EnrichResult{}, fmt.Errorf("load receipt items: %w", err)
	}
	store, _ := n.store.ReceiptStoreName(ctx, receiptID, userID)
	before := append([]domain.ReceiptItem(nil), items...) // for the no-downgrade rule
	country := receiptCountry(items)

	todo := make([]int, 0, len(items))     // need figures
	badNames := make([]int, 0, len(items)) // figures fine, name broken
	for i, it := range items {
		if it.NotFood || it.EnrichSource == domain.SourceUser {
			continue // the user's own correction is final
		}
		if refresh || !it.Verified() {
			todo = append(todo, i)
		} else if !validNameRU(it.Name) {
			badNames = append(badNames, i)
		}
	}
	res := EnrichResult{Edible: len(todo)}
	if len(todo) == 0 && len(badNames) == 0 {
		return res, nil
	}
	// A retry starts from a clean slate, not from the old guess.
	for _, idx := range todo {
		items[idx].EnrichSource, items[idx].Kcal100g = "", 0
	}

	// --- 1. decode what each line is ---
	decoded, err := n.decodeReceipt(ctx, store, items, append(append([]int{}, todo...), badNames...))
	if err != nil {
		n.logger.Warn("receipt enrichment: decode failed, searching with raw names", "receipt", receiptID, "err", err)
	}
	for idx, d := range decoded {
		it := &items[idx]
		if d.NameRU != "" && d.NameRU != it.Name { // only valid Russian reaches here
			it.Name = d.NameRU
			res.Renamed++
		}
		if d.Brand != "" {
			it.Brand = d.Brand
		}
		if d.Category != "" {
			it.Category = d.Category
		}
	}
	queryOf := func(idx int) (query, brand string) {
		if d, ok := decoded[idx]; ok && strings.TrimSpace(d.Query) != "" {
			return d.Query, d.Brand
		}
		return items[idx].RawName, items[idx].Brand
	}
	anchor := func(idx int) decodedItem { return decoded[idx] } // zero value = no anchor

	// --- 2. what we already know about this exact line ---
	var pending []int
	cached := make(map[int]bool)
	for _, idx := range todo {
		if refresh {
			pending = append(pending, idx) // re-check from scratch, not from the cache
			continue
		}
		known, ok, err := n.store.KnownNutrition(ctx, userID, items[idx].RawName)
		if err != nil {
			n.logger.Warn("enrich: cache lookup failed", "err", err)
		}
		if !ok {
			pending = append(pending, idx)
			continue
		}
		copyNutrition(&items[idx], known)
		cached[idx] = true
		res.FromCache++
	}

	// --- 3. Open Food Facts, by decoded name, brand-checked ---
	// Only lines that were decoded: a full-text search on a raw abbreviation
	// is how "Clem./Mand." became almonds in the first version.
	var mu sync.Mutex
	var forOFF []int
	for _, idx := range pending {
		if _, ok := decoded[idx]; ok {
			forOFF = append(forOFF, idx)
		}
	}
	forEach(forOFF, enrichParallel, func(idx int) {
		query, brand := queryOf(idx)
		p := n.lookupOFF(ctx, query, brand, store, country)
		if p == nil || !anchor(idx).plausible(p.Kcal100g, false) {
			return
		}
		mu.Lock()
		defer mu.Unlock()
		it := &items[idx]
		it.Kcal100g, it.Protein100g, it.Fat100g = p.Kcal100g, p.Protein100, p.Fat100
		it.Carbs100g, it.Fiber100g, it.OFFCode = p.Carbs100, p.Fiber100, p.Barcode
		it.EnrichSource = "openfoodfacts"
		it.SourceURL = ""
	})
	pending = unfilled(items, pending)

	// --- 4. the web ---
	if len(pending) > 0 && n.tavily != nil {
		found := n.lookupWeb(ctx, items, pending, queryOf)
		for idx, g := range found {
			if !anchor(idx).plausible(g.Kcal, true) {
				n.logger.Info("web value rejected", "item", items[idx].RawName,
					"reason", "too far from the textbook figure", "kcal", g.Kcal, "anchor", anchor(idx).Kcal, "url", g.URL)
				continue
			}
			// Pages very often print the energy and skip a macro — a light
			// spritzer listed as "19 kcal" with no carbohydrate line. The
			// energy is the number the diary adds up, and it is real; only
			// the split is missing. Keep the printed energy and complete the
			// split, instead of discarding a correct page.
			if !macrosConsistent(g.Kcal, g.Protein, g.Fat, g.Carbs) {
				p, f, c, ok := completeMacros(g.Kcal, g.Protein, g.Fat, g.Carbs, anchor(idx).nutrGuess)
				if !ok {
					n.logger.Info("web value rejected", "item", items[idx].RawName,
						"reason", "macros missing and nothing to complete them from", "kcal", g.Kcal, "url", g.URL)
					continue
				}
				n.logger.Info("web energy kept, macro split completed", "item", items[idx].RawName,
					"kcal", g.Kcal, "printed", fmt.Sprintf("%.1f/%.1f/%.1f", g.Protein, g.Fat, g.Carbs),
					"completed", fmt.Sprintf("%.1f/%.1f/%.1f", p, f, c), "url", g.URL)
				g.Protein, g.Fat, g.Carbs = p, f, c
			}
			it := &items[idx]
			it.Kcal100g, it.Protein100g, it.Fat100g = g.Kcal, g.Protein, g.Fat
			it.Carbs100g, it.Fiber100g = g.Carbs, g.Fiber
			it.EnrichSource, it.SourceURL = "web", g.URL
		}
		pending = unfilled(items, pending)
	}

	// --- 4b. the same product from other makers ---
	// After the web on purpose: a page for THIS product beats the median of
	// other makers' versions of it.
	forEach(pending, enrichParallel, func(idx int) {
		d, ok := decoded[idx]
		if !ok || strings.TrimSpace(d.Brand) == "" {
			return // unbranded lines already searched without a brand filter
		}
		p := n.lookupSimilar(ctx, d, country)
		if p == nil {
			return
		}
		mu.Lock()
		defer mu.Unlock()
		it := &items[idx]
		it.Kcal100g, it.Protein100g, it.Fat100g = p.Kcal100g, p.Protein100, p.Fat100
		it.Carbs100g, it.Fiber100g, it.OFFCode = p.Carbs100, p.Fiber100, p.Barcode
		it.EnrichSource, it.SourceURL = "similar", ""
	})
	pending = unfilled(items, pending)

	// --- 5. a textbook estimate for whatever is left ---
	// The decode pass already produced one; only lines it missed need a
	// separate call.
	var unguessed []int
	for _, idx := range pending {
		d, ok := decoded[idx]
		if !ok || d.Kcal < minKcal100 || d.Kcal > maxKcal100 {
			unguessed = append(unguessed, idx)
			continue
		}
		it := &items[idx]
		it.Kcal100g, it.Protein100g, it.Fat100g = d.Kcal, d.Protein, d.Fat
		it.Carbs100g, it.Fiber100g = d.Carbs, d.Fiber
		it.EnrichSource, it.SourceURL = "model", ""
	}
	pending = unguessed
	if len(pending) > 0 {
		guesses, err := n.guessNutrition(ctx, items, pending)
		if err != nil {
			n.logger.Warn("receipt enrichment: model fallback failed", "receipt", receiptID, "err", err)
		}
		for pos, idx := range pending {
			g, ok := guesses[pos]
			if !ok || g.Kcal < minKcal100 || g.Kcal > maxKcal100 {
				continue
			}
			it := &items[idx]
			it.Kcal100g, it.Protein100g, it.Fat100g = g.Kcal, g.Protein, g.Fat
			it.Carbs100g, it.Fiber100g = g.Carbs, g.Fiber
			it.EnrichSource, it.SourceURL = "model", ""
		}
	}

	// --- write back ---
	// Name-only repairs keep their verified figures untouched.
	for _, idx := range badNames {
		if !validNameRU(items[idx].Name) {
			continue // the decode could not fix it either
		}
		if err := n.store.SaveItemNutrition(ctx, receiptID, items[idx].LineNo, items[idx]); err != nil {
			n.logger.Warn("receipt enrichment: name repair failed", "receipt", receiptID, "line", items[idx].LineNo, "err", err)
		}
	}
	for _, idx := range todo {
		// An old value whose source today's rules would refuse is not worth
		// keeping — it was kept once already by mistake.
		keepable := before[idx].Verified() && !(before[idx].EnrichSource == "web" && recipePage(before[idx].SourceURL))
		if refresh && keepable && !items[idx].Verified() {
			// This pass found less than the last one did: keep the real
			// figures — and take the new name only if it is a valid one.
			kept := before[idx]
			if validNameRU(items[idx].Name) {
				kept.Name, kept.Brand, kept.Category = items[idx].Name, items[idx].Brand, items[idx].Category
			}
			items[idx] = kept
			res.Kept++
			if err := n.store.SaveItemNutrition(ctx, receiptID, kept.LineNo, kept); err != nil {
				n.logger.Warn("receipt refresh: save failed", "receipt", receiptID, "line", kept.LineNo, "err", err)
			}
			continue
		}
		it := items[idx]
		if !cached[idx] { // a cache hit is counted once, as a cache hit
			switch it.EnrichSource {
			case "openfoodfacts":
				res.FromOFF++
			case "similar":
				res.FromSimilar++
			case "web":
				res.FromWeb++
			case "model":
				res.FromModel++
			case "":
				res.Failed++
			}
		}
		if err := n.store.SaveItemNutrition(ctx, receiptID, it.LineNo, it); err != nil {
			n.logger.Warn("receipt enrichment: save failed", "receipt", receiptID, "line", it.LineNo, "err", err)
		}
	}
	return res, nil
}

func copyNutrition(dst *domain.ReceiptItem, src domain.ReceiptItem) {
	dst.Kcal100g, dst.Protein100g, dst.Fat100g = src.Kcal100g, src.Protein100g, src.Fat100g
	dst.Carbs100g, dst.Fiber100g, dst.OFFCode = src.Carbs100g, src.Fiber100g, src.OFFCode
	dst.EnrichSource, dst.SourceURL = src.EnrichSource, src.SourceURL
	if dst.Name == dst.RawName && src.Name != "" {
		dst.Name = src.Name
	}
}

// unfilled keeps the indexes that still have no figures.
func unfilled(items []domain.ReceiptItem, idxs []int) []int {
	var out []int
	for _, i := range idxs {
		if items[i].EnrichSource == "" {
			out = append(out, i)
		}
	}
	return out
}

// forEach runs fn over idxs with bounded parallelism.
func forEach(idxs []int, parallel int, fn func(idx int)) {
	sem := make(chan struct{}, parallel)
	var wg sync.WaitGroup
	for _, idx := range idxs {
		wg.Add(1)
		go func(idx int) {
			defer wg.Done()
			sem <- struct{}{}
			defer func() { <-sem }()
			fn(idx)
		}(idx)
	}
	wg.Wait()
}

// --- 1. decode ---

type decodedItem struct {
	Brand     string `json:"brand"`
	Product   string `json:"product"`
	Query     string `json:"query"`
	NameRU    string `json:"name_ru"`
	Category  string `json:"category"`
	Confident bool   `json:"confident"`
	// Textbook per-100 g values for this kind of product: the fallback when
	// nothing better is found, and the yardstick every found value is
	// checked against.
	nutrGuess
}

// plausible reports whether a found energy value could describe the same
// product as the textbook anchor.
//
// How strict to be depends on how the value was found. A database hit is a
// full-text match nobody checked for meaning, so an unbranded one is held
// close to the textbook (that is where carrot salad passed for carrots).
// A value pulled from a web page was already checked by the extractor for
// "same brand, same kind" — and the textbook anchor is itself a guess that
// can be wrong: on the real receipt it put Butterschinken at 200 kcal and
// the tight window then threw away a correct 120 from the product's page.
func (d decodedItem) plausible(kcal float64, semanticallyChecked bool) bool {
	if d.Kcal <= 0 {
		return true // no anchor to judge by
	}
	f := plausibleFactor
	switch {
	case semanticallyChecked:
		f = webFactor
	case strings.TrimSpace(d.Brand) == "":
		f = genericFactor
	}
	r := kcal / d.Kcal
	return r <= f && r >= 1/f
}

const decodeInstruction = `Ты расшифровываешь позиции кассового чека. Названия на чеке сильно сокращены, часто это собственные марки сети. Для каждой позиции определи, какой это РЕАЛЬНЫЙ товар.

Собственные марки и сокращения (Германия):
- Kaufland: «K.»/«KLC»/«K-Cl.» = K-Classic, «KPur»/«K.Pur» = K-Purland (мясо), «KTG» = K-to go, «K.Bio» = K-Bio, «KFav» = K-Favourites, «Yofina» — йогурты Kaufland.
- REWE: «REWE Best.»/«RB» = REWE Beste Wahl, «ja!», «REWE Bio», «Wellplus» — линейка REWE.
- Lidl: Milbona (молочное, сыр), Pilos, Italiamo (итальянское: десерты с рикоттой, паста, соусы), Deluxe, Chef Select, Vitasia (азиатское), Kania (специи, соусы), Solevita (соки), Freeway (лимонады), Crownfield (хлопья), Fin Carré (шоколад), Bellarom (кофе), Grafschafter, Snack Day, Combino (паста), «Rettertüte» — пакет уценённых овощей/фруктов, состав неизвестен.
- Aldi: Milsani, Moser Roth, Gut Drei Eichen, River (лимонады), Rio d'Oro (соки). Edeka: Gut & Günstig, Edeka Bio, Elkos. Netto: Gut & Günstig. Penny: Penny Ready.
- REWE: «ja!» и «REWE Beste Wahl».
- Напитки: «Rhön.»/«RHOEN.»/«Rhönsp.» = Rhön Sprudel; «L&F» у них = линейка «leicht & fruchtig» — лёгкие шорле около 20 ккал на 100 мл, не соки. «AP.TR» = Apfel-Traube(-Cranberry), «AP.LI» = Apfel-Limette, «APPLE PL» = Apfel-Pflaume. «Power.» рядом со вкусом = Powerade.
- Бренды: «Phil.» = Philadelphia, «Ehrm.» = Ehrmann, «Almi» = Almighurt (Ehrmann), «Star.» = Starbucks, «Mül.» = Müller, «Lindt», «Milka», «Dr.Oe.» = Dr. Oetker, «Hochl.» = Hochland, «Bergbauern» = Bergader Bergbauern (сыр).
- Обманчивые названия: «Baguette-Salami» — сорт САЛЯМИ в форме батона, а не бутерброд с колбасой; «Philadelphia Milka» / «MILKA PHILADEL» — сливочный сыр Philadelphia со вкусом Milka, не шоколад; «TRAUBE»/«Trauben» без «Saft» — виноград, «HELL» = светлый, «KERN»/«kernlos» = без косточек.
- Слова: Hackfl. = Hackfleisch, Hä./Hähn. = Hähnchen, Hin./Innenf. = Innenfilet, Schnitz = Schnitzel, Pudd. = Pudding, Joghurt, Würz/Wuerz = würzig, Schmelz = Schmelzkäse, Räucher = geräuchert, Vollk. = Vollkorn, Bodenh. = Bodenhaltung, «kg»/«DEA»/«Risen» — весовой товар/происхождение.
Для российских магазинов действуй так же: «ПРОСТОКВ.» = Простоквашино и т.п.

Как продано — тоже улика. Позиция «на вес» (кг) — это свежий или развесной продукт: фрукты, овощи, сыр или мясо с прилавка. Её НЕ бывает соком, напитком или фасованной упаковкой.

Верни ТОЛЬКО JSON-массив, без пояснений и markdown-заборов, по объекту на позицию В ТОМ ЖЕ ПОРЯДКЕ:
[{"brand":"K-Purland","product":"Hähnchen-Innenfilet Schnitzel","query":"K-Purland Hähnchen Innenfilet Schnitzel","name_ru":"Шницель из куриного филе K-Purland","category":"мясо","confident":true,"kcal":110,"protein":23,"fat":1.5,"carbs":0,"fiber":0}]
- brand — марка, только если она действительно читается из названия или однозначно следует из сети; иначе "".
- product — полное название на языке чека, как на упаковке.
- query — запрос для поиска товара в базах питания: марка + товар, без количества и цены.
- name_ru — короткое название СТРОГО по-русски, кириллицей (марку можно оставить латиницей): «Молочный мусс Milbona», а не перевод на другой язык.
- category — одно обиходное русское слово: хлеб, молочное, сыр, мясо, рыба, овощи, фрукты, сладкое, напитки, бакалея, готовые блюда, яйца, снеки.
- confident:false — если расшифровка неуверенная; тогда дай самое вероятное прочтение. Не выдумывай марку, которой нет.
- kcal, protein, fat, carbs, fiber — типичные справочные значения НА 100 г (для напитков — на 100 мл) для такого товара в таком виде, в каком он продаётся (сухие макароны ≠ готовые).`

// decodeReceipt decodes all lines, in parallel chunks. A failed chunk only
// costs its own lines their decode; the rest still get theirs.
func (n *Nutritionist) decodeReceipt(ctx context.Context, store string, items []domain.ReceiptItem, idxs []int) (map[int]decodedItem, error) {
	var mu sync.Mutex
	out := make(map[int]decodedItem, len(idxs))
	var firstErr error
	var chunks [][]int
	for i := 0; i < len(idxs); i += decodeChunk {
		end := i + decodeChunk
		if end > len(idxs) {
			end = len(idxs)
		}
		chunks = append(chunks, idxs[i:end])
	}
	positions := make([]int, len(chunks))
	for i := range positions {
		positions[i] = i
	}
	forEach(positions, enrichParallel, func(ci int) {
		got, err := n.decodeChunk(ctx, store, items, chunks[ci])
		mu.Lock()
		defer mu.Unlock()
		if err != nil {
			if firstErr == nil {
				firstErr = err
			}
			return
		}
		for k, v := range got {
			out[k] = v
		}
	})
	if len(out) == 0 && firstErr != nil {
		return nil, firstErr
	}
	return out, nil
}

func (n *Nutritionist) decodeChunk(ctx context.Context, store string, items []domain.ReceiptItem, idxs []int) (map[int]decodedItem, error) {
	var sb strings.Builder
	if store != "" {
		fmt.Fprintf(&sb, "Магазин: %s\n", store)
	}
	sb.WriteString("Позиции:\n")
	for pos, idx := range idxs {
		it := items[idx]
		fmt.Fprintf(&sb, "%d. %s", pos+1, it.RawName)
		// How it was sold is evidence about WHAT it is: "TRAUBE HELL KERN —
		// 1,154 кг" is loose grapes, and became "grape juice" when the
		// decode never saw the weight.
		if sold := soldAs(it); sold != "" {
			fmt.Fprintf(&sb, " — %s", sold)
		}
		if it.PackG > 0 {
			fmt.Fprintf(&sb, " (упаковка %g)", it.PackG)
		}
		sb.WriteString("\n")
	}
	var list []decodedItem
	prompt := sb.String()
	for attempt := 0; ; attempt++ {
		list = nil
		if err := n.completeJSON(ctx, decodeInstruction, prompt, &list); err != nil {
			return nil, fmt.Errorf("decode: %w", err)
		}
		bad := 0
		for _, d := range list {
			if d.NameRU != "" && !validNameRU(d.NameRU) {
				bad++
			}
		}
		if bad == 0 || attempt > 0 {
			if bad > 0 {
				n.logger.Warn("receipt decode: names not in Russian even after a retry; keeping the old ones", "bad", bad)
			}
			break
		}
		n.logger.Info("receipt decode: names came back not in Russian, asking again", "bad", bad)
		prompt = sb.String() + "\n\nВАЖНО: name_ru — строго по-русски, кириллицей. Никаких китайских иероглифов и латиницы вместо русских слов (марку можно латиницей)."
	}
	// Whatever is still not Russian is dropped, so the stored name stays.
	for i := range list {
		if !validNameRU(list[i].NameRU) {
			list[i].NameRU = ""
		}
		if list[i].Category != "" && !validNameRU(list[i].Category) {
			list[i].Category = ""
		}
	}
	res := make(map[int]decodedItem, len(list))
	for pos, d := range list {
		if pos >= len(idxs) {
			break
		}
		res[idxs[pos]] = d
	}
	return res, nil
}

// validNameRU accepts a display name only if it is actually Russian: some
// Cyrillic, and no CJK at all. DeepSeek models occasionally slide into
// Chinese mid-answer on mixed German/Russian input — on production that
// turned a whole chunk of a Lidl receipt into 碎牛肉 and 酸黄瓜 while the
// categories in the very same objects stayed Russian.
func validNameRU(s string) bool {
	hasCyr := false
	for _, r := range s {
		switch {
		case unicode.In(r, unicode.Han, unicode.Hiragana, unicode.Katakana, unicode.Hangul):
			return false
		case unicode.Is(unicode.Cyrillic, r):
			hasCyr = true
		}
	}
	return hasCyr
}

// containsCJK reports Chinese/Japanese/Korean script anywhere in s.
func containsCJK(s string) bool {
	for _, r := range s {
		if unicode.In(r, unicode.Han, unicode.Hiragana, unicode.Katakana, unicode.Hangul) {
			return true
		}
	}
	return false
}

// receiptCountry guesses which country's products to prefer. The users shop
// in Germany and Russia; a Cyrillic receipt is Russian, anything else German.
func receiptCountry(items []domain.ReceiptItem) string {
	for _, it := range items {
		for _, r := range it.RawName {
			if unicode.Is(unicode.Cyrillic, r) {
				return "en:russia"
			}
		}
	}
	return "en:germany"
}

// soldAs renders the quantity the way the till printed it: "1,154 кг",
// "2 шт". A weight is the strong signal — nothing bottled is sold by the kilo.
func soldAs(it domain.ReceiptItem) string {
	unit := strings.ToLower(strings.TrimSpace(it.Unit))
	if it.Quantity <= 0 || unit == "" {
		return ""
	}
	q := strconv.FormatFloat(it.Quantity, 'f', -1, 64)
	if unit == "кг" || unit == "kg" {
		return strings.Replace(q, ".", ",", 1) + " кг, на вес"
	}
	return q + " " + unit
}

// --- 3. Open Food Facts ---

// lookupSimilar is the second chance when the line's own brand isn't in the
// database: the same product from OTHER makers. A grated mozzarella is a
// grated mozzarella — Schärdinger, Mondo Italiano and Dennree sit at
// 309–332 kcal, and Lidl's Milbona at 331; the textbook said 280. So when at
// least two other brands carry the full product name and agree with each
// other, their median is a far better figure than a guess — and it is
// labelled as an analogue, not passed off as the product itself.
func (n *Nutritionist) lookupSimilar(ctx context.Context, d decodedItem, country string) *offProduct {
	if n.off == nil {
		return nil
	}
	product := strings.TrimSpace(d.Product)
	// The product's own words, without the brand: what every analogue must
	// carry to count as the same kind of thing.
	var need []string
	brandWords := make(map[string]bool)
	for _, w := range words(d.Brand) {
		brandWords[w] = true
	}
	for _, w := range words(product) {
		if len([]rune(w)) >= 4 && !brandWords[w] {
			need = append(need, w)
		}
	}
	if len(need) == 0 {
		return nil
	}
	cctx, cancel := context.WithTimeout(ctx, offCallLimit)
	defer cancel()
	products, err := n.off.Search(cctx, strings.Join(need, " "), 10)
	if err != nil {
		return nil
	}
	var cands []offProduct
	for _, p := range products {
		name := strings.ToLower(p.Name)
		all := true
		for _, w := range need {
			if !strings.Contains(name, w) {
				all = false
				break
			}
		}
		if !all || p.SoldOnlyElsewhere(country) ||
			!macrosConsistent(p.Kcal100g, p.Protein100, p.Fat100, p.Carbs100) ||
			!d.plausible(p.Kcal100g, false) {
			continue
		}
		cands = append(cands, offProduct{Barcode: p.Barcode, Kcal100g: p.Kcal100g,
			Protein100: p.Protein100, Fat100: p.Fat100, Carbs100: p.Carbs100, Fiber100: p.Fiber100})
	}
	if len(cands) < 2 {
		return nil
	}
	sort.Slice(cands, func(i, j int) bool { return cands[i].Kcal100g < cands[j].Kcal100g })
	// Analogues that disagree among themselves are different products, not
	// one product from different makers.
	if cands[len(cands)-1].Kcal100g > cands[0].Kcal100g*1.25 {
		return nil
	}
	median := cands[len(cands)/2]
	return &median
}

// lookupOFF searches by the decoded name and takes the first hit that is
// plausibly THE product: the right words, macros that add up, and — for a
// branded line — the same brand. A branded yoghurt matched to another
// maker's yoghurt is exactly the "close enough" this pipeline exists to
// stop doing; the web step gets a chance at the real one instead.
func (n *Nutritionist) lookupOFF(ctx context.Context, query, brand, store, country string) *offProduct {
	if n.off == nil || len([]rune(strings.TrimSpace(query))) < 3 {
		return nil
	}
	cctx, cancel := context.WithTimeout(ctx, offCallLimit)
	defer cancel()
	products, err := n.off.Search(cctx, query, 5)
	if err != nil {
		return nil
	}
	for i := range products {
		p := products[i]
		if p.Kcal100g < minKcal100 || p.Kcal100g > maxKcal100 {
			continue
		}
		if !sharesWord(query, p.Name) {
			continue
		}
		if !brandCompatible(brand, store, p.Brand, p.Name) {
			continue
		}
		// The same brand's drink or sauce is a different recipe across
		// borders — sugar taxes see to that. A record for the French
		// Powerade said 45 kcal; the German one is 18. If the product is
		// listed only elsewhere, leave it to the web to find the local one.
		if p.SoldOnlyElsewhere(country) {
			continue
		}
		// Crowd-sourced records are often half-filled — a bread with 268
		// kcal, 0 g protein and 0 g fat. Half a label is worse than a
		// textbook estimate.
		if !macrosConsistent(p.Kcal100g, p.Protein100, p.Fat100, p.Carbs100) {
			continue
		}
		return &offProduct{
			Barcode: p.Barcode, Kcal100g: p.Kcal100g, Protein100: p.Protein100,
			Fat100: p.Fat100, Carbs100: p.Carbs100, Fiber100: p.Fiber100,
		}
	}
	return nil
}

type offProduct struct {
	Barcode                                          string
	Kcal100g, Protein100, Fat100, Carbs100, Fiber100 float64
}

// brandCompatible accepts a record when the line is unbranded, or when the
// expected brand — or, for a chain's own label, the chain itself — shows up
// in the record's brand or name.
func brandCompatible(want, store, gotBrand, gotName string) bool {
	if strings.TrimSpace(want) == "" {
		return true
	}
	hay := strings.ToLower(gotBrand + " " + gotName)
	for _, w := range words(want + " " + store) {
		if len([]rune(w)) >= 3 && strings.Contains(hay, w) {
			return true
		}
	}
	return false
}

func words(s string) []string {
	return strings.FieldsFunc(strings.ToLower(s), func(r rune) bool {
		return !unicode.IsLetter(r) && !unicode.IsDigit(r)
	})
}

// sharesWord reports whether the found product's name actually contains one
// of the query's meaningful words — a cheap guard against confident
// nonsense from a full-text search.
func sharesWord(query, found string) bool {
	found = strings.ToLower(found)
	if found == "" {
		return false
	}
	for _, w := range words(query) {
		if len([]rune(w)) >= 4 && strings.Contains(found, w) {
			return true
		}
	}
	return false
}

// completeMacros fills in a macro split around a printed energy value that
// came without one, or with a partial one.
//
// With a textbook profile for the product, its split is scaled to the
// printed energy: the calories are the page's, the proportions are typical
// for the kind of product. Without one, only the drink case is safe — no
// protein and no fat printed means the energy is sugar, so it all goes to
// carbohydrate. Anything else is refused rather than invented.
func completeMacros(kcal, p, f, c float64, anchor nutrGuess) (float64, float64, float64, bool) {
	if anchor.Kcal > 0 && macrosConsistent(anchor.Kcal, anchor.Protein, anchor.Fat, anchor.Carbs) {
		k := kcal / anchor.Kcal
		return round1(anchor.Protein * k), round1(anchor.Fat * k), round1(anchor.Carbs * k), true
	}
	// Only when nothing but the energy was printed ("< 0,5 g" fat counts as
	// nothing): a bread page with carbohydrates and no protein line is a
	// half-filled record, not a soft drink.
	if p <= 0.5 && f <= 0.5 && c <= 0.5 {
		return 0, 0, round1(kcal / 4), true
	}
	return 0, 0, 0, false
}

func round1(v float64) float64 { return float64(int(v*10+0.5)) / 10 }

// macrosConsistent checks the stated energy against the energy its macros
// imply (Atwater: 4/9/4 kcal per gram). A record that disagrees with itself
// by more than 30 % is missing nutrients rather than describing a food.
func macrosConsistent(kcal, protein, fat, carbs float64) bool {
	if kcal <= 0 {
		return false
	}
	fromMacros := 4*protein + 9*fat + 4*carbs
	if fromMacros <= 0 {
		return false
	}
	ratio := fromMacros / kcal
	return ratio >= 0.7 && ratio <= 1.3
}

// --- 4. the web ---

type webFact struct {
	nutrGuess
	URL string `json:"url"`
}

const webInstruction = `Ты извлекаешь пищевую ценность из фрагментов веб-страниц. Для каждого товара даны фрагменты, найденные поиском.
Верни ТОЛЬКО JSON-массив, без пояснений и markdown-заборов, по объекту на товар В ТОМ ЖЕ ПОРЯДКЕ:
[{"kcal":343,"protein":25,"fat":27,"carbs":0,"fiber":0,"url":"https://…"}]
Правила — строгие:
- Бери только значения, которые ЯВНО написаны во фрагменте, и только если фрагмент про ЭТОТ товар: та же марка и тот же вид (сыр «würzig» ≠ сыр «nussig», «Mousse» ≠ «Joghurt», тёртая моцарелла ≠ моцарелла шариком).
- Если цифры даны на упаковку или порцию С УКАЗАННОЙ массой («250 г — 828 kcal») — пересчитай на 100 г. Это арифметика, а не догадка. Без массы — не пересчитывай.
- Страница РЕЦЕПТА (Rezept, «selbstgemacht», домашнее приготовление) — это не товар из магазина: для фасованного продукта её цифры не подходят, даже если название совпадает.
- Нет подходящих цифр — верни {"kcal":0}. НЕ угадывай и не подставляй справочные значения: для этого есть отдельный шаг.
- Клетчатка не указана — fiber 0. kJ переводи в ккал только если ккал не указаны (1 ккал = 4.184 кДж).
- url — адрес фрагмента, из которого взяты цифры.`

// lookupWeb searches the web for each product and asks the model to pull
// the printed values out of what came back — in one call for all of them.
func (n *Nutritionist) lookupWeb(ctx context.Context, items []domain.ReceiptItem, idxs []int,
	queryOf func(int) (string, string)) map[int]webFact {

	type hit struct {
		idx     int
		results []tavily.Result
	}
	var mu sync.Mutex
	var hits []hit
	forEach(idxs, enrichParallel, func(idx int) {
		query, _ := queryOf(idx)
		cctx, cancel := context.WithTimeout(ctx, webCallLimit)
		defer cancel()
		results, err := n.tavily.Search(cctx, query+" "+nutritionWords(items[idx].RawName), webResultsPerQ)
		if err != nil || len(results) == 0 {
			return
		}
		mu.Lock()
		hits = append(hits, hit{idx: idx, results: results})
		mu.Unlock()
	})
	if len(hits) == 0 {
		return nil
	}

	// Extraction runs in chunks, in parallel: a long prompt is slow, and one
	// failed call must not take every product's figures down with it — on the
	// first production re-run a single failure left a whole receipt with no
	// web results at all.
	found := make(map[int]webFact, len(hits))
	var chunks [][]hit
	for i := 0; i < len(hits); i += decodeChunk {
		end := i + decodeChunk
		if end > len(hits) {
			end = len(hits)
		}
		chunks = append(chunks, hits[i:end])
	}
	positions := make([]int, len(chunks))
	for i := range positions {
		positions[i] = i
	}
	forEach(positions, enrichParallel, func(ci int) {
		chunk := chunks[ci]
		var sb strings.Builder
		for pos, h := range chunk {
			query, _ := queryOf(h.idx)
			fmt.Fprintf(&sb, "%d. Товар: %s (на чеке: %s)\n", pos+1, query, items[h.idx].RawName)
			for _, r := range h.results {
				snippet := []rune(strings.Join(strings.Fields(r.Snippet), " "))
				if len(snippet) > webSnippetRunes {
					snippet = snippet[:webSnippetRunes]
				}
				fmt.Fprintf(&sb, "   [%s] %s\n", r.URL, string(snippet))
			}
		}
		var list []webFact
		if err := n.completeJSON(ctx, webInstruction, sb.String(), &list); err != nil {
			n.logger.Warn("receipt enrichment: web extraction failed", "chunk", ci, "items", len(chunk), "err", err)
			return
		}
		mu.Lock()
		defer mu.Unlock()
		for pos, f := range list {
			if pos >= len(chunk) {
				break
			}
			name := items[chunk[pos].idx].RawName
			if f.Kcal == 0 {
				continue // the extractor found nothing for it — the normal "no"
			}
			// Every refusal is logged with its reason: "the web found nothing"
			// and "the web found something we threw away" look identical in
			// the result and need opposite fixes.
			reject := ""
			switch {
			case f.Kcal < minKcal100 || f.Kcal > maxKcal100:
				reject = "energy out of range"
			case recipePage(f.URL):
				reject = "a recipe page, not the product"
			case !citedFrom(f.URL, chunk[pos].results):
				// The URL must be one we actually showed — a model citing a
				// page it never saw is a model inventing the numbers too.
				reject = "cited a page it was not shown"
			}
			if reject != "" {
				n.logger.Info("web value rejected", "item", name, "reason", reject,
					"kcal", f.Kcal, "p", f.Protein, "f", f.Fat, "c", f.Carbs, "url", f.URL)
				continue
			}
			found[chunk[pos].idx] = f
		}
	})
	return found
}

// recipePage recognises a recipe rather than a product page. A homemade
// strawberry milk on kochbar.de came out at 36 kcal; the bottled drink is
// about twice that. The extractor is told to skip recipes, but a cheap,
// certain check on the address catches what it misses.
func recipePage(url string) bool {
	u := strings.ToLower(url)
	for _, marker := range []string{"/rezept", "rezepte", "/recipe", "chefkoch.", "kochbar.",
		"lecker.de", "essen-und-trinken.de", "eatsmarter.de/rezepte", "allrecipes.", "povarenok.", "russianfood."} {
		if strings.Contains(u, marker) {
			return true
		}
	}
	return false
}

func citedFrom(url string, results []tavily.Result) bool {
	url = strings.TrimSpace(url)
	if url == "" {
		return false
	}
	for _, r := range results {
		if r.URL == url {
			return true
		}
	}
	return false
}

// nutritionWords picks the search suffix in the receipt's language — German
// sites answer "Nährwerte", Russian ones "КБЖУ".
func nutritionWords(rawName string) string {
	for _, r := range rawName {
		if unicode.Is(unicode.Cyrillic, r) {
			return "КБЖУ на 100 г"
		}
	}
	return "Nährwerte pro 100g"
}

// --- 5. textbook estimate ---

type nutrGuess struct {
	Kcal    float64 `json:"kcal"`
	Protein float64 `json:"protein"`
	Fat     float64 `json:"fat"`
	Carbs   float64 `json:"carbs"`
	Fiber   float64 `json:"fiber"`
}

const guessInstruction = `Ты — справочник по пищевой ценности. На вход — список продуктов из кассового чека (названия могут быть сокращены или на другом языке).
Верни ТОЛЬКО JSON-массив, без пояснений и без markdown-заборов, по одному объекту на каждый продукт В ТОМ ЖЕ ПОРЯДКЕ:
[{"kcal":390,"protein":6.0,"fat":18.0,"carbs":50.0,"fiber":2.0}, …]
Это типичные справочные значения НА 100 Г продукта (для напитков — на 100 мл).
Если продукт несъедобный или понять его невозможно — верни {"kcal":0,"protein":0,"fat":0,"carbs":0,"fiber":0}.`

// guessNutrition asks the reasoning model for textbook per-100 g values for
// the lines no source could match, in ONE call. Keys of the result are
// positions in idxs.
func (n *Nutritionist) guessNutrition(ctx context.Context, items []domain.ReceiptItem, idxs []int) (map[int]nutrGuess, error) {
	var sb strings.Builder
	for pos, idx := range idxs {
		it := items[idx]
		fmt.Fprintf(&sb, "%d. %s", pos+1, it.Name)
		if !strings.EqualFold(it.RawName, it.Name) {
			fmt.Fprintf(&sb, " (в чеке: %s)", it.RawName)
		}
		if it.Category != "" {
			fmt.Fprintf(&sb, " [%s]", it.Category)
		}
		sb.WriteString("\n")
	}
	var list []nutrGuess
	if err := n.completeJSON(ctx, guessInstruction, sb.String(), &list); err != nil {
		return nil, fmt.Errorf("guess: %w", err)
	}
	res := make(map[int]nutrGuess, len(list))
	for i, g := range list {
		if i >= len(idxs) {
			break
		}
		res[i] = g
	}
	return res, nil
}

// complete is one plain completion: a system instruction, one user message,
// the last text part of the answer. It runs on the fast model when one is
// set — decoding a receipt is pattern work, not reasoning, and the reasoning
// model took 96 s over eight lines where the fast one takes 11.
func (n *Nutritionist) complete(ctx context.Context, instruction, user string) (string, error) {
	llm := n.llm
	if n.fast != nil {
		llm = n.fast
	}
	req := &adkmodel.LLMRequest{
		Contents: []*genai.Content{genai.NewContentFromText(user, genai.RoleUser)},
		Config: &genai.GenerateContentConfig{
			SystemInstruction: genai.NewContentFromText(instruction, genai.RoleUser),
		},
	}
	var out string
	for resp, err := range llm.GenerateContent(ctx, req, false) {
		if err != nil {
			return "", err
		}
		if resp == nil || resp.Content == nil {
			continue
		}
		for _, p := range resp.Content.Parts {
			if p != nil && p.Text != "" {
				out = p.Text
			}
		}
	}
	return out, nil
}

// completeJSON asks for a JSON array and decodes it into out, trying once
// more if the answer has none or doesn't parse. The fast model now and then
// answers in prose; on the production re-run that cost a whole chunk of a
// receipt its decode. A second, blunter request is cheap next to that.
func (n *Nutritionist) completeJSON(ctx context.Context, instruction, user string, out any) error {
	var lastErr error
	for attempt := 0; attempt < 2; attempt++ {
		prompt := user
		if attempt > 0 {
			prompt += "\n\nОтвет должен быть ТОЛЬКО JSON-массивом, начинающимся с [ и заканчивающимся ]. Без текста до и после."
		}
		answer, err := n.complete(ctx, instruction, prompt)
		if err != nil {
			lastErr = err
			continue
		}
		raw := jsonArray(answer)
		if raw == "" {
			lastErr = fmt.Errorf("no JSON array in the answer")
			continue
		}
		if err := json.Unmarshal([]byte(raw), out); err != nil {
			lastErr = fmt.Errorf("unparsable JSON: %w", err)
			continue
		}
		return nil
	}
	return lastErr
}

// jsonArray pulls the first [...] block out of a reply, tolerating the
// markdown fences and preamble models add despite being told not to.
func jsonArray(s string) string {
	start := strings.Index(s, "[")
	end := strings.LastIndex(s, "]")
	if start < 0 || end <= start {
		return ""
	}
	return s[start : end+1]
}
