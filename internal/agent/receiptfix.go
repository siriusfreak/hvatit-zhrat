package agent

import (
	"context"
	"fmt"
	"math"
	"strings"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// Corrections to a receipt in the user's words: «это были не сельди, а
// индейка по 120 ккал на 100 грамм». The model only maps the sentence onto
// lines and fills what the user left out; the code checks every number and
// writes the result as the user's own (domain.SourceUser), which outranks
// any lookup from then on.

// ReceiptFixChange is one corrected line, before and after.
type ReceiptFixChange struct {
	Before, After domain.ReceiptItem
}

// ReceiptFixResult is what a correction did.
type ReceiptFixResult struct {
	// NotAFix: the message is not about correcting the receipt at all
	// («съел два куска отсюда») — the caller routes it as usual.
	NotAFix bool
	Changes []ReceiptFixChange
	Items   []domain.ReceiptItem // the receipts that changed, after the fix
}

// receiptFixAnswer is the model's reading of the message.
type receiptFixAnswer struct {
	Intent string           `json:"intent"` // "fix" | "other"
	Fixes  []receiptFixLine `json:"fixes"`
}

type receiptFixLine struct {
	Receipt int64   `json:"receipt"`
	Line    int     `json:"line"`
	Name    string  `json:"name"`
	Kcal    float64 `json:"kcal"`
	Protein float64 `json:"protein"`
	Fat     float64 `json:"fat"`
	Carbs   float64 `json:"carbs"`
	Fiber   float64 `json:"fiber"`
	NotFood bool    `json:"not_food"`
}

const receiptFixInstruction = `Ты правишь позиции чеков из магазина по словам пользователя. На входе — один или
несколько чеков (номер чека, дата, магазин), под каждым его строки (номер строки, как напечатано на кассе,
текущее название, текущие КБЖУ на 100 г), и сообщение пользователя.

Ответь ТОЛЬКО JSON-массивом из одного объекта:
[{"intent": "fix" или "other", "fixes": [{"receipt": номер чека, "line": N, "name": "...", "kcal": .., "protein": .., "fat": .., "carbs": .., "fiber": .., "not_food": false}]}]

intent:
- "fix" — пользователь исправляет, что это за товар, его КБЖУ, или говорит, что это не еда.
- "other" — сообщение не про исправление чека (например, «съел два куска отсюда», вопрос про рецепт). Тогда fixes пустой.

Правила для fixes — по объекту на КАЖДУЮ затронутую строку:
- Меняй только то, о чём говорит пользователь. Если товар, о котором он говорит, стоит в нескольких строках — правь все эти строки.
- Если пользователь называет дату или магазин — правь только в этих чеках; если нет — во всех чеках, где есть этот товар.
- name — новое название по-русски, коротко, как на ценнике («Индейка копчёная»). Если название не меняется — пустая строка.
- Цифры, которые назвал пользователь, бери ровно как есть. Недостающие Б/Ж/У/клетчатку оцени для названного продукта так, чтобы 4·Б + 9·Ж + 4·У было близко к ккал.
- Если пользователь поменял только сам продукт, без цифр, — поставь типичные КБЖУ на 100 г для этого продукта.
- Если пользователь говорит, что цифры у строки верные, — верни текущие цифры строки.
- «Это не еда», «это пакет» — not_food: true, цифры 0.
- Все цифры — на 100 г продукта.`

// FixReceipts applies a correction written in words to the lines of one or
// several receipts (a reply to the /receipts list is about all of them).
func (n *Nutritionist) FixReceipts(ctx context.Context, receiptIDs []int64, userID int64, message string) (ReceiptFixResult, error) {
	type key struct {
		receipt int64
		line    int
	}
	byKey := map[key]domain.ReceiptItem{}
	var b strings.Builder
	for _, id := range receiptIDs {
		items, err := n.store.ReceiptItemsFor(ctx, id, userID)
		if err != nil {
			return ReceiptFixResult{}, fmt.Errorf("load receipt %d: %w", id, err)
		}
		if len(items) == 0 {
			continue
		}
		fmt.Fprintf(&b, "Чек %d — %s, %s:\n", id, items[0].PurchasedAt.Format("02.01.2006"), items[0].Store)
		for _, it := range items {
			byKey[key{id, it.LineNo}] = it
			fmt.Fprintf(&b, "%d | %s | %s", it.LineNo, it.RawName, it.Name)
			switch {
			case it.NotFood:
				b.WriteString(" | не еда")
			case it.Enriched():
				fmt.Fprintf(&b, " | %.0f ккал, Б %.1f, Ж %.1f, У %.1f на 100 г", it.Kcal100g, it.Protein100g, it.Fat100g, it.Carbs100g)
			default:
				b.WriteString(" | КБЖУ неизвестны")
			}
			b.WriteString("\n")
		}
		b.WriteString("\n")
	}
	if len(byKey) == 0 {
		return ReceiptFixResult{}, fmt.Errorf("no receipt lines to fix")
	}
	b.WriteString("Сообщение пользователя:\n" + message)

	var answer []receiptFixAnswer
	if err := n.completeJSON(ctx, receiptFixInstruction, b.String(), &answer); err != nil {
		return ReceiptFixResult{}, fmt.Errorf("read the correction: %w", err)
	}
	if len(answer) == 0 || answer[0].Intent != "fix" {
		return ReceiptFixResult{NotAFix: true}, nil
	}

	var res ReceiptFixResult
	touched := map[int64]bool{}
	for _, f := range answer[0].Fixes {
		if f.Receipt == 0 && len(receiptIDs) == 1 {
			f.Receipt = receiptIDs[0]
		}
		before, ok := byKey[key{f.Receipt, f.Line}]
		if !ok {
			continue
		}
		after, ok := applyReceiptFix(before, f)
		if !ok {
			continue
		}
		if err := n.store.FixReceiptItem(ctx, f.Receipt, userID, f.Line, after); err != nil {
			return res, err
		}
		res.Changes = append(res.Changes, ReceiptFixChange{Before: before, After: after})
		touched[f.Receipt] = true
	}
	for _, id := range receiptIDs {
		if !touched[id] {
			continue
		}
		items, err := n.store.ReceiptItemsFor(ctx, id, userID)
		if err != nil {
			return res, fmt.Errorf("reload receipt %d: %w", id, err)
		}
		res.Items = append(res.Items, items...)
	}
	return res, nil
}

// applyReceiptFix checks the model's figures and builds the corrected line.
// Anything implausible is refused rather than stored as the user's word.
func applyReceiptFix(before domain.ReceiptItem, f receiptFixLine) (domain.ReceiptItem, bool) {
	after := before
	after.EnrichSource = domain.SourceUser
	if name := strings.TrimSpace(f.Name); name != "" {
		if !validNameRU(name) {
			return before, false
		}
		after.Name = name
	}
	if f.NotFood {
		after.NotFood = true
		after.Kcal100g, after.Protein100g, after.Fat100g, after.Carbs100g, after.Fiber100g = 0, 0, 0, 0, 0
		return after, true
	}
	ok := f.Kcal > 0 && f.Kcal <= 900 &&
		f.Protein >= 0 && f.Fat >= 0 && f.Carbs >= 0 && f.Fiber >= 0 &&
		f.Protein+f.Fat+f.Carbs <= 105
	if !ok {
		return before, false
	}
	round := func(x float64) float64 { return math.Round(x*10) / 10 }
	after.NotFood = false
	after.Kcal100g = math.Round(f.Kcal)
	after.Protein100g, after.Fat100g, after.Carbs100g, after.Fiber100g =
		round(f.Protein), round(f.Fat), round(f.Carbs), round(f.Fiber)
	return after, true
}
