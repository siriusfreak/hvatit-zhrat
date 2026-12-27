// Package claude talks to the Claude Messages API through the official Go
// SDK: Model is the ADK model.LLM adapter for the reasoning agent and the
// fast model, Vision is the one-shot image describer behind analyze_images.
//
// It replaces the Token Factory pair (nebiusvision + visionclient) whenever
// ANTHROPIC_API_KEY is set; the old pair stays as the fallback.
//
// Thinking. Claude 5.5 models think adaptively and return signed thinking
// blocks next to their tool calls. Those have to go back unchanged while the
// turn is in progress — but only as long as nothing sent before them changed.
// The user message of every turn carries the current minute, so a past
// turn's blocks would not survive the signature check: they are replayed
// only within the current turn (after the last user text) and stripped from
// earlier ones, which the API allows. If the check still fails (a 400 that
// mentions the signature), the request is retried once with all thinking
// stripped — the model just plans again.
//
// In genai a thinking block lives as Part{Thought: true}: the text (usually
// empty — the default display is "omitted") in Text, the signature in
// ThoughtSignature. redacted_thinking keeps its data in the same field behind
// redactedPrefix.
//
// What is never sent: temperature/top_p/top_k (Claude 5.5 answers 400),
// forced tool_choice (400 on Sonnet 5.5; the default auto is used), a
// `thinking` setting (disabled is a 400 on Sonnet 5.5 — depth is controlled
// with output_config.effort), and a history that ends with an assistant turn
// (prefill, 400).
package claude

import (
	"cmp"
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"iter"
	"log/slog"
	"maps"
	"net/http"
	"slices"
	"strings"
	"time"

	"github.com/anthropics/anthropic-sdk-go"
	"github.com/anthropics/anthropic-sdk-go/option"
	"google.golang.org/adk/model"
	"google.golang.org/genai"
)

// redactedPrefix tells a redacted_thinking block from a thinking one inside
// Part.ThoughtSignature.
const redactedPrefix = "redacted:"

// defaultMaxTokens caps an answer when the request doesn't. Thinking counts
// towards it; a recipe with its HTML table or a long receipt decoded into
// JSON must not be cut in the middle.
const defaultMaxTokens = 16000

// requestTimeout is per attempt, same as the Token Factory client. An
// explicit timeout also lifts the SDK's "use streaming" guard for
// non-streaming requests with a large max_tokens.
const requestTimeout = 300 * time.Second

// maxRetries is the SDK's own retry budget (429, 5xx, 408/409, connection
// errors) with its backoff and retry-after handling — three attempts in all,
// as the Token Factory client made on 429. There is no extra loop on top.
const maxRetries = 2

// continueText closes a history that would otherwise end with the model's
// reply (a prefill, which Claude 5.5 rejects).
const continueText = "Продолжай."

// notExecuted answers a tool call that never ran: the bot stops the agent at
// MAX_TOOL_CALLS right after the call is recorded, then asks for a final
// answer in the same session. Claude rejects a tool_use without a
// tool_result after it.
const notExecuted = `{"error":"not executed: the tool-call limit for this turn was reached"}`

type Model struct {
	client  anthropic.Client
	modelID string
	effort  anthropic.OutputConfigEffort
	logger  *slog.Logger
}

// New builds the adapter. effort is low|medium|high|xhigh|max, empty for the
// model's default. opts go after the defaults (tests point the client at a fake).
func New(apiKey, modelID, effort string, logger *slog.Logger, opts ...option.RequestOption) *Model {
	if logger == nil {
		logger = slog.Default()
	}
	return &Model{
		client:  newClient(apiKey, opts),
		modelID: modelID,
		effort:  anthropic.OutputConfigEffort(effort),
		logger:  logger,
	}
}

func newClient(apiKey string, opts []option.RequestOption) anthropic.Client {
	return anthropic.NewClient(append([]option.RequestOption{
		option.WithAPIKey(apiKey),
		option.WithRequestTimeout(requestTimeout),
		option.WithMaxRetries(maxRetries),
	}, opts...)...)
}

func (m *Model) Name() string { return m.modelID }

