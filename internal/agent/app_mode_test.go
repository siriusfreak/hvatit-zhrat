package agent

import (
	"context"
	"fmt"
	"iter"
	"log/slog"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	adkmodel "google.golang.org/adk/model"
	"google.golang.org/adk/session"
	"google.golang.org/adk/tool"
	"google.golang.org/genai"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
)

// legacyBuildUserContent is buildUserContent exactly as it was before the app
// fields existed (commit 7280908). The bot never sets those fields, so its
// turns must read the same, byte for byte.
func legacyBuildUserContent(caption string, images []domain.ImageBlob, editing []*domain.MealEntry, now time.Time, tz, receiptText string, draft *domain.MealEntry, draftSplitDays int, replyContext string) *genai.Content {
	var b []string
	if !now.IsZero() {
		nowText := now.Format("2006-01-02 15:04")
		if tz != "" {
			nowText += " " + tz
		}
		b = append(b, "Сейчас: "+nowText+". Это значение по умолчанию для eaten_at — не угадывай другую дату/время, если пользователь явно не сказал.")
	}
	switch len(editing) {
	case 0:
	case 1:
		b = append(b, "Режим РЕДАКТИРОВАНИЯ существующей записи. Применяй изменения через update_meal_entry. meal_id не передавать — он берётся из контекста. Текущее состояние:")
		b = append(b, mealSnapshot(editing[0]))
	default:
		b = append(b, fmt.Sprintf("Режим РЕДАКТИРОВАНИЯ (пользователь ответил на сводку из %d приёмов). Определи, какой из них он хочет править, и вызови update_meal_entry с конкретным meal_id из списка ниже. Приёмы:", len(editing)))
		for _, m := range editing {
			if m == nil {
				continue
			}
			b = append(b, mealSnapshot(m))
		}
	}
	if len(images) > 0 {
		ids := make([]string, len(images))
		for i := range images {
			ids[i] = fmt.Sprintf("%d", i)
		}
		switch len(editing) {
		case 0:
			b = append(b, fmt.Sprintf("Прикреплено %d фото с image_ids=[%s] (часть одного приёма пищи). Чтобы их увидеть, вызови analyze_images.",
				len(images), strings.Join(ids, ",")))
		default:
			b = append(b, fmt.Sprintf("Прикреплено %d новых фото с image_ids=[%s] (дополнения к редактируемому приёму). analyze_images — чтобы их прочитать.",
				len(images), strings.Join(ids, ",")))
		}
	}
	if draft != nil && len(editing) == 0 {
		split := ""
		if draftSplitDays > 1 {
			split = fmt.Sprintf("split_days: %d (сохрани, если пользователь не просит иначе)\n", draftSplitDays)
		}
		b = append(b, "На экране у пользователя НЕСОХРАНЁННЫЙ ЧЕРНОВИК — его ещё нет в дневнике:\n"+
			draftSnapshot(draft)+split+
			"\nЕсли сообщение ниже дополняет или исправляет этот приём («и ещё …», «тоже половину …», «соус не ел», "+
			"«порция больше») — снова вызови propose_meal_entry с ПОЛНЫМ составом: всё, что было в черновике, плюс правка. "+
			"Новый черновик заменит этот. update_meal_entry и get_recent_meals тут не помогут: записи в дневнике ещё нет. "+
			"Если сообщение явно про ДРУГОЙ приём пищи — не затирай черновик молча: спроси через ask_user, "+
			"добавить к текущему или это отдельный приём.")
	}
	if rc := strings.TrimSpace(replyContext); rc != "" {
		if r := []rune(rc); len(r) > 400 {
			rc = string(r[:400]) + "…"
		}
		b = append(b, "Пользователь ответил (reply) на это сообщение бота:\n«"+rc+"»")
	}
	if receiptText != "" {
		b = append(b, "ТЕКСТ ЧЕКА (PDF, текстовый слой документа — читай прямо отсюда, analyze_images не нужен). "+
			"Это ПОКУПКИ, а не съеденная еда: разбери позиции и вызови save_receipt, propose_meal_entry НЕ зови.\n"+
			"---\n"+receiptText+"\n---")
	}
	caption = strings.TrimSpace(caption)
	if caption != "" {
		b = append(b, "Сообщение пользователя: "+caption)
	}
	text := strings.Join(b, "\n\n")
	if text == "" {
		text = "(пустое сообщение)"
	}
	return &genai.Content{Role: genai.RoleUser, Parts: []*genai.Part{{Text: text}}}
}

