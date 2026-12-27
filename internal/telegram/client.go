// Package telegram is a minimal HTTP client for the Telegram Bot API.
// We only implement the methods we actually use; nothing else.
package telegram

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"mime/multipart"
	"net/http"
	"net/url"
	"regexp"
	"strconv"
	"strings"
	"time"
)

const apiBase = "https://api.telegram.org"

// Client is the only holder of the bot token: every Bot API URL carries it
// in the path, so it never leaves this package and every transport error is
// scrubbed of it before it is returned (see scrub).
type Client struct {
	token string
	base  string // API origin; tests point it at a local server
	http  *http.Client
	poll  *http.Client // long polling: no client timeout, the context bounds it
}

func NewClient(token string) *Client {
	return &Client{
		token: token,
		base:  apiBase,
		http:  &http.Client{Timeout: 30 * time.Second},
		poll:  &http.Client{},
	}
}

func (c *Client) methodURL(method string) string {
	return fmt.Sprintf("%s/bot%s/%s", c.base, c.token, method)
}

// redactedToken stands in for the bot token in error text.
const redactedToken = "<token>"

// scrub cuts the bot token out of an error's text. http.Client errors
// (*url.Error) quote the whole request URL, token included — a network blip
// used to print it straight into the pod logs. The result unwraps to the
// underlying cause and never to the URL-quoting layer, so errors.Is(err,
// context.Canceled) and the like still hold while the token stays out of
// reach of anyone who digs into the chain.
func (c *Client) scrub(err error) error {
	if err == nil || c.token == "" || !strings.Contains(err.Error(), c.token) {
		return err
	}
	var cause error
	if ue := (*url.Error)(nil); errors.As(err, &ue) && ue.Err != nil && !strings.Contains(ue.Err.Error(), c.token) {
		cause = ue.Err
	}
	return &scrubbedError{msg: strings.ReplaceAll(err.Error(), c.token, redactedToken), cause: cause}
}

type scrubbedError struct {
	msg   string
	cause error
}

func (e *scrubbedError) Error() string { return e.msg }
func (e *scrubbedError) Unwrap() error { return e.cause }

// --- updates ---

// GetUpdates long-polls the Bot API: Telegram holds the request up to
// timeoutSec and answers as soon as something arrives. The "result" array is
// decoded into out.
func (c *Client) GetUpdates(ctx context.Context, offset int64, timeoutSec int, allowed []string, out any) error {
	body, err := json.Marshal(map[string]any{
		"offset":          offset,
		"timeout":         timeoutSec,
		"allowed_updates": allowed,
	})
	if err != nil {
		return fmt.Errorf("marshal getUpdates: %w", err)
	}
	ctx, cancel := context.WithTimeout(ctx, time.Duration(timeoutSec+10)*time.Second)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, c.methodURL("getUpdates"), bytes.NewReader(body))
	if err != nil {
		return fmt.Errorf("telegram getUpdates: %w", c.scrub(err))
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := c.poll.Do(req)
	if err != nil {
		return fmt.Errorf("telegram getUpdates: %w", c.scrub(err))
	}
	defer resp.Body.Close()
	raw, err := io.ReadAll(resp.Body)
	if err != nil {
		return fmt.Errorf("telegram getUpdates: %w", c.scrub(err))
	}
	var r struct {
		OK          bool            `json:"ok"`
		Description string          `json:"description"`
		Result      json.RawMessage `json:"result"`
	}
	if err := json.Unmarshal(raw, &r); err != nil {
		return fmt.Errorf("decode getUpdates: %w (raw=%s)", err, truncate(string(raw), 200))
	}
	if !r.OK {
		return fmt.Errorf("telegram getUpdates: %s", r.Description)
	}
	return json.Unmarshal(r.Result, out)
}

// --- keyboard markup helpers ---

// Inline keyboard (attached to a specific message; clicks → callback_query).

