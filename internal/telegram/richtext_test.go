package telegram

import "testing"

// Rich messages are HTML, where a newline is whitespace. An announcement
// typed with blank lines between sections came out as one run-on paragraph
// because of it — this is that bug.
func TestPlainToRichHTML(t *testing.T) {
	cases := map[string]string{
		// Paragraphs and single breaks both survive.
		"первая\nвторая": "<p>первая<br/>вторая</p>",
		// A blank line has to render as a blank line: separate <p> blocks
		// are drawn with no gap by Telegram, a double <br/> is not.
		"абзац\n\nдругой":      "<p>абзац<br/><br/>другой</p>",
		"а\n\n\n\nб":           "<p>а<br/><br/>б</p>",
		"\n\nс краёв\n\n":      "<p>с краёв</p>",
		"<b>жирный</b>\nтекст": "<p><b>жирный</b><br/>текст</p>",
		// A single line still becomes a block, so anything glued in front of
		// it (a header) does not end up on the same line.
		"одна строка": "<p>одна строка</p>",
		// Nothing to do.
		"":    "",
		"   ": "   ",
	}
	for in, want := range cases {
		if got := PlainToRichHTML(in); got != want {
			t.Errorf("PlainToRichHTML(%q) = %q, want %q", in, got, want)
		}
	}

	// Content that already carries block markup owns its own layout and
	// must come through byte-for-byte — our cards rely on that.
	for _, in := range []string{
		"<h4>Заголовок</h4>\n<p>Текст</p>\n",
		"<table compact><tr><td>a</td></tr></table>\n",
		"<p>раз</p>\n<details><summary>два</summary></details>",
		"строка<br/>другая\n",
	} {
		if got := PlainToRichHTML(in); got != in {
			t.Errorf("PlainToRichHTML rewrote authored markup:\n in: %q\nout: %q", in, got)
		}
	}

	// Windows line endings behave like the rest.
	if got := PlainToRichHTML("а\r\nб"); got != "<p>а<br/>б</p>" {
		t.Errorf("CRLF: got %q", got)
	}

	// And the round trip back to classic HTML still reads as lines.
	if got := DegradeRichHTML(PlainToRichHTML("первая\nвторая")); got != "первая\nвторая" {
		t.Errorf("degrade round-trip = %q", got)
	}
}
