// Package nebiusvision is an ADK model.LLM adapter for any OpenAI-compatible
// chat-completions endpoint (LLM_PROVIDER=openai: OpenAI, OpenRouter, vLLM,
// Ollama, Nebius Token Factory, where it started).
//
// Despite the name, in this app it is wired to a text-only reasoning model
// (Kimi-K2.6) — image understanding lives in a separate tool that calls
// `internal/llm/visionclient`. The vision codepath in this adapter (Text +
// InlineData Parts → OpenAI image_url content array) still works correctly
// and can be used by simply pointing the adapter at a vision-capable model.
//
// Originally forked from hackernews-summarizator's `openaicompat` package and
// extended with multimodal user messages.
package nebiusvision

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"iter"
	"log/slog"
	"net/http"
	"regexp"
	"strings"
	"sync/atomic"
	"time"

	"google.golang.org/adk/model"
	"google.golang.org/genai"
)

type Model struct {
	apiKey  string
	modelID string
	baseURL string
	http    *http.Client
	logger  *slog.Logger

	// reasoningEffort, when set ("low"/"medium"/"high"), is sent as
	// reasoning_effort. For reasoning models (DeepSeek-V4 & co) this routes
	// the chain-of-thought into reasoning_content — which we drop — instead
	// of the model narrating it inside the visible answer.
	reasoningEffort   string
	effortUnsupported atomic.Bool // set once the server rejects the parameter
}

// SetReasoningEffort configures reasoning_effort ("" disables).
func (m *Model) SetReasoningEffort(level string) { m.reasoningEffort = strings.TrimSpace(level) }

func New(apiKey, modelID, baseURL string, logger *slog.Logger) *Model {
	if logger == nil {
		logger = slog.Default()
	}
	return &Model{
		apiKey:  apiKey,
		modelID: modelID,
		baseURL: strings.TrimRight(baseURL, "/"),
		http:    &http.Client{Timeout: 300 * time.Second},
		logger:  logger,
	}
}

func (m *Model) Name() string { return m.modelID }

func (m *Model) GenerateContent(ctx context.Context, req *model.LLMRequest, _ bool) iter.Seq2[*model.LLMResponse, error] {
	return func(yield func(*model.LLMResponse, error) bool) {
		resp, err := m.generate(ctx, req)
		yield(resp, err)
	}
}

// --- OpenAI wire types ---

// oaiMessage's Content field is `any` so we can serialize either a plain
// string (text-only message) or a content-parts array (multimodal user
// message). Tool messages stay text-only.
type oaiMessage struct {
	Role       string        `json:"role"`
	Content    any           `json:"content,omitempty"`
	ToolCalls  []oaiToolCall `json:"tool_calls,omitempty"`
	ToolCallID string        `json:"tool_call_id,omitempty"`
	// Name on a `tool` message is the function name. Optional in the OpenAI
	// spec, but some models (e.g. Kimi-K3) reject tool messages without a
	// resolvable name. Harmless for models that ignore it.
	Name string `json:"name,omitempty"`
	// ReasoningContent/Reasoning: some VL / reasoning models emit chain-of-thought
	// in dedicated fields. We deserialize so decoding doesn't fail, then drop them.
	ReasoningContent string `json:"reasoning_content,omitempty"`
	Reasoning        string `json:"reasoning,omitempty"`
}

type oaiContentPart struct {
	Type     string       `json:"type"`
	Text     string       `json:"text,omitempty"`
	ImageURL *oaiImageURL `json:"image_url,omitempty"`
}

type oaiImageURL struct {
	URL string `json:"url"`
}

type oaiToolCall struct {
	ID       string      `json:"id"`
	Type     string      `json:"type"`
	Function oaiFunction `json:"function"`
}

type oaiFunction struct {
	Name      string `json:"name"`
	Arguments string `json:"arguments"`
}

type oaiTool struct {
	Type     string          `json:"type"`
	Function oaiToolFunction `json:"function"`
}