type InlineKeyboardButton struct {
	Text         string `json:"text"`
	CallbackData string `json:"callback_data,omitempty"`
}

type InlineKeyboardMarkup struct {
	InlineKeyboard [][]InlineKeyboardButton `json:"inline_keyboard"`
}

// Reply keyboard (persistent UI under the input field; clicks → plain text
// message containing the button's label).

type KeyboardButton struct {
	Text string `json:"text"`
}

type ReplyKeyboardMarkup struct {
	Keyboard       [][]KeyboardButton `json:"keyboard"`
	ResizeKeyboard bool               `json:"resize_keyboard,omitempty"`
	IsPersistent   bool               `json:"is_persistent,omitempty"`
	Selective      bool               `json:"selective,omitempty"`
}

// ReplyKeyboardRemove hides the persistent keyboard.
type ReplyKeyboardRemove struct {
	RemoveKeyboard bool `json:"remove_keyboard"`
	Selective      bool `json:"selective,omitempty"`
}

// --- send/edit message ---

// SendMessageOptions.ReplyMarkup is `any` because Telegram lets us send one
// of several markup shapes: *InlineKeyboardMarkup, *ReplyKeyboardMarkup,
// *ReplyKeyboardRemove, etc. We only type-check at compile time via the
// helpers above.
type SendMessageOptions struct {
	ReplyToMessageID int64
	DisablePreview   bool
	ReplyMarkup      any
}

type sendMessageReq struct {
	ChatID                int64  `json:"chat_id"`
	Text                  string `json:"text"`
	ParseMode             string `json:"parse_mode,omitempty"`
	DisableWebPagePreview bool   `json:"disable_web_page_preview,omitempty"`
	ReplyToMessageID      int64  `json:"reply_to_message_id,omitempty"`
	AllowSendWithoutReply bool   `json:"allow_sending_without_reply,omitempty"`
	ReplyMarkup           any    `json:"reply_markup,omitempty"`
}

type sendMessageResp struct {
	OK     bool `json:"ok"`
	Result struct {
		MessageID int64 `json:"message_id"`
	} `json:"result"`
	Description string `json:"description"`
	Parameters  *struct {
		RetryAfter int `json:"retry_after"`
	} `json:"parameters"`
}

// SendHTML posts an HTML-formatted message and returns the new message_id.
func (c *Client) SendHTML(ctx context.Context, chatID int64, html string, opt SendMessageOptions) (int64, error) {
	req := sendMessageReq{
		ChatID:                chatID,
		Text:                  html,
		ParseMode:             "HTML",
		DisableWebPagePreview: opt.DisablePreview,
		ReplyToMessageID:      opt.ReplyToMessageID,
		AllowSendWithoutReply: opt.ReplyToMessageID != 0,
		ReplyMarkup:           opt.ReplyMarkup,
	}
	var resp sendMessageResp
	if err := c.postJSON(ctx, "sendMessage", req, &resp); err != nil {
		return 0, err
	}
	if !resp.OK {
		return 0, fmt.Errorf("telegram sendMessage: %s", resp.Description)
	}
	return resp.Result.MessageID, nil
}

// SendPlain posts a plain-text message (HTML-escaped). Useful for ack and
// error notifications where we don't want surprises.
func (c *Client) SendPlain(ctx context.Context, chatID int64, text string, opt SendMessageOptions) (int64, error) {
	return c.SendHTML(ctx, chatID, EscapeHTML(text), opt)
}

// --- rich messages (Bot API 10.1+) ---

// replyParameters is the modern replacement for reply_to_message_id that
// sendRichMessage expects.
type replyParameters struct {
	MessageID                int64 `json:"message_id"`
	AllowSendingWithoutReply bool  `json:"allow_sending_without_reply,omitempty"`
}

type richMessage struct {
	HTML string `json:"html"`
}

