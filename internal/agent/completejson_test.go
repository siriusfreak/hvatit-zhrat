package agent

import (
	"context"
	"iter"
	"log/slog"
	"strings"
	"testing"

	adkmodel "google.golang.org/adk/model"
	"google.golang.org/genai"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// scriptedLLM answers with the given texts in order, and records prompts.
type scriptedLLM struct {
	answers []string
	prompts []string
}

func (s *scriptedLLM) Name() string { return "scripted" }

func (s *scriptedLLM) GenerateContent(_ context.Context, req *adkmodel.LLMRequest, _ bool) iter.Seq2[*adkmodel.LLMResponse, error] {
	var prompt string
	if len(req.Contents) > 0 && len(req.Contents[0].Parts) > 0 {
		prompt = req.Contents[0].Parts[0].Text
	}
	s.prompts = append(s.prompts, prompt)
	answer := ""
	if len(s.answers) > 0 {
		answer, s.answers = s.answers[0], s.answers[1:]
	}
	return func(yield func(*adkmodel.LLMResponse, error) bool) {
		yield(&adkmodel.LLMResponse{Content: genai.NewContentFromText(answer, genai.RoleModel)}, nil)
	}
}

// The fast model now and then answers in prose. One blunter retry is cheap;
// losing a whole chunk of a receipt's decode is not — that happened on the
// production re-run.
func TestCompleteJSONRetriesProse(t *testing.T) {
	llm := &scriptedLLM{answers: []string{
		"Конечно! Вот расшифровка позиций чека, надеюсь, это поможет.",
		`[{"kcal": 343}]`,
	}}
	n := &Nutritionist{llm: llm, logger: slog.Default()}

	var out []nutrGuess
	if err := n.completeJSON(context.Background(), "instr", "позиции", &out); err != nil {
		t.Fatalf("completeJSON: %v", err)
	}
	if len(out) != 1 || out[0].Kcal != 343 {
		t.Fatalf("decoded %+v", out)
	}
	if len(llm.prompts) != 2 || !strings.Contains(llm.prompts[1], "ТОЛЬКО JSON-массивом") {
		t.Errorf("the retry should restate the format: prompts=%q", llm.prompts)
	}
}

func TestCompleteJSONGivesUpAfterTwo(t *testing.T) {
	llm := &scriptedLLM{answers: []string{"проза", "снова проза", "[]"}}
	n := &Nutritionist{llm: llm, logger: slog.Default()}
	var out []nutrGuess
	if err := n.completeJSON(context.Background(), "instr", "x", &out); err == nil {
		t.Fatal("two prose answers in a row must be an error, not an empty success")
	}
	if len(llm.prompts) != 2 {
		t.Errorf("exactly one retry expected, got %d calls", len(llm.prompts))
	}
}

// The fast model, when set, does the bulk work — the reasoning model was
// 8x slower on the same decode.
func TestCompleteUsesTheFastModel(t *testing.T) {
	slow := &scriptedLLM{answers: []string{"[]"}}
	fast := &scriptedLLM{answers: []string{"[]"}}
	n := &Nutritionist{llm: slow, logger: slog.Default()}
	n.SetFastModel(fast)
	if _, err := n.complete(context.Background(), "i", "u"); err != nil {
		t.Fatal(err)
	}
	if len(fast.prompts) != 1 || len(slow.prompts) != 0 {
		t.Errorf("fast=%d slow=%d calls; the fast model should have taken it", len(fast.prompts), len(slow.prompts))
	}
}

func TestValidNameRU(t *testing.T) {
	for _, ok := range []string{"Говяжий фарш", "Молочный мусс Milbona", "Сыр Bergader Bergbauern", "Йогурт K-Classic 4-Korn"} {
		if !validNameRU(ok) {
			t.Errorf("validNameRU(%q) = false, want true", ok)
		}
	}
	for _, bad := range []string{
		"碎牛肉", "高蛋白开心果慕斯", "小麦面粉405型", // what production actually got
		"Rinderhackfleisch", // no Cyrillic at all
		"Фарш 牛肉",           // mixed
		"",
	} {
		if validNameRU(bad) {
			t.Errorf("validNameRU(%q) = true, want false", bad)
		}
	}
}

// When the model drifts into Chinese, the chunk is asked again; whatever is
// still not Russian after that is dropped so the stored name survives.
func TestDecodeRetriesNamesThatAreNotRussian(t *testing.T) {
	llm := &scriptedLLM{answers: []string{
		`[{"name_ru":"碎牛肉","category":"мясо","kcal":188},{"name_ru":"酸黄瓜","category":"овощи","kcal":16}]`,
		`[{"name_ru":"Говяжий фарш","category":"мясо","kcal":188},{"name_ru":"Корнишоны","category":"овощи","kcal":16}]`,
	}}
	n := &Nutritionist{llm: llm, logger: slog.Default()}
	items := []domain.ReceiptItem{{RawName: "Rinderhackfleisch"}, {RawName: "Cornichons"}}
	got, err := n.decodeChunk(context.Background(), "Lidl", items, []int{0, 1})
	if err != nil {
		t.Fatalf("decodeChunk: %v", err)
	}
	if got[0].NameRU != "Говяжий фарш" || got[1].NameRU != "Корнишоны" {
		t.Errorf("names after retry: %q, %q", got[0].NameRU, got[1].NameRU)
	}
	if len(llm.prompts) != 2 || !strings.Contains(llm.prompts[1], "кириллицей") {
		t.Errorf("the retry should demand Cyrillic; prompts=%d", len(llm.prompts))
	}

	// Still Chinese after the retry: the name is dropped, not stored.
	stubborn := &scriptedLLM{answers: []string{
		`[{"name_ru":"碎牛肉","category":"мясо","kcal":188}]`,
		`[{"name_ru":"碎牛肉","category":"мясо","kcal":188}]`,
	}}
	n = &Nutritionist{llm: stubborn, logger: slog.Default()}
	got, err = n.decodeChunk(context.Background(), "Lidl", items[:1], []int{0})
	if err != nil {
		t.Fatalf("decodeChunk: %v", err)
	}
	if got[0].NameRU != "" {
		t.Errorf("a name still in Chinese must be dropped, got %q", got[0].NameRU)
	}
	if got[0].Kcal != 188 || got[0].Category != "мясо" {
		t.Errorf("the rest of the decode should survive: %+v", got[0])
	}
}
