package feedback

import (
	"fmt"
	"net/url"
	"regexp"
	"strings"
	"unicode"
	"unicode/utf8"
)

// The scrubber of the app's log lines (ADR-0006 §3.3). The app scrubs every line before it attaches it and the
// server scrubs again: what matches is replaced by a label, never silently removed, so the administrator sees
// that something was there. The order matters and is the same in hz-core::diag::scrub; the golden cases of
// both (testdata/scrub_golden.json here, app/crates/hz-core/src/diag/scrub_golden.json there, the same format:
// "out": null = the line is dropped) are run by the tests of both. The patterns are the same strings too.
//
//  1. `Bearer …`, JWTs, API keys (`sk-audio-…`, `sk-ant-…`), the values of authorization, cookie and API key
//     headers → <token>
//  2. values of secret-looking keys (token, session, password, passwd, secret, key, api_key, and names made of
//     them: `refresh_token`, `offline_token`, `refreshToken`, `client_secret`, `session_id`, `sessionId`, … with
//     `=`, `:` or JSON; `code` and `state` only with `=` or as a JSON string, so that a gRPC `code: Unavailable`
//     stays) → name=<redacted>, in JSON "name":"<redacted>"
//  3. credentials in URLs (`https://user:pass@`) → <redacted>@; a URL's query and fragment → ?<redacted>
//  4. import and invite codes (XXXX-XXXX, XXXX-XXXX-XXXX with a letter in them) → <code>
//  5. e-mail addresses → <email>
//  6. paths of photo and audio files (…/x.jpg, .heic, .png, .m4a, …) → <file>
//  7. base64 or hex longer than 32 characters, with a digit and a letter in it → <blob n>
//  8. text in quotes ("…", «…», '…') longer than 12 characters: meal names and captions → «…» (n)
//  9. a line longer than 300 characters is cut, with …
//
// A line that is more than half labels after that is dropped (it says nothing any more).

var (
	reBearer = regexp.MustCompile(`(?i)\bbearer\s+[A-Za-z0-9._~+/=-]+`)
	reJWT    = regexp.MustCompile(`\beyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]*`)
	reAPIKey = regexp.MustCompile(`\bsk-(?:[a-z0-9]+-[A-Za-z0-9_-]{8,}|[A-Za-z0-9]{20,})`)
	reHeader = regexp.MustCompile(`(?i)\b(authorization|proxy-authorization|cookie|set-cookie|x-api-key)("?\s*[:=]\s*"?)([^\s",;}]+)`)

	// secretName: a key name made of token, secret, password, passwd, key, api_key or session, with prefixes and
	// suffixes joined by `_`, `-` or camelCase. The same string is SECRET_NAME in hz-core.
	secretName  = `(?:[a-z0-9]+[_-])*(?:[a-z0-9]*(?-i:[a-z0-9](?:Token|Secret|Password|Passwd|Key|Session))|token|secret|password|passwd|api_?key|key|session)(?:[_-][a-z0-9]+|(?-i:[A-Z][a-z0-9]*))*`
	reSecretKey = regexp.MustCompile(`(?i)"?\b(` + secretName + `)\b"?\s*[:=]\s*("[^"]*"|'[^']*'|[^\s&,;)}\]]+)`)
	reQueryKey  = regexp.MustCompile(`(?i)\b(code|state)=[^\s&#"']+`)
	reJSONKey   = regexp.MustCompile(`(?i)("(?:code|state)"\s*:\s*)"[^"]*"`)

	reUserinfo = regexp.MustCompile(`(?i)\b([a-z][a-z0-9+.-]*://)[^/\s@]+@`)
	reQuery    = regexp.MustCompile(`(?i)((?:\b[a-z][a-z0-9+.-]*://|/)[^\s?#"'<>]*)[?#][^\s"']+`)

	reCode  = regexp.MustCompile(`\b[A-Z0-9]{4}-[A-Z0-9]{4}(?:-[A-Z0-9]{4})?\b`)
	reEmail = regexp.MustCompile(`[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}`)
	reFile  = regexp.MustCompile(`[^\s"'<>()=,;]+\.(?i:jpe?g|heic|heif|png|webp|gif|m4a|mp3|mp4|mov|wav|aac|caf|ogg|opus)\b`)
	reBlob  = regexp.MustCompile(`[A-Za-z0-9+/_=]{33,}`)

	reDQuote = regexp.MustCompile(`"([^"]{13,})"`)
	reGQuote = regexp.MustCompile(`«([^»]{13,})»`)
	reSQuote = regexp.MustCompile(`(^|[^\p{L}\p{N}])'([^']{13,})'`)

	reLabel = regexp.MustCompile(`<token>|<redacted>|<code>|<email>|<file>|<blob \d+>|«…» \(\d+\)`)
)

