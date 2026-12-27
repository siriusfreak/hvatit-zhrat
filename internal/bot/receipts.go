package bot

import (
	"context"
	"errors"
	"fmt"
	"regexp"
	"strconv"
	"strings"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/pdftext"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/telegram"
)

// Store receipts are a PURCHASE log, kept apart from the calorie diary. The
// point is disambiguation: "два кусочка хлеба" is a guess until a receipt
// says the bread in this kitchen is «ХЛЕБ ЦЕЛЬНОЗЕРН.400Г». Two ways in —
// a photo (read by the vision model, see visionPolicy) and a PDF e-receipt
// (read here from its text layer, no model involved).

// handlePDFReceipt downloads a PDF attachment, reads its text layer and hands
// the text to the agent. A scan without a text layer is a dead end we can
// name precisely — we say so and ask for a photo instead of failing vaguely.
func (s *Service) handlePDFReceipt(ctx context.Context, msg *Message, doc *Document) {
	name := strings.TrimSpace(doc.FileName)
	if name == "" {
		name = "receipt.pdf"
	}
	if doc.FileSize > pdftext.MaxBytes {
		s.replyHTML(ctx, msg.Chat.ID, msg.MessageID, fmt.Sprintf(
			"📄 Файл великоват (%d МБ) — Telegram отдаёт ботам максимум %d МБ. Пришли чек картинкой.",
			doc.FileSize>>20, pdftext.MaxBytes>>20))
		return
	}

	dlCtx, cancel := context.WithTimeout(ctx, 60*time.Second)
	data, _, err := s.tg.DownloadFile(dlCtx, doc.FileID)
	cancel()
	if err != nil {
		s.logger.Error("PDF NOT DOWNLOADED — receipt dropped", "user", msg.From.ID, "file", name, "err", err)
		s.replyPlain(ctx, msg.Chat.ID, msg.MessageID, "⚠ Не смог скачать файл: "+err.Error())
		return
	}

	text, err := pdftext.ExtractContext(ctx, data)
	switch {
	case errors.Is(err, pdftext.ErrNoTextLayer):
		s.logger.Info("pdf receipt has no text layer", "user", msg.From.ID, "file", name, "bytes", len(data))
		s.replyHTML(ctx, msg.Chat.ID, msg.MessageID,
			"📄 В этом PDF нет текстового слоя — внутри картинка (скан или фото). "+
				"Пришли чек <b>фотографией или скриншотом</b>, распознаю его глазами.")
		return
	case err != nil:
		s.logger.Error("PDF NOT PARSED — receipt dropped", "user", msg.From.ID, "file", name, "bytes", len(data), "err", err)
		s.replyPlain(ctx, msg.Chat.ID, msg.MessageID, "⚠ Не смог прочитать PDF: "+err.Error()+
			"\nПришли чек картинкой — распознаю по фото.")
		return
	}

	s.logger.Info("pdf receipt accepted", "user", msg.From.ID, "file", name, "bytes", len(data), "text_chars", len([]rune(text)))
	s.recipes.Clear(msg.From.ID)
	s.edits.Clear(msg.From.ID)
	// A receipt is its own subject: don't let it continue a meal session.
	s.sessions.Clear(msg.From.ID)

	req := mealRequest{
		UserID:      msg.From.ID,
		ChatID:      msg.Chat.ID,
		Caption:     strings.TrimSpace(msg.Caption + " " + msg.Text),
		LastMsgID:   msg.MessageID,
		ReceiptText: text,
		Reason:      "receipt:pdf",
	}
	select {
	case s.jobs <- req:
	default:
		s.logger.Warn("worker queue full, dropping pdf receipt", "user", msg.From.ID)
		s.replyHTML(ctx, msg.Chat.ID, msg.MessageID, "⚠ Очередь занята, пришли чек ещё раз через минуту.")
	}
}