func TestBotTurnTextUnchanged(t *testing.T) {
	berlin, _ := time.LoadLocation("Europe/Berlin")
	now := time.Date(2026, 12, 26, 19, 43, 0, 0, berlin)
	meal := &domain.MealEntry{ID: 7, EatenAt: now.Add(-3 * time.Hour), Description: "Борщ", Confidence: domain.ConfidenceMedium,
		Source: domain.SourcePhoto, Items: []domain.MealItem{{Name: "Борщ", Grams: 300, Kcal: 210}}, ImageKeys: []string{"meals/1/a.jpg"}}
	other := &domain.MealEntry{ID: 8, Description: "Латте", Items: []domain.MealItem{{Name: "Латте", Grams: 350, Kcal: 190}}}
	draft := &domain.MealEntry{Description: "Суп", Items: []domain.MealItem{{Name: "Суп", Grams: 250, Kcal: 120}}, WaterML: 200}
	draft.SumTotals()
	imgs := []domain.ImageBlob{{MimeType: "image/jpeg", Data: []byte{1}}, {MimeType: "image/jpeg", Data: []byte{2}}}

	cases := []ProcessInput{
		{},
		{Caption: "  съел яблоко  ", Now: now, Timezone: "Europe/Berlin"},
		{Caption: "ужин", Now: now},
		{Caption: "фото", Images: imgs, Now: now, Timezone: "Europe/Berlin"},
		{Caption: "убери сыр", Editing: []*domain.MealEntry{meal}, Images: imgs[:1], Now: now, Timezone: "Europe/Berlin"},
		{Caption: "латте удали", Editing: []*domain.MealEntry{meal, nil, other}, Now: now, Timezone: "Europe/Berlin"},
		{Caption: "и хлеб", Draft: draft, DraftSplitDays: 3, Now: now, Timezone: "Europe/Berlin"},
		{Caption: "и хлеб", Draft: draft, Editing: []*domain.MealEntry{meal}, Now: now},
		{Caption: "а если 5 км?", ReplyContext: strings.Repeat("банк ", 120), Now: now},
		{Caption: "", Now: now, Timezone: "UTC"},
	}
	for i, in := range cases {
		for _, receipt := range []string{"", "ИТОГО 100"} {
			got := buildUserContent(in, receipt).Parts[0].Text
			want := legacyBuildUserContent(in.Caption, in.Images, in.Editing, in.Now, in.Timezone, receipt, in.Draft, in.DraftSplitDays, in.ReplyContext).Parts[0].Text
			if got != want {
				t.Errorf("case %d (receipt %q): the bot's turn text changed:\n--- got\n%s\n--- want\n%s", i, receipt, got, want)
			}
		}
	}
}

func toolNames(t *testing.T, d *toolDeps) []string {
	t.Helper()
	tools, err := buildTools(d)
	if err != nil {
		t.Fatalf("buildTools: %v", err)
	}
	names := make([]string, 0, len(tools))
	for _, tl := range tools {
		names = append(names, tl.Name())
	}
	return names
}