// Scrub cleans one log line. keep is false when the line should be left out (empty, or mostly labels).
func Scrub(line string) (out string, keep bool) {
	s := strings.Map(func(r rune) rune {
		if r == utf8.RuneError || unicode.IsControl(r) {
			return ' '
		}
		return r
	}, line)
	s = strings.TrimSpace(s)
	if s == "" {
		return "", false
	}

	s = reBearer.ReplaceAllString(s, "<token>")
	s = reJWT.ReplaceAllString(s, "<token>")
	s = reAPIKey.ReplaceAllString(s, "<token>")
	s = reHeader.ReplaceAllString(s, "${1}: <token>")

	s = replaceSubmatch(reSecretKey, s, func(sub []string) string {
		m := sub[0]
		if value := sub[2]; strings.HasPrefix(m, `"`) && strings.HasPrefix(value, `"`) {
			return m[:len(m)-len(value)] + `"<redacted>"` // JSON stays JSON: "access_token":"<redacted>"
		}
		return sub[1] + "=<redacted>"
	})
	s = reQueryKey.ReplaceAllString(s, "${1}=<redacted>")
	s = reJSONKey.ReplaceAllString(s, `${1}"<redacted>"`)

	s = reUserinfo.ReplaceAllString(s, "${1}<redacted>@")
	s = reQuery.ReplaceAllString(s, "${1}?<redacted>")

	s = reCode.ReplaceAllStringFunc(s, func(m string) string {
		if strings.IndexFunc(m, func(r rune) bool { return r >= 'A' && r <= 'Z' }) < 0 {
			return m // 2025-2026, 1234-5678: numbers, not a code
		}
		return "<code>"
	})
	s = reEmail.ReplaceAllString(s, "<email>")
	s = reFile.ReplaceAllString(s, "<file>")
	s = reBlob.ReplaceAllStringFunc(s, func(m string) string {
		if !strings.ContainsAny(m, "0123456789") || strings.IndexFunc(m, unicode.IsLetter) < 0 {
			return m
		}
		return fmt.Sprintf("<blob %d>", len(m))
	})

	quoted := func(inner string) string { return fmt.Sprintf("«…» (%d)", utf8.RuneCountInString(inner)) }
	s = reDQuote.ReplaceAllStringFunc(s, func(m string) string { return quoted(m[1 : len(m)-1]) })
	s = reGQuote.ReplaceAllStringFunc(s, func(m string) string {
		return quoted(strings.TrimSuffix(strings.TrimPrefix(m, "«"), "»"))
	})
	s = replaceSubmatch(reSQuote, s, func(sub []string) string { return sub[1] + quoted(sub[2]) })

	s = Clip(s, MaxLogLineRunes)

	total := utf8.RuneCountInString(s)
	labels := 0
	for _, m := range reLabel.FindAllString(s, -1) {
		labels += utf8.RuneCountInString(m)
	}
	if labels*2 > total {
		return s, false
	}
	return s, true
}

// replaceSubmatch is ReplaceAllStringFunc with the groups of each match as they matched in s. Matching the
// match again on its own can fail (a `\b` at its start depends on the character before it), so it never does.
func replaceSubmatch(re *regexp.Regexp, s string, f func(sub []string) string) string {
	var b strings.Builder
	last := 0
	for _, idx := range re.FindAllStringSubmatchIndex(s, -1) {
		sub := make([]string, len(idx)/2)
		for i := range sub {
			if idx[2*i] >= 0 {
				sub[i] = s[idx[2*i]:idx[2*i+1]]
			}
		}
		b.WriteString(s[last:idx[0]])
		b.WriteString(f(sub))
		last = idx[1]
	}
	b.WriteString(s[last:])
	return b.String()
}

// ScrubField cleans a short field of the diagnostics (a version, a model, a locale): the line rules, then at
// most MaxFieldRunes; "" when nothing usable is left.
func ScrubField(s string) string {
	out, keep := Scrub(s)
	if !keep {
		return ""
	}
	return Clip(out, MaxFieldRunes)
}

// ServerURL keeps only the scheme, host and port of the server's address (no login, path or query).
func ServerURL(raw string) string {
	raw = strings.TrimSpace(raw)
	if raw == "" {
		return ""
	}
	u, err := url.Parse(raw)
	if err != nil || u.Scheme == "" || u.Host == "" {
		return ScrubField(raw)
	}
	return Clip(strings.ToLower(u.Scheme)+"://"+u.Host, MaxFieldRunes)
}

// Screen is the route without its query and with every id-like segment (digits, UUIDs, long tokens) as :id, as
// the app is asked to send it: "/inbox/draft/123?x" → "/inbox/draft/:id".
func Screen(raw string) string {
	raw = strings.TrimSpace(raw)
	if i := strings.IndexAny(raw, "?#"); i >= 0 {
		raw = raw[:i]
	}
	if raw == "" {
		return ""
	}
	parts := strings.Split(raw, "/")
	for i, p := range parts {
		if idLike(p) {
			parts[i] = ":id"
		}
	}
	return ScrubField(strings.Join(parts, "/"))
}

func idLike(p string) bool {
	if p == "" || strings.HasPrefix(p, ":") {
		return false
	}
	digits, other := 0, 0
	for _, r := range p {
		switch {
		case r >= '0' && r <= '9':
			digits++
		case r == '-' || r >= 'a' && r <= 'f' || r >= 'A' && r <= 'F':
		default:
			other++
		}
	}
	if digits == len(p) || (p[0] == '-' && digits == len(p)-1 && digits > 0) {
		return true // 123, -17
	}
	if other == 0 && digits > 0 && len(p) >= 16 {
		return true // a UUID, a hex hash
	}
	return len(p) > 24 && digits > 0
}
