package whisper

import (
	"bytes"
	"context"
	"crypto/sha256"
	"io"
	"log/slog"
	"mime"
	"mime/multipart"
	"net/http"
	"net/http/httptest"
	"runtime"
	"strconv"
	"testing"
)

// The form whisper gets is the one it always got — the recording as the "file" part, the fields next to
// it, a Content-Length — but the client no longer copies the recording into a second buffer.
func TestTranscribeStreamsTheRecording(t *testing.T) {
	audio := bytes.Repeat([]byte("OggS-voice-"), 1<<20) // 11 MiB
	want := sha256.Sum256(audio)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/v1/audio/transcriptions" || r.Header.Get("Content-Length") != strconv.FormatInt(r.ContentLength, 10) || r.ContentLength <= int64(len(audio)) {
			http.Error(w, "bad request line or length", http.StatusBadRequest)
			return
		}
		_, params, err := mime.ParseMediaType(r.Header.Get("Content-Type"))
		if err != nil {
			http.Error(w, err.Error(), http.StatusBadRequest)
			return
		}
		mr := multipart.NewReader(r.Body, params["boundary"])
		fields := map[string]string{}
		var got [32]byte
		var name string
		for {
			p, err := mr.NextPart()
			if err == io.EOF {
				break
			}
			if err != nil {
				http.Error(w, err.Error(), http.StatusBadRequest)
				return
			}
			if p.FormName() == "file" {
				h := sha256.New()
				_, _ = io.Copy(h, p)
				copy(got[:], h.Sum(nil))
				name = p.FileName()
				continue
			}
			v, _ := io.ReadAll(p)
			fields[p.FormName()] = string(v)
		}
		if got != want || name != "voice.m4a" || fields["model"] != "whisper-x" || fields["language"] != "ru" || fields["response_format"] != "json" {
			http.Error(w, "form mismatch", http.StatusBadRequest)
			return
		}
		_, _ = io.WriteString(w, `{"text":" гречка "}`)
	}))
	defer srv.Close()
	c := New(Config{BaseURL: srv.URL + "/v1", Model: "whisper-x", Language: "ru"}, slog.New(slog.DiscardHandler))

	runtime.GC()
	var before, after runtime.MemStats
	runtime.ReadMemStats(&before)
	text, err := c.Transcribe(context.Background(), audio, "voice.m4a")
	runtime.ReadMemStats(&after)
	if err != nil || text != "гречка" {
		t.Fatalf("transcribe: %q %v", text, err)
	}
	if alloc := after.TotalAlloc - before.TotalAlloc; alloc > uint64(len(audio))/2 {
		t.Errorf("the client and the test server allocated %d MiB for an %d MiB recording", alloc>>20, len(audio)>>20)
	}
}