type oaiToolFunction struct {
	Name        string `json:"name"`
	Description string `json:"description"`
	Parameters  any    `json:"parameters,omitempty"`
}

type oaiRequest struct {
	Model           string       `json:"model"`
	Messages        []oaiMessage `json:"messages"`
	Tools           []oaiTool    `json:"tools,omitempty"`
	ReasoningEffort string       `json:"reasoning_effort,omitempty"`
}

type oaiResponse struct {
	Choices []oaiChoice `json:"choices"`
}

type oaiChoice struct {
	Message      oaiMessage `json:"message"`
	FinishReason string     `json:"finish_reason"`
}

func (m *Model) generate(ctx context.Context, req *model.LLMRequest) (*model.LLMResponse, error) {
	oaiReq := oaiRequest{
		Model:    m.modelID,
		Messages: convertMessages(req),
		Tools:    convertTools(req),
	}

	const maxRetries = 3
	backoff := 2 * time.Second
	for attempt := range maxRetries {
		// Marshal per attempt: reasoning_effort may get dropped mid-loop if
		// the server turns out not to support it.
		oaiReq.ReasoningEffort = ""
		if m.reasoningEffort != "" && !m.effortUnsupported.Load() {
			oaiReq.ReasoningEffort = m.reasoningEffort
		}
		data, err := json.Marshal(oaiReq)
		if err != nil {
			return nil, fmt.Errorf("marshal request: %w", err)
		}
		httpReq, err := http.NewRequestWithContext(ctx, http.MethodPost, m.baseURL+"/chat/completions", bytes.NewReader(data))
		if err != nil {
			return nil, err
		}
		httpReq.Header.Set("Content-Type", "application/json")
		if m.apiKey != "" { // a server of one's own (Ollama, vLLM) may take none
			httpReq.Header.Set("Authorization", "Bearer "+m.apiKey)
		}

		start := time.Now()
		resp, err := m.http.Do(httpReq)
		elapsed := time.Since(start)
		if err != nil {
			m.logger.Warn("reasoning call failed", "model", m.modelID, "attempt", attempt+1, "latency_ms", elapsed.Milliseconds(), "err", err)
			return nil, fmt.Errorf("nebius request: %w", err)
		}
		m.logger.Info("reasoning call", "model", m.modelID, "attempt", attempt+1, "status", resp.StatusCode, "latency_ms", elapsed.Milliseconds())

		if resp.StatusCode == http.StatusTooManyRequests {
			resp.Body.Close()
			if attempt == maxRetries-1 {
				return nil, fmt.Errorf("nebius returned 429 after %d retries", maxRetries)
			}
			select {
			case <-ctx.Done():
				return nil, ctx.Err()
			case <-time.After(backoff):
			}
			backoff *= 2
			continue
		}

		if resp.StatusCode != http.StatusOK {
			body, _ := io.ReadAll(resp.Body)
			resp.Body.Close()
			// A model that doesn't know reasoning_effort answers 400 — drop the
			// parameter for good and retry right away.
			if resp.StatusCode == http.StatusBadRequest && oaiReq.ReasoningEffort != "" &&
				strings.Contains(strings.ToLower(string(body)), "reasoning") {
				m.effortUnsupported.Store(true)
				m.logger.Warn("reasoning_effort rejected by server, disabling", "model", m.modelID, "body", truncateStr(string(body), 200))
				continue
			}
			return nil, fmt.Errorf("nebius returned %d: %s", resp.StatusCode, string(body))
		}

		var oaiResp oaiResponse
		dec := json.NewDecoder(resp.Body)
		if err := dec.Decode(&oaiResp); err != nil {
			resp.Body.Close()
			return nil, fmt.Errorf("decode response: %w", err)
		}
		resp.Body.Close()

		if len(oaiResp.Choices) == 0 {
			return nil, fmt.Errorf("no choices in response")
		}
		return convertResponse(oaiResp.Choices[0]), nil
	}
	return nil, fmt.Errorf("nebius: exhausted retries")
}