type sendRichMessageReq struct {
	ChatID          int64            `json:"chat_id"`
	RichMessage     richMessage      `json:"rich_message"`
	ReplyParameters *replyParameters `json:"reply_parameters,omitempty"`
	ReplyMarkup     any              `json:"reply_markup,omitempty"`
}

var (
	// Block-level markup means the caller is authoring rich HTML and owns
	// its own layout; its newlines are insignificant whitespace.
	blockTagRE  = regexp.MustCompile(`(?is)<(p|div|h[1-6]|ul|ol|li|table|tr|t[dh]|details|summary|footer|blockquote|pre|hr|br)\b`)
	blankLineRE = regexp.MustCompile(`\n\s*\n`)
)

// HasBlockMarkup reports whether the text already lays itself out with
// block-level tags, in which case its newlines are insignificant whitespace
// and nothing should be rewritten.
func HasBlockMarkup(s string) bool { return blockTagRE.MatchString(s) }

// PlainToRichHTML makes line breaks survive the rich-message dialect.
//
// Rich messages are HTML: a bare "\n" is whitespace, not a line break, so
// text written by a person — an announcement, or a model's answer — would
// otherwise arrive as one run-on paragraph.
//
// Blank lines become a DOUBLE <br/> rather than separate paragraphs. That
// is not a stylistic choice: Telegram renders consecutive <p> blocks with
// no vertical gap at all, so an announcement written in sections came out
// as a wall of text. Measured against the live renderer, "a<br/><br/>b" is
// what actually produces an empty line.
//
// Plain text always comes back wrapped in a block, single line or not, so
// that anything concatenated in front of it starts on its own line. Text
// that already carries block markup is returned untouched.
func PlainToRichHTML(s string) string {
	s = strings.ReplaceAll(s, "\r\n", "\n")
	if strings.TrimSpace(s) == "" || HasBlockMarkup(s) {
		return s
	}
	paras := make([]string, 0, 4)
	for _, para := range blankLineRE.Split(strings.Trim(s, "\n"), -1) {
		para = strings.Trim(para, "\n")
		if strings.TrimSpace(para) == "" {
			continue
		}
		paras = append(paras, strings.ReplaceAll(para, "\n", "<br/>"))
	}
	if len(paras) == 0 {
		return s
	}
	return "<p>" + strings.Join(paras, "<br/><br/>") + "</p>"
}

// SendRichHTML posts a rich message (headings, tables, lists, <details>,
// <footer>, <hr/>, …) authored in Telegram's rich-HTML dialect and returns
// the new message_id. Rich HTML is a superset of classic parse_mode=HTML, so
// plain <b>/<i>/<code> text is fine too. Limit is 32768 chars (vs 4096).
// If the server rejects it (older API / unsupported chat), the markup is
// degraded to classic HTML and sent via sendMessage instead.
func (c *Client) SendRichHTML(ctx context.Context, chatID int64, html string, opt SendMessageOptions) (int64, error) {
	req := sendRichMessageReq{
		ChatID: chatID,
		// Line breaks in hand-written text would otherwise be swallowed by
		// the HTML dialect; the classic fallback below needs no such help.
		RichMessage: richMessage{HTML: PlainToRichHTML(html)},
		ReplyMarkup: opt.ReplyMarkup,
	}
	if opt.ReplyToMessageID != 0 {
		req.ReplyParameters = &replyParameters{MessageID: opt.ReplyToMessageID, AllowSendingWithoutReply: true}
	}
	var resp sendMessageResp
	err := c.postJSON(ctx, "sendRichMessage", req, &resp)
	if err == nil && resp.OK {
		return resp.Result.MessageID, nil
	}
	return c.SendHTML(ctx, chatID, DegradeRichHTML(html), opt)
}