// receiptEnrichTimeout bounds the background enrichment. It is off the
// user's critical path — the receipt card has already been sent.
// A 26-line receipt takes about a minute end to end; this leaves room for a
// long one and a slow search without letting a hung call live forever.
const receiptEnrichTimeout = 5 * time.Minute

// enrichReceiptAsync attaches per-100 g nutrition to a freshly saved receipt
// and reports what it found. Done right away, so that by the time the user
// writes «два кусочка хлеба» the numbers are already sitting next to the
// purchase instead of being looked up mid-conversation.
func (s *Service) enrichReceiptAsync(ctx context.Context, chatID, replyTo, userID, receiptID int64) {
	cctx, cancel := context.WithTimeout(ctx, receiptEnrichTimeout)
	defer cancel()

	start := time.Now()
	res, err := s.agent.EnrichReceipt(cctx, receiptID, userID)
	if err != nil {
		s.logger.Error("RECEIPT NOT ENRICHED — purchases saved without nutrition",
			"receipt", receiptID, "user", userID, "err", err)
		return
	}
	s.logger.Info("receipt enriched", "receipt", receiptID, "edible", res.Edible,
		"off", res.FromOFF, "model", res.FromModel, "failed", res.Failed,
		"latency_ms", time.Since(start).Milliseconds())
	if res.Edible == 0 {
		return
	}
	items, err := s.store.ReceiptItemsFor(cctx, receiptID, userID)
	if err != nil {
		s.logger.Warn("enrich: reload items failed", "receipt", receiptID, "err", err)
		return
	}
	msgID, err := s.tg.SendRichHTML(cctx, chatID, formatEnrichmentHTML(res, items),
		telegram.SendMessageOptions{ReplyToMessageID: replyTo})
	if err != nil {
		s.logger.Warn("enrich: send summary failed", "err", err)
		return
	}
	s.registerReceiptMessage(cctx, chatID, msgID, receiptID, userID)
}

// registerReceiptMessage makes a bot message about a receipt answerable: a
// reply to it becomes a correction of that receipt.
func (s *Service) registerReceiptMessage(ctx context.Context, chatID, msgID, receiptID, userID int64) {
	if msgID == 0 {
		return
	}
	if err := s.store.RegisterReceiptMessage(ctx, chatID, msgID, receiptID, userID); err != nil {
		s.logger.Warn("register receipt message failed", "receipt", receiptID, "msg", msgID, "err", err)
	}
}

// formatEnrichmentHTML reports what was found for a receipt — and, per line,
// where the numbers came from. A real product record and a textbook guess
// look identical in a table of digits; the source column is what lets the
// user trust the first and double-check the second.
func formatEnrichmentHTML(res agent.EnrichResult, items []domain.ReceiptItem) string {
	var b strings.Builder
	fmt.Fprintf(&b, "<p>🔎 <b>КБЖУ по реальным товарам: %d из %d</b>", res.Verified(), res.Edible)
	var parts []string
	if res.FromOFF > 0 {
		parts = append(parts, fmt.Sprintf("🗂 база продуктов %d", res.FromOFF))
	}
	if res.FromSimilar > 0 {
		parts = append(parts, fmt.Sprintf("🗂≈ аналоги %d", res.FromSimilar))
	}
	if res.FromWeb > 0 {
		parts = append(parts, fmt.Sprintf("🌐 сайты %d", res.FromWeb))
	}
	if res.FromCache > 0 {
		parts = append(parts, fmt.Sprintf("♻️ уже знал %d", res.FromCache))
	}
	if res.FromModel > 0 {
		parts = append(parts, fmt.Sprintf("🧮 оценка %d", res.FromModel))
	}
	if len(parts) > 0 {
		b.WriteString("<br/><i>" + strings.Join(parts, " · ") + "</i>")
	}
	if res.Renamed > 0 {
		fmt.Fprintf(&b, "<br/>✏️ Расшифровал названия: %d", res.Renamed)
	}
	b.WriteString("</p>\n")

	b.WriteString("<details><summary>На 100 г и откуда цифры</summary>")
	b.WriteString(nutritionTableHTML(items))
	b.WriteString("</details>\n")
	b.WriteString("<footer>Теперь «кусок хлеба» посчитаю по твоему хлебу, а 🍳 Рецепт предложит блюда из купленного. " +
		"Что-то не так — ответь на это сообщение: «сельди — это индейка, 120 ккал».</footer>")
	return b.String()
}

