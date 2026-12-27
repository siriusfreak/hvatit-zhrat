package telegram

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"testing"
	"time"
)

// A fake, but shaped like the real thing.
const testToken = "123456789:AAF-not-a-real-token_xyz"

func testClient(base string) *Client {
	return &Client{token: testToken, base: base, http: &http.Client{Timeout: 5 * time.Second}, poll: &http.Client{}}
}

// mustNotLeak fails when the token is in the error's text or can be dug out
// of its chain: the URL-quoting *url.Error must not be reachable.
func mustNotLeak(t *testing.T, what string, err error) {
	t.Helper()
	if err == nil {
		t.Fatalf("%s: want an error", what)
	}
	if strings.Contains(err.Error(), testToken) {
		t.Errorf("%s: the token is in the error text: %q", what, err.Error())
	}
	var ue *url.Error
	if errors.As(err, &ue) && strings.Contains(ue.URL, testToken) {
		t.Errorf("%s: the token is reachable through the error chain", what)
	}
}

// Every Bot API URL carries the token; when the network fails, Go quotes the
// URL in the error and the bot logs it. None of that may show the token.
func TestTransportErrorsHideToken(t *testing.T) {
	srv := httptest.NewServer(http.NotFoundHandler())
	srv.Close() // connection refused from here on
	c := testClient(srv.URL)
	ctx := context.Background()

	_, err := c.SendHTML(ctx, 1, "x", SendMessageOptions{})
	mustNotLeak(t, "sendMessage", err)
	if !strings.Contains(err.Error(), "sendMessage") || !strings.Contains(err.Error(), redactedToken) {
		t.Errorf("the error should still say what failed and where: %q", err.Error())
	}

	_, err = c.SendPhoto(ctx, 1, []byte("png"), "p.png", "", SendMessageOptions{})
	mustNotLeak(t, "sendPhoto", err)

	var ups []map[string]any
	mustNotLeak(t, "getUpdates", c.GetUpdates(ctx, 0, 1, nil, &ups))

	_, _, err = c.DownloadFile(ctx, "file-id")
	mustNotLeak(t, "getFile", err)
}

// The file itself is fetched from a second URL with the token in it; a
// connection dropped mid-download must not print it either.
func TestDownloadFailureHidesToken(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if strings.HasSuffix(r.URL.Path, "/getFile") {
			_, _ = w.Write([]byte(`{"ok":true,"result":{"file_path":"photos/a.jpg"}}`))
			return
		}
		conn, _, err := w.(http.Hijacker).Hijack()
		if err == nil {
			conn.Close() // no response at all
		}
	}))
	defer srv.Close()

	_, _, err := testClient(srv.URL).DownloadFile(context.Background(), "file-id")
	mustNotLeak(t, "file download", err)
}

// Scrubbing cleans the text, not the meaning: shutdown still sees its own
// cancellation, and a normal poll still decodes.
func TestScrubKeepsTheCause(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = w.Write([]byte(`{"ok":true,"result":[{"update_id":5},{"update_id":6}]}`))
	}))
	defer srv.Close()
	c := testClient(srv.URL)

	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	_, err := c.SendHTML(ctx, 1, "x", SendMessageOptions{})
	mustNotLeak(t, "cancelled send", err)
	if !errors.Is(err, context.Canceled) {
		t.Errorf("cancellation is no longer detectable: %v", err)
	}

	var ups []struct {
		UpdateID int64 `json:"update_id"`
	}
	if err := c.GetUpdates(context.Background(), 0, 1, nil, &ups); err != nil || len(ups) != 2 || ups[1].UpdateID != 6 {
		t.Errorf("GetUpdates = %v, %+v", err, ups)
	}
}
