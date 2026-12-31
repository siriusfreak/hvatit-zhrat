// Package i18n is the server's half of the app's two languages (docs/app/ADR-0003-i18n.md): Russian, the
// reference, and US English. Every text the app shows is written once with both languages side by side:
//
//	i18n.Tr(ctx, "Черновик не найден", "Draft not found")
//	i18n.Trf(ctx, "В черновике уже %d фото", "This draft already has %d photos", n)
//	var msgBusy = i18n.T("Сервер занят", "The server is busy") // a message kept in a variable: msgBusy.In(lang)
//
// The language of a call is the app's `hz-locale` metadata (the rpc interceptor puts it into the context with
// WithLang); texts written outside a call (draft status lines of the worker, notices) use the language stored
// on the account (users.locale, AccountService.UpdateMe). Anything unknown is Russian.
package i18n

import (
	"context"
	"fmt"
	"strconv"
	"strings"
)

// Lang is a language of the app: RU or EN.
type Lang string

const (
	RU Lang = "ru"
	EN Lang = "en"
)

// Parse reads "ru", "en", "ru-RU", "en_US.UTF-8"…: ru* is Russian, any other language English; ok is false for
// an empty or unreadable value.
func Parse(s string) (Lang, bool) {
	s = strings.ToLower(strings.TrimSpace(s))
	if s == "" {
		return RU, false
	}
	base := strings.FieldsFunc(s, func(r rune) bool { return r == '-' || r == '_' || r == '.' || r == '@' })
	if len(base) == 0 {
		return RU, false
	}
	for _, r := range base[0] {
		if r < 'a' || r > 'z' {
			return RU, false
		}
	}
	if base[0] == "ru" {
		return RU, true
	}
	return EN, true
}

// Of is Parse with Russian for anything unreadable ("" = never set: Russian).
func Of(s string) Lang {
	l, _ := Parse(s)
	return l
}

// Pick is ru or en by the language.
func (l Lang) Pick(ru, en string) string {
	if l == EN {
		return en
	}
	return ru
}

// Text is one message in both languages.
type Text struct {
	RU, EN string
}

// T is a message in both languages.
func T(ru, en string) Text { return Text{RU: ru, EN: en} }

// In is the message in l.
func (t Text) In(l Lang) string { return l.Pick(t.RU, t.EN) }

// F is the message in l with fmt.Sprintf arguments.
func (t Text) F(l Lang, args ...any) string { return fmt.Sprintf(t.In(l), args...) }

// String is the Russian text (logs, errors that never reach a person).
func (t Text) String() string { return t.RU }

type langKey struct{}

// WithLang is ctx with the language of the person it serves.
func WithLang(ctx context.Context, l Lang) context.Context {
	return context.WithValue(ctx, langKey{}, l)
}

// From is the language of ctx (Russian when none was set).
func From(ctx context.Context) Lang {
	if l, ok := ctx.Value(langKey{}).(Lang); ok {
		return l
	}
	return RU
}

// Has reports whether ctx names a language.
func Has(ctx context.Context) bool {
	_, ok := ctx.Value(langKey{}).(Lang)
	return ok
}

// Tr is ru or en by the language of ctx.
func Tr(ctx context.Context, ru, en string) string { return From(ctx).Pick(ru, en) }

// Trf is Tr with fmt.Sprintf arguments.
func Trf(ctx context.Context, ru, en string, args ...any) string {
	return fmt.Sprintf(Tr(ctx, ru, en), args...)
}

// Plural is the form of a word for n: Russian one/few/many, English one/other.
func (l Lang) Plural(n int, one, few, many, enOne, enOther string) string {
	if l == EN {
		if n == 1 || n == -1 {
			return enOne
		}
		return enOther
	}
	if n < 0 {
		n = -n
	}
	d10, d100 := n%10, n%100
	switch {
	case d10 == 1 && d100 != 11:
		return one
	case d10 >= 2 && d10 <= 4 && (d100 < 12 || d100 > 14):
		return few
	}
	return many
}

// Instruction is the line the AI's prompts end with: answer the person in their language.
func (l Lang) Instruction() string {
	if l == EN {
		return "Write every text the person will read (descriptions, dish names, questions and their options, " +
			"comments, refinements) in natural US English, with metric units (g, ml, kcal). Keep tool names and " +
			"JSON keys as they are."
	}
	return "Все тексты для человека (описания, названия блюд, вопросы и варианты ответов, комментарии, уточнения) " +
		"пиши по-русски."
}

// Int groups an integer by thousands: Russian «1 840» (U+202F, as internal/views), English «1,840»; negative
// numbers take the minus sign U+2212.
func (l Lang) Int(n int) string {
	sep := "\u202F"
	if l == EN {
		sep = ","
	}
	sign := ""
	if n < 0 {
		sign, n = "\u2212", -n
	}
	s := strconv.Itoa(n)
	var b strings.Builder
	for i, r := range s {
		if i > 0 && (len(s)-i)%3 == 0 {
			b.WriteString(sep)
		}
		b.WriteRune(r)
	}
	return sign + b.String()
}

// Unit is a number and its unit, joined by U+00A0: «120 ккал» / «120 kcal».
func (l Lang) Unit(n int, ru, en string) string { return l.Int(n) + "\u00A0" + l.Pick(ru, en) }

// Count is a number and the word that agrees with it: «3 дня» / «3 days».
func (l Lang) Count(n int, one, few, many, enOne, enOther string) string {
	return l.Int(n) + "\u00A0" + l.Plural(n, one, few, many, enOne, enOther)
}

// Days is «3 дня» / «3 days».
func (l Lang) Days(n int) string { return l.Count(n, "день", "дня", "дней", "day", "days") }