func TestToolSetsByMode(t *testing.T) {
	botNew := []string{"analyze_images", "get_recent_meals", "find_similar_past_meals", "lookup_off_barcode", "search_off_product",
		"get_today_summary", "get_user_profile", "update_meal_entry", "delete_meal_entry", "move_meal_to_day", "log_water",
		"ask_user", "save_receipt", "find_recent_purchases", "log_activity", "propose_meal_entry"}
	if got := toolNames(t, &toolDeps{}); !slices.Equal(got, botNew) {
		t.Errorf("bot, new meal:\n got %v\nwant %v", got, botNew)
	}
	botEdit := botNew[:len(botNew)-1]
	if got := toolNames(t, &toolDeps{allowedMealIDs: []int64{5}}); !slices.Equal(got, botEdit) {
		t.Errorf("bot, edit:\n got %v\nwant %v", got, botEdit)
	}

	direct := []string{"update_meal_entry", "delete_meal_entry", "move_meal_to_day", "log_water", "log_activity"}
	unattended := toolNames(t, &toolDeps{unattended: true, draftOnly: true, channel: ChannelApp})
	for _, n := range append(slices.Clone(direct), "ask_user") {
		if slices.Contains(unattended, n) {
			t.Errorf("unattended run offers %s: %v", n, unattended)
		}
	}
	for _, n := range []string{"analyze_images", "propose_meal_entry", "report_not_food", "save_receipt", "find_recent_purchases"} {
		if !slices.Contains(unattended, n) {
			t.Errorf("unattended run lacks %s: %v", n, unattended)
		}
	}

	attended := toolNames(t, &toolDeps{draftOnly: true, channel: ChannelApp})
	for _, n := range direct {
		if slices.Contains(attended, n) {
			t.Errorf("draft-only run offers the direct write %s: %v", n, attended)
		}
	}
	if !slices.Contains(attended, "ask_user") || !slices.Contains(attended, "propose_meal_entry") || slices.Contains(attended, "report_not_food") {
		t.Errorf("draft-only new meal: want ask_user and propose_meal_entry, no report_not_food: %v", attended)
	}

	edit := toolNames(t, &toolDeps{draftOnly: true, channel: ChannelApp, allowedMealIDs: []int64{5}})
	if !slices.Contains(edit, "update_meal_entry") || slices.Contains(edit, "propose_meal_entry") ||
		slices.Contains(edit, "delete_meal_entry") || slices.Contains(edit, "move_meal_to_day") {
		t.Errorf("draft-only edit: want only update_meal_entry of the meal tools: %v", edit)
	}
}

// The descriptions the bot's model reads must not move either.
func TestBotToolDescriptionsUnchanged(t *testing.T) {
	want := map[string]string{
		"propose_meal_entry": "Подготовить НОВУЮ запись приёма пищи (не сохраняет — пользователь подтвердит кнопкой). Зови ровно один раз, когда определил состав. items — массив компонентов с КБЖУ на КОНКРЕТНУЮ массу (не на 100 г). После вызова твой текст-ответ НЕ нужен: бот сам покажет пользователю расклад и кнопки. Если еда куплена/приготовлена на несколько дней («это на 3 дня») — передай split_days=N и считай КБЖУ на ВЕСЬ объём: бот сам разложит поровну по дням. water_ml — вклад приёма в норму воды (мл): любой безалкогольный напиток (вода, кофе, чай, молоко, сок, газировка) и лёгкое пиво ≤4% — полный объём; суп/бульон — ~80% объёма; твёрдая еда — 0; вино/крепкий алкоголь — 0. У каждого item указывай fiber_g (клетчатка, г): с этикетки (Ballaststoffe/Fibre) или по справочным значениям на данную массу.",
		"update_meal_entry":  "Обновить СУЩЕСТВУЮЩИЙ приём пищи в режиме редактирования. Полностью заменяет description/items (передавай ПОЛНЫЙ новый состав, не дельту). meal_id берётся из контекста — НЕ передавай его параметром.",
		"ask_user":           "Задать пользователю ОДИН уточняющий вопрос с 2–4 короткими вариантами ответа — бот покажет их кнопками. Используй ВМЕСТО текстового вопроса. Варианты — конкретные альтернативы с цифрами, напр. «Всю упаковку (190 г, ~456 ккал)», «Половину (~228 ккал)», «Другое количество». После вызова ничего не пиши.",
		"save_receipt":       "Сохранить КАССОВЫЙ ЧЕК из магазина в отдельный журнал покупок (это НЕ приём пищи и НЕ калории). Зови, когда analyze_images вернула описание, начинающееся с «ТИП: ЧЕК», или когда в сообщении есть блок «ТЕКСТ ЧЕКА». store — КОРОТКОЕ название сети или магазина («REWE», «Пятёрочка», «Ozon»), без адреса, юрлица и ИНН. items — все позиции чека: raw_name как напечатано в чеке (дословно, с сокращениями, на языке чека), name — читаемое название ПО-РУССКИ (переведи, если чек не на русском: «VOLLKORNTOAST» → «Тост цельнозерновой»), brand, category — обязательно, одно обиходное РУССКОЕ слово («хлеб», «молочное», «овощи», «мясо», «напитки», «сладкое»): именно по нему потом находится покупка, когда пользователь пишет «кусок хлеба», quantity+unit («шт»/«кг»/«л»/«уп»), pack_g — масса/объём одной упаковки в граммах или мл, если она есть в названии («400г» → 400), price. not_food=true для несъедобного (пакет, бытовая химия). purchased_at — дата и время с чека. Потом НИЧЕГО не пиши: бот сам покажет карточку чека.",
	}
	tools, err := buildTools(&toolDeps{})
	if err != nil {
		t.Fatal(err)
	}
	seen := 0
	for _, tl := range tools {
		if w, ok := want[tl.Name()]; ok {
			seen++
			if tl.Description() != w {
				t.Errorf("%s: the bot's description changed:\n%s", tl.Name(), tl.Description())
			}
		}
	}
	if seen != len(want) {
		t.Errorf("checked %d of %d descriptions", seen, len(want))
	}

	appTools, err := buildTools(&toolDeps{channel: ChannelApp, draftOnly: true})
	if err != nil {
		t.Fatal(err)
	}
	for _, tl := range appTools {
		if strings.Contains(tl.Description(), "бот сам") || strings.Contains(tl.Description(), "бот покажет") {
			t.Errorf("%s: the app's description talks about the bot: %s", tl.Name(), tl.Description())
		}
	}
}

