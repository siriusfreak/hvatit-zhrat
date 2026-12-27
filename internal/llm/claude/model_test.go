package claude

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"image"
	"image/png"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/anthropics/anthropic-sdk-go"
	"github.com/anthropics/anthropic-sdk-go/option"
	"google.golang.org/adk/model"
	"google.golang.org/genai"
)

var quiet = slog.New(slog.NewTextHandler(io.Discard, nil))

// fakeAPI is a fake Messages API: it answers with replies in order and
// records the request bodies.
func fakeAPI(t *testing.T, replies ...func(w http.ResponseWriter)) (string, *[]map[string]any) {
	t.Helper()
	var sent []map[string]any
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/v1/messages" || r.Header.Get("X-Api-Key") != "key" {
			t.Errorf("unexpected request %s key=%q", r.URL.Path, r.Header.Get("X-Api-Key"))
		}
		var body map[string]any
		raw, _ := io.ReadAll(r.Body)
		if err := json.Unmarshal(raw, &body); err != nil {
			t.Errorf("request body: %v", err)
		}
		sent = append(sent, body)
		if len(sent) > len(replies) {
			t.Errorf("unexpected request #%d", len(sent))
			w.WriteHeader(500)
			return
		}
		replies[len(sent)-1](w)
	}))
	t.Cleanup(srv.Close)
	return srv.URL, &sent
}

func testModel(t *testing.T, replies ...func(w http.ResponseWriter)) (*Model, *[]map[string]any) {
	url, sent := fakeAPI(t, replies...)
	return New("key", "claude-sonnet-5-5", "low", quiet, option.WithBaseURL(url), option.WithMaxRetries(0)), sent
}

func jsonReply(body string) func(w http.ResponseWriter) {
	return func(w http.ResponseWriter) {
		w.Header().Set("Content-Type", "application/json")
		_, _ = io.WriteString(w, body)
	}
}

func sseReply(events ...string) func(w http.ResponseWriter) {
	return func(w http.ResponseWriter) {
		w.Header().Set("Content-Type", "text/event-stream")
		for _, e := range events {
			var head struct{ Type string }
			_ = json.Unmarshal([]byte(e), &head)
			fmt.Fprintf(w, "event: %s\ndata: %s\n\n", head.Type, e)
		}
	}
}

func collect(t *testing.T, seq func(func(*model.LLMResponse, error) bool)) []*model.LLMResponse {
	t.Helper()
	var out []*model.LLMResponse
	for r, err := range seq {
		if err != nil {
			t.Fatal(err)
		}
		out = append(out, r)
	}
	return out
}

