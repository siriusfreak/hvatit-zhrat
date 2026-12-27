package views

import (
	"strings"
	"testing"
)

// The recipe model answers in the rich-HTML format of agent.recipeInstruction; the app shows text.
func TestPlainTextRecipe(t *testing.T) {
	in := `<h4>Обед ~14:00 — Курица с булгуром</h4>
<ul><li>Куриное филе — 150 г</li><li>Булгур — 60 г</li></ul>
<details><summary>Приготовление</summary><ol><li>Отварить булгур.</li><li>Обжарить филе &amp; подать.</li></ol></details>
<p><b>~439 ккал</b> · Б 50 · Ж 24 · У 5</p>
<table compact><tr><th>Приём</th><th align="right">ккал</th></tr><tr><td><b>Итого</b></td><td align="right">439</td></tr></table>
<p>🛒 <b>Докупить:</b> лимон</p>`
	want := `**Обед ~14:00 — Курица с булгуром**

• Куриное филе — 150 г
• Булгур — 60 г

Приготовление

1. Отварить булгур.
2. Обжарить филе & подать.

**~439 ккал** · Б 50 · Ж 24 · У 5

Приём · ккал
**Итого** · 439

🛒 **Докупить:** лимон`
	if got := PlainText(in); got != want {
		t.Errorf("got:\n%s\n\nwant:\n%s", got, want)
	}
}

func TestPlainTextEdges(t *testing.T) {
	cases := map[string]string{
		"plain text stays": "plain text stays",
		"строка<br/>вторая<br>третья":            "строка\nвторая\nтретья",
		"<b> жирный </b>текст":                   "**жирный** текст",
		"<b></b>пусто":                           "пусто",
		"<i>курсив</i> и <code>код</code>":       "курсив и код",
		"<b>вложенный <b>жирный</b></b>":         "**вложенный жирный**",
		"<a href=\"https://x\">ссылка</a>":       "ссылка",
		"5 &lt; 7 &gt; 3":                        "5 < 7 > 3",
		"a < b":                                  "a < b",
		"<p>один</p>\n\n\n\n<p>два</p>":          "один\n\nдва",
		"<b>незакрытый":                          "**незакрытый**",
		"<ul><li>a<ul><li>b</li></ul></li></ul>": "• a\n– b",
	}
	for in, want := range cases {
		if got := PlainText(in); got != want {
			t.Errorf("PlainText(%q) = %q, want %q", in, got, want)
		}
	}
}

// The progress caption is the bot's HTML; it must come out readable with no tags left.
func TestPlainTextCaption(t *testing.T) {
	in := "📉 <b>Месяц: −1,2 кг</b> по расчёту\nВ среднем 1 950 ккал в день\n<i>Не в счёте: 2 дня без записей.</i>"
	got := PlainText(in)
	if strings.ContainsAny(got, "<>") || !strings.Contains(got, "**Месяц: −1,2 кг**") || !strings.Contains(got, "Не в счёте") {
		t.Errorf("caption %q", got)
	}
}
