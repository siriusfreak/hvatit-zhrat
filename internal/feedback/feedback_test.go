package feedback

import (
	"encoding/json"
	"errors"
	"os"
	"strings"
	"testing"
	"unicode/utf8"
)

// The golden cases are shared with hz-core::diag::scrub: both scrubbers must give exactly these answers. The
// format is the same in both files: "out" is the scrubbed line, null when the line is dropped.
func TestScrubGolden(t *testing.T) {
	for _, path := range []string{"testdata/scrub_golden.json", "../../app/crates/hz-core/src/diag/scrub_golden.json"} {
		data, err := os.ReadFile(path)
		if errors.Is(err, os.ErrNotExist) && strings.HasPrefix(path, "../") {
			t.Logf("%s: not in this checkout", path)
			continue
		}
		if err != nil {
			t.Fatal(err)
		}
		var cases []struct {
			In  string  `json:"in"`
			Out *string `json:"out"`
		}
		if err := json.Unmarshal(data, &cases); err != nil {
			t.Fatalf("%s: %v", path, err)
		}
		if len(cases) < 20 {
			t.Fatalf("%s: only %d golden cases", path, len(cases))
		}
		for _, c := range cases {
			out, keep := Scrub(c.In)
			switch {
			case c.Out == nil && keep:
				t.Errorf("%s: Scrub(%q) = %q, want it dropped", path, c.In, out)
			case c.Out != nil && (!keep || out != *c.Out):
				t.Errorf("%s: Scrub(%q) = %q (kept %v), want %q", path, c.In, out, keep, *c.Out)
			}
			// A second pass changes nothing: the server scrubs what the app scrubbed already.
			if again, _ := Scrub(out); keep && again != out {
				t.Errorf("Scrub is not idempotent on %q: %q", out, again)
			}
		}
	}
}

func TestScrubCutsLongLines(t *testing.T) {
	out, keep := Scrub(strings.Repeat("слово ", 100))
	if !keep || utf8.RuneCountInString(out) != MaxLogLineRunes || !strings.HasSuffix(out, "…") {
		t.Fatalf("long line: %d runes, %v: %q", utf8.RuneCountInString(out), keep, out)
	}
}

func TestClientIDAndText(t *testing.T) {
	for id, ok := range map[string]bool{
		"3f2a1b4c-9d8e-4f00-a1b2-c3d4e5f60718": true,
		"abc":                                  true,
		"":                                     false,
		"has space":                            false,
		"slash/no":                             false,
		strings.Repeat("a", 65):                false,
		strings.Repeat("a", 64):                true,
		"кириллица":                            false,
	} {
		if ValidClientID(id) != ok {
			t.Errorf("ValidClientID(%q) != %v", id, ok)
		}
	}
	if s, p := NormalizeText("  \r\n "); p != TextEmpty || s != "" {
		t.Errorf("blank text: %q %v", s, p)
	}
	if s, p := NormalizeText(" Не грузится\r\nфото\x00 "); p != TextOK || s != "Не грузится\nфото" {
		t.Errorf("normalised: %q %v", s, p)
	}
	if _, p := NormalizeText(strings.Repeat("я", MaxTextRunes)); p != TextOK {
		t.Errorf("4000 characters are fine: %v", p)
	}
	if _, p := NormalizeText(strings.Repeat("я", MaxTextRunes+1)); p != TextTooLong {
		t.Errorf("4001 characters: %v", p)
	}
}

func TestServerURLAndScreen(t *testing.T) {
	for in, want := range map[string]string{
		"https://user:pw@Food.Example.org:8443/api?x=1": "https://Food.Example.org:8443",
		"HTTP://10.0.0.5:9090":                          "http://10.0.0.5:9090",
		"":                                              "",
		"not a url":                                     "not a url",
	} {
		if got := ServerURL(in); got != want {
			t.Errorf("ServerURL(%q) = %q, want %q", in, got, want)
		}
	}
	for in, want := range map[string]string{
		"/inbox/draft/123?tab=1":                     "/inbox/draft/:id",
		"/admin/users/-17":                           "/admin/users/:id",
		"/meal/3f2a1b4c-9d8e-4f00-a1b2-c3d4e5f60718": "/meal/:id",
		"/inbox/draft/:id":                           "/inbox/draft/:id",
		"/today":                                     "/today",
		"/settings/water-containers":                 "/settings/water-containers",
		"/day/2026-12-29":                            "/day/2026-12-29", // a date says when, not whose
	} {
		if got := Screen(in); got != want {
			t.Errorf("Screen(%q) = %q, want %q", in, got, want)
		}
	}
}

// A match whose start is a word boundary only because of the character before it (U+212A KELVIN SIGN folds to
// k but is no ASCII word character): the scrubber used to match the match again on its own and panic.
func TestScrubKeepsTheGroupsOfTheMatch(t *testing.T) {
	out, _ := Scrub("x\u212aey=1 and x'\u212a long text in quotes'")
	if strings.Contains(out, "=1") {
		t.Fatalf("Scrub kept the value: %q", out)
	}
}
