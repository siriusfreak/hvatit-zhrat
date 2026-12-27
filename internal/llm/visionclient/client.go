// Package visionclient is a standalone OpenAI-compatible vision client.
//
// It is intentionally NOT an ADK model.LLM adapter: the main reasoning agent
// (Kimi-K2.6) is text-only, and we expose image understanding as a *tool* the
// agent calls. This package implements that tool's backend — a one-shot
// "describe these images per this prompt" call.
package visionclient

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"regexp"
	"strings"
	"time"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

type Client struct {
	apiKey  string
	modelID string
	baseURL string
	http    *http.Client
	logger  *slog.Logger
}

func New(apiKey, modelID, baseURL string, logger *slog.Logger) *Client {
	if logger == nil {
		logger = slog.Default()
	}
	return &Client{
		apiKey:  apiKey,
		modelID: modelID,
		baseURL: strings.TrimRight(baseURL, "/"),
		http:    &http.Client{Timeout: 300 * time.Second},
		logger:  logger,
	}
}

func (c *Client) Model() string { return c.modelID }

// Describe sends prompt + images to the vision model and returns the model's
// text answer. images must be non-empty.
func (c *Client) Describe(ctx context.Context, prompt string, images []domain.ImageBlob) (string, error) {
	if len(images) == 0 {
		return "", errors.New("visionclient.Describe: at least one image required")
	}
	if strings.TrimSpace(prompt) == "" {
		return "", errors.New("visionclient.Describe: prompt is empty")
	}

	parts := make([]contentPart, 0, 1+len(images))
	parts = append(parts, contentPart{Type: "text", Text: prompt})
	for _, img := range images {
		mime := img.MimeType
		if mime == "" {
			mime = "image/jpeg"
		}
		b64 := base64.StdEncoding.EncodeToString(img.Data)
		parts = append(parts, contentPart{
			Type:     "image_url",
			ImageURL: &imageURL{URL: "data:" + mime + ";base64," + b64},
		})
	}

	req := chatRequest{
		Model: c.modelID,
		Messages: []message{
			{Role: "user", Content: parts},
		},
	}
	body, err := json.Marshal(req)
	if err != nil {
		return "", fmt.Errorf("marshal request: %w", err)
	}

	const maxRetries = 3
	backoff := 2 * time.Second

	for attempt := 0; attempt < maxRetries; attempt++ {
		httpReq, err := http.NewRequestWithContext(ctx, http.MethodPost, c.baseURL+"/chat/completions", bytes.NewReader(body))
		if err != nil {
			return "", err
		}
		httpReq.Header.Set("Content-Type", "application/json")
		if c.apiKey != "" { // a server of one's own (Ollama, vLLM) may take none
			httpReq.Header.Set("Authorization", "Bearer "+c.apiKey)
		}

		start := time.Now()
		resp, err := c.http.Do(httpReq)
		elapsed := time.Since(start)
		if err != nil {
			c.logger.Warn("vision call failed", "model", c.modelID, "attempt", attempt+1, "n_images", len(images), "latency_ms", elapsed.Milliseconds(), "err", err)
			return "", fmt.Errorf("vision request: %w", err)
		}
		c.logger.Info("vision call", "model", c.modelID, "attempt", attempt+1, "n_images", len(images), "status", resp.StatusCode, "latency_ms", elapsed.Milliseconds())

		if resp.StatusCode == http.StatusTooManyRequests {
			resp.Body.Close()
			if attempt == maxRetries-1 {
				return "", fmt.Errorf("vision: 429 after %d retries", maxRetries)
			}
			select {
			case <-ctx.Done():
				return "", ctx.Err()
			case <-time.After(backoff):
			}
			backoff *= 2
			continue
		}

		if resp.StatusCode/100 != 2 {
			raw, _ := io.ReadAll(io.LimitReader(resp.Body, 2048))
			resp.Body.Close()
			return "", fmt.Errorf("vision %d: %s", resp.StatusCode, string(raw))
		}

		var out chatResponse
		if err := json.NewDecoder(resp.Body).Decode(&out); err != nil {
			resp.Body.Close()
			return "", fmt.Errorf("vision decode: %w", err)
		}
		resp.Body.Close()

		if len(out.Choices) == 0 {
			return "", errors.New("vision: no choices in response")
		}
		text := stringContent(out.Choices[0].Message.Content)
		text = stripReasoningTags(text)
		text = strings.TrimSpace(text)
		if text == "" {
			return "", errors.New("vision: empty response")
		}
		return text, nil
	}
	return "", errors.New("vision: exhausted retries")
}

// --- wire types ---

type chatRequest struct {
	Model    string    `json:"model"`
	Messages []message `json:"messages"`
}

type message struct {
	Role    string `json:"role"`
	Content any    `json:"content"`
}

type contentPart struct {
	Type     string    `json:"type"`
	Text     string    `json:"text,omitempty"`
	ImageURL *imageURL `json:"image_url,omitempty"`
}

type imageURL struct {
	URL string `json:"url"`
}

type chatResponse struct {
	Choices []chatChoice `json:"choices"`
}

type chatChoice struct {
	Message struct {
		Role    string `json:"role"`
		Content any    `json:"content"`
		// Some reasoning-capable models put chain-of-thought into dedicated
		// fields. Decode-and-drop.
		ReasoningContent string `json:"reasoning_content,omitempty"`
		Reasoning        string `json:"reasoning,omitempty"`
	} `json:"message"`
	FinishReason string `json:"finish_reason"`
}

// --- helpers shared in spirit with nebiusvision ---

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
			// Skip typed reasoning/thinking parts — only answer text belongs
			// in the description (see nebiusvision.stringContent).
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
	return s
}