// convertMessages turns the ADK LLMRequest into the OpenAI message array.
//
// Per-Content handling:
//   - System instruction → `system` message (text only).
//   - assistant Content with FunctionCall parts → `assistant` message with tool_calls.
//   - user Content with FunctionResponse parts → one `tool` message per response.
//   - user Content with Text + InlineData parts → ONE `user` message with a
//     content-parts array (multimodal). Pure text stays as a plain string.
func convertMessages(req *model.LLMRequest) []oaiMessage {
	var msgs []oaiMessage

	if req.Config != nil && req.Config.SystemInstruction != nil {
		if text := extractText(req.Config.SystemInstruction); text != "" {
			msgs = append(msgs, oaiMessage{Role: "system", Content: text})
		}
	}

	for _, c := range req.Contents {
		if c == nil {
			continue
		}
		role := c.Role
		if role == "model" {
			role = "assistant"
		}
		if role == "" {
			role = "user"
		}

		// Pass 1: handle function call / function response parts separately —
		// they map to dedicated OpenAI message kinds and must not be mixed
		// with text/image content arrays.
		var textParts []string
		var imageParts []oaiContentPart
		for _, p := range c.Parts {
			switch {
			case p == nil:
				continue
			case p.FunctionCall != nil:
				argsJSON, _ := json.Marshal(p.FunctionCall.Args)
				msgs = append(msgs, oaiMessage{
					Role: "assistant",
					ToolCalls: []oaiToolCall{{
						ID:   p.FunctionCall.ID,
						Type: "function",
						Function: oaiFunction{
							Name:      p.FunctionCall.Name,
							Arguments: string(argsJSON),
						},
					}},
				})
			case p.FunctionResponse != nil:
				respJSON, _ := json.Marshal(p.FunctionResponse.Response)
				msgs = append(msgs, oaiMessage{
					Role:       "tool",
					Content:    string(respJSON),
					ToolCallID: p.FunctionResponse.ID,
					Name:       p.FunctionResponse.Name,
				})
			case p.InlineData != nil && len(p.InlineData.Data) > 0:
				mime := p.InlineData.MIMEType
				if mime == "" {
					mime = "image/jpeg"
				}
				b64 := base64.StdEncoding.EncodeToString(p.InlineData.Data)
				imageParts = append(imageParts, oaiContentPart{
					Type:     "image_url",
					ImageURL: &oaiImageURL{URL: "data:" + mime + ";base64," + b64},
				})
			case p.Text != "":
				textParts = append(textParts, p.Text)
			}
		}

		// Pass 2: emit one combined message for text+image content.
		if len(imageParts) > 0 {
			parts := make([]oaiContentPart, 0, len(textParts)+len(imageParts))
			for _, t := range textParts {
				parts = append(parts, oaiContentPart{Type: "text", Text: t})
			}
			parts = append(parts, imageParts...)
			msgs = append(msgs, oaiMessage{Role: role, Content: parts})
		} else if len(textParts) > 0 {
			// Plain-text message: stay with a string Content for max compatibility.
			msgs = append(msgs, oaiMessage{Role: role, Content: strings.Join(textParts, "\n\n")})
		}
	}

	return msgs
}

func convertTools(req *model.LLMRequest) []oaiTool {
	if req.Config == nil {
		return nil
	}
	var tools []oaiTool
	for _, t := range req.Config.Tools {
		if t == nil || t.FunctionDeclarations == nil {
			continue
		}
		for _, fd := range t.FunctionDeclarations {
			tools = append(tools, oaiTool{
				Type: "function",
				Function: oaiToolFunction{
					Name:        fd.Name,
					Description: fd.Description,
					Parameters:  schemaToMap(fd.Parameters),
				},
			})
		}
	}
	return tools
}