func TestToClaudeMessages(t *testing.T) {
	got := toClaudeMessages([]*genai.Content{
		genai.NewContentFromText("гречка 200 г", genai.RoleUser),
		{Role: genai.RoleModel, Parts: []*genai.Part{{Thought: true, ThoughtSignature: []byte("old")}, {Text: "Записать?"}}},
		genai.NewContentFromText("и курица", genai.RoleUser),
		{Role: genai.RoleModel, Parts: []*genai.Part{
			{Thought: true, ThoughtSignature: []byte("new")},
			{Thought: true, ThoughtSignature: []byte(redactedPrefix + "opaque")},
			{FunctionCall: &genai.FunctionCall{ID: "toolu_1", Name: "get_recent_meals", Args: map[string]any{"days": 3}}},
			{FunctionCall: &genai.FunctionCall{Name: "get_user_profile"}},
		}},
		// ADK puts the results of parallel calls into separate contents.
		{Role: genai.RoleUser, Parts: []*genai.Part{
			{FunctionResponse: &genai.FunctionResponse{ID: "toolu_1", Name: "get_recent_meals", Response: map[string]any{"meals": []any{}}}},
		}},
		{Role: genai.RoleUser, Parts: []*genai.Part{
			{FunctionResponse: &genai.FunctionResponse{Name: "get_user_profile", Response: map[string]any{"error": "no profile"}}},
		}},
		// A thought-only reply has no place in the history.
		{Role: genai.RoleModel, Parts: []*genai.Part{{Thought: true, ThoughtSignature: []byte("lonely")}}},
	}, quiet)
	raw, _ := json.Marshal(got)
	want := `[{"content":[{"text":"гречка 200 г","type":"text"}],"role":"user"},` +
		`{"content":[{"text":"Записать?","type":"text"}],"role":"assistant"},` + // the past turn's thinking is gone
		`{"content":[{"text":"и курица","type":"text"}],"role":"user"},` +
		`{"content":[{"signature":"new","thinking":"","type":"thinking"},{"data":"opaque","type":"redacted_thinking"},` +
		`{"id":"toolu_1","input":{"days":3},"name":"get_recent_meals","type":"tool_use"},` +
		`{"id":"toolu_adk_1","input":{},"name":"get_user_profile","type":"tool_use"}],"role":"assistant"},` +
		`{"content":[{"tool_use_id":"toolu_1","is_error":false,"content":[{"text":"{\"meals\":[]}","type":"text"}],"type":"tool_result"},` +
		`{"tool_use_id":"toolu_adk_1","is_error":true,"content":[{"text":"{\"error\":\"no profile\"}","type":"text"}],"type":"tool_result"}],"role":"user"}]`
	if string(raw) != want {
		t.Fatalf("messages\n got %s\nwant %s", raw, want)
	}
}

func TestToClaudeMessagesNoPrefill(t *testing.T) {
	got := toClaudeMessages([]*genai.Content{
		genai.NewContentFromText("что приготовить?", genai.RoleUser),
		genai.NewContentFromText("Омлет.", genai.RoleModel),
	}, quiet)
	if n := len(got); n != 3 || got[n-1].Role != anthropic.MessageParamRoleUser {
		t.Fatalf("the history must end with a user turn: %+v", got)
	}
}

// The bot stops the agent at MAX_TOOL_CALLS right after a call is stored and
// then asks for a final answer in the same session: the dangling call gets
// an error result, placed before the nudge.
func TestToClaudeMessagesUnansweredCall(t *testing.T) {
	got := toClaudeMessages([]*genai.Content{
		genai.NewContentFromText("сосиски", genai.RoleUser),
		{Role: genai.RoleModel, Parts: []*genai.Part{
			{FunctionCall: &genai.FunctionCall{ID: "toolu_1", Name: "search_off_product", Args: map[string]any{"query": "a"}}},
			{FunctionCall: &genai.FunctionCall{ID: "toolu_2", Name: "search_off_product", Args: map[string]any{"query": "b"}}},
		}},
		{Role: genai.RoleUser, Parts: []*genai.Part{
			{FunctionResponse: &genai.FunctionResponse{ID: "toolu_1", Name: "search_off_product", Response: map[string]any{"ok": true}}},
		}},
		{Role: genai.RoleModel, Parts: []*genai.Part{
			{FunctionCall: &genai.FunctionCall{ID: "toolu_3", Name: "propose_meal_entry", Args: map[string]any{}}},
		}},
		genai.NewContentFromText("Сформулируй финальный ответ.", genai.RoleUser),
	}, quiet)
	raw, _ := json.Marshal(got)
	s := string(raw)
	for _, id := range []string{"toolu_2", "toolu_3"} {
		if !strings.Contains(s, `"tool_use_id":"`+id+`","is_error":true`) {
			t.Errorf("no error result for %s: %s", id, s)
		}
	}
	last := got[len(got)-1]
	if len(got) != 5 || last.Role != anthropic.MessageParamRoleUser ||
		last.Content[0].OfToolResult == nil || last.Content[1].OfText == nil {
		t.Fatalf("the result must come first, then the nudge: %s", s)
	}

	// The call is the very last thing: the result closes the history.
	got = toClaudeMessages([]*genai.Content{
		genai.NewContentFromText("сосиски", genai.RoleUser),
		{Role: genai.RoleModel, Parts: []*genai.Part{{FunctionCall: &genai.FunctionCall{ID: "toolu_9", Name: "ask_user"}}}},
	}, quiet)
	if len(got) != 3 || got[2].Content[0].OfToolResult == nil || got[2].Content[0].OfToolResult.ToolUseID != "toolu_9" {
		raw, _ := json.Marshal(got)
		t.Fatalf("history %s", raw)
	}
}