// SendRichDraft streams an ephemeral "in progress" bubble via
// sendRichMessageDraft (private chats only). Re-sending with the same
// draftID animates the update. The bubble disappears ~30s after the last
// update or as soon as the bot sends a real message — so always follow up
// with SendRichHTML/SendHTML for the final answer.
func (c *Client) SendRichDraft(ctx context.Context, chatID, draftID int64, html string, canStop bool) error {
	var resp struct {
		OK          bool   `json:"ok"`
		Description string `json:"description"`
	}
	req := map[string]any{
		"chat_id":      chatID,
		"draft_id":     draftID,
		"rich_message": richMessage{HTML: html},
	}
	if canStop {
		req["can_stop"] = true
	}
	if err := c.postJSON(ctx, "sendRichMessageDraft", req, &resp); err != nil {
		return err
	}
	if !resp.OK {
		return fmt.Errorf("telegram sendRichMessageDraft: %s", resp.Description)
	}
	return nil
}

var richDegradeRules = []struct {
	re *regexp.Regexp
	to string
}{
	{regexp.MustCompile(`(?is)<h[1-6][^>]*>`), "<b>"},
	{regexp.MustCompile(`(?is)</h[1-6]>`), "</b>\n"},
	{regexp.MustCompile(`(?is)<summary[^>]*>`), "<b>"},
	{regexp.MustCompile(`(?is)</summary>`), "</b>\n"},
	{regexp.MustCompile(`(?is)<details[^>]*>|</details>|<footer[^>]*>|</footer>|<table[^>]*>|</table>|<thead>|</thead>|<tbody>|</tbody>|<caption[^>]*>|</caption>`), ""},
	{regexp.MustCompile(`(?is)<tr[^>]*>`), ""},
	{regexp.MustCompile(`(?is)</tr>`), "\n"},
	{regexp.MustCompile(`(?is)</t[dh]>`), "  "},
	{regexp.MustCompile(`(?is)<t[dh][^>]*>`), ""},
	{regexp.MustCompile(`(?is)<ul[^>]*>|</ul>|<ol[^>]*>|</ol>`), "\n"},
	{regexp.MustCompile(`(?is)<li[^>]*>`), "• "},
	{regexp.MustCompile(`(?is)</li>`), "\n"},
	{regexp.MustCompile(`(?is)<p[^>]*>`), ""},
	{regexp.MustCompile(`(?is)</p>`), "\n"},
	{regexp.MustCompile(`(?is)<br\s*/?>`), "\n"},
	{regexp.MustCompile(`(?is)<hr\s*/?>`), "\n———\n"},
	{regexp.MustCompile(`(?is)<mark>`), "<b>"},
	{regexp.MustCompile(`(?is)</mark>`), "</b>"},
}

var multiNewline = regexp.MustCompile(`\n{3,}`)

// DegradeRichHTML rewrites rich-only markup (headings, tables, lists,
// details, footer, hr, p, br, mark) into something classic parse_mode=HTML
// accepts while keeping the text readable. Best-effort, fallback path only.
func DegradeRichHTML(s string) string {
	for _, r := range richDegradeRules {
		s = r.re.ReplaceAllString(s, r.to)
	}
	return strings.TrimSpace(multiNewline.ReplaceAllString(s, "\n\n"))
}

// SendChatAction shows the "typing..." indicator (action="typing") and similar.
// Lasts ~5 seconds; call again for longer operations.
func (c *Client) SendChatAction(ctx context.Context, chatID int64, action string) error {
	var resp struct {
		OK          bool   `json:"ok"`
		Description string `json:"description"`
	}
	return c.postJSON(ctx, "sendChatAction", map[string]any{
		"chat_id": chatID,
		"action":  action,
	}, &resp)
}

