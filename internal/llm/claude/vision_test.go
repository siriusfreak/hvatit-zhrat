package claude

import (
	"context"
	"encoding/base64"
	"net/http"
	"strings"
	"testing"

	"github.com/anthropics/anthropic-sdk-go/option"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

func testVision(t *testing.T, replies ...func(w http.ResponseWriter)) (*Vision, *[]map[string]any) {
	url, sent := fakeAPI(t, replies...)
	return NewVision("key", "claude-sonnet-5-5", "low", quiet, option.WithBaseURL(url), option.WithMaxRetries(0)), sent
}

func TestDescribe(t *testing.T) {
	v, sent := testVision(t, jsonReply(`{"id":"m","type":"message","role":"assistant","model":"claude-sonnet-5-5",
		"content":[{"type":"thinking","thinking":"","signature":"s"},{"type":"text","text":"\n Гречка ~200 г, "},{"type":"text","text":"котлета ~120 г. "}],
		"stop_reason":"end_turn","usage":{"input_tokens":1500,"output_tokens":20}}`))
	png := pngBytes(t)
	out, err := v.Describe(context.Background(), "Что на тарелке и сколько весит?", []domain.ImageBlob{
		{MimeType: "", Data: []byte("\xff\xd8\xff\xe0 photo")},
		{MimeType: "application/octet-stream", Data: png},
	})
	if err != nil {
		t.Fatal(err)
	}
	if out != "Гречка ~200 г, котлета ~120 г." {
		t.Fatalf("answer %q", out)
	}

	body := (*sent)[0]
	for _, k := range []string{"temperature", "top_p", "top_k", "thinking", "tools", "system"} {
		if _, ok := body[k]; ok {
			t.Errorf("%s must not be sent: %v", k, body[k])
		}
	}
	if body["model"] != "claude-sonnet-5-5" || body["output_config"].(map[string]any)["effort"] != "low" || body["max_tokens"] != float64(defaultMaxTokens) {
		t.Errorf("model/effort/max_tokens: %v %v %v", body["model"], body["output_config"], body["max_tokens"])
	}
	msgs := body["messages"].([]any)
	if len(msgs) != 1 || msgs[0].(map[string]any)["role"] != "user" {
		t.Fatalf("one user message expected: %v", msgs)
	}
	content := msgs[0].(map[string]any)["content"].([]any)
	if len(content) != 3 {
		t.Fatalf("two images and the prompt expected: %v", content)
	}
	src0 := content[0].(map[string]any)["source"].(map[string]any)
	src1 := content[1].(map[string]any)["source"].(map[string]any)
	if src0["type"] != "base64" || src0["media_type"] != "image/jpeg" || src1["media_type"] != "image/png" ||
		src1["data"] != base64.StdEncoding.EncodeToString(png) {
		t.Errorf("image blocks: %v / %v", src0["media_type"], src1["media_type"])
	}
	if last := content[2].(map[string]any); last["type"] != "text" || last["text"] != "Что на тарелке и сколько весит?" {
		t.Errorf("the prompt goes after the images: %v", last)
	}
}

func TestDescribeErrors(t *testing.T) {
	v, sent := testVision(t,
		jsonReply(`{"id":"m","type":"message","role":"assistant","model":"claude-sonnet-5-5","content":[],
			"stop_reason":"refusal","stop_details":{"type":"refusal","category":"bio","explanation":"no"},"usage":{"input_tokens":1,"output_tokens":0}}`),
		jsonReply(`{"id":"m","type":"message","role":"assistant","model":"claude-sonnet-5-5",
			"content":[{"type":"thinking","thinking":"","signature":"s"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}`),
	)
	ctx := context.Background()
	img := []domain.ImageBlob{{MimeType: "image/png", Data: pngBytes(t)}}

	if _, err := v.Describe(ctx, "x", nil); err == nil {
		t.Error("no images must fail")
	}
	if _, err := v.Describe(ctx, "  ", img); err == nil {
		t.Error("an empty prompt must fail")
	}
	if _, err := v.Describe(ctx, "x", []domain.ImageBlob{{MimeType: "image/heic", Data: []byte("....ftypheic")}}); err == nil ||
		!strings.Contains(err.Error(), "image/heic") {
		t.Errorf("HEIC must be refused before the call, got %v", err)
	}
	if len(*sent) != 0 {
		t.Fatalf("invalid input reached the API: %d requests", len(*sent))
	}
	if _, err := v.Describe(ctx, "x", img); err == nil || !strings.Contains(err.Error(), "refused (bio no)") {
		t.Errorf("refusal: %v", err)
	}
	if _, err := v.Describe(ctx, "x", img); err == nil || !strings.Contains(err.Error(), "empty") {
		t.Errorf("thinking only: %v", err)
	}
}