// errStopped: the consumer stopped reading the stream (the runner cancelled).
var errStopped = errors.New("stream consumer stopped")

// GenerateContent answers in one piece, or — with stream — as Partial text
// increments followed by one aggregated final response, which is what the
// runner stores in the session.
func (m *Model) GenerateContent(ctx context.Context, req *model.LLMRequest, stream bool) iter.Seq2[*model.LLMResponse, error] {
	return func(yield func(*model.LLMResponse, error) bool) {
		params, err := m.params(req)
		if err != nil {
			yield(nil, fmt.Errorf("claude: %w", err))
			return
		}
		msg, err := m.call(ctx, params, stream, yield)
		if isThinkingBindingError(err) {
			m.logger.Warn("claude rejected replayed thinking, retrying without it", "model", params.Model, "err", err)
			params.Messages = withoutThinking(params.Messages)
			msg, err = m.call(ctx, params, stream, yield)
		}
		if errors.Is(err, errStopped) {
			return
		}
		if err != nil {
			yield(nil, fmt.Errorf("claude: %w", err))
			return
		}
		yield(m.fromClaude(msg))
	}
}

// call is one request plus the log line the Token Factory client used to
// write for every call.
func (m *Model) call(ctx context.Context, params anthropic.MessageNewParams, stream bool, yield func(*model.LLMResponse, error) bool) (*anthropic.Message, error) {
	start := time.Now()
	msg, err := m.send(ctx, params, stream, yield)
	latency := time.Since(start).Milliseconds()
	if err != nil {
		if !errors.Is(err, errStopped) {
			m.logger.Warn("claude call failed", "model", params.Model, "latency_ms", latency, "err", err)
		}
		return nil, err
	}
	m.logger.Info("claude call", "model", params.Model, "latency_ms", latency, "stop_reason", msg.StopReason,
		"input_tokens", msg.Usage.InputTokens, "cache_read_tokens", msg.Usage.CacheReadInputTokens,
		"cache_write_tokens", msg.Usage.CacheCreationInputTokens, "output_tokens", msg.Usage.OutputTokens)
	return msg, nil
}

// send makes one request. In a stream the API error arrives before the
// first event, so a retry after it never repeats text already handed out.
func (m *Model) send(ctx context.Context, params anthropic.MessageNewParams, stream bool, yield func(*model.LLMResponse, error) bool) (*anthropic.Message, error) {
	if !stream {
		return m.client.Messages.New(ctx, params)
	}
	s := m.client.Messages.NewStreaming(ctx, params)
	defer s.Close()
	var msg anthropic.Message
	for s.Next() {
		ev := s.Current()
		if err := msg.Accumulate(ev); err != nil {
			return nil, err
		}
		delta, ok := ev.AsAny().(anthropic.ContentBlockDeltaEvent)
		if !ok {
			continue
		}
		if t, ok := delta.Delta.AsAny().(anthropic.TextDelta); ok && t.Text != "" {
			if !yield(&model.LLMResponse{Content: genai.NewContentFromText(t.Text, genai.RoleModel), Partial: true}, nil) {
				return nil, errStopped
			}
		}
	}
	if err := s.Err(); err != nil {
		return nil, err
	}
	return &msg, nil
}

// isThinkingBindingError: the API refused a thinking block's signature —
// something before it changed.
func isThinkingBindingError(err error) bool {
	var apiErr *anthropic.Error
	return errors.As(err, &apiErr) && apiErr.StatusCode == http.StatusBadRequest && strings.Contains(apiErr.Error(), "signature")
}

// params translates an ADK request. Temperature and the other sampling
// knobs in req.Config are dropped on purpose (see the package comment).
func (m *Model) params(req *model.LLMRequest) (anthropic.MessageNewParams, error) {
	p := anthropic.MessageNewParams{
		Model:     anthropic.Model(cmp.Or(req.Model, m.modelID)),
		MaxTokens: defaultMaxTokens,
		Messages:  toClaudeMessages(req.Contents, m.logger),
		// Cache up to the last block: within a turn every request repeats
		// the previous one and adds a tool result.
		CacheControl: anthropic.NewCacheControlEphemeralParam(),
	}
	if m.effort != "" {
		p.OutputConfig.Effort = m.effort
	}
	cfg := req.Config
	if cfg == nil {
		return p, nil
	}
	if cfg.MaxOutputTokens > 0 {
		p.MaxTokens = int64(cfg.MaxOutputTokens)
	}
	if text := systemText(cfg.SystemInstruction); text != "" {
		p.System = []anthropic.TextBlockParam{{Text: text}}
	}
	tools, err := toClaudeTools(cfg.Tools)
	if err != nil {
		return p, err
	}
	p.Tools = tools
	return p, nil
}