// EditMessageReplyMarkup replaces the inline keyboard on an existing message
// (without touching the text). Pass markup=nil to remove the buttons.
func (c *Client) EditMessageReplyMarkup(ctx context.Context, chatID, messageID int64, markup *InlineKeyboardMarkup) error {
	req := map[string]any{
		"chat_id":    chatID,
		"message_id": messageID,
	}
	if markup != nil {
		req["reply_markup"] = markup
	} else {
		req["reply_markup"] = InlineKeyboardMarkup{InlineKeyboard: [][]InlineKeyboardButton{}}
	}
	var resp struct {
		OK          bool   `json:"ok"`
		Description string `json:"description"`
	}
	if err := c.postJSON(ctx, "editMessageReplyMarkup", req, &resp); err != nil {
		return err
	}
	if !resp.OK {
		return fmt.Errorf("telegram editMessageReplyMarkup: %s", resp.Description)
	}
	return nil
}

// SendMessageDraft streams a "thinking" preview bubble (Bot API 9.5+). It is
// NOT a persisted message — Telegram shows it as a live draft/typing preview
// and replaces it when the bot finally sends a real message. Call repeatedly
// with updated text to show progress. Errors are the caller's to ignore: on
// older Bot API servers this method simply doesn't exist and we fall back to
// the plain "typing" chat action.
func (c *Client) SendMessageDraft(ctx context.Context, chatID int64, html string) error {
	var resp struct {
		OK          bool   `json:"ok"`
		Description string `json:"description"`
	}
	if err := c.postJSON(ctx, "sendMessageDraft", map[string]any{
		"chat_id":    chatID,
		"text":       html,
		"parse_mode": "HTML",
	}, &resp); err != nil {
		return err
	}
	if !resp.OK {
		return fmt.Errorf("telegram sendMessageDraft: %s", resp.Description)
	}
	return nil
}

// ClearMessageDraft removes the thinking bubble (Bot API 10.0+ allows empty
// text). Best-effort — ignore the error if the server is older.
func (c *Client) ClearMessageDraft(ctx context.Context, chatID int64) error {
	return c.SendMessageDraft(ctx, chatID, "")
}

// EditMessageText replaces the text (and optionally the inline keyboard) of an
// existing message. Used for the live "thinking…" placeholder that morphs into
// the final answer. Pass markup=nil to leave the existing keyboard untouched.
func (c *Client) EditMessageText(ctx context.Context, chatID, messageID int64, html string, markup *InlineKeyboardMarkup) error {
	req := map[string]any{
		"chat_id":                  chatID,
		"message_id":               messageID,
		"text":                     html,
		"parse_mode":               "HTML",
		"disable_web_page_preview": true,
	}
	if markup != nil {
		req["reply_markup"] = markup
	}
	var resp struct {
		OK          bool   `json:"ok"`
		Description string `json:"description"`
	}
	if err := c.postJSON(ctx, "editMessageText", req, &resp); err != nil {
		return err
	}
	if !resp.OK {
		return fmt.Errorf("telegram editMessageText: %s", resp.Description)
	}
	return nil
}

// AnswerCallbackQuery dismisses the spinner on the user's pressed button.
// Always call within ~10s of a callback_query or the client UI hangs.
func (c *Client) AnswerCallbackQuery(ctx context.Context, callbackQueryID, text string) error {
	req := map[string]any{"callback_query_id": callbackQueryID}
	if text != "" {
		req["text"] = text
	}
	var resp struct {
		OK          bool   `json:"ok"`
		Description string `json:"description"`
	}
	return c.postJSON(ctx, "answerCallbackQuery", req, &resp)
}

// --- photos ---