func TestInstructionByChannel(t *testing.T) {
	if instructionFor(ChannelTelegram) != nutritionistInstruction {
		t.Fatal("the bot's system prompt must be the embedded prompt, unchanged")
	}
	app := instructionFor(ChannelApp)
	if !strings.HasPrefix(app, "Ты — нутрициолог-ассистент в мобильном приложении «Хватит жрать».") {
		t.Errorf("the app prompt is not re-addressed (did the first line of prompt_nutritionist.md change?)")
	}
	if !strings.Contains(app, "# Канал: мобильное приложение") || !strings.Contains(app, "Приложение само покажет черновик") {
		t.Errorf("the app addendum is missing")
	}
}

func TestAppTurnText(t *testing.T) {
	msk, _ := time.LoadLocation("Europe/Moscow")
	now := time.Date(2026, 12, 26, 18, 0, 0, 0, msk)
	first := time.Date(2026, 12, 26, 13, 5, 0, 0, msk)
	in := ProcessInput{
		Caption:        "обед",
		Images:         []domain.ImageBlob{{Data: []byte{1}}, {Data: []byte{2}}, {Data: []byte{3}}},
		PhotoTimes:     []time.Time{first, first.Add(7 * time.Minute), {}},
		DefaultEatenAt: first,
		Now:            now,
		Timezone:       "Europe/Moscow",
		Unattended:     true,
		DraftOnly:      true,
		Channel:        ChannelApp,
		VisionNotes:    "Фото 0: тарелка борща",
	}
	text := buildUserContent(in, "").Parts[0].Text
	for _, want := range []string{
		"Сейчас: 2026-12-26 18:00 Europe/Moscow.",
		"По умолчанию eaten_at = 2026-12-26 13:05 (время съёмки первого фото)",
		"2026-12-26T13:05:00+03:00",
		"Время съёмки: фото 0 — 2026-12-26 13:05, фото 1 — 13:12, фото 2 — неизвестно.",
		"ask_user нет", "report_not_food",
		"Фото 0: тарелка борща",
		"Сообщение пользователя: обед",
	} {
		if !strings.Contains(text, want) {
			t.Errorf("missing %q in:\n%s", want, text)
		}
	}
	if strings.Contains(text, "Это значение по умолчанию для eaten_at") {
		t.Errorf("«now» must not be called the default when DefaultEatenAt is set:\n%s", text)
	}

	// Photos added to a draft are its continuation, and in an unattended turn
	// the model is not told to ask with ask_user.
	in.Draft = &domain.MealEntry{Description: "Борщ", Items: []domain.MealItem{{Name: "Борщ", Grams: 300, Kcal: 210}}}
	text = buildUserContent(in, "").Parts[0].Text
	if !strings.Contains(text, "дополнение к черновику ниже") || !strings.Contains(text, "НЕСОХРАНЁННЫЙ ЧЕРНОВИК") ||
		strings.Contains(text, "спроси через ask_user") {
		t.Errorf("draft with photos, unattended:\n%s", text)
	}

	// An edit prepared earlier comes back with the saved state, anchored at
	// the meal's own time (three days ago), never at «now».
	eaten := now.AddDate(0, 0, -3)
	meal := &domain.MealEntry{ID: 9, EatenAt: eaten, Description: "Сельдь", Items: []domain.MealItem{{Name: "Сельдь", Grams: 100, Kcal: 250}}}
	edit := ProcessInput{Caption: "и без масла", Editing: []*domain.MealEntry{meal}, Draft: in.Draft, DraftOnly: true, Channel: ChannelApp, Now: now,
		Images: in.Images[:1], DefaultEatenAt: eaten}
	text = buildUserContent(edit, "").Parts[0].Text
	if !strings.Contains(text, "Предложенная правка этого приёма") || !strings.Contains(text, "meal_id=9") ||
		!strings.Contains(text, "фото этого приёма") {
		t.Errorf("edit draft:\n%s", text)
	}
	for _, want := range []string{"Сейчас: 2026-12-26 18:00.", "По умолчанию eaten_at = 2026-12-23 18:00 — время этого приёма в дневнике",
		"eaten_at не передавай", "2026-12-23T18:00:00+03:00"} {
		if !strings.Contains(text, want) {
			t.Errorf("edit draft: missing %q in:\n%s", want, text)
		}
	}
	if strings.Contains(text, "Это значение по умолчанию для eaten_at") || strings.Contains(text, "время съёмки") {
		t.Errorf("an edit must not call «now» or the photo the default:\n%s", text)
	}
}

