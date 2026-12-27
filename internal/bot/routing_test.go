package bot

import "testing"

// People answer an attachment instead of re-sending it: they reply to their
// own PDF with «разбери ещё раз» (or just a dot). Telegram then puts the file
// on reply_to_message, and looking only at the incoming message made the bot
// answer with its generic "send me a photo" line.
func TestPdfOf(t *testing.T) {
	pdf := &Document{FileID: "f-pdf", FileName: "bon.pdf", MimeType: "application/pdf"}
	other := &Document{FileID: "f-doc", FileName: "notes.docx",
		MimeType: "application/vnd.openxmlformats-officedocument.wordprocessingml.document"}

	tests := []struct {
		name string
		msg  *Message
		want string
	}{
		{"attached here", &Message{Document: pdf}, "f-pdf"},
		{"reply to a pdf, nothing attached", &Message{Text: ".", ReplyToMessage: &Message{Document: pdf}}, "f-pdf"},
		{"own attachment wins over the reply", &Message{
			Document:       &Document{FileID: "mine", FileName: "a.pdf", MimeType: "application/pdf"},
			ReplyToMessage: &Message{Document: pdf},
		}, "mine"},
		{"plain text", &Message{Text: "съел яблоко"}, ""},
		{"reply to a text message", &Message{Text: "ещё раз", ReplyToMessage: &Message{Text: "привет"}}, ""},
		{"some other file type", &Message{Document: other}, ""},
		{"pdf by extension, octet-stream mime", &Message{
			Document: &Document{FileID: "ext", FileName: "Kassenbon.PDF", MimeType: "application/octet-stream"},
		}, "ext"},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			got := ""
			if d := pdfOf(tc.msg); d != nil {
				got = d.FileID
			}
			if got != tc.want {
				t.Fatalf("pdfOf → %q, want %q", got, tc.want)
			}
		})
	}
}

// Same story for pictures: a reply to an old photo is about that photo.
func TestPhotoFileID(t *testing.T) {
	sizes := []PhotoSize{{FileID: "small", Width: 90, Height: 90}, {FileID: "big", Width: 1280, Height: 960}}
	imgDoc := &Document{FileID: "f-img", FileName: "shot.png", MimeType: "image/png"}

	tests := []struct {
		name     string
		msg      *Message
		wantID   string
		wantMime string
	}{
		{"largest of the sizes", &Message{Photo: sizes}, "big", ""},
		{"image sent as a file", &Message{Document: imgDoc}, "f-img", "image/png"},
		{"reply to a photo", &Message{Text: "это на 3 дня", ReplyToMessage: &Message{Photo: sizes}}, "big", ""},
		{"reply to an image file", &Message{Text: "ещё", ReplyToMessage: &Message{Document: imgDoc}}, "f-img", "image/png"},
		{"own photo wins over the reply", &Message{
			Photo: []PhotoSize{{FileID: "mine", Width: 800, Height: 600}}, ReplyToMessage: &Message{Photo: sizes},
		}, "mine", ""},
		{"nothing to download", &Message{Text: "привет"}, "", ""},
		{"a pdf is not a photo", &Message{Document: &Document{FileID: "p", FileName: "a.pdf", MimeType: "application/pdf"}}, "", ""},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			id, mime := photoFileID(tc.msg)
			if id != tc.wantID || mime != tc.wantMime {
				t.Fatalf("photoFileID → (%q, %q), want (%q, %q)", id, mime, tc.wantID, tc.wantMime)
			}
		})
	}
}