// systemText joins every text part of the system instruction. ADK appends
// its own identity line as a separate part after the agent's instruction.
func systemText(c *genai.Content) string {
	if c == nil {
		return ""
	}
	var out []string
	for _, p := range c.Parts {
		if p != nil && !p.Thought && strings.TrimSpace(p.Text) != "" {
			out = append(out, p.Text)
		}
	}
	return strings.Join(out, "\n\n")
}

// joinText is the visible text of a content, thoughts excluded.
func joinText(parts []*genai.Part) string {
	var b strings.Builder
	for _, p := range parts {
		if p != nil && !p.Thought {
			b.WriteString(p.Text)
		}
	}
	return b.String()
}

// toClaudeMessages builds the message history. ADK puts tool results into
// user contents, sometimes one content per call: neighbouring messages of
// the same role are merged, and tool results go first in the user message,
// as the API requires. Thinking is kept only after the last user text.
func toClaudeMessages(contents []*genai.Content, logger *slog.Logger) []anthropic.MessageParam {
	turnStart := 0
	for i, c := range contents {
		if c != nil && c.Role != genai.RoleModel && joinText(c.Parts) != "" {
			turnStart = i
		}
	}

	ids := &callIDs{}
	var msgs []anthropic.MessageParam
	add := func(role anthropic.MessageParamRole, blocks []anthropic.ContentBlockParamUnion) {
		if len(blocks) == 0 {
			return
		}
		if n := len(msgs); n > 0 && msgs[n-1].Role == role {
			msgs[n-1].Content = append(msgs[n-1].Content, blocks...)
			return
		}
		msgs = append(msgs, anthropic.MessageParam{Role: role, Content: blocks})
	}

	for i, c := range contents {
		if c == nil {
			continue
		}
		if c.Role == genai.RoleModel {
			add(anthropic.MessageParamRoleAssistant, assistantBlocks(c.Parts, i > turnStart, ids))
			continue
		}
		var results, rest []anthropic.ContentBlockParamUnion
		for _, p := range c.Parts {
			switch {
			case p == nil || p.Thought:
			case p.FunctionResponse != nil:
				out, _ := json.Marshal(p.FunctionResponse.Response)
				_, failed := p.FunctionResponse.Response["error"]
				results = append(results, anthropic.NewToolResultBlock(ids.result(p.FunctionResponse), string(out), failed))
			case p.InlineData != nil:
				if b, ok := mediaBlock(p.InlineData); ok {
					rest = append(rest, b)
				} else if len(p.InlineData.Data) > 0 {
					logger.Warn("claude: attachment dropped, unsupported type", "mime", p.InlineData.MIMEType, "bytes", len(p.InlineData.Data))
				}
			case p.Text != "":
				rest = append(rest, anthropic.NewTextBlock(p.Text))
			}
		}
		// Tool results go first, into the message right after the calls: if
		// the previous user content is already there, they join it.
		add(anthropic.MessageParamRoleUser, append(results, rest...))
	}
	msgs = answerOrphanCalls(msgs)
	// A history ending with the model's reply would be a prefill. ADK does
	// not do that, but an extra line beats a 400.
	if n := len(msgs); n > 0 && msgs[n-1].Role == anthropic.MessageParamRoleAssistant {
		msgs = append(msgs, anthropic.NewUserMessage(anthropic.NewTextBlock(continueText)))
	}
	return msgs
}