func TestProposalTimeDefaults(t *testing.T) {
	items := []SaveMealItem{{Name: "Борщ", Grams: 300, Kcal: 210}}
	photo := time.Now().Add(-72 * time.Hour).Truncate(time.Second).UTC()
	d := &toolDeps{userID: 1, defaultEatenAt: photo, imageKeys: []string{"meals/1/a.jpg"}}

	// Omitted: the capture time, not now.
	if got := buildEntryFromInput(d, SaveMealInput{Items: items}).EatenAt; !got.Equal(photo) {
		t.Errorf("omitted eaten_at: got %v, want the photo time %v", got, photo)
	}
	// The model echoing "now" for a photo from three days ago is ignored.
	if got := buildEntryFromInput(d, SaveMealInput{Items: items, EatenAt: time.Now().Format(time.RFC3339)}).EatenAt; !got.Equal(photo) {
		t.Errorf("now for an old photo: got %v, want %v", got, photo)
	}
	// A time the person named around the photo ("за полчаса до фото") is kept.
	earlier := photo.Add(-30 * time.Minute)
	if got := buildEntryFromInput(d, SaveMealInput{Items: items, EatenAt: earlier.Format(time.RFC3339)}).EatenAt; !got.Equal(earlier) {
		t.Errorf("time near the photo: got %v, want %v", got, earlier)
	}
	// Garbage keeps the default.
	if got := buildEntryFromInput(d, SaveMealInput{Items: items, EatenAt: "вчера вечером"}).EatenAt; !got.Equal(photo) {
		t.Errorf("unparseable: got %v", got)
	}

	// The bot (no default): the window is around now, as before.
	bot := &toolDeps{userID: 1}
	before := time.Now()
	got := buildEntryFromInput(bot, SaveMealInput{Items: items, EatenAt: photo.Format(time.RFC3339)}).EatenAt
	if got.Before(before.Add(-time.Second)) {
		t.Errorf("bot: a three-day-old time must snap to now, got %v", got)
	}
	hourAgo := time.Now().Add(-time.Hour).Truncate(time.Second)
	if got := buildEntryFromInput(bot, SaveMealInput{Items: items, EatenAt: hourAgo.Format(time.RFC3339)}).EatenAt; !got.Equal(hourAgo) {
		t.Errorf("bot: an hour ago must be kept, got %v", got)
	}
}