// nutritionTableHTML is the per-100 g table of a receipt's food lines with
// a mark for where each figure came from.
func nutritionTableHTML(items []domain.ReceiptItem) string {
	var b strings.Builder
	b.WriteString(`<table compact><tr><th>Продукт</th><th align="right">ккал</th><th align="right">Б</th><th align="right">Ж</th><th align="right">У</th><th></th></tr>`)
	for _, it := range items {
		if it.NotFood {
			continue
		}
		if !it.Enriched() {
			fmt.Fprintf(&b, `<tr><td>%s</td><td colspan="5"><i>не нашёл</i></td></tr>`, telegram.EscapeHTML(it.Name))
			continue
		}
		fmt.Fprintf(&b, `<tr><td>%s</td><td align="right">%.0f</td><td align="right">%.1f</td><td align="right">%.1f</td><td align="right">%.1f</td><td>%s</td></tr>`,
			telegram.EscapeHTML(it.Name), it.Kcal100g, it.Protein100g, it.Fat100g, it.Carbs100g, sourceMark(it.EnrichSource))
	}
	b.WriteString("</table>")
	b.WriteString("<p><i>✍️ поправлено тобой · 🗂 карточка товара в Open Food Facts · 🗂≈ тот же продукт других марок (медиана) · 🌐 цифры со страницы товара · 🧮 справочная оценка — её стоит проверить</i></p>")
	return b.String()
}

func sourceMark(src string) string {
	switch src {
	case domain.SourceUser:
		return "✍️"
	case "openfoodfacts":
		return "🗂"
	case "similar":
		return "🗂≈"
	case "web":
		return "🌐"
	case "model":
		return "🧮"
	}
	return ""
}

// --- rendering ---

func receiptKeyboard(receiptID int64) *telegram.InlineKeyboardMarkup {
	return &telegram.InlineKeyboardMarkup{
		InlineKeyboard: [][]telegram.InlineKeyboardButton{
			{{Text: "🗑 Удалить чек", CallbackData: fmt.Sprintf("receipt:del:%d", receiptID)}},
		},
	}
}

// formatReceiptHTML draws the parsed receipt. Unlike a meal card this is not
// a draft awaiting confirmation — the rows are already stored; the card is
// there so the user can see what was read and undo a bad parse.
func formatReceiptHTML(r domain.Receipt) string {
	var b strings.Builder
	title := "🧾 Чек записан"
	if r.Store != "" {
		title += ": " + telegram.EscapeHTML(r.Store)
	}
	fmt.Fprintf(&b, "<h4>%s</h4>\n", title)
	if !r.PurchasedAt.IsZero() {
		fmt.Fprintf(&b, "<p><i>%s</i></p>\n", r.PurchasedAt.Format("02.01.2006 15:04"))
	}

	b.WriteString(`<table bordered striped compact><tr><th>Покупка</th><th align="right">Кол-во</th><th align="right">Цена</th></tr>`)
	food := 0
	for _, it := range r.Items {
		if !it.NotFood {
			food++
		}
		name := telegram.EscapeHTML(it.Name)
		if it.NotFood {
			name = "<i>" + name + "</i>"
		}
		fmt.Fprintf(&b, `<tr><td>%s</td><td align="right">%s</td><td align="right">%s</td></tr>`,
			name, telegram.EscapeHTML(fmtQuantity(it)), fmtMoney(it.Price, ""))
	}
	b.WriteString("</table>\n")

	fmt.Fprintf(&b, "<p><b>%d позиц.</b>", len(r.Items))
	if food != len(r.Items) {
		fmt.Fprintf(&b, ", из них съедобных %d", food)
	}
	if r.Total > 0 {
		fmt.Fprintf(&b, " · итого <b>%s</b>", fmtMoney(r.Total, r.Currency))
	}
	b.WriteString("</p>\n")
	b.WriteString("<footer>В калории это не пошло — буду сверяться с покупками, когда ты напишешь что-то вроде «два кусочка хлеба».</footer>")
	return b.String()
}

