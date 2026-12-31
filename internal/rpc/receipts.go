package rpc

import (
	"context"
	"errors"
	"slices"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/pdftext"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/views"
)

// receiptServer implements hzv1.ReceiptServiceServer: the purchase log from PDF and typed receipts,
// its enrichment and corrections (internal/bot/receipts.go without Telegram).
type receiptServer struct {
	hzv1.UnimplementedReceiptServiceServer
	d  *Deps
	ai receiptAI // nil without an agent
	bg sync.WaitGroup

	mu        sync.Mutex
	enriching map[int64]bool // receipts whose enrichment is running
}

// receiptAI is what the receipt service needs of the agent; *agent.Nutritionist in production.
type receiptAI interface {
	Process(ctx context.Context, in agent.ProcessInput) (agent.ProcessResult, error)
	EndSession(ctx context.Context, userID int64, sessionID string) error
	EnrichReceipt(ctx context.Context, receiptID, userID int64) (agent.EnrichResult, error)
	FixReceipts(ctx context.Context, receiptIDs []int64, userID int64, message string) (agent.ReceiptFixResult, error)
}

var _ receiptAI = (*agent.Nutritionist)(nil)

func NewReceiptServer(d *Deps) hzv1.ReceiptServiceServer {
	s := &receiptServer{d: d}
	if d != nil && d.Agent != nil { // a nil *Nutritionist must not become a non-nil interface
		s.ai = d.Agent
	}
	return s
}

const (
	// receiptTurnTimeout bounds reading a receipt: one agent turn over its text.
	receiptTurnTimeout = 3 * time.Minute
	// receiptEnrichTimeout is the bot's: a 26-line receipt takes about a minute end to end.
	receiptEnrichTimeout = 5 * time.Minute
	// receiptSettleTimeout bounds the one-row fix of a fresh receipt after its request may be gone.
	receiptSettleTimeout = 10 * time.Second
	// receiptFixTimeout is the bot's: a single fast-model call.
	receiptFixTimeout  = 90 * time.Second
	maxReceiptTextLen  = 20000
	maxFixTextLen      = 2000
	maxFixReceipts     = 30
	defaultReceiptDays = 30
	maxReceiptDays     = 365
	defaultReceipts    = 20
	maxReceipts        = 100
)

// requireAIConsent refuses to send the person's texts to the AI before they agreed to it.
func requireAIConsent(ctx context.Context, c Caller) error {
	if c.Consent {
		return nil
	}
	return StatusReason(ctx, codes.FailedPrecondition, hzv1.Reason_REASON_CONSENT_REQUIRED,
		i18n.Tr(ctx, "Сначала разрешите отправлять фото и тексты ИИ — это в настройках, без этого разбирать нечем.", "First allow sending photos and texts to the AI — it's in Settings; without it there's nothing to analyze with."))
}

func aiUnavailable(ctx context.Context) error {
	return status.Error(codes.Unavailable, i18n.Tr(ctx, "ИИ сейчас не отвечает — попробуйте чуть позже.", "The AI isn't answering right now — try a bit later."))
}

// aiError maps a failed agent call: the caller's own deadline or cancellation as such, the rest is
// logged and becomes UNAVAILABLE (the app retries later).
func aiError(ctx context.Context, d *Deps, what string, err error) error {
	if ctx.Err() != nil {
		return status.FromContextError(ctx.Err()).Err()
	}
	if errors.Is(err, context.DeadlineExceeded) {
		return status.Error(codes.DeadlineExceeded, i18n.Tr(ctx, "ИИ думал слишком долго — попробуйте ещё раз.", "The AI took too long — please try again."))
	}
	diaryLog(d).ErrorContext(ctx, "rpc: "+what, "err", err)
	return aiUnavailable(ctx)
}

func (s *receiptServer) ListReceipts(ctx context.Context, req *hzv1.ListReceiptsRequest) (*hzv1.ListReceiptsResponse, error) {
	days, limit := int(req.GetDays()), int(req.GetLimit())
	switch {
	case days < 0 || days > maxReceiptDays:
		return nil, diaryInvalid(i18n.Trf(ctx, "Чеки показываю за 1–%s.", "Receipts are shown for 1–%s.", i18n.From(ctx).Days(maxReceiptDays)))
	case limit < 0 || limit > maxReceipts:
		return nil, diaryInvalid(i18n.Trf(ctx, "Не больше %s чеков за раз.", "No more than %s receipts at once.", i18n.From(ctx).Int(maxReceipts)))
	}
	if days == 0 {
		days = defaultReceiptDays
	}
	if limit == 0 {
		limit = defaultReceipts
	}
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	list, err := s.d.Store.ReceiptsSince(ctx, dc.c.UserID, dc.now.AddDate(0, 0, -days), limit)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "list receipts", err)
	}
	out := &hzv1.ListReceiptsResponse{Receipts: make([]*hzv1.Receipt, 0, len(list))}
	for _, r := range list {
		out.Receipts = append(out.Receipts, ReceiptToProto(r))
	}
	return out, nil
}