func TestResolveUpdateEatenAt(t *testing.T) {
	now := time.Date(2026, 12, 26, 18, 0, 37, 0, time.UTC)
	old := now.AddDate(0, 0, -3)       // a meal from three days ago
	morning := now.Add(-9 * time.Hour) // this morning's breakfast
	asNow := now.Truncate(time.Minute) // «Сейчас: 2026-12-26 18:00»
	echo := asNow.Format(time.RFC3339) // copied by the model
	cases := []struct {
		name          string
		raw           string
		current, want time.Time
		said          string
	}{
		{"omitted keeps the meal's time", "", old, old, "это была индейка"},
		{"snapshot format keeps it", old.Format("2006-01-02 15:04 MST"), old, old, ""},
		{"garbage keeps it", "вчера", old, old, ""},
		{"two hours later that day", old.Add(2 * time.Hour).Format(time.RFC3339), old, old.Add(2 * time.Hour), "это было на два часа позже"},
		{"the day before", old.Add(-20 * time.Hour).Format(time.RFC3339), old, old.Add(-20 * time.Hour), ""},
		{"an hour ago", now.Add(-time.Hour).Format(time.RFC3339), old, now.Add(-time.Hour), "это было час назад"},
		{"a year ago is a hallucination", now.AddDate(-1, 0, 0).Format(time.RFC3339), old, old, ""},
		{"tomorrow is a hallucination", now.Add(30 * time.Hour).Format(time.RFC3339), old, old, ""},
		// The model copying «Сейчас» is not the person moving the meal.
		{"«now» echoed for a meal from three days ago", echo, old, old, "это была индейка, а не сельдь"},
		{"«now» echoed for this morning's meal", echo, morning, morning, "убери сыр"},
		{"«now» echoed with a photo and no words", echo, old, old, ""},
		// Unless the person said so.
		{"«только что»", echo, old, asNow, "я это съел только что"},
		{"a clock time near now", now.Add(-5 * time.Minute).Format(time.RFC3339), old, now.Add(-5 * time.Minute), "это было в 17:55"},
		{"minutes ago", now.Add(-7 * time.Minute).Format(time.RFC3339), old, now.Add(-7 * time.Minute), "минут 7 назад"},
		{"today", echo, old, asNow, "это сегодняшний обед"},
		{"a move request", echo, morning, asNow, "перенеси на сейчас"},
		// A meal saved a few minutes ago may take «now»: it hardly moves.
		{"a recent meal", echo, now.Add(-3 * time.Minute), asNow, ""},
	}
	for _, c := range cases {
		if got := resolveUpdateEatenAt(c.raw, c.current, now, c.said); !got.Equal(c.want) {
			t.Errorf("%s: got %v, want %v", c.name, got, c.want)
		}
	}
}

func TestNamesTime(t *testing.T) {
	for said, want := range map[string]bool{
		"": false,
		"это была индейка, а не сельдь": false,
		"съел только часть, соус не ел": false,
		"добавь майонез":                false,
		"порция в 2 раза больше":        false,
		"средняя порция":                false,
		"Уточнение от пользователя: «Порция больше». Пересчитай этот же приём пищи с учётом поправки и снова вызови update_meal_entry.": false,
		"это было в 14:30":     true,
		"Вчера вечером":        true,
		"час назад":            true,
		"2 часа назад":         true,
		"минут 10 назад":       true,
		"сейчас съел":          true,
		"только что":           true,
		"это был ужин 25 мая":  true,
		"в среду":              true,
		"утром, а не днём":     true,
		"поменяй время":        true,
		"перенеси на сегодня":  true,
		"ел в 9.15":            true,
		"это было позавчера":   true,
		"на завтрак в пятницу": true,
	} {
		if got := namesTime(said); got != want {
			t.Errorf("namesTime(%q) = %v, want %v", said, got, want)
		}
	}
}

// testToolCtx is the smallest tool.Context the handlers accept: they only use
// it as a context.Context.
type testToolCtx struct {
	tool.Context
	ctx context.Context
}

func (c testToolCtx) Deadline() (time.Time, bool) { return c.ctx.Deadline() }
func (c testToolCtx) Done() <-chan struct{}       { return c.ctx.Done() }
func (c testToolCtx) Err() error                  { return c.ctx.Err() }
func (c testToolCtx) Value(k any) any             { return c.ctx.Value(k) }