// fmtQuantity renders "2 шт", "0,412 кг" or "" when the line carried none.
func fmtQuantity(it domain.ReceiptItem) string {
	unit := it.Unit
	if it.Quantity == 0 {
		if unit == "" {
			return ""
		}
		return unit
	}
	q := strconv.FormatFloat(it.Quantity, 'f', -1, 64)
	if it.Quantity != float64(int64(it.Quantity)) {
		q = strings.Replace(strconv.FormatFloat(it.Quantity, 'f', 3, 64), ".", ",", 1)
		q = strings.TrimRight(strings.TrimRight(q, "0"), ",")
	}
	if unit == "" {
		return q
	}
	return q + " " + unit
}

// fmtMoney prints a price the way a receipt does (comma decimals), with the
// currency only where it isn't noise.
func fmtMoney(v float64, currency string) string {
	if v == 0 {
		return ""
	}
	s := strings.Replace(fmt.Sprintf("%.2f", v), ".", ",", 1)
	if currency != "" {
		s += " " + telegram.EscapeHTML(currency)
	}
	return s
}

// --- /receipts ---

func (s *Service) cmdReceipts(ctx context.Context, chatID, replyTo, userID int64) {
	if err := s.ensureUser(ctx, userID); err != nil {
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	receipts, err := s.store.RecentReceipts(ctx, userID, 30, 5)
	if err != nil {
		s.logger.Warn("recent receipts failed", "user", userID, "err", err)
		s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("Ошибка: "+err.Error()))
		return
	}
	if len(receipts) == 0 {
		s.replyHTML(ctx, chatID, replyTo,
			"🧾 Чеков за последний месяц нет.\n\nПришли чек <b>фото</b> или <b>PDF</b> — я разберу его на позиции и потом буду понимать, "+
				"какой именно продукт ты имеешь в виду, когда пишешь «кусок хлеба» или «ложка йогурта».")
		return
	}
	msgID, err := s.tg.SendRichHTML(ctx, chatID, formatReceiptsListHTML(receipts), telegram.SendMessageOptions{
		ReplyToMessageID: replyTo,
		ReplyMarkup:      mainReplyKeyboardFor(s.isAdmin(chatID)),
	})
	if err != nil {
		s.logger.Warn("send /receipts failed", "err", err)
		return
	}
	// A reply to the list corrects any receipt on it: «09.10 были не сельди…».
	for _, r := range receipts {
		s.registerReceiptMessage(ctx, chatID, msgID, r.ID, userID)
	}
}

// formatReceiptsListHTML lists recent receipts, each collapsible so a month
// of groceries stays one screen tall.
func formatReceiptsListHTML(receipts []domain.Receipt) string {
	var b strings.Builder
	b.WriteString("<h4>🧾 " + receiptsListTitle + "</h4>\n")
	for _, r := range receipts {
		head := r.PurchasedAt.Format("02.01")
		if r.Store != "" {
			head += " · " + telegram.EscapeHTML(r.Store)
		}
		head += fmt.Sprintf(" · %d позиц.", len(r.Items))
		if r.Total > 0 {
			head += " · " + fmtMoney(r.Total, r.Currency)
		}
		fmt.Fprintf(&b, "<details><summary>%s</summary><ul>", head)
		for _, it := range r.Items {
			line := telegram.EscapeHTML(it.Name)
			if q := fmtQuantity(it); q != "" {
				line += " — " + telegram.EscapeHTML(q)
			}
			fmt.Fprintf(&b, "<li>%s</li>", line)
		}
		b.WriteString("</ul></details>\n")
	}
	b.WriteString("<footer>Покупки не идут в калории — они помогают точнее опознать еду.</footer>")
	return b.String()
}