// answerOrphanCalls gives every tool_use a tool_result in the next message.
// The bot cancels a run at MAX_TOOL_CALLS right after the call event has
// been stored in the session, then nudges the model for a final answer — the
// Token Factory models tolerated the dangling call, Claude does not.
func answerOrphanCalls(msgs []anthropic.MessageParam) []anthropic.MessageParam {
	for i := 0; i < len(msgs); i++ {
		if msgs[i].Role != anthropic.MessageParamRoleAssistant {
			continue
		}
		var calls []string
		for _, b := range msgs[i].Content {
			if b.OfToolUse != nil {
				calls = append(calls, b.OfToolUse.ID)
			}
		}
		if len(calls) == 0 {
			continue
		}
		if i+1 == len(msgs) {
			msgs = append(msgs, anthropic.MessageParam{Role: anthropic.MessageParamRoleUser})
		}
		next := &msgs[i+1]
		answered := map[string]bool{}
		split := 0
		for split < len(next.Content) && next.Content[split].OfToolResult != nil {
			answered[next.Content[split].OfToolResult.ToolUseID] = true
			split++
		}
		var missing []anthropic.ContentBlockParamUnion
		for _, id := range calls {
			if !answered[id] {
				missing = append(missing, anthropic.NewToolResultBlock(id, notExecuted, true))
			}
		}
		if len(missing) > 0 {
			next.Content = slices.Concat(next.Content[:split], missing, next.Content[split:])
		}
	}
	return msgs
}

// assistantBlocks translates a model reply. keepThinking: the reply belongs
// to the current turn, its thinking goes back as is.
func assistantBlocks(parts []*genai.Part, keepThinking bool, ids *callIDs) []anthropic.ContentBlockParamUnion {
	var blocks []anthropic.ContentBlockParamUnion
	substantive := false
	for _, p := range parts {
		switch {
		case p == nil:
		case p.Thought:
			if !keepThinking || len(p.ThoughtSignature) == 0 {
				continue
			}
			sig := string(p.ThoughtSignature)
			if data, ok := strings.CutPrefix(sig, redactedPrefix); ok {
				blocks = append(blocks, anthropic.NewRedactedThinkingBlock(data))
			} else {
				blocks = append(blocks, anthropic.NewThinkingBlock(sig, p.Text))
			}
		case p.FunctionCall != nil:
			args := p.FunctionCall.Args
			if args == nil {
				args = map[string]any{}
			}
			blocks = append(blocks, anthropic.NewToolUseBlock(ids.call(p.FunctionCall), args, p.FunctionCall.Name))
			substantive = true
		case p.Text != "":
			blocks = append(blocks, anthropic.NewTextBlock(p.Text))
			substantive = true
		}
	}
	if !substantive {
		return nil
	}
	return blocks
}

// callIDs fills in ids for calls that have none (ADK strips the ones it
// generated itself) and matches results to them by name: the API requires a
// tool_result to point at its tool_use.
type callIDs struct {
	n       int
	pending map[string][]string
}

func (c *callIDs) call(fc *genai.FunctionCall) string {
	if fc.ID != "" {
		return fc.ID
	}
	c.n++
	id := fmt.Sprintf("toolu_adk_%d", c.n)
	if c.pending == nil {
		c.pending = map[string][]string{}
	}
	c.pending[fc.Name] = append(c.pending[fc.Name], id)
	return id
}

func (c *callIDs) result(fr *genai.FunctionResponse) string {
	if fr.ID != "" {
		return fr.ID
	}
	if q := c.pending[fr.Name]; len(q) > 0 {
		c.pending[fr.Name] = q[1:]
		return q[0]
	}
	return "toolu_adk_orphan"
}

// mediaBlock turns InlineData into an image or a PDF block; the API takes
// no other binary types.
func mediaBlock(b *genai.Blob) (anthropic.ContentBlockParamUnion, bool) {
	if len(b.Data) == 0 {
		return anthropic.ContentBlockParamUnion{}, false
	}
	data := base64.StdEncoding.EncodeToString(b.Data)
	if strings.EqualFold(strings.TrimSpace(b.MIMEType), "application/pdf") {
		return anthropic.NewDocumentBlock(anthropic.Base64PDFSourceParam{Data: data}), true
	}
	if mime, ok := imageMediaType(b.MIMEType, b.Data); ok {
		return anthropic.NewImageBlockBase64(mime, data), true
	}
	return anthropic.ContentBlockParamUnion{}, false
}

