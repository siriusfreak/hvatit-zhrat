package bot

import "strings"

// Subset of the Telegram getUpdates payload we actually use. Documented at
// https://core.telegram.org/bots/api — we hand-roll the types to avoid
// pulling in a wrapper library.

type Update struct {
	UpdateID      int64          `json:"update_id"`
	Message       *Message       `json:"message,omitempty"`
	EditedMessage *Message       `json:"edited_message,omitempty"`
	ChannelPost   *Message       `json:"channel_post,omitempty"`
	CallbackQuery *CallbackQuery `json:"callback_query,omitempty"`
}

// firstMessage returns whichever Message field is present in the Update.
func (u *Update) firstMessage() *Message {
	switch {
	case u.Message != nil:
		return u.Message
	case u.EditedMessage != nil:
		return u.EditedMessage
	case u.ChannelPost != nil:
		return u.ChannelPost
	}
	return nil
}

type Message struct {
	MessageID       int64       `json:"message_id"`
	From            *User       `json:"from,omitempty"`
	Chat            Chat        `json:"chat"`
	Date            int64       `json:"date"`
	Text            string      `json:"text,omitempty"`
	Caption         string      `json:"caption,omitempty"`
	Photo           []PhotoSize `json:"photo,omitempty"`
	MediaGroupID    string      `json:"media_group_id,omitempty"`
	Entities        []Entity    `json:"entities,omitempty"`
	CaptionEntities []Entity    `json:"caption_entities,omitempty"`
	// Document is a file attachment: an image the user sent "as a file", or
	// a PDF (which in this bot means an electronic store receipt).
	Document *Document `json:"document,omitempty"`
	// Voice is a recorded voice note (OGG/Opus), Audio a music/audio file,
	// VideoNote a round video. All three are speech we can transcribe.
	Voice     *Voice `json:"voice,omitempty"`
	Audio     *Audio `json:"audio,omitempty"`
	VideoNote *Voice `json:"video_note,omitempty"`
	// ReplyToMessage is the message this one replies to (Telegram fills it
	// when the user uses the in-app Reply gesture). We use it to route edits
	// back to the meal a bot reply was about.
	ReplyToMessage *Message `json:"reply_to_message,omitempty"`

	// receiptReplyChecked: this reply to a receipt message was already read
	// as "not a correction" and is being routed again as an ordinary one.
	receiptReplyChecked bool
}

// Document is a file attachment. MimeType and FileName are client-supplied
// and both may be missing, so callers check them together.
type Document struct {
	FileID       string `json:"file_id"`
	FileUniqueID string `json:"file_unique_id"`
	FileName     string `json:"file_name,omitempty"`
	MimeType     string `json:"mime_type,omitempty"`
	FileSize     int64  `json:"file_size,omitempty"`
}

// Voice is a voice note or a round video — both are just speech to us.
type Voice struct {
	FileID   string `json:"file_id"`
	Duration int    `json:"duration"`
	MimeType string `json:"mime_type,omitempty"`
	FileSize int64  `json:"file_size,omitempty"`
}

// Audio is an audio file, which unlike a voice note carries a name.
type Audio struct {
	FileID   string `json:"file_id"`
	Duration int    `json:"duration"`
	MimeType string `json:"mime_type,omitempty"`
	FileName string `json:"file_name,omitempty"`
	FileSize int64  `json:"file_size,omitempty"`
}

// IsPDF reports whether the attachment is a PDF, by declared type or by
// extension (Telegram Desktop sometimes sends application/octet-stream).
func (d *Document) IsPDF() bool {
	if d == nil {
		return false
	}
	return strings.EqualFold(d.MimeType, "application/pdf") ||
		strings.HasSuffix(strings.ToLower(d.FileName), ".pdf")
}

// IsImage reports whether the attachment is a picture sent as a file
// (uncompressed photo, screenshot of a delivery order, …).
func (d *Document) IsImage() bool {
	if d == nil {
		return false
	}
	if strings.HasPrefix(strings.ToLower(d.MimeType), "image/") {
		return true
	}
	name := strings.ToLower(d.FileName)
	for _, ext := range []string{".jpg", ".jpeg", ".png", ".webp", ".heic"} {
		if strings.HasSuffix(name, ext) {
			return true
		}
	}
	return false
}

type User struct {
	ID        int64  `json:"id"`
	IsBot     bool   `json:"is_bot"`
	FirstName string `json:"first_name,omitempty"`
	Username  string `json:"username,omitempty"`
}

type Chat struct {
	ID   int64  `json:"id"`
	Type string `json:"type"`
}

type PhotoSize struct {
	FileID       string `json:"file_id"`
	FileUniqueID string `json:"file_unique_id"`
	Width        int    `json:"width"`
	Height       int    `json:"height"`
	FileSize     int64  `json:"file_size,omitempty"`
}

type Entity struct {
	Type   string `json:"type"`
	Offset int    `json:"offset"`
	Length int    `json:"length"`
	URL    string `json:"url,omitempty"`
}

type CallbackQuery struct {
	ID      string   `json:"id"`
	From    User     `json:"from"`
	Message *Message `json:"message,omitempty"`
	Data    string   `json:"data,omitempty"`
}

// LargestPhoto returns the highest-resolution PhotoSize in the array (last
// element by Telegram convention) or the zero value if no photos.
func LargestPhoto(p []PhotoSize) PhotoSize {
	if len(p) == 0 {
		return PhotoSize{}
	}
	best := p[0]
	for _, ps := range p[1:] {
		if int64(ps.Width)*int64(ps.Height) > int64(best.Width)*int64(best.Height) {
			best = ps
		}
	}
	return best
}