func schemaToMap(s *genai.Schema) map[string]any {
	if s == nil {
		return map[string]any{"type": "object", "properties": map[string]any{}}
	}
	result := map[string]any{}
	switch s.Type {
	case genai.TypeObject:
		result["type"] = "object"
	case genai.TypeArray:
		result["type"] = "array"
	case genai.TypeString:
		result["type"] = "string"
	case genai.TypeNumber:
		result["type"] = "number"
	case genai.TypeInteger:
		result["type"] = "integer"
	case genai.TypeBoolean:
		result["type"] = "boolean"
	}
	if s.Description != "" {
		result["description"] = s.Description
	}
	if len(s.Required) > 0 {
		result["required"] = s.Required
	}
	if s.Properties != nil {
		props := map[string]any{}
		for k, v := range s.Properties {
			props[k] = schemaToMap(v)
		}
		result["properties"] = props
	}
	if s.Items != nil {
		result["items"] = schemaToMap(s.Items)
	}
	if len(s.Enum) > 0 {
		result["enum"] = s.Enum
	}
	return result
}

func truncateStr(s string, n int) string {
	if len(s) <= n {
		return s
	}
	return s[:n] + "…"
}

func convertResponse(choice oaiChoice) *model.LLMResponse {
	content := &genai.Content{Role: "model"}

	if len(choice.Message.ToolCalls) > 0 {
		for _, tc := range choice.Message.ToolCalls {
			var args map[string]any
			_ = json.Unmarshal([]byte(tc.Function.Arguments), &args)
			content.Parts = append(content.Parts, &genai.Part{
				FunctionCall: &genai.FunctionCall{
					ID:   tc.ID,
					Name: tc.Function.Name,
					Args: args,
				},
			})
		}
	} else {
		// Trim: some models prefix the answer with blank lines (where a stripped
		// thinking block used to be), which would otherwise show up in Telegram.
		text := strings.TrimSpace(stripReasoningTags(stringContent(choice.Message.Content)))
		content.Parts = append(content.Parts, &genai.Part{Text: text})
	}

	resp := &model.LLMResponse{Content: content, TurnComplete: true}
	switch choice.FinishReason {
	case "stop", "tool_calls":
		resp.FinishReason = genai.FinishReasonStop
	}
	return resp
}

// stringContent unwraps the response `content` which can be a plain string
// (typical) or a content-parts array (some models echo back the multimodal
// shape). We only care about text in the response.
func stringContent(c any) string {
	switch v := c.(type) {
	case string:
		return v
	case []any:
		var parts []string
		for _, p := range v {
			m, ok := p.(map[string]any)
			if !ok {
				continue
			}
			// Some providers (DeepSeek, GLM) return chain-of-thought as a
			// separately typed part ({"type":"reasoning"|"thinking",...}).
			// Keep only genuine answer text, or the reasoning leaks to the user.
			if typ, _ := m["type"].(string); typ != "" && typ != "text" && typ != "output_text" {
				continue
			}
			if t, ok := m["text"].(string); ok && t != "" {
				parts = append(parts, t)
			}
		}
		return strings.Join(parts, "")
	case nil:
		return ""
	default:
		// Fallback: marshal whatever we got so we don't silently lose it.
		b, _ := json.Marshal(v)
		return string(b)
	}
}

var (
	thinkRE     = regexp.MustCompile(`(?si)<think>.*?</think>`)
	reasoningRE = regexp.MustCompile(`(?si)<reasoning>.*?</reasoning>`)
)

func stripReasoningTags(s string) string {
	s = thinkRE.ReplaceAllString(s, "")
	s = reasoningRE.ReplaceAllString(s, "")
	return strings.TrimSpace(s)
}

func extractText(c *genai.Content) string {
	if c == nil {
		return ""
	}
	for _, p := range c.Parts {
		if p != nil && p.Text != "" {
			return p.Text
		}
	}
	return ""
}