// imageMediaType is the media type Claude is told for an image: what the
// bytes say first (the API rejects a PNG declared as JPEG, and Telegram
// documents and MinIO objects often come as application/octet-stream), then
// the declared one. An empty type is a Telegram photo, i.e. JPEG — the same
// default the Token Factory clients used. Claude takes JPEG, PNG, GIF and
// WebP only; HEIC and the like are refused here rather than by a 400.
func imageMediaType(declared string, data []byte) (string, bool) {
	if sniffed := http.DetectContentType(data); supportedImage(sniffed) {
		return sniffed, true
	}
	declared = strings.ToLower(strings.TrimSpace(declared))
	if declared == "" || declared == "image/jpg" {
		declared = "image/jpeg"
	}
	return declared, supportedImage(declared)
}

func supportedImage(mime string) bool {
	switch mime {
	case "image/jpeg", "image/png", "image/gif", "image/webp":
		return true
	}
	return false
}

// withoutThinking strips every thinking block — recovery after the API
// refused their signatures.
func withoutThinking(msgs []anthropic.MessageParam) []anthropic.MessageParam {
	out := make([]anthropic.MessageParam, 0, len(msgs))
	for _, m := range msgs {
		m.Content = slices.DeleteFunc(slices.Clone(m.Content), func(b anthropic.ContentBlockParamUnion) bool {
			return b.OfThinking != nil || b.OfRedactedThinking != nil
		})
		if len(m.Content) > 0 {
			out = append(out, m)
		}
	}
	return out
}

// toClaudeTools translates ADK function declarations with their full JSON
// schema. The cache breakpoint goes on the last tool: the tool set is the
// same on every request, the conversation after it is not.
func toClaudeTools(tools []*genai.Tool) ([]anthropic.ToolUnionParam, error) {
	var out []anthropic.ToolUnionParam
	for _, t := range tools {
		if t == nil {
			continue
		}
		for _, fn := range t.FunctionDeclarations {
			if fn == nil {
				continue
			}
			schema, err := parameters(fn)
			if err != nil {
				return nil, fmt.Errorf("tool %s: %w", fn.Name, err)
			}
			tool := anthropic.ToolParam{Name: fn.Name, InputSchema: inputSchema(schema)}
			if fn.Description != "" {
				tool.Description = anthropic.String(fn.Description)
			}
			out = append(out, anthropic.ToolUnionParam{OfTool: &tool})
		}
	}
	if n := len(out); n > 0 {
		out[n-1].OfTool.CacheControl = anthropic.NewCacheControlEphemeralParam()
	}
	return out, nil
}

// parameters returns a declaration's JSON schema. functiontool fills
// ParametersJsonSchema; a hand-written genai.Schema needs its upper-case type
// names lowered.
func parameters(fn *genai.FunctionDeclaration) (map[string]any, error) {
	var src any = fn.ParametersJsonSchema
	if fn.Parameters != nil {
		src = fn.Parameters
	}
	schema := map[string]any{}
	if src != nil {
		raw, err := json.Marshal(src)
		if err != nil {
			return nil, err
		}
		if err := json.Unmarshal(raw, &schema); err != nil {
			return nil, err
		}
		if fn.Parameters != nil {
			lowerTypes(schema)
		}
	}
	if schema == nil {
		schema = map[string]any{}
	}
	if _, ok := schema["properties"]; !ok {
		schema["properties"] = map[string]any{}
	}
	return schema, nil
}

func lowerTypes(v any) {
	switch v := v.(type) {
	case map[string]any:
		for k, val := range v {
			if s, ok := val.(string); ok && k == "type" {
				v[k] = strings.ToLower(s)
				continue
			}
			lowerTypes(val)
		}
	case []any:
		for _, val := range v {
			lowerTypes(val)
		}
	}
}

