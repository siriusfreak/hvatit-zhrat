package telegram

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
)

// Charts go up as files, not URLs. The multipart body has to carry every
// field Telegram reads with the PNG bytes untouched, and editMessageMedia has
// to point its media at the attached part — a mistake in either only shows
// up as a dead button in the chat.
func TestPhotoUploads(t *testing.T) {
	type call struct {
		method   string
		fields   map[string]string
		file     []byte
		filename string
	}
	var (
		mu    sync.Mutex
		calls []call
	)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if err := r.ParseMultipartForm(1 << 20); err != nil {
			t.Errorf("not a multipart form: %v", err)
			http.Error(w, "bad", http.StatusBadRequest)
			return
		}
		c := call{method: strings.TrimPrefix(r.URL.Path, "/botTOKEN/"), fields: map[string]string{}}
		for k, v := range r.MultipartForm.Value {
			c.fields[k] = v[0]
		}
		if f, hdr, err := r.FormFile("photo"); err == nil {
			c.file, _ = io.ReadAll(f)
			c.filename = hdr.Filename
			f.Close()
		}
		mu.Lock()
		calls = append(calls, c)
		mu.Unlock()
		_, _ = w.Write([]byte(`{"ok":true,"result":{"message_id":42}}`))
	}))
	defer srv.Close()

	c := &Client{token: "TOKEN", base: srv.URL, http: srv.Client()}
	png := []byte("\x89PNG\r\n\x1a\nnot really")
	kb := &InlineKeyboardMarkup{InlineKeyboard: [][]InlineKeyboardButton{{{Text: "Месяц", CallbackData: "progress:1m"}}}}
	ctx := context.Background()

	id, err := c.SendPhoto(ctx, 7, png, "progress.png", "<b>Неделя</b>", SendMessageOptions{ReplyToMessageID: 5, ReplyMarkup: kb})
	if err != nil || id != 42 {
		t.Fatalf("SendPhoto = %d, %v", id, err)
	}
	if err := c.EditMessagePhoto(ctx, 7, 42, png, "progress.png", "<b>Месяц</b>", kb); err != nil {
		t.Fatalf("EditMessagePhoto: %v", err)
	}
	if len(calls) != 2 {
		t.Fatalf("want 2 requests, got %d", len(calls))
	}

	send := calls[0]
	if send.method != "sendPhoto" || send.fields["chat_id"] != "7" || send.fields["caption"] != "<b>Неделя</b>" ||
		send.fields["parse_mode"] != "HTML" {
		t.Errorf("sendPhoto fields: %s %v", send.method, send.fields)
	}
	if !strings.Contains(send.fields["reply_markup"], `"callback_data":"progress:1m"`) {
		t.Errorf("reply_markup: %s", send.fields["reply_markup"])
	}
	var rp replyParameters
	if err := json.Unmarshal([]byte(send.fields["reply_parameters"]), &rp); err != nil || rp.MessageID != 5 {
		t.Errorf("reply_parameters: %s (%v)", send.fields["reply_parameters"], err)
	}

	edit := calls[1]
	if edit.method != "editMessageMedia" || edit.fields["chat_id"] != "7" || edit.fields["message_id"] != "42" {
		t.Errorf("editMessageMedia fields: %s %v", edit.method, edit.fields)
	}
	var media map[string]string
	if err := json.Unmarshal([]byte(edit.fields["media"]), &media); err != nil {
		t.Fatalf("media is not JSON: %q", edit.fields["media"])
	}
	if media["type"] != "photo" || media["media"] != "attach://photo" || media["caption"] != "<b>Месяц</b>" || media["parse_mode"] != "HTML" {
		t.Errorf("media: %v", media)
	}

	for _, c := range calls {
		if !bytes.Equal(c.file, png) || c.filename != "progress.png" {
			t.Errorf("%s: file part %q (%d bytes), want the PNG untouched", c.method, c.filename, len(c.file))
		}
	}
}
