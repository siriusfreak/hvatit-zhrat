// Package feedback holds the rules of the people's reports about the app (docs/app/ADR-0006-feedback-and-tour.md):
// the limits, the checks of a report, the scrubber of the app's log lines (the same rules as hz-core::diag::scrub,
// with the golden cases shared with the Rust side, scrub.go) and the notice the administrators
// get in Telegram. It knows nothing of gRPC or of the database: internal/rpc and internal/store/postgres use it.
package feedback

import (
	"strings"
	"time"
	"unicode/utf8"
)

const (
	// MaxTextRunes bounds the person's text after trimming (ADR-0006 F4).
	MaxTextRunes = 4000
	// PerDay is how many reports one person may send in 24 hours; a repeat of a stored one does not count.
	PerDay = 10
	// Window is the period PerDay counts in.
	Window = 24 * time.Hour
	// MaxDiagnosticsBytes bounds the stored diagnostics (protojson); log lines are dropped, oldest first, until
	// they fit.
	MaxDiagnosticsBytes = 64 << 10
	// MaxLogLines is how many log lines are kept (the newest); MaxLogLineRunes bounds each.
	MaxLogLines     = 200
	MaxLogLineRunes = 300
	// MaxScreenshotBytes bounds the screenshot as sent; MaxScreenshotEdge its long edge.
	MaxScreenshotBytes = 2 << 20
	MaxScreenshotEdge  = 4096
	// MaxClientIDLen bounds the app's idempotency key.
	MaxClientIDLen = 64
	// MaxFieldRunes bounds every short field of the diagnostics (versions, model, locale, route…).
	MaxFieldRunes = 120
	// RetentionDays is the default of FEEDBACK_RETENTION_DAYS: reports in DONE older than this are removed.
	RetentionDays = 180
	// NoticeTextRunes is how much of the text the Telegram notice quotes.
	NoticeTextRunes = 700
	// ScreenshotHint is uploads.hint of a stored screenshot.
	ScreenshotHint = "feedback"
)

// The stored values of kind, source and status.
const (
	KindBug   = "bug"
	KindIdea  = "idea"
	KindOther = "other"

	SourceSettings = "settings"
	SourceShake    = "shake"

	StatusNew  = "new"
	StatusSeen = "seen"
	StatusDone = "done"
)

// ValidClientID reports whether id is a usable idempotency key: 1..64 characters of [0-9A-Za-z-] (a UUID).
func ValidClientID(id string) bool {
	if id == "" || len(id) > MaxClientIDLen {
		return false
	}
	for _, r := range id {
		if !(r >= '0' && r <= '9' || r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r == '-') {
			return false
		}
	}
	return true
}

// TextProblem is what is wrong with a report's text.
type TextProblem int

const (
	TextOK TextProblem = iota
	TextEmpty
	TextTooLong
)

// NormalizeText trims the text, turns CRLF into LF and drops control characters other than newlines and tabs.
func NormalizeText(s string) (string, TextProblem) {
	s = strings.ReplaceAll(s, "\r\n", "\n")
	s = strings.Map(func(r rune) rune {
		switch {
		case r == '\n' || r == '\t':
			return r
		case r == '\r':
			return '\n'
		case r < 0x20 || r == 0x7f || r == utf8.RuneError:
			return -1
		}
		return r
	}, s)
	s = strings.TrimSpace(s)
	switch n := utf8.RuneCountInString(s); {
	case n == 0:
		return "", TextEmpty
	case n > MaxTextRunes:
		return s, TextTooLong
	}
	return s, TextOK
}

// ValidStatus reports whether s is a stored status.
func ValidStatus(s string) bool { return s == StatusNew || s == StatusSeen || s == StatusDone }

// Clip cuts s to n runes, adding "…" when it was longer.
func Clip(s string, n int) string {
	if utf8.RuneCountInString(s) <= n {
		return s
	}
	r := []rune(s)
	return strings.TrimRight(string(r[:max(n-1, 0)]), " \n\t") + "…"
}

// Notice is what the administrators are told of a new report (rpc.TelegramHooks.NotifyAdminsFeedback). The
// screenshot is the bytes as the person sent them (already checked to be an image), nil = none.
type Notice struct {
	ID          int64
	Kind        string // KindBug | KindIdea | KindOther
	Source      string // SourceSettings | SourceShake | ""
	Text        string
	UserID      int64
	Name        string // the author's display name as the server knows it
	Username    string // Telegram or provider login, "" = none
	Platform    string // ios | android | desktop | ""
	OSVersion   string
	DeviceModel string
	AppVersion  string
	Build       string
	Screen      string
	Screenshot  []byte
	ScreenMime  string
}
