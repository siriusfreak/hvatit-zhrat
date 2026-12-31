package i18n

import (
	"context"
	"testing"
)

func TestParse(t *testing.T) {
	for in, want := range map[string]Lang{"ru": RU, "ru-RU": RU, "RU_ua.UTF-8": RU, "en": EN, "en-US": EN, "de_DE": EN, "": RU, "??": RU} {
		if got := Of(in); got != want {
			t.Errorf("Of(%q) = %q, want %q", in, got, want)
		}
	}
	if _, ok := Parse(""); ok {
		t.Error(`Parse("") ok`)
	}
}

func TestContextAndTexts(t *testing.T) {
	ctx := context.Background()
	if From(ctx) != RU || Has(ctx) {
		t.Fatal("the default is Russian, unset")
	}
	ctx = WithLang(ctx, EN)
	if got := Trf(ctx, "%d фото", "%d photos", 3); got != "3 photos" {
		t.Errorf("Trf = %q", got)
	}
	msg := T("Черновик не найден", "Draft not found")
	if msg.In(RU) != "Черновик не найден" || msg.In(EN) != "Draft not found" || msg.String() != msg.RU {
		t.Errorf("Text = %+v", msg)
	}
	if got := RU.Plural(3, "день", "дня", "дней", "day", "days"); got != "дня" {
		t.Errorf("ru plural = %q", got)
	}
	if got := EN.Plural(1, "день", "дня", "дней", "day", "days"); got != "day" {
		t.Errorf("en plural = %q", got)
	}
	if got := RU.Plural(11, "день", "дня", "дней", "day", "days"); got != "дней" {
		t.Errorf("ru plural 11 = %q", got)
	}
}

func TestNumbers(t *testing.T) {
	if got := EN.Int(-12500); got != "\u221212,500" {
		t.Errorf("EN.Int = %q", got)
	}
	if got := RU.Int(1840); got != "1\u202F840" {
		t.Errorf("RU.Int = %q", got)
	}
	if got := EN.Days(1); got != "1\u00A0day" {
		t.Errorf("EN.Days = %q", got)
	}
	if got := RU.Unit(250, "мл", "ml"); got != "250\u00A0мл" {
		t.Errorf("RU.Unit = %q", got)
	}
}