func (s *receiptServer) GetReceipt(ctx context.Context, req *hzv1.GetReceiptRequest) (*hzv1.GetReceiptResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	r, err := s.d.Store.GetReceipt(ctx, req.GetReceiptId(), dc.c.UserID)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "get receipt", err)
	}
	return &hzv1.GetReceiptResponse{Receipt: ReceiptToProto(r)}, nil
}

// receiptText reads the input of AddReceipt: the text layer of a PDF, or a typed list of purchases.
func receiptText(ctx context.Context, req *hzv1.AddReceiptRequest) (string, domain.ReceiptSource, error) {
	switch in := req.GetInput().(type) {
	case *hzv1.AddReceiptRequest_Pdf:
		if len(in.Pdf) == 0 {
			return "", "", diaryInvalid(i18n.Tr(ctx, "Файл пустой.", "The file is empty."))
		}
		if len(in.Pdf) > pdftext.MaxBytes {
			return "", "", diaryInvalid(i18n.Trf(ctx, "Файл великоват: не больше %d МБ. Сфотографируйте чек.", "The file is too big: %d MB at most. Take a photo of the receipt instead.", pdftext.MaxBytes>>20))
		}
		text, err := pdftext.ExtractContext(ctx, in.Pdf)
		switch {
		case ctx.Err() != nil:
			return "", "", status.FromContextError(ctx.Err()).Err()
		case errors.Is(err, pdftext.ErrNoTextLayer):
			return "", "", diaryInvalid(i18n.Tr(ctx, "В этом PDF нет текстового слоя — внутри картинка (скан или фото). Сфотографируйте чек, разберу его по фото.", "This PDF has no text layer — it's an image inside (a scan or a photo). Take a photo of the receipt and I'll read it from that."))
		case errors.Is(err, pdftext.ErrTooComplex):
			return "", "", diaryInvalid(i18n.Tr(ctx, "Этот PDF слишком сложный для чека. Сфотографируйте чек, разберу его по фото.", "This PDF is too complex for a receipt. Take a photo of the receipt and I'll read it from that."))
		case err != nil:
			return "", "", diaryInvalid(i18n.Tr(ctx, "Не смог прочитать этот PDF. Сфотографируйте чек, разберу его по фото.", "Couldn't read this PDF. Take a photo of the receipt and I'll read it from that."))
		}
		return text, domain.ReceiptSourcePDF, nil
	case *hzv1.AddReceiptRequest_Text:
		text := strings.TrimSpace(in.Text)
		if text == "" {
			return "", "", diaryInvalid(i18n.Tr(ctx, "Напишите, что купили — построчно, с ценами, если они есть.", "Write what you bought — one item per line, with prices if you have them."))
		}
		if utf8.RuneCountInString(text) > maxReceiptTextLen {
			return "", "", diaryInvalid(i18n.Trf(ctx, "Слишком длинный текст: не больше %s символов.", "The text is too long: %s characters at most.", i18n.From(ctx).Int(maxReceiptTextLen)))
		}
		return text, domain.ReceiptSourceText, nil
	}
	return "", "", diaryInvalid(i18n.Tr(ctx, "Пришлите PDF чека или список покупок текстом.", "Send the receipt's PDF or a shopping list as text."))
}