// In DraftOnly mode update_meal_entry prepares the change and touches nothing
// (the store is nil here: any write would panic).
func TestDraftOnlyEditIsAProposal(t *testing.T) {
	eaten := time.Now().AddDate(0, 0, -2).Truncate(time.Second)
	meal := &domain.MealEntry{ID: 42, TGUserID: 1, EatenAt: eaten, Description: "Сельдь", ImageKeys: []string{"meals/1/a.jpg"}}
	d := &toolDeps{userID: 1, draftOnly: true, channel: ChannelApp, allowedMealIDs: []int64{42}, editing: []*domain.MealEntry{meal},
		imageKeys: meal.ImageKeys}
	out, err := makeProposeEditHandler(d)(testToolCtx{ctx: context.Background()}, UpdateMealInput{
		Description: "Индейка", Items: []SaveMealItem{{Name: "Индейка", Grams: 150, Kcal: 160, ProteinG: 30}},
	})
	if err != nil {
		t.Fatalf("handler: %v", err)
	}
	if out.ID != 42 || d.proposed == nil || d.proposed.ID != 42 || d.proposed.Description != "Индейка" {
		t.Fatalf("proposal: out=%+v proposed=%+v", out, d.proposed)
	}
	if !d.proposed.EatenAt.Equal(eaten) {
		t.Errorf("the edit moved the meal: %v, want %v", d.proposed.EatenAt, eaten)
	}
	if !slices.Equal(d.proposed.ImageKeys, meal.ImageKeys) || d.proposed.TotalProteinG != 30 {
		t.Errorf("proposal lost keys or totals: %+v", d.proposed)
	}
	if d.saved != nil && *d.saved {
		t.Error("a draft-only edit must not count as saved")
	}
}

func TestProposalQuestionAndNotFood(t *testing.T) {
	d := &toolDeps{userID: 1, channel: ChannelApp}
	ctx := testToolCtx{ctx: context.Background()}
	_, err := makeProposeMealHandler(d)(ctx, SaveMealInput{
		Description: "Сельдь", Items: []SaveMealItem{{Name: "Сельдь", Grams: 190, Kcal: 456}},
		Question: "  Всю упаковку?  ", QuestionOptions: []string{"Всю (190 г)", "Половину", "Всю (190 г)", " "},
	})
	if err != nil {
		t.Fatal(err)
	}
	if q := d.proposedQuestion; q == nil || q.Text != "Всю упаковку?" || !slices.Equal(q.Options, []string{"Всю (190 г)", "Половину"}) {
		t.Fatalf("question: %+v", d.proposedQuestion)
	}
	// A second proposal without a question drops the first one's question.
	if _, err := makeProposeMealHandler(d)(ctx, SaveMealInput{Items: []SaveMealItem{{Name: "Сельдь", Grams: 95, Kcal: 228}}}); err != nil {
		t.Fatal(err)
	}
	if d.proposedQuestion != nil {
		t.Errorf("stale question kept: %+v", d.proposedQuestion)
	}

	if _, err := makeReportNotFoodHandler(d)(ctx, ReportNotFoodInput{Reason: " "}); err == nil {
		t.Error("an empty reason must be refused")
	}
	if _, err := makeReportNotFoodHandler(d)(ctx, ReportNotFoodInput{Reason: "на фото кот"}); err != nil || d.notFood != "на фото кот" {
		t.Errorf("not food: %q, %v", d.notFood, err)
	}
}

// toolScript is a reasoning model that answers with prepared responses in
// order and records what it was asked.
type toolScript struct {
	mu        sync.Mutex
	responses []*genai.Content
	requests  []*adkmodel.LLMRequest
}

func (s *toolScript) Name() string { return "tool-script" }

func (s *toolScript) GenerateContent(_ context.Context, req *adkmodel.LLMRequest, _ bool) iter.Seq2[*adkmodel.LLMResponse, error] {
	s.mu.Lock()
	s.requests = append(s.requests, req)
	var c *genai.Content
	if len(s.responses) > 0 {
		c, s.responses = s.responses[0], s.responses[1:]
	} else {
		c = genai.NewContentFromText("", genai.RoleModel)
	}
	s.mu.Unlock()
	return func(yield func(*adkmodel.LLMResponse, error) bool) {
		yield(&adkmodel.LLMResponse{Content: c, TurnComplete: true, UsageMetadata: &genai.GenerateContentResponseUsageMetadata{
			PromptTokenCount: 100, CachedContentTokenCount: 40, CandidatesTokenCount: 10,
		}}, nil)
	}
}

func call(name string, args map[string]any) *genai.Content {
	return &genai.Content{Role: genai.RoleModel, Parts: []*genai.Part{{FunctionCall: &genai.FunctionCall{ID: "call-" + name, Name: name, Args: args}}}}
}

type fixedVision string

