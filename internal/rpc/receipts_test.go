package rpc

import (
	"context"
	"errors"
	"iter"
	"log/slog"
	"os"
	"strings"
	"sync"
	"testing"
	"time"

	adkmodel "google.golang.org/adk/model"
	"google.golang.org/genai"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"

	hzv1 "github.com/siriusfreak/hvatit-zhrat/gen/go/hvatit/v1"
	"github.com/siriusfreak/hvatit-zhrat/internal/agent"
	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// fakeReceiptAI stands in for the agent: Process saves a fixed receipt through the store, as
// save_receipt would, unless save is off; with hang it then waits for the request to end, as a turn
// cut by the client's deadline does. EnrichReceipt leaves a model's estimate on every food line, as the
// real one does at least, unless enrichFailure is set; with gate it waits for the gate first.
type fakeReceiptAI struct {
	store    *postgres.Store
	save     bool
	enriched chan int64

	mu            sync.Mutex
	hang          bool
	gate          chan struct{}
	inputs        []agent.ProcessInput
	ended         []string
	fix           agent.ReceiptFixResult
	fixIDs        [][]int64
	failure       error
	enrichFailure error
}

func newFakeReceiptAI(save bool) *fakeReceiptAI {
	return &fakeReceiptAI{save: save, enriched: make(chan int64, 16)}
}

func (f *fakeReceiptAI) Process(ctx context.Context, in agent.ProcessInput) (agent.ProcessResult, error) {
	f.mu.Lock()
	f.inputs = append(f.inputs, in)
	failure, save, hang := f.failure, f.save, f.hang
	f.mu.Unlock()
	res := agent.ProcessResult{SessionID: "sess-1"}
	if failure != nil {
		return res, failure
	}
	if !save {
		return res, nil
	}
	r := domain.Receipt{TGUserID: in.UserID, PurchasedAt: in.Now.Add(-time.Hour), Store: "Пятёрочка", Total: 512.4, Currency: "₽",
		Source: domain.ReceiptSourcePDF, RawText: in.ReceiptText, Items: []domain.ReceiptItem{
			{RawName: "ХЛЕБ ЦЕЛЬНОЗЕРН.400Г", Name: "Хлеб цельнозерновой", Category: "хлеб", Quantity: 1, Unit: "шт", Price: 64.99},
			{RawName: "ПАКЕТ МАЙКА", Name: "Пакет", NotFood: true, Price: 9.99},
		}}
	id, dup, err := f.store.InsertReceipt(ctx, r)
	if err != nil {
		return res, err
	}
	if hang {
		<-ctx.Done()
		return res, ctx.Err()
	}
	if !dup {
		r.ID = id
		res.Receipt = &r
	}
	return res, nil
}

func (f *fakeReceiptAI) EndSession(_ context.Context, _ int64, sessionID string) error {
	f.mu.Lock()
	f.ended = append(f.ended, sessionID)
	f.mu.Unlock()
	return nil
}

func (f *fakeReceiptAI) EnrichReceipt(ctx context.Context, receiptID, userID int64) (agent.EnrichResult, error) {
	f.enriched <- receiptID
	f.mu.Lock()
	failure, gate := f.enrichFailure, f.gate
	f.mu.Unlock()
	if gate != nil {
		<-gate
	}
	if failure != nil {
		return agent.EnrichResult{}, failure
	}
	return fakeEnrich(ctx, f.store, receiptID, userID)
}

// fakeEnrich writes a model's estimate on every food line without figures.
func fakeEnrich(ctx context.Context, store *postgres.Store, receiptID, userID int64) (agent.EnrichResult, error) {
	items, err := store.ReceiptItemsFor(ctx, receiptID, userID)
	if err != nil {
		return agent.EnrichResult{}, err
	}
	var res agent.EnrichResult
	for _, it := range items {
		if it.NotFood || it.EnrichSource != "" {
			continue
		}
		it.Kcal100g, it.Protein100g, it.Fat100g, it.Carbs100g, it.EnrichSource = 250, 8, 3, 45, "model"
		if err := store.SaveItemNutrition(ctx, receiptID, it.LineNo, it); err != nil {
			return res, err
		}
		res.Edible++
		res.FromModel++
	}
	return res, nil
}

func (f *fakeReceiptAI) FixReceipts(_ context.Context, ids []int64, _ int64, _ string) (agent.ReceiptFixResult, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.fixIDs = append(f.fixIDs, ids)
	return f.fix, nil
}

func TestAddReceipt(t *testing.T) {
	ai := newFakeReceiptAI(true)
	e := startDiaryEnv(t, diaryEnvOptions{receiptAI: ai})
	ai.store = e.store

	text := "Пятёрочка, 20.12\nХлеб цельнозерновой 64,99\nПакет 9,99\nИтого 512,40"
	resp, err := e.receipts.AddReceipt(e.ctx, &hzv1.AddReceiptRequest{Input: &hzv1.AddReceiptRequest_Text{Text: text}})
	if err != nil {
		t.Fatal(err)
	}
	r := resp.GetReceipt()
	if resp.GetDuplicate() || r.GetStore() != "Пятёрочка" || r.GetSource() != hzv1.ReceiptSource_RECEIPT_SOURCE_TEXT ||
		len(r.GetItems()) != 2 || r.GetEdibleCount() != 1 || r.GetTotal() != 512.4 {
		t.Errorf("receipt %+v", resp)
	}
	select {
	case id := <-ai.enriched:
		if id != r.GetId() {
			t.Errorf("enriched %d, want %d", id, r.GetId())
		}
	case <-time.After(5 * time.Second):
		t.Fatal("the receipt was not enriched")
	}
	ai.mu.Lock()
	in, ended := ai.inputs[0], append([]string(nil), ai.ended...)
	ai.mu.Unlock()
	if in.ReceiptText != text || in.Channel != agent.ChannelApp || !in.DraftOnly || in.UserID != e.uid() || !in.Now.Equal(e.now) ||
		len(ended) != 1 || ended[0] != "sess-1" {
		t.Errorf("agent input %+v, sessions ended %v", in, ended)
	}

	// The same receipt again: the stored one, marked a duplicate, not enriched twice.
	again, err := e.receipts.AddReceipt(e.ctx, &hzv1.AddReceiptRequest{Input: &hzv1.AddReceiptRequest_Text{Text: text}})
	if err != nil || !again.GetDuplicate() || again.GetReceipt().GetId() != r.GetId() {
		t.Fatalf("duplicate %+v %v", again, err)
	}
	e.receiptSrv.bg.Wait()
	if len(ai.enriched) != 0 {
		t.Error("a duplicate must not be enriched again")
	}

	// A PDF: its text layer goes to the agent, the source stays PDF; a scan without one is refused.
	pdf, err := os.ReadFile("../pdftext/testdata/receipt_text.pdf")
	if err != nil {
		t.Fatal(err)
	}
	ai.mu.Lock()
	ai.save = false
	ai.mu.Unlock()
	_, err = e.receipts.AddReceipt(e.ctx, &hzv1.AddReceiptRequest{Input: &hzv1.AddReceiptRequest_Pdf{Pdf: pdf}})
	wantDiaryCode(t, err, codes.InvalidArgument) // nothing saved: «не нашёл покупок»
	ai.mu.Lock()
	last := ai.inputs[len(ai.inputs)-1]
	ai.mu.Unlock()
	if strings.TrimSpace(last.ReceiptText) == "" {
		t.Error("the PDF's text layer did not reach the agent")
	}
	scan, err := os.ReadFile("../pdftext/testdata/receipt_scan.pdf")
	if err != nil {
		t.Fatal(err)
	}
	_, err = e.receipts.AddReceipt(e.ctx, &hzv1.AddReceiptRequest{Input: &hzv1.AddReceiptRequest_Pdf{Pdf: scan}})
	wantDiaryCode(t, err, codes.InvalidArgument)
	for _, bad := range []*hzv1.AddReceiptRequest{
		{}, {Input: &hzv1.AddReceiptRequest_Text{Text: "  "}}, {Input: &hzv1.AddReceiptRequest_Pdf{Pdf: nil}},
	} {
		_, err := e.receipts.AddReceipt(e.ctx, bad)
		wantDiaryCode(t, err, codes.InvalidArgument)
	}

	// The AI failing is UNAVAILABLE; the AI without consent is never called.
	ai.mu.Lock()
	ai.failure = errors.New("model overloaded")
	ai.mu.Unlock()
	_, err = e.receipts.AddReceipt(e.ctx, &hzv1.AddReceiptRequest{Input: &hzv1.AddReceiptRequest_Text{Text: text}})
	wantDiaryCode(t, err, codes.Unavailable)
	e.setCaller(func(c *Caller) { c.Consent = false })
	var md metadata.MD
	_, err = e.receipts.AddReceipt(e.ctx, &hzv1.AddReceiptRequest{Input: &hzv1.AddReceiptRequest_Text{Text: text}}, grpc.Trailer(&md))
	wantDiaryCode(t, err, codes.FailedPrecondition)
	if diaryReason(md) != "CONSENT_REQUIRED" {
		t.Errorf("reason %q", diaryReason(md))
	}
}

// A client that gives up after save_receipt (its deadline, a dropped connection) still has its receipt
// finished: the source of a typed one and the enrichment do not depend on the request, and the retry —
// a duplicate — answers with that receipt and does not enrich it again.
func TestAddReceiptInterrupted(t *testing.T) {
	ai := newFakeReceiptAI(true)
	ai.hang = true
	e := startDiaryEnv(t, diaryEnvOptions{receiptAI: ai})
	ai.store = e.store
	text := "Пятёрочка, 20.12\nХлеб цельнозерновой 64,99\nПакет 9,99\nИтого 512,40"

	cctx, cancel := context.WithTimeout(e.ctx, 300*time.Millisecond)
	defer cancel()
	_, err := e.receipts.AddReceipt(cctx, &hzv1.AddReceiptRequest{Input: &hzv1.AddReceiptRequest_Text{Text: text}})
	wantDiaryCode(t, err, codes.DeadlineExceeded)
	var id int64
	select {
	case id = <-ai.enriched:
	case <-time.After(5 * time.Second):
		t.Fatal("the receipt of an interrupted request was never enriched")
	}
	e.receiptSrv.bg.Wait()
	r, err := e.store.GetReceipt(e.ctx, id, e.uid())
	if err != nil || r.Source != domain.ReceiptSourceText || r.Items[0].EnrichSource != "model" {
		t.Fatalf("stored %+v %v", r, err)
	}

	ai.mu.Lock()
	ai.hang = false
	ai.mu.Unlock()
	again, err := e.receipts.AddReceipt(e.ctx, &hzv1.AddReceiptRequest{Input: &hzv1.AddReceiptRequest_Text{Text: text}})
	if err != nil || !again.GetDuplicate() || again.GetReceipt().GetId() != id ||
		again.GetReceipt().GetSource() != hzv1.ReceiptSource_RECEIPT_SOURCE_TEXT || again.GetReceipt().GetEnrichedCount() != 1 {
		t.Fatalf("retry %+v %v", again, err)
	}
	e.receiptSrv.bg.Wait()
	if len(ai.enriched) != 0 {
		t.Error("the retry enriched the receipt again")
	}
}

// A re-send of a receipt whose enrichment failed enriches it — once, however many re-sends arrive while
// it runs — and a re-send of an enriched one does not.
func TestAddReceiptEnrichesAnUnfinishedOne(t *testing.T) {
	ai := newFakeReceiptAI(true)
	ai.enrichFailure = errors.New("Open Food Facts is down")
	e := startDiaryEnv(t, diaryEnvOptions{receiptAI: ai})
	ai.store = e.store
	text := "Пятёрочка, 20.12\nХлеб цельнозерновой 64,99\nПакет 9,99\nИтого 512,40"
	add := func() *hzv1.AddReceiptResponse {
		t.Helper()
		resp, err := e.receipts.AddReceipt(e.ctx, &hzv1.AddReceiptRequest{Input: &hzv1.AddReceiptRequest_Text{Text: text}})
		if err != nil {
			t.Fatal(err)
		}
		return resp
	}
	first := add()
	<-ai.enriched
	e.receiptSrv.bg.Wait()
	if first.GetDuplicate() || first.GetReceipt().GetEnrichedCount() != 0 {
		t.Fatalf("first %+v", first)
	}

	gate := make(chan struct{})
	ai.mu.Lock()
	ai.enrichFailure, ai.gate = nil, gate
	ai.mu.Unlock()
	if again := add(); !again.GetDuplicate() {
		t.Fatalf("re-send %+v", again)
	}
	<-ai.enriched
	if again := add(); !again.GetDuplicate() { // while the enrichment runs
		t.Fatalf("re-send %+v", again)
	}
	close(gate)
	e.receiptSrv.bg.Wait()
	if len(ai.enriched) != 0 {
		t.Errorf("enriched %d more times while it ran", len(ai.enriched))
	}
	r, err := e.receipts.GetReceipt(e.ctx, &hzv1.GetReceiptRequest{ReceiptId: first.GetReceipt().GetId()})
	if err != nil || r.GetReceipt().GetEnrichedCount() != 1 {
		t.Fatalf("after the re-send %+v %v", r, err)
	}
	add()
	e.receiptSrv.bg.Wait()
	if len(ai.enriched) != 0 {
		t.Error("an enriched receipt was enriched again")
	}
}

func TestAddReceiptWithoutAgent(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	_, err := e.receipts.AddReceipt(e.ctx, &hzv1.AddReceiptRequest{Input: &hzv1.AddReceiptRequest_Text{Text: "хлеб 50"}})
	wantDiaryCode(t, err, codes.Unavailable)
	_, err = e.receipts.FixReceiptsByText(e.ctx, &hzv1.FixReceiptsByTextRequest{ReceiptIds: []int64{1}, Text: "это индейка"})
	wantDiaryCode(t, err, codes.Unavailable)
}

func (e *diaryEnv) receipt(userID int64, at time.Time, total float64) int64 {
	e.t.Helper()
	id, _, err := e.store.InsertReceipt(e.ctx, domain.Receipt{TGUserID: userID, PurchasedAt: at, Store: "REWE", Total: total, Currency: "EUR",
		Source: domain.ReceiptSourcePhoto, Items: []domain.ReceiptItem{
			{RawName: "HERINGSFILET", Name: "Сельдь", Category: "рыба", Price: 2.49},
			{RawName: "TRAGETASCHE", Name: "Пакет", NotFood: true, Price: 0.25},
		}})
	if err != nil {
		e.t.Fatal(err)
	}
	return id
}

func TestReceiptsReadAndEdit(t *testing.T) {
	ai := newFakeReceiptAI(false)
	e := startDiaryEnv(t, diaryEnvOptions{receiptAI: ai})
	ai.store = e.store
	uid := e.uid()
	other := e.newUser("Europe/Berlin")
	recent := e.receipt(uid, e.now.Add(-2*time.Hour), 12.5)
	old := e.receipt(uid, e.now.AddDate(0, 0, -40), 30)
	foreign := e.receipt(other, e.now, 7)

	list, err := e.receipts.ListReceipts(e.ctx, &hzv1.ListReceiptsRequest{})
	if err != nil || len(list.GetReceipts()) != 1 || list.GetReceipts()[0].GetId() != recent || len(list.GetReceipts()[0].GetItems()) != 2 {
		t.Fatalf("default list %+v %v", list, err)
	}
	if two, _ := e.receipts.ListReceipts(e.ctx, &hzv1.ListReceiptsRequest{Days: 60}); len(two.GetReceipts()) != 2 || two.GetReceipts()[1].GetId() != old {
		t.Errorf("60 days %+v", two)
	}
	if one, _ := e.receipts.ListReceipts(e.ctx, &hzv1.ListReceiptsRequest{Days: 60, Limit: 1}); len(one.GetReceipts()) != 1 {
		t.Errorf("limit %+v", one)
	}
	_, err = e.receipts.ListReceipts(e.ctx, &hzv1.ListReceiptsRequest{Days: 366})
	wantDiaryCode(t, err, codes.InvalidArgument)
	_, err = e.receipts.GetReceipt(e.ctx, &hzv1.GetReceiptRequest{ReceiptId: foreign})
	wantDiaryCode(t, err, codes.NotFound)

	// The structured fix holds to the text fix's rules.
	edit, err := e.receipts.EditReceiptItem(e.ctx, &hzv1.EditReceiptItemRequest{ReceiptId: recent, LineNo: 1, Name: "Индейка копчёная",
		Per_100GSet: true, Per_100G: &hzv1.Macros{Kcal: 120.4, ProteinG: 22, FatG: 3.4}})
	if err != nil {
		t.Fatal(err)
	}
	if it := edit.GetItem(); it.GetName() != "Индейка копчёная" || it.GetPer_100G().GetKcal() != 120 || it.GetEnrichSource() != "user" || it.GetRawName() != "HERINGSFILET" {
		t.Errorf("edited %+v", it)
	}
	if it, _ := e.receipts.GetReceipt(e.ctx, &hzv1.GetReceiptRequest{ReceiptId: recent}); it.GetReceipt().GetEnrichedCount() != 1 {
		t.Errorf("enriched count %+v", it.GetReceipt())
	}
	for _, bad := range []*hzv1.EditReceiptItemRequest{
		{ReceiptId: recent, LineNo: 1, Per_100GSet: true, Per_100G: &hzv1.Macros{Kcal: 950}},
		{ReceiptId: recent, LineNo: 1, Name: "Smoked turkey"},
		{ReceiptId: old, LineNo: 1, Name: "Сельдь атлантическая"}, // no figures to keep
		{ReceiptId: recent, LineNo: 0},
	} {
		_, err := e.receipts.EditReceiptItem(e.ctx, bad)
		wantDiaryCode(t, err, codes.InvalidArgument)
	}
	_, err = e.receipts.EditReceiptItem(e.ctx, &hzv1.EditReceiptItemRequest{ReceiptId: recent, LineNo: 9, NotFood: true})
	wantDiaryCode(t, err, codes.NotFound)
	_, err = e.receipts.EditReceiptItem(e.ctx, &hzv1.EditReceiptItemRequest{ReceiptId: foreign, LineNo: 1, NotFood: true})
	wantDiaryCode(t, err, codes.NotFound)

	// The text fix goes through the agent; its result is mapped line by line.
	before, _ := e.store.ReceiptItemsFor(e.ctx, old, uid)
	after := before[0]
	after.Name, after.Kcal100g, after.EnrichSource = "Индейка", 120, "user"
	ai.mu.Lock()
	ai.fix = agent.ReceiptFixResult{Changes: []agent.ReceiptFixChange{{Before: before[0], After: after}}}
	ai.mu.Unlock()
	fix, err := e.receipts.FixReceiptsByText(e.ctx, &hzv1.FixReceiptsByTextRequest{ReceiptIds: []int64{old, recent}, Text: "сельди — это индейка, 120 ккал"})
	if err != nil {
		t.Fatal(err)
	}
	if len(fix.GetFixes()) != 1 || fix.GetFixes()[0].GetReceiptId() != old || fix.GetFixes()[0].GetLineNo() != 1 ||
		fix.GetFixes()[0].GetAfter().GetName() != "Индейка" || !strings.Contains(fix.GetMessage(), "Поправил") {
		t.Errorf("fix %+v", fix)
	}
	ai.mu.Lock()
	ai.fix = agent.ReceiptFixResult{NotAFix: true}
	ai.mu.Unlock()
	if nf, err := e.receipts.FixReceiptsByText(e.ctx, &hzv1.FixReceiptsByTextRequest{ReceiptIds: []int64{old}, Text: "съел два куска"}); err != nil || !nf.GetNotAFix() {
		t.Errorf("not a fix %+v %v", nf, err)
	}
	_, err = e.receipts.FixReceiptsByText(e.ctx, &hzv1.FixReceiptsByTextRequest{ReceiptIds: []int64{old, foreign}, Text: "это индейка"})
	wantDiaryCode(t, err, codes.NotFound)
	_, err = e.receipts.FixReceiptsByText(e.ctx, &hzv1.FixReceiptsByTextRequest{ReceiptIds: []int64{old}})
	wantDiaryCode(t, err, codes.InvalidArgument)

	del, err := e.receipts.DeleteReceipt(e.ctx, &hzv1.DeleteReceiptRequest{ReceiptId: recent})
	if err != nil || del.GetStore() != "REWE" || del.GetItems() != 2 {
		t.Errorf("delete %+v %v", del, err)
	}
	_, err = e.receipts.DeleteReceipt(e.ctx, &hzv1.DeleteReceiptRequest{ReceiptId: recent})
	wantDiaryCode(t, err, codes.NotFound)
}

// receiptScriptLLM is a reasoning model answering with prepared responses in order.
type receiptScriptLLM struct {
	mu        sync.Mutex
	responses []*genai.Content
}

func (s *receiptScriptLLM) Name() string { return "scripted" }

func (s *receiptScriptLLM) GenerateContent(context.Context, *adkmodel.LLMRequest, bool) iter.Seq2[*adkmodel.LLMResponse, error] {
	s.mu.Lock()
	c := genai.NewContentFromText("", genai.RoleModel)
	if len(s.responses) > 0 {
		c, s.responses = s.responses[0], s.responses[1:]
	}
	s.mu.Unlock()
	return func(yield func(*adkmodel.LLMResponse, error) bool) {
		yield(&adkmodel.LLMResponse{Content: c, TurnComplete: true}, nil)
	}
}

// realAgentNoEnrich is the real agent with the background enrichment replaced (it would call the
// model again).
type realAgentNoEnrich struct {
	*agent.Nutritionist
	store    *postgres.Store
	enriched chan int64
}

func (r realAgentNoEnrich) EnrichReceipt(ctx context.Context, receiptID, userID int64) (agent.EnrichResult, error) {
	r.enriched <- receiptID
	return fakeEnrich(ctx, r.store, receiptID, userID)
}

// The receipt goes through the real agent and its save_receipt tool (ADK, a scripted model): the store
// sees the insert through the tool's context, so a re-send is told apart from a new receipt.
func TestAddReceiptThroughTheAgent(t *testing.T) {
	e := startDiaryEnv(t, diaryEnvOptions{})
	saveCall := func() *genai.Content {
		return &genai.Content{Role: genai.RoleModel, Parts: []*genai.Part{{FunctionCall: &genai.FunctionCall{
			ID: "call-1", Name: "save_receipt", Args: map[string]any{
				"store": "REWE Markt, Erika Mustermann oHG, Musterstadt", "purchased_at": e.now.Add(-30 * time.Minute).Format(time.RFC3339),
				"total": 12.47, "currency": "EUR",
				"items": []any{
					map[string]any{"raw_name": "VOLLKORNTOAST", "name": "Тост цельнозерновой", "category": "хлеб", "quantity": 1, "unit": "шт", "price": 1.49},
					map[string]any{"raw_name": "TRAGETASCHE", "name": "Пакет", "not_food": true, "price": 0.25},
				},
			}}}}}
	}
	llm := &receiptScriptLLM{responses: []*genai.Content{
		saveCall(), genai.NewContentFromText("Чек записан.", genai.RoleModel),
		saveCall(), genai.NewContentFromText("Этот чек уже был.", genai.RoleModel),
	}}
	real := realAgentNoEnrich{
		Nutritionist: agent.New(llm, nil, nil, e.store, nil, nil, 8, slog.New(slog.NewTextHandler(os.Stderr, &slog.HandlerOptions{Level: slog.LevelWarn}))),
		store:        e.store,
		enriched:     make(chan int64, 4),
	}
	e.receiptSrv.ai = real

	text := "REWE\nVOLLKORNTOAST 1,49\nTRAGETASCHE 0,25\nSUMME 12,47"
	first, err := e.receipts.AddReceipt(e.ctx, &hzv1.AddReceiptRequest{Input: &hzv1.AddReceiptRequest_Text{Text: text}})
	if err != nil {
		t.Fatal(err)
	}
	r := first.GetReceipt()
	if first.GetDuplicate() || r.GetStore() != "REWE Markt" || r.GetTotal() != 12.47 || len(r.GetItems()) != 2 ||
		r.GetSource() != hzv1.ReceiptSource_RECEIPT_SOURCE_TEXT || r.GetItems()[1].GetNotFood() != true {
		t.Errorf("first %+v", first)
	}
	second, err := e.receipts.AddReceipt(e.ctx, &hzv1.AddReceiptRequest{Input: &hzv1.AddReceiptRequest_Text{Text: text}})
	if err != nil || !second.GetDuplicate() || second.GetReceipt().GetId() != r.GetId() {
		t.Fatalf("second %+v %v", second, err)
	}
	e.receiptSrv.bg.Wait()
	if len(real.enriched) != 1 {
		t.Errorf("enriched %d times, want once", len(real.enriched))
	}
}