// SendPhoto uploads an image and posts it with an HTML caption (≤1024
// characters). Returns the new message_id.
func (c *Client) SendPhoto(ctx context.Context, chatID int64, photo []byte, filename, captionHTML string, opt SendMessageOptions) (int64, error) {
	fields := map[string]string{
		"chat_id":    strconv.FormatInt(chatID, 10),
		"caption":    captionHTML,
		"parse_mode": "HTML",
	}
	if opt.ReplyToMessageID != 0 {
		rp, err := json.Marshal(replyParameters{MessageID: opt.ReplyToMessageID, AllowSendingWithoutReply: true})
		if err != nil {
			return 0, fmt.Errorf("marshal reply_parameters: %w", err)
		}
		fields["reply_parameters"] = string(rp)
	}
	if opt.ReplyMarkup != nil {
		m, err := json.Marshal(opt.ReplyMarkup)
		if err != nil {
			return 0, fmt.Errorf("marshal reply_markup: %w", err)
		}
		fields["reply_markup"] = string(m)
	}
	var resp sendMessageResp
	if err := c.postMultipart(ctx, "sendPhoto", fields, "photo", filename, photo, &resp); err != nil {
		return 0, err
	}
	if !resp.OK {
		return 0, fmt.Errorf("telegram sendPhoto: %s", resp.Description)
	}
	return resp.Result.MessageID, nil
}

// EditMessagePhoto swaps the picture of an existing photo message in place,
// together with its caption and inline keyboard (markup=nil drops the
// keyboard — editMessageMedia does not keep the old one).
func (c *Client) EditMessagePhoto(ctx context.Context, chatID, messageID int64, photo []byte, filename, captionHTML string, markup *InlineKeyboardMarkup) error {
	media, err := json.Marshal(map[string]string{
		"type":       "photo",
		"media":      "attach://photo",
		"caption":    captionHTML,
		"parse_mode": "HTML",
	})
	if err != nil {
		return fmt.Errorf("marshal media: %w", err)
	}
	fields := map[string]string{
		"chat_id":    strconv.FormatInt(chatID, 10),
		"message_id": strconv.FormatInt(messageID, 10),
		"media":      string(media),
	}
	if markup != nil {
		m, err := json.Marshal(markup)
		if err != nil {
			return fmt.Errorf("marshal reply_markup: %w", err)
		}
		fields["reply_markup"] = string(m)
	}
	var resp struct {
		OK          bool   `json:"ok"`
		Description string `json:"description"`
	}
	if err := c.postMultipart(ctx, "editMessageMedia", fields, "photo", filename, photo, &resp); err != nil {
		return err
	}
	if !resp.OK {
		return fmt.Errorf("telegram editMessageMedia: %s", resp.Description)
	}
	return nil
}

// --- file download ---

type getFileResp struct {
	OK     bool `json:"ok"`
	Result struct {
		FilePath string `json:"file_path"`
		FileSize int64  `json:"file_size"`
	} `json:"result"`
	Description string `json:"description"`
}

// DownloadFile fetches the bytes of the file referenced by fileID. We do
// getFile → GET /file/bot{TOKEN}/{file_path} in one go.
func (c *Client) DownloadFile(ctx context.Context, fileID string) ([]byte, string, error) {
	var resp getFileResp
	if err := c.postJSON(ctx, "getFile", map[string]any{"file_id": fileID}, &resp); err != nil {
		return nil, "", err
	}
	if !resp.OK || resp.Result.FilePath == "" {
		return nil, "", fmt.Errorf("telegram getFile: %s", resp.Description)
	}
	fileURL := fmt.Sprintf("%s/file/bot%s/%s", c.base, c.token, resp.Result.FilePath)
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, fileURL, nil)
	if err != nil {
		return nil, "", fmt.Errorf("download file: %w", c.scrub(err))
	}
	httpResp, err := c.http.Do(req)
	if err != nil {
		return nil, "", fmt.Errorf("download file: %w", c.scrub(err))
	}
	defer httpResp.Body.Close()
	if httpResp.StatusCode/100 != 2 {
		body, _ := io.ReadAll(io.LimitReader(httpResp.Body, 512))
		return nil, "", fmt.Errorf("download file %d: %s", httpResp.StatusCode, string(body))
	}
	data, err := io.ReadAll(httpResp.Body)
	if err != nil {
		return nil, "", fmt.Errorf("download file: %w", c.scrub(err))
	}
	return data, mimeFromPath(resp.Result.FilePath), nil
}

// --- low-level POST helpers ---