// AddReceipt reads a PDF or a typed receipt with the agent, which saves it (save_receipt), answers
// with the stored receipt and enriches it in the background. A re-send of a stored receipt (same total
// within ±2 min) answers with the stored one and duplicate = true.
func (s *receiptServer) AddReceipt(ctx context.Context, req *hzv1.AddReceiptRequest) (*hzv1.AddReceiptResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	// Consent and the AI first: a PDF is parsed only for someone whose receipt will be read.
	if err := requireAIConsent(ctx, dc.c); err != nil {
		return nil, err
	}
	if s.ai == nil {
		return nil, aiUnavailable(ctx)
	}
	release, err := s.d.inlineAI(ctx, dc.c)
	if err != nil {
		return nil, err
	}
	defer release()
	text, source, err := receiptText(ctx, req)
	if err != nil {
		return nil, err
	}
	uid := dc.c.UserID
	actx, cancel := context.WithTimeout(ctx, receiptTurnTimeout)
	defer cancel()
	wctx, inserts := postgres.WatchReceiptInserts(actx)
	res, err := s.ai.Process(wctx, agent.ProcessInput{
		UserID:      uid,
		ReceiptText: text, // the receipt prompt: save_receipt, never a meal
		Now:         dc.now,
		Timezone:    dc.loc.String(),
		Channel:     agent.ChannelApp,
		DraftOnly:   true, // nothing but the receipt is written
	})
	if res.SessionID != "" { // the app never continues a session
		if err := s.ai.EndSession(context.WithoutCancel(ctx), uid, res.SessionID); err != nil {
			diaryLog(s.d).WarnContext(ctx, "rpc: end agent session", "user", uid, "err", err)
		}
	}
	out := receiptOutcomeOf(res, inserts())
	// What save_receipt stored stays stored whatever happens to this request now (its deadline, a dropped
	// connection), so it is finished off the request: a retry is a duplicate and would not do it again.
	for _, id := range out.saved {
		s.settleReceipt(ctx, id, uid, source)
	}
	if err != nil {
		if out.id == 0 || ctx.Err() != nil {
			return nil, aiError(ctx, s.d, "read receipt", err)
		}
		// Whatever failed came after save_receipt, which needs no answer of the model.
		diaryLog(s.d).WarnContext(ctx, "rpc: receipt turn failed after the receipt was stored", "receipt", out.id, "err", err)
	}
	if out.id == 0 {
		return nil, diaryInvalid(i18n.Tr(ctx, "Не нашёл здесь покупок. Пришлите чек целиком или перечислите покупки построчно.", "Found no purchases here. Send the whole receipt or list the items one per line."))
	}
	r, err := s.d.Store.GetReceipt(ctx, out.id, uid)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "load receipt", err)
	}
	if out.duplicate && receiptUnenriched(r) {
		// A re-send of a receipt whose enrichment never ran (the process stopped mid-way) or failed.
		s.enrichLater(ctx, out.id, uid)
	}
	return &hzv1.AddReceiptResponse{Receipt: ReceiptToProto(r), Duplicate: out.duplicate}, nil
}

// receiptOutcome is what a receipt turn of the agent stored.
type receiptOutcome struct {
	saved     []int64 // receipts written by this turn
	id        int64   // the one to answer with: the first saved, else the stored one a re-send matched
	duplicate bool
}

// receiptOutcomeOf reads the turn's result and the store's records of it: save_receipt hands back no
// receipt for a re-send, and the result may be lost with the turn's error, but the store saw every call.
func receiptOutcomeOf(res agent.ProcessResult, inserts []postgres.ReceiptInsert) receiptOutcome {
	var out receiptOutcome
	if res.Receipt != nil && res.Receipt.ID != 0 {
		out.saved = append(out.saved, res.Receipt.ID)
	}
	for _, ins := range inserts {
		if !ins.Duplicate && !slices.Contains(out.saved, ins.ID) {
			out.saved = append(out.saved, ins.ID)
		}
	}
	switch {
	case len(out.saved) > 0:
		out.id = out.saved[0]
	case len(inserts) > 0:
		out.id, out.duplicate = inserts[0].ID, true
	}
	return out
}

// settleReceipt finishes a receipt save_receipt has just written, on a context detached from the
// request: the source a typed receipt really came from (the agent marks every text it reads as a
// PDF's), then the enrichment in the background.
func (s *receiptServer) settleReceipt(ctx context.Context, receiptID, userID int64, source domain.ReceiptSource) {
	if source == domain.ReceiptSourceText {
		sctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), receiptSettleTimeout)
		err := s.d.Store.SetReceiptSource(sctx, receiptID, userID, source)
		cancel()
		if err != nil {
			diaryLog(s.d).WarnContext(ctx, "rpc: receipt source", "receipt", receiptID, "err", err)
		}
	}
	s.enrichLater(ctx, receiptID, userID)
}

