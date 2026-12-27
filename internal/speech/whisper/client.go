// Package whisper transcribes voice messages through an OpenAI-compatible
// speech-to-text endpoint (speaches, faster-whisper-server, or OpenAI
// itself). The bot talks to one running inside the cluster, so there is no
// API key by default and no traffic leaves the network.
package whisper

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"mime/multipart"
	"net/http"
	"strings"
	"time"
)

// MaxBytes matches Telegram's own bot-download limit: anything larger never
// reaches us anyway.
const MaxBytes = 20 << 20

type Client struct {
	baseURL  string
	model    string
	language string
	apiKey   string
	http     *http.Client
	logger   *slog.Logger
}

type Config struct {
	BaseURL  string // e.g. http://whisper.whisper.svc.cluster.local:8000/v1
	Model    string
	Language string // ISO code; empty lets the model detect it
	APIKey   string // optional — in-cluster deployments need none
}

// New returns nil when no endpoint is configured, which callers read as
// "voice transcription is off" the same way the Tavily client works.
func New(cfg Config, logger *slog.Logger) *Client {
	if strings.TrimSpace(cfg.BaseURL) == "" {
		return nil
	}
	if logger == nil {
		logger = slog.Default()
	}
	return &Client{
		baseURL:  strings.TrimRight(cfg.BaseURL, "/"),
		model:    cfg.Model,
		language: cfg.Language,
		apiKey:   cfg.APIKey,
		// Generous: a cold model has to load before the first answer.
		http:   &http.Client{Timeout: 3 * time.Minute},
		logger: logger,
	}
}

func (c *Client) Model() string { return c.model }

// Transcribe turns speech into text. filename matters: the server picks the
// decoder from its extension, and Telegram voice notes are .ogg (Opus).
func (c *Client) Transcribe(ctx context.Context, data []byte, filename string) (string, error) {
	if len(data) == 0 {
		return "", errors.New("пустая запись")
	}
	if len(data) > MaxBytes {
		return "", fmt.Errorf("запись слишком большая (%d МБ)", len(data)>>20)
	}
	if filename == "" {
		filename = "voice.ogg"
	}

	head, tail, contentType, err := c.multipartAround(filename)
	if err != nil {
		return "", err
	}
	// The recording goes out as it is, between its part's header and the other fields: no second copy of
	// up to 20 MiB per call (each one in flight holds its recording for minutes).
	body := func() io.ReadCloser {
		return io.NopCloser(io.MultiReader(bytes.NewReader(head), bytes.NewReader(data), bytes.NewReader(tail)))
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, c.baseURL+"/audio/transcriptions", body())
	if err != nil {
		return "", err
	}
	req.ContentLength = int64(len(head) + len(data) + len(tail))
	req.GetBody = func() (io.ReadCloser, error) { return body(), nil }
	req.Header.Set("Content-Type", contentType)
	if c.apiKey != "" {
		req.Header.Set("Authorization", "Bearer "+c.apiKey)
	}

	start := time.Now()
	resp, err := c.http.Do(req)
	if err != nil {
		return "", fmt.Errorf("whisper request: %w", err)
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	c.logger.Info("whisper call", "model", c.model, "bytes", len(data),
		"status", resp.StatusCode, "latency_ms", time.Since(start).Milliseconds())
	if resp.StatusCode/100 != 2 {
		return "", fmt.Errorf("whisper %d: %s", resp.StatusCode, truncate(string(raw), 200))
	}

	var out struct {
		Text string `json:"text"`
	}
	if err := json.Unmarshal(raw, &out); err != nil {
		return "", fmt.Errorf("whisper decode: %w", err)
	}
	text := strings.TrimSpace(out.Text)
	if text == "" {
		return "", errors.New("в записи не распознана речь")
	}
	return text, nil
}

// multipartAround is the multipart form of a transcription without the recording itself: what comes
// before its bytes (the boundary and the part's header) and after them (the other fields and the closing
// boundary). A multipart.Writer does not count what a part holds, so the file part is left open, unwritten.
func (c *Client) multipartAround(filename string) (head, tail []byte, contentType string, err error) {
	var buf bytes.Buffer
	w := multipart.NewWriter(&buf)
	if _, err := w.CreateFormFile("file", filename); err != nil {
		return nil, nil, "", err
	}
	head = bytes.Clone(buf.Bytes())
	buf.Reset()
	fields := [][2]string{{"response_format", "json"}}
	if c.model != "" {
		fields = append(fields, [2]string{"model", c.model})
	}
	if c.language != "" {
		fields = append(fields, [2]string{"language", c.language})
	}
	for _, f := range fields {
		if err := w.WriteField(f[0], f[1]); err != nil {
			return nil, nil, "", err
		}
	}
	if err := w.Close(); err != nil {
		return nil, nil, "", err
	}
	return head, bytes.Clone(buf.Bytes()), w.FormDataContentType(), nil
}

func truncate(s string, n int) string {
	if len(s) <= n {
		return s
	}
	return s[:n] + "…"
}
