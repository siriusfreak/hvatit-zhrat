package claude

import (
	"context"
	"encoding/base64"
	"errors"
	"fmt"
	"log/slog"
	"strings"
	"time"

	"github.com/anthropics/anthropic-sdk-go"
	"github.com/anthropics/anthropic-sdk-go/option"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// Vision is the Claude counterpart of visionclient.Client: a one-shot
// "describe these images per this prompt" call behind the analyze_images
// tool and the receipt probe. The reasoning agent never sees image bytes.
type Vision struct {
	client  anthropic.Client
	modelID string
	effort  anthropic.OutputConfigEffort
	logger  *slog.Logger
}

// NewVision builds the client; arguments as for New.
func NewVision(apiKey, modelID, effort string, logger *slog.Logger, opts ...option.RequestOption) *Vision {
	if logger == nil {
		logger = slog.Default()
	}
	return &Vision{
		client:  newClient(apiKey, opts),
		modelID: modelID,
		effort:  anthropic.OutputConfigEffort(effort),
		logger:  logger,
	}
}

func (v *Vision) Model() string { return v.modelID }

// Describe sends the images and then the prompt (Claude reads images best
// when they come before the question) and returns the text answer. images
// must be non-empty.
func (v *Vision) Describe(ctx context.Context, prompt string, images []domain.ImageBlob) (string, error) {
	if len(images) == 0 {
		return "", errors.New("claude vision: at least one image required")
	}
	if strings.TrimSpace(prompt) == "" {
		return "", errors.New("claude vision: prompt is empty")
	}
	blocks := make([]anthropic.ContentBlockParamUnion, 0, len(images)+1)
	for i, img := range images {
		mime, ok := imageMediaType(img.MimeType, img.Data)
		if !ok || len(img.Data) == 0 {
			return "", fmt.Errorf("claude vision: image %d: unsupported type %q (JPEG, PNG, GIF, WebP only)", i, img.MimeType)
		}
		blocks = append(blocks, anthropic.NewImageBlockBase64(mime, base64.StdEncoding.EncodeToString(img.Data)))
	}
	blocks = append(blocks, anthropic.NewTextBlock(prompt))

	params := anthropic.MessageNewParams{
		Model:     anthropic.Model(v.modelID),
		MaxTokens: defaultMaxTokens,
		Messages:  []anthropic.MessageParam{anthropic.NewUserMessage(blocks...)},
	}
	if v.effort != "" {
		params.OutputConfig.Effort = v.effort
	}

	start := time.Now()
	msg, err := v.client.Messages.New(ctx, params)
	latency := time.Since(start).Milliseconds()
	if err != nil {
		v.logger.Warn("vision call failed", "model", v.modelID, "n_images", len(images), "latency_ms", latency, "err", err)
		return "", fmt.Errorf("claude vision: %w", err)
	}
	v.logger.Info("vision call", "model", v.modelID, "n_images", len(images), "latency_ms", latency,
		"stop_reason", msg.StopReason, "input_tokens", msg.Usage.InputTokens, "output_tokens", msg.Usage.OutputTokens)

	if msg.StopReason == anthropic.StopReasonRefusal {
		return "", fmt.Errorf("claude vision: refused (%s)", strings.TrimSpace(string(msg.StopDetails.Category)+" "+msg.StopDetails.Explanation))
	}
	var parts []string
	for _, b := range msg.Content {
		if t, ok := b.AsAny().(anthropic.TextBlock); ok && t.Text != "" {
			parts = append(parts, t.Text)
		}
	}
	text := strings.TrimSpace(strings.Join(parts, ""))
	if text == "" {
		return "", errors.New("claude vision: empty response")
	}
	if msg.StopReason == anthropic.StopReasonMaxTokens {
		v.logger.Warn("vision answer cut at max_tokens", "model", v.modelID, "output_tokens", msg.Usage.OutputTokens)
	}
	return text, nil
}