// --- callbacks ---

// handleReceiptDelete backs out a bad parse: the whole receipt and its lines
// go, so a mis-read receipt can be re-sent clean.
func (s *Service) handleReceiptDelete(ctx context.Context, cb *CallbackQuery) {
	id, err := strconv.ParseInt(strings.TrimPrefix(cb.Data, "receipt:del:"), 10, 64)
	if err != nil || id <= 0 || cb.Message == nil {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "")
		return
	}
	store, items, err := s.store.DeleteReceipt(ctx, id, cb.From.ID)
	if errors.Is(err, postgres.ErrReceiptNotFound) {
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Этот чек уже удалён")
		_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, nil)
		return
	}
	if err != nil {
		s.logger.Warn("delete receipt failed", "receipt", id, "user", cb.From.ID, "err", err)
		_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Не вышло удалить")
		return
	}
	_ = s.tg.AnswerCallbackQuery(ctx, cb.ID, "Удалил")
	_ = s.tg.EditMessageReplyMarkup(ctx, cb.Message.Chat.ID, cb.Message.MessageID, nil)
	what := "🗑 Чек удалён"
	if store != "" {
		what += " (" + telegram.EscapeHTML(store) + ")"
	}
	s.replyHTML(ctx, cb.Message.Chat.ID, cb.Message.MessageID, fmt.Sprintf("%s — %d позиц. из журнала покупок.", what, items))
}

// --- corrections by reply ---

// receiptFixTimeout bounds one correction: a single fast-model call.
const receiptFixTimeout = 90 * time.Second

// handleReceiptFix reads a reply to a receipt message as a correction and
// answers with what changed. The answer is itself a receipt message, so the
// dialog can go on. A reply that turns out not to be a correction («съел два
// куска отсюда») is routed again as an ordinary message.
func (s *Service) handleReceiptFix(ctx context.Context, msg *Message, receiptIDs []int64, text string) {
	chatID, userID, replyTo := msg.Chat.ID, msg.From.ID, msg.MessageID
	_ = s.tg.SendChatAction(ctx, chatID, "typing")
	go func() {
		fctx, cancel := context.WithTimeout(context.Background(), receiptFixTimeout)
		defer cancel()
		res, err := s.agent.FixReceipts(fctx, receiptIDs, userID, text)
		if err != nil {
			s.logger.Error("RECEIPT FIX FAILED", "receipts", receiptIDs, "user", userID, "err", err)
			s.replyHTML(ctx, chatID, replyTo, telegram.EscapeHTML("⚠ Не смог поправить чек: "+err.Error()))
			return
		}
		if res.NotAFix {
			s.logger.Info("reply to a receipt is not a correction — routing as usual", "receipts", receiptIDs, "user", userID)
			msg.receiptReplyChecked = true
			s.handleUpdate(ctx, Update{Message: msg})
			return
		}
		s.logger.Info("receipt corrected", "receipts", receiptIDs, "user", userID, "lines", len(res.Changes))
		msgID, err := s.tg.SendRichHTML(ctx, chatID, formatReceiptFixHTML(res),
			telegram.SendMessageOptions{ReplyToMessageID: replyTo})
		if err != nil {
			s.logger.Warn("send receipt fix failed", "err", err)
			return
		}
		// The answer continues the dialog about the same receipts.
		for _, id := range receiptIDs {
			s.registerReceiptMessage(ctx, chatID, msgID, id, userID)
		}
	}()
}

