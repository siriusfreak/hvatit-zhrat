package bot

import "testing"

// Three kinds of message carry speech, and each needs a filename the
// transcription server can pick a decoder from.
func TestSpeechIn(t *testing.T) {
	cases := []struct {
		name     string
		msg      *Message
		wantID   string
		wantFile string
		wantSecs int
	}{
		{"voice note", &Message{Voice: &Voice{FileID: "v1", Duration: 12}}, "v1", "voice.ogg", 12},
		{"round video", &Message{VideoNote: &Voice{FileID: "n1", Duration: 5}}, "n1", "note.mp4", 5},
		{"audio file keeps its name", &Message{Audio: &Audio{FileID: "a1", Duration: 90, FileName: "запись.m4a"}}, "a1", "запись.m4a", 90},
		{"audio without a name", &Message{Audio: &Audio{FileID: "a2", Duration: 3}}, "a2", "audio.mp3", 3},
		{"a voice note wins over an audio file", &Message{
			Voice: &Voice{FileID: "v", Duration: 1}, Audio: &Audio{FileID: "a", Duration: 2},
		}, "v", "voice.ogg", 1},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			id, file, secs, ok := speechIn(tc.msg)
			if !ok || id != tc.wantID || file != tc.wantFile || secs != tc.wantSecs {
				t.Fatalf("speechIn = (%q, %q, %d, %v), want (%q, %q, %d, true)",
					id, file, secs, ok, tc.wantID, tc.wantFile, tc.wantSecs)
			}
		})
	}

	// Messages with no speech in them must pass straight through.
	for _, msg := range []*Message{
		{Text: "съел яблоко"},
		{Photo: []PhotoSize{{FileID: "p"}}},
		{Document: &Document{FileID: "d", FileName: "bon.pdf"}},
		{Voice: &Voice{Duration: 5}}, // present but with no file to fetch
		{},
	} {
		if id, _, _, ok := speechIn(msg); ok {
			t.Errorf("speechIn found audio %q where there is none: %+v", id, msg)
		}
	}
}