// receiptUnenriched reports whether a receipt has food lines without any figures (an empty
// enrich_source): its enrichment never ran or failed. Lines holding only a model's estimate do not
// count — EnrichReceipt would redo them all on every re-send.
func receiptUnenriched(r domain.Receipt) bool {
	for _, it := range r.Items {
		if !it.NotFood && it.EnrichSource == "" {
			return true
		}
	}
	return false
}

// enrichLater attaches per-100 g figures to a receipt off the request — once at a time per receipt:
// GetReceipt shows the progress (enriched_count).
func (s *receiptServer) enrichLater(ctx context.Context, receiptID, userID int64) {
	s.mu.Lock()
	if s.enriching[receiptID] {
		s.mu.Unlock()
		return
	}
	if s.enriching == nil {
		s.enriching = map[int64]bool{}
	}
	s.enriching[receiptID] = true
	s.mu.Unlock()
	bg, cancel := context.WithTimeout(context.WithoutCancel(ctx), receiptEnrichTimeout)
	s.bg.Add(1)
	go func() {
		defer s.bg.Done()
		defer cancel()
		defer func() {
			s.mu.Lock()
			delete(s.enriching, receiptID)
			s.mu.Unlock()
		}()
		// A few enrichments at once in all: each is a run of model calls on the shared key.
		if turns := s.d.enrichTurns; turns != nil {
			select {
			case turns <- struct{}{}:
				defer func() { <-turns }()
			case <-bg.Done():
				diaryLog(s.d).Error("RECEIPT NOT ENRICHED — no turn in time", "receipt", receiptID, "user", userID)
				return
			}
		}
		start := time.Now()
		res, err := s.ai.EnrichReceipt(bg, receiptID, userID)
		if err != nil {
			diaryLog(s.d).Error("RECEIPT NOT ENRICHED — purchases saved without nutrition",
				"receipt", receiptID, "user", userID, "err", err)
			return
		}
		diaryLog(s.d).Info("receipt enriched", "receipt", receiptID, "edible", res.Edible, "off", res.FromOFF,
			"model", res.FromModel, "failed", res.Failed, "latency_ms", time.Since(start).Milliseconds())
	}()
}

func (s *receiptServer) DeleteReceipt(ctx context.Context, req *hzv1.DeleteReceiptRequest) (*hzv1.DeleteReceiptResponse, error) {
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	store, items, err := s.d.Store.DeleteReceipt(ctx, req.GetReceiptId(), dc.c.UserID)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "delete receipt", err)
	}
	return &hzv1.DeleteReceiptResponse{Store: store, Items: int32(items)}, nil
}