// inputSchema spreads a JSON schema over the SDK fields; everything except
// properties and required (additionalProperties, $defs, …) goes as is. The
// SDK always sends type: object.
func inputSchema(schema map[string]any) anthropic.ToolInputSchemaParam {
	s := anthropic.ToolInputSchemaParam{Properties: schema["properties"], ExtraFields: map[string]any{}}
	if req, ok := schema["required"].([]any); ok {
		for _, r := range req {
			if name, ok := r.(string); ok {
				s.Required = append(s.Required, name)
			}
		}
	}
	for _, k := range slices.Sorted(maps.Keys(schema)) {
		if k != "properties" && k != "required" && k != "type" {
			s.ExtraFields[k] = schema[k]
		}
	}
	return s
}

// fromClaude translates a response. A response with nothing but thinking is
// returned without parts, i.e. as an empty final answer: there is nothing in
// it worth keeping in the session, and an ADK that treats a thought-only
// reply as unfinished would ask again with the model's turn last — a
// prefill, which the API rejects.
func (m *Model) fromClaude(msg *anthropic.Message) (*model.LLMResponse, error) {
	content := &genai.Content{Role: genai.RoleModel}
	substantive := false
	for _, b := range msg.Content {
		switch b := b.AsAny().(type) {
		case anthropic.ThinkingBlock:
			content.Parts = append(content.Parts, &genai.Part{Thought: true, Text: b.Thinking, ThoughtSignature: []byte(b.Signature)})
		case anthropic.RedactedThinkingBlock:
			content.Parts = append(content.Parts, &genai.Part{Thought: true, ThoughtSignature: []byte(redactedPrefix + b.Data)})
		case anthropic.TextBlock:
			if b.Text != "" {
				content.Parts = append(content.Parts, genai.NewPartFromText(b.Text))
				substantive = true
			}
		case anthropic.ToolUseBlock:
			args := map[string]any{}
			if raw := strings.TrimSpace(string(b.Input)); raw != "" && raw != "null" {
				if err := json.Unmarshal(b.Input, &args); err != nil {
					return nil, fmt.Errorf("claude: tool call %s: arguments are not JSON: %w", b.Name, err)
				}
			}
			content.Parts = append(content.Parts, &genai.Part{FunctionCall: &genai.FunctionCall{ID: b.ID, Name: b.Name, Args: args}})
			substantive = true
		}
	}
	if !substantive {
		content.Parts = nil
	}
	u := msg.Usage
	prompt := u.InputTokens + u.CacheReadInputTokens + u.CacheCreationInputTokens
	resp := &model.LLMResponse{
		Content:      content,
		FinishReason: finishReason(msg.StopReason),
		ModelVersion: string(msg.Model),
		TurnComplete: true,
		UsageMetadata: &genai.GenerateContentResponseUsageMetadata{
			PromptTokenCount:        int32(prompt),
			CachedContentTokenCount: int32(u.CacheReadInputTokens),
			CandidatesTokenCount:    int32(u.OutputTokens),
			TotalTokenCount:         int32(prompt + u.OutputTokens),
		},
	}
	switch msg.StopReason {
	case anthropic.StopReasonRefusal:
		resp.ErrorCode = "refusal"
		resp.ErrorMessage = strings.TrimSpace(string(msg.StopDetails.Category) + " " + msg.StopDetails.Explanation)
		m.logger.Warn("claude refused", "model", msg.Model, "category", msg.StopDetails.Category, "explanation", msg.StopDetails.Explanation)
	case anthropic.StopReasonMaxTokens:
		m.logger.Warn("claude answer cut at max_tokens", "model", msg.Model, "output_tokens", u.OutputTokens)
	}
	return resp, nil
}

func finishReason(r anthropic.StopReason) genai.FinishReason {
	switch r {
	case anthropic.StopReasonEndTurn, anthropic.StopReasonToolUse, anthropic.StopReasonStopSequence:
		return genai.FinishReasonStop
	case anthropic.StopReasonMaxTokens, anthropic.StopReasonModelContextWindowExceeded:
		return genai.FinishReasonMaxTokens
	case anthropic.StopReasonRefusal:
		return genai.FinishReasonSafety
	case "":
		return genai.FinishReasonUnspecified
	default:
		return genai.FinishReasonOther
	}
}