func (v fixedVision) Describe(context.Context, string, []domain.ImageBlob) (string, error) {
	return string(v), nil
}

// One unattended app turn end to end through ADK: the tools it is offered,
// the prompt it reads, the photo time that wins over "now", the question in
// the draft, the vision notes, the usage and the session that is dropped.
func TestUnattendedTurnEndToEnd(t *testing.T) {
	photo := time.Now().Add(-5 * time.Hour).Truncate(time.Second)
	llm := &toolScript{responses: []*genai.Content{
		call("analyze_images", map[string]any{"prompt": "что на фото"}),
		call("propose_meal_entry", map[string]any{
			"description": "Борщ со сметаной",
			"eaten_at":    time.Now().Format(time.RFC3339), // the model echoes "now"
			"confidence":  "high",
			"items":       []any{map[string]any{"name": "Борщ", "grams": 350, "kcal": 245, "protein_g": 8, "fat_g": 12, "carbs_g": 25, "fiber_g": 4}},
			"question":    "Со сметаной?", "question_options": []any{"Да", "Нет"},
		}),
		genai.NewContentFromText("", genai.RoleModel),
	}}
	n := New(llm, fixedVision("Тарелка борща, ~350 мл, сметана сверху"), nil, nil, nil, nil, 8, slog.Default())

	res, err := n.Process(context.Background(), ProcessInput{
		UserID:         -5,
		Images:         []domain.ImageBlob{{MimeType: "image/jpeg", Data: []byte{1}}},
		ImageKeys:      []string{"meals/-5/a.jpg"},
		PhotoTimes:     []time.Time{photo},
		DefaultEatenAt: photo,
		Now:            time.Now(),
		Timezone:       "UTC",
		Unattended:     true,
		Channel:        ChannelApp,
	})
	if err != nil {
		t.Fatalf("Process: %v", err)
	}
	if res.Proposed == nil || !res.Proposed.EatenAt.Equal(photo) {
		t.Fatalf("proposal time: %+v, want %v", res.Proposed, photo)
	}
	if res.Question == nil || res.Question.Text != "Со сметаной?" || len(res.Question.Options) != 2 {
		t.Errorf("question: %+v", res.Question)
	}
	if res.VisionNotes != "Тарелка борща, ~350 мл, сметана сверху" {
		t.Errorf("vision notes: %q", res.VisionNotes)
	}
	if !slices.Equal(res.Proposed.ImageKeys, []string{"meals/-5/a.jpg"}) || res.Proposed.Source != domain.SourcePhoto {
		t.Errorf("keys/source: %+v", res.Proposed)
	}
	if res.Usage.ModelCalls != 3 || res.Usage.PromptTokens != 300 || res.Usage.CachedTokens != 120 || res.Usage.OutputTokens != 30 || res.Usage.ToolCalls != 2 {
		t.Errorf("usage: %+v", res.Usage)
	}

	first := llm.requests[0]
	var offered []string
	for _, tl := range first.Config.Tools {
		for _, fd := range tl.FunctionDeclarations {
			offered = append(offered, fd.Name)
		}
	}
	for _, name := range []string{"ask_user", "update_meal_entry", "log_water", "log_activity"} {
		if slices.Contains(offered, name) {
			t.Errorf("unattended turn offered %s", name)
		}
	}
	if !slices.Contains(offered, "report_not_food") {
		t.Errorf("report_not_food not offered: %v", offered)
	}
	if si := first.Config.SystemInstruction; si == nil || !strings.Contains(si.Parts[0].Text, "# Канал: мобильное приложение") {
		t.Error("the app turn did not get the app prompt")
	}

	// The session is gone after EndSession.
	sid := res.SessionID
	if _, err := n.sessvc.Get(context.Background(), &session.GetRequest{AppName: appName, UserID: "-5", SessionID: sid}); err != nil {
		t.Fatalf("session should exist before EndSession: %v", err)
	}
	if err := n.EndSession(context.Background(), -5, sid); err != nil {
		t.Fatalf("EndSession: %v", err)
	}
	if _, err := n.sessvc.Get(context.Background(), &session.GetRequest{AppName: appName, UserID: "-5", SessionID: sid}); err == nil {
		t.Error("session survived EndSession")
	}
	if err := n.EndSession(context.Background(), -5, ""); err != nil {
		t.Errorf("empty session id: %v", err)
	}
}