func pngBytes(t *testing.T) []byte {
	t.Helper()
	var buf bytes.Buffer
	if err := png.Encode(&buf, image.NewRGBA(image.Rect(0, 0, 2, 2))); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

func TestToClaudeMessagesMedia(t *testing.T) {
	jpeg := []byte("\xff\xd8\xff\xe0 not really a jpeg")
	got := toClaudeMessages([]*genai.Content{{Role: genai.RoleUser, Parts: []*genai.Part{
		{Text: "что это?"},
		{InlineData: &genai.Blob{MIMEType: "", Data: jpeg}},                                // Telegram photo
		{InlineData: &genai.Blob{MIMEType: "image/jpeg", Data: pngBytes(t)}},               // mislabelled
		{InlineData: &genai.Blob{MIMEType: "application/octet-stream", Data: pngBytes(t)}}, // document
		{InlineData: &genai.Blob{MIMEType: "application/pdf", Data: []byte("%PDF-1.4")}},   // receipt
		{InlineData: &genai.Blob{MIMEType: "image/heic", Data: []byte("....ftypheic")}},    // dropped
		{InlineData: &genai.Blob{MIMEType: "image/jpeg"}},                                  // empty, dropped
	}}}, quiet)
	if len(got) != 1 {
		t.Fatalf("messages %+v", got)
	}
	var kinds []string
	for _, b := range got[0].Content {
		switch {
		case b.OfText != nil:
			kinds = append(kinds, "text")
		case b.OfImage != nil:
			kinds = append(kinds, string(b.OfImage.Source.OfBase64.MediaType))
		case b.OfDocument != nil:
			kinds = append(kinds, "pdf")
		}
	}
	if strings.Join(kinds, ",") != "text,image/jpeg,image/png,image/png,pdf" {
		t.Fatalf("blocks %v", kinds)
	}
	if d := got[0].Content[1].OfImage.Source.OfBase64.Data; d != base64.StdEncoding.EncodeToString(jpeg) {
		t.Fatalf("image data %q", d)
	}
}

func TestGenerate(t *testing.T) {
	m, sent := testModel(t, jsonReply(`{"id":"msg_1","type":"message","role":"assistant","model":"claude-sonnet-5-5",
		"content":[{"type":"thinking","thinking":"","signature":"sig"},{"type":"text","text":"Смотрю фото."},
		{"type":"tool_use","id":"toolu_1","name":"analyze_images","input":{"prompt":"что на тарелке","image_ids":[0]}}],
		"stop_reason":"tool_use","usage":{"input_tokens":10,"cache_read_input_tokens":90,"cache_creation_input_tokens":5,"output_tokens":7}}`))
	req := &model.LLMRequest{
		Model:    "claude-sonnet-5-5",
		Contents: []*genai.Content{genai.NewContentFromText("обед", genai.RoleUser)},
		Config: &genai.GenerateContentConfig{
			SystemInstruction: &genai.Content{Parts: []*genai.Part{{Text: "Ты нутрициолог."}, {Text: "You are an agent."}}},
			Temperature:       genai.Ptr[float32](0.3),
			TopP:              genai.Ptr[float32](0.9),
			Tools: []*genai.Tool{{FunctionDeclarations: []*genai.FunctionDeclaration{
				{Name: "analyze_images", Description: "vision", ParametersJsonSchema: map[string]any{
					"type": "object",
					"properties": map[string]any{
						"image_ids": map[string]any{"type": []any{"null", "array"}, "items": map[string]any{"type": "integer"}},
						"prompt":    map[string]any{"type": "string"},
					},
					"required": []any{"prompt"}, "additionalProperties": false,
				}},
				{Name: "get_user_profile", ParametersJsonSchema: map[string]any{"type": "object", "additionalProperties": false}},
				{Name: "legacy", Parameters: &genai.Schema{Type: genai.TypeObject, Properties: map[string]*genai.Schema{"n": {Type: genai.TypeInteger}}}},
			}}},
		},
	}
	resps := collect(t, m.GenerateContent(context.Background(), req, false))

	body := (*sent)[0]
	for _, k := range []string{"temperature", "top_p", "top_k", "thinking", "tool_choice"} {
		if _, ok := body[k]; ok {
			t.Errorf("%s must not be sent: %v", k, body[k])
		}
	}
	if body["model"] != "claude-sonnet-5-5" || body["max_tokens"] != float64(defaultMaxTokens) {
		t.Errorf("model/max_tokens: %v %v", body["model"], body["max_tokens"])
	}
	if eff := body["output_config"].(map[string]any)["effort"]; eff != "low" {
		t.Errorf("effort %v", eff)
	}
	if body["cache_control"] == nil {
		t.Error("the conversation must be cached")
	}
	if sys := body["system"].([]any)[0].(map[string]any)["text"]; sys != "Ты нутрициолог.\n\nYou are an agent." {
		t.Errorf("system %q", sys)
	}
	tools := body["tools"].([]any)
	first, second, last := tools[0].(map[string]any), tools[1].(map[string]any), tools[2].(map[string]any)
	schema := first["input_schema"].(map[string]any)
	if schema["type"] != "object" || schema["additionalProperties"] != false || schema["required"].([]any)[0] != "prompt" ||
		schema["properties"].(map[string]any)["image_ids"].(map[string]any)["items"] == nil {
		t.Errorf("schema lost fields: %v", schema)
	}
	if first["description"] != "vision" || first["cache_control"] != nil || second["cache_control"] != nil || last["cache_control"] == nil {
		t.Error("description kept; cache breakpoint on the last tool only")
	}
	if s := second["input_schema"].(map[string]any); s["type"] != "object" || s["properties"] == nil {
		t.Errorf("a tool without parameters still needs an object schema: %v", s)
	}
	if p := last["input_schema"].(map[string]any)["properties"].(map[string]any)["n"].(map[string]any); p["type"] != "integer" {
		t.Errorf("genai.Schema types are lowered: %v", p)
	}

	if len(resps) != 1 {
		t.Fatalf("one response expected, got %d", len(resps))
	}
	r := resps[0]
	parts := r.Content.Parts
	if len(parts) != 3 || !parts[0].Thought || string(parts[0].ThoughtSignature) != "sig" || parts[1].Text != "Смотрю фото." ||
		parts[2].FunctionCall.ID != "toolu_1" || parts[2].FunctionCall.Args["prompt"] != "что на тарелке" {
		t.Fatalf("parts %+v", parts)
	}
	u := r.UsageMetadata
	if r.FinishReason != genai.FinishReasonStop || u.PromptTokenCount != 105 || u.CachedContentTokenCount != 90 ||
		u.CandidatesTokenCount != 7 || u.TotalTokenCount != 112 || r.ModelVersion != "claude-sonnet-5-5" {
		t.Fatalf("response %+v usage %+v", r, u)
	}
}

func TestGenerateMaxTokensAndDefaultEffort(t *testing.T) {
	url, sent := fakeAPI(t, jsonReply(`{"id":"m","type":"message","role":"assistant","model":"claude-haiku-5-5",
		"content":[{"type":"text","text":"[]"}],"stop_reason":"max_tokens","usage":{"input_tokens":1,"output_tokens":1}}`))
	m := New("key", "claude-haiku-5-5", "", quiet, option.WithBaseURL(url), option.WithMaxRetries(0))
	req := &model.LLMRequest{
		Contents: []*genai.Content{genai.NewContentFromText("чек", genai.RoleUser)},
		Config:   &genai.GenerateContentConfig{MaxOutputTokens: 2048},
	}
	r := collect(t, m.GenerateContent(context.Background(), req, false))[0]
	body := (*sent)[0]
	if body["model"] != "claude-haiku-5-5" || body["max_tokens"] != float64(2048) {
		t.Errorf("the adapter's model and the request's max tokens: %v %v", body["model"], body["max_tokens"])
	}
	if _, ok := body["output_config"]; ok {
		t.Errorf("no effort configured, none sent: %v", body["output_config"])
	}
	if r.FinishReason != genai.FinishReasonMaxTokens || r.Content.Parts[0].Text != "[]" {
		t.Fatalf("response %+v", r)
	}
}

func TestStream(t *testing.T) {
	m, sent := testModel(t, sseReply(
		`{"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude-sonnet-5-5","content":[],"stop_reason":null,"usage":{"input_tokens":10,"output_tokens":0}}}`,
		`{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}`,
		`{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig"}}`,
		`{"type":"content_block_stop","index":0}`,
		`{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}`,
		`{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Омлет "}}`,
		`{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"из трёх яиц."}}`,
		`{"type":"content_block_stop","index":1}`,
		`{"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":12}}`,
		`{"type":"message_stop"}`,
	))
	req := &model.LLMRequest{Contents: []*genai.Content{genai.NewContentFromText("ужин", genai.RoleUser)}}
	var partial []string
	var final *model.LLMResponse
	for _, r := range collect(t, m.GenerateContent(context.Background(), req, true)) {
		if r.Partial {
			partial = append(partial, r.Content.Parts[0].Text)
			continue
		}
		final = r
	}
	if (*sent)[0]["stream"] != true {
		t.Errorf("stream flag not sent: %v", (*sent)[0]["stream"])
	}
	if strings.Join(partial, "|") != "Омлет |из трёх яиц." {
		t.Fatalf("partials %q", partial)
	}
	if final == nil || len(final.Content.Parts) != 2 || final.Content.Parts[1].Text != "Омлет из трёх яиц." ||
		string(final.Content.Parts[0].ThoughtSignature) != "sig" || final.UsageMetadata.CandidatesTokenCount != 12 ||
		final.FinishReason != genai.FinishReasonStop {
		t.Fatalf("final %+v", final)
	}
}

// A thinking signature failed the check (something before it changed): the
// request is repeated once without thinking.
func TestRetriesWithoutThinking(t *testing.T) {
	m, sent := testModel(t,
		func(w http.ResponseWriter) {
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(400)
			_, _ = io.WriteString(w, `{"type":"error","error":{"type":"invalid_request_error","message":"messages.1.content.0: Invalid `+"`signature`"+` in `+"`thinking`"+` block."}}`)
		},
		jsonReply(`{"id":"msg_2","type":"message","role":"assistant","model":"claude-sonnet-5-5","content":[{"type":"text","text":"Записал."}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}`),
	)
	req := &model.LLMRequest{Contents: []*genai.Content{
		genai.NewContentFromText("кофе с молоком", genai.RoleUser),
		{Role: genai.RoleModel, Parts: []*genai.Part{{Thought: true, ThoughtSignature: []byte("sig")}, {FunctionCall: &genai.FunctionCall{ID: "toolu_1", Name: "log_water"}}}},
		{Role: genai.RoleUser, Parts: []*genai.Part{{FunctionResponse: &genai.FunctionResponse{ID: "toolu_1", Name: "log_water", Response: map[string]any{}}}}},
	}}
	for _, r := range collect(t, m.GenerateContent(context.Background(), req, false)) {
		if r.Content.Parts[0].Text != "Записал." {
			t.Fatalf("response %+v", r.Content)
		}
	}
	if len(*sent) != 2 {
		t.Fatalf("one retry expected, got %d requests", len(*sent))
	}
	first, _ := json.Marshal((*sent)[0]["messages"])
	retry, _ := json.Marshal((*sent)[1]["messages"])
	if !strings.Contains(string(first), `"signature":"sig"`) {
		t.Fatalf("the current turn's thinking is replayed: %s", first)
	}
	if strings.Contains(string(retry), "thinking") || !strings.Contains(string(retry), "tool_use") {
		t.Fatalf("the retry keeps tool calls and drops thinking: %s", retry)
	}
}

// Any other 400 is not retried.
func TestBadRequestNotRetried(t *testing.T) {
	m, sent := testModel(t, func(w http.ResponseWriter) {
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(400)
		_, _ = io.WriteString(w, `{"type":"error","error":{"type":"invalid_request_error","message":"messages: roles must alternate"}}`)
	})
	req := &model.LLMRequest{Contents: []*genai.Content{genai.NewContentFromText("x", genai.RoleUser)}}
	var gotErr error
	for _, err := range m.GenerateContent(context.Background(), req, false) {
		gotErr = err
	}
	if gotErr == nil || !strings.Contains(gotErr.Error(), "roles must alternate") || len(*sent) != 1 {
		t.Fatalf("err %v after %d requests", gotErr, len(*sent))
	}
}

func decodeMessage(t *testing.T, body string) *anthropic.Message {
	t.Helper()
	var msg anthropic.Message
	if err := json.Unmarshal([]byte(body), &msg); err != nil {
		t.Fatal(err)
	}
	return &msg
}

func TestFromClaudeThoughtOnly(t *testing.T) {
	m := New("key", "claude-sonnet-5-5", "low", quiet)
	r, err := m.fromClaude(decodeMessage(t, `{"id":"m","type":"message","role":"assistant","model":"claude-sonnet-5-5",
		"content":[{"type":"thinking","thinking":"","signature":"s"},{"type":"redacted_thinking","data":"r"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}`))
	if err != nil {
		t.Fatal(err)
	}
	if len(r.Content.Parts) != 0 {
		t.Fatalf("a thought-only answer must come back empty: %+v", r.Content.Parts)
	}
}

func TestFromClaudeRedactedThinking(t *testing.T) {
	m := New("key", "claude-sonnet-5-5", "low", quiet)
	r, _ := m.fromClaude(decodeMessage(t, `{"id":"m","type":"message","role":"assistant","model":"claude-sonnet-5-5",
		"content":[{"type":"redacted_thinking","data":"opaque"},{"type":"text","text":"Готово."}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}`))
	back := assistantBlocks(r.Content.Parts, true, &callIDs{})
	if len(back) != 2 || back[0].OfRedactedThinking == nil || back[0].OfRedactedThinking.Data != "opaque" {
		t.Fatalf("redacted thinking must round-trip: %+v", back)
	}
}

func TestFromClaudeRefusal(t *testing.T) {
	m := New("key", "claude-sonnet-5-5", "low", quiet)
	r, _ := m.fromClaude(decodeMessage(t, `{"id":"m","type":"message","role":"assistant","model":"claude-sonnet-5-5","content":[],
		"stop_reason":"refusal","stop_details":{"type":"refusal","category":"bio","explanation":"nope"},"usage":{"input_tokens":1,"output_tokens":0}}`))
	if r.FinishReason != genai.FinishReasonSafety || r.ErrorCode != "refusal" || r.ErrorMessage != "bio nope" || len(r.Content.Parts) != 0 {
		t.Fatalf("refusal %+v", r)
	}
}