func (c *Client) postJSON(ctx context.Context, method string, body, out any) error {
	data, err := json.Marshal(body)
	if err != nil {
		return fmt.Errorf("marshal %s: %w", method, err)
	}
	return c.post(ctx, method, "application/json", data, out)
}

// postMultipart sends form fields plus one file — the only way to upload
// bytes rather than point Telegram at a URL.
func (c *Client) postMultipart(ctx context.Context, method string, fields map[string]string, fileField, filename string, file []byte, out any) error {
	var buf bytes.Buffer
	w := multipart.NewWriter(&buf)
	for k, v := range fields {
		if err := w.WriteField(k, v); err != nil {
			return fmt.Errorf("%s: form field %s: %w", method, k, err)
		}
	}
	fw, err := w.CreateFormFile(fileField, filename)
	if err != nil {
		return fmt.Errorf("%s: form file: %w", method, err)
	}
	if _, err := fw.Write(file); err != nil {
		return fmt.Errorf("%s: form file: %w", method, err)
	}
	if err := w.Close(); err != nil {
		return fmt.Errorf("%s: form: %w", method, err)
	}
	return c.post(ctx, method, w.FormDataContentType(), buf.Bytes(), out)
}

// post sends a prepared body, retrying on 429 as Telegram asks.
func (c *Client) post(ctx context.Context, method, contentType string, data []byte, out any) error {
	endpoint := c.methodURL(method)

	const maxRetries = 3
	for attempt := 0; attempt < maxRetries; attempt++ {
		req, err := http.NewRequestWithContext(ctx, http.MethodPost, endpoint, bytes.NewReader(data))
		if err != nil {
			return fmt.Errorf("telegram %s: %w", method, c.scrub(err))
		}
		req.Header.Set("Content-Type", contentType)
		resp, err := c.http.Do(req)
		if err != nil {
			return fmt.Errorf("telegram %s: %w", method, c.scrub(err))
		}
		raw, _ := io.ReadAll(resp.Body)
		resp.Body.Close()

		// Decode regardless of status so we can read retry_after on 429s.
		if out != nil {
			_ = json.Unmarshal(raw, out)
		}
		if resp.StatusCode == http.StatusTooManyRequests {
			var probe struct {
				Parameters *struct {
					RetryAfter int `json:"retry_after"`
				} `json:"parameters"`
			}
			_ = json.Unmarshal(raw, &probe)
			wait := 2 * time.Second
			if probe.Parameters != nil && probe.Parameters.RetryAfter > 0 {
				wait = time.Duration(probe.Parameters.RetryAfter) * time.Second
			}
			select {
			case <-ctx.Done():
				return ctx.Err()
			case <-time.After(wait):
				continue
			}
		}
		if resp.StatusCode/100 != 2 {
			return fmt.Errorf("telegram %s: status %d, body=%s", method, resp.StatusCode, truncate(string(raw), 256))
		}
		return nil
	}
	return fmt.Errorf("telegram %s: exhausted retries", method)
}

func mimeFromPath(p string) string {
	p = strings.ToLower(p)
	switch {
	case strings.HasSuffix(p, ".jpg"), strings.HasSuffix(p, ".jpeg"):
		return "image/jpeg"
	case strings.HasSuffix(p, ".png"):
		return "image/png"
	case strings.HasSuffix(p, ".webp"):
		return "image/webp"
	case strings.HasSuffix(p, ".pdf"):
		return "application/pdf"
	default:
		return "image/jpeg"
	}
}

// EscapeHTML escapes the three characters Telegram's HTML parse mode requires
// outside of tags. We never produce attribute text so this is enough.
func EscapeHTML(s string) string {
	r := strings.NewReplacer(
		"&", "&amp;",
		"<", "&lt;",
		">", "&gt;",
	)
	return r.Replace(s)
}

func truncate(s string, n int) string {
	if len(s) <= n {
		return s
	}
	return s[:n] + "…"
}