// FixReceiptsByText maps «сельди — это индейка, 120 ккал» onto lines of these receipts with the agent,
// which checks every figure (agent.FixReceipts) and saves them as the person's own.
func (s *receiptServer) FixReceiptsByText(ctx context.Context, req *hzv1.FixReceiptsByTextRequest) (*hzv1.FixReceiptsByTextResponse, error) {
	ids := req.GetReceiptIds()
	text := strings.TrimSpace(req.GetText())
	switch {
	case len(ids) == 0:
		return nil, diaryInvalid(i18n.Tr(ctx, "Укажите, какой чек поправить.", "Say which receipt to fix."))
	case len(ids) > maxFixReceipts:
		return nil, diaryInvalid(i18n.Trf(ctx, "Не больше %s чеков за раз.", "No more than %s receipts at once.", i18n.From(ctx).Int(maxFixReceipts)))
	case text == "":
		return nil, diaryInvalid(i18n.Tr(ctx, "Напишите, что не так: например, «сельди — это индейка, 120 ккал на 100 г».", "Say what's wrong: for example, “the herring is turkey, 120 kcal per 100 g”."))
	case utf8.RuneCountInString(text) > maxFixTextLen:
		return nil, diaryInvalid(i18n.Trf(ctx, "Слишком длинное исправление: не больше %s символов.", "The fix is too long: %s characters at most.", i18n.From(ctx).Int(maxFixTextLen)))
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
	release, err := s.d.inlineAI(ctx, dc.c)
	if err != nil {
		return nil, err
	}
	defer release()
	owned, err := s.d.Store.ReceiptsOwned(ctx, dc.c.UserID, ids)
	if err != nil {
		return nil, diaryStoreErr(ctx, s.d, "receipts owned", err)
	}
	if !owned {
		return nil, diaryStoreErr(ctx, s.d, "fix receipts", postgres.ErrReceiptNotFound)
	}
	fctx, cancel := context.WithTimeout(ctx, receiptFixTimeout)
	defer cancel()
	res, err := s.ai.FixReceipts(fctx, ids, dc.c.UserID, text)
	if err != nil {
		return nil, aiError(ctx, s.d, "fix receipts", err)
	}
	if res.NotAFix {
		return &hzv1.FixReceiptsByTextResponse{NotAFix: true,
			Message: i18n.Tr(ctx, "Это не похоже на исправление чека. Напишите, например: «сельди — это индейка, 120 ккал на 100 г» или «пакет — не еда».", "That doesn't look like a receipt fix. Write, for example: “the herring is turkey, 120 kcal per 100 g” or “the bag isn't food”.")}, nil
	}
	out := &hzv1.FixReceiptsByTextResponse{}
	for _, c := range res.Changes {
		out.Fixes = append(out.Fixes, &hzv1.ReceiptFix{
			ReceiptId: c.Before.ReceiptID, LineNo: int32(c.Before.LineNo),
			Before: ReceiptItemToProto(c.Before), After: ReceiptItemToProto(c.After),
		})
	}
	if len(out.Fixes) == 0 {
		out.Message = i18n.Tr(ctx, "🤔 Не понял, какую строку поправить. Напишите, например: «сельди — это индейка, 120 ккал на 100 г» или «пакет — не еда».", "🤔 I didn't get which line to fix. Write, for example: “the herring is turkey, 120 kcal per 100 g” or “the bag isn't food”.")
	} else {
		out.Message = i18n.Trf(ctx, "✍️ Поправил %s. Такой же товар в следующих чеках посчитаю так же.", "✍️ Fixed %s. I'll count the same product the same way in future receipts.",
			i18n.From(ctx).Count(len(out.Fixes), "строку", "строки", "строк", "line", "lines"))
	}
	return out, nil
}

// EditReceiptItem is the structured fix of one line, held to the rules of the text fix.
func (s *receiptServer) EditReceiptItem(ctx context.Context, req *hzv1.EditReceiptItemRequest) (*hzv1.EditReceiptItemResponse, error) {
	if req.GetLineNo() <= 0 {
		return nil, diaryInvalid(i18n.Tr(ctx, "Укажите строку чека.", "Say which receipt line."))
	}
	dc, err := beginDiaryCall(ctx, s.d)
	if err != nil {
		return nil, err
	}
	before, err := s.receiptLine(ctx, dc, req.GetReceiptId(), int(req.GetLineNo()))
	if err != nil {
		return nil, err
	}
	fix := views.ItemFix{Name: req.GetName(), NotFood: req.GetNotFood()}
	if req.GetPer_100GSet() {
		m := req.GetPer_100G()
		fix.Per100g = &views.Per100g{Kcal: m.GetKcal(), ProteinG: m.GetProteinG(), FatG: m.GetFatG(), CarbsG: m.GetCarbsG(), FiberG: m.GetFiberG()}
	}
	after, err := views.ApplyItemFix(before, fix)
	var ferr *views.ReceiptFixError
	if errors.As(err, &ferr) {
		return nil, diaryInvalid(pickEn(ctx, ferr.Msg, ferr.En))
	} else if err != nil {
		return nil, diaryInvalid(err.Error())
	}
	if err := s.d.Store.FixReceiptItem(ctx, req.GetReceiptId(), dc.c.UserID, int(req.GetLineNo()), after); err != nil {
		return nil, diaryStoreErr(ctx, s.d, "fix receipt item", err)
	}
	saved, err := s.receiptLine(ctx, dc, req.GetReceiptId(), int(req.GetLineNo()))
	if err != nil {
		return nil, err
	}
	return &hzv1.EditReceiptItemResponse{Item: ReceiptItemToProto(saved)}, nil
}

func (s *receiptServer) receiptLine(ctx context.Context, dc diaryCall, receiptID int64, lineNo int) (domain.ReceiptItem, error) {
	items, err := s.d.Store.ReceiptItemsFor(ctx, receiptID, dc.c.UserID)
	if err != nil {
		return domain.ReceiptItem{}, diaryStoreErr(ctx, s.d, "receipt items", err)
	}
	if len(items) == 0 {
		return domain.ReceiptItem{}, diaryStoreErr(ctx, s.d, "receipt items", postgres.ErrReceiptNotFound)
	}
	for _, it := range items {
		if it.LineNo == lineNo {
			return it, nil
		}
	}
	return domain.ReceiptItem{}, status.Error(codes.NotFound, i18n.Tr(ctx, "В этом чеке нет такой строки.", "This receipt has no such line."))
}