// formatReceiptFixHTML says what changed, line by line (identical lines
// fixed the same way are merged), then shows the whole receipt again.
func formatReceiptFixHTML(res agent.ReceiptFixResult) string {
	var b strings.Builder
	if len(res.Changes) == 0 {
		b.WriteString("<p>🤔 Не понял, какую строку поправить. Напиши, например: " +
			"<i>«сельди — это индейка, 120 ккал на 100 г»</i> или <i>«пакет — не еда»</i>.</p>\n")
		return b.String()
	}
	type key struct{ before, after string }
	counts := map[key]int{}
	var order []key
	for _, c := range res.Changes {
		var after string
		if c.After.NotFood {
			after = "<b>не еда</b>"
		} else {
			after = fmt.Sprintf("<b>%s</b>: %.0f ккал · Б %.1f · Ж %.1f · У %.1f на 100 г",
				telegram.EscapeHTML(c.After.Name), c.After.Kcal100g, c.After.Protein100g, c.After.Fat100g, c.After.Carbs100g)
		}
		where := ""
		if !c.Before.PurchasedAt.IsZero() {
			where = " <i>(" + c.Before.PurchasedAt.Format("02.01") + " " + telegram.EscapeHTML(c.Before.Store) + ")</i>"
		}
		k := key{telegram.EscapeHTML(c.Before.Name) + where, after}
		if counts[k] == 0 {
			order = append(order, k)
		}
		counts[k]++
	}
	b.WriteString("<p>✍️ <b>Поправил</b></p><ul>")
	for _, k := range order {
		times := ""
		if counts[k] > 1 {
			times = fmt.Sprintf(" (%d строки)", counts[k])
		}
		fmt.Fprintf(&b, "<li>%s%s → %s</li>", k.before, times, k.after)
	}
	b.WriteString("</ul>\n")
	b.WriteString("<details><summary>Весь чек на 100 г</summary>")
	b.WriteString(nutritionTableHTML(res.Items))
	b.WriteString("</details>\n")
	b.WriteString("<footer>Такой же товар в следующих чеках посчитаю так же. Ещё что-то не так — ответь на это сообщение.</footer>")
	return b.String()
}

// enrichedOfRe reads «КБЖУ по реальным товарам: 4 из 6» off a summary.
var enrichedOfRe = regexp.MustCompile(`КБЖУ по реальным товарам: \d+ из (\d+)`)

// receiptFromQuote finds the receipts an untracked bot message was about.
// Messages sent before replies were tracked have no mapping, but Telegram
// hands back the quoted text: the /receipts list means the receipts it
// lists; otherwise the receipt whose product names it mentions most wins;
// failing that, a КБЖУ summary names how many food lines its receipt had,
// and the latest receipt with that many is taken.
func (s *Service) receiptFromQuote(ctx context.Context, userID int64, quoted string) ([]int64, bool) {
	if strings.TrimSpace(quoted) == "" {
		return nil, false
	}
	if strings.Contains(quoted, receiptsListTitle) {
		listed, err := s.store.RecentReceipts(ctx, userID, 30, 5) // what /receipts shows
		if err != nil || len(listed) == 0 {
			return nil, false
		}
		ids := make([]int64, len(listed))
		for i, r := range listed {
			ids[i] = r.ID
		}
		return ids, true
	}
	receipts, err := s.store.RecentReceipts(ctx, userID, 60, 30)
	if err != nil || len(receipts) == 0 {
		return nil, false
	}
	q := strings.ToLower(quoted)
	best, bestHits := int64(0), 1 // at least two names must match
	for _, r := range receipts {
		hits := 0
		for _, it := range r.Items {
			if name := strings.ToLower(strings.TrimSpace(it.Name)); len([]rune(name)) >= 4 && strings.Contains(q, name) {
				hits++
			}
		}
		if hits > bestHits {
			best, bestHits = r.ID, hits
		}
	}
	if best != 0 {
		return []int64{best}, true
	}
	m := enrichedOfRe.FindStringSubmatch(quoted)
	if m == nil {
		return nil, false
	}
	want, _ := strconv.Atoi(m[1])
	for _, r := range receipts { // newest first
		food := 0
		for _, it := range r.Items {
			if !it.NotFood {
				food++
			}
		}
		if food == want {
			return []int64{r.ID}, true
		}
	}
	return nil, false
}

// receiptsListTitle heads the /receipts list; a quote carrying it is that list.
const receiptsListTitle = "Последние чеки"
