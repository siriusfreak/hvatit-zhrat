package agent

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"regexp"
	"strings"
	"sync"
	"sync/atomic"
	"time"
	"unicode"

	"github.com/google/jsonschema-go/jsonschema"
	"google.golang.org/adk/tool"
	"google.golang.org/adk/tool/functiontool"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/nutrition/openfoodfacts"
	"github.com/siriusfreak/hvatit-zhrat/internal/profile"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/web/tavily"
)

// toolDeps holds everything a tool handler needs to do its work for a single
// agent run. We instantiate one toolDeps per Process call so user_id is bound
// in closures (the model never sees or supplies user_id).
//
// images are the user-supplied photos for this turn. The reasoning model is
// text-only — it never sees image bytes. Instead it calls the analyze_images
// tool, which fetches bytes from here by index and forwards them to the
// dedicated vision model.
//
// allowedMealIDs decides the mode:
//   - empty                → NEW meal: agent gets save_meal_entry.
//   - exactly one element  → SINGLE edit (button or single-meal reply):
//     agent gets update_meal_entry, meal_id is auto-supplied by the closure.
//   - more than one        → MULTI edit (reply to a summary listing N meals):
//     agent gets update_meal_entry and MUST pass meal_id in input; the
//     handler validates it against this list.
type toolDeps struct {
	store          *postgres.Store
	off            *openfoodfacts.Client
	vision         Vision
	tavily         *tavily.Client // optional; nil means search_nutrition tool is hidden
	images         []domain.ImageBlob
	imageKeys      []string // S3 keys uploaded THIS turn (parallel to images)
	userID         int64
	allowedMealIDs []int64
	saved          *bool  // set when update_meal_entry / delete_meal_entry succeeds
	savedMealID    *int64 // populated alongside `saved`
	// progress, if set, streams a human status line to the user (e.g. per-photo
	// recognition progress). May be nil.
	progress func(string)
	// proposed captures the full MealEntry that propose_meal_entry built in
	// NEW-meal mode. The bot reads it after the run and asks the user to
	// confirm before persisting.
	proposed *domain.MealEntry
	// proposedRefinements are up to 3 short "what I'm unsure about" options
	// the agent offers; the bot turns them into tap-to-correct buttons.
	proposedRefinements []string
	// proposedRefinementPatches are the corrections of those options (app only, ADR-0004), parallel to them.
	proposedRefinementPatches []domain.Patch
	// proposedSplitDays > 1 means "spread this meal evenly over N days".
	proposedSplitDays int
	// asked is set by ask_user: a clarifying question the bot renders with
	// tap-able answer buttons instead of the model's free text.
	asked *Question
	// receipt is set by save_receipt once a store receipt has been persisted
	// (receipts are reference data, not diary entries — they don't need the
	// user's confirmation, they need an undo button). nil on a re-send.
	receipt *domain.Receipt
	// receiptSource / receiptRawText describe where the receipt text came
	// from — a photo read by vision, or a PDF's own text layer.
	receiptSource  domain.ReceiptSource
	receiptRawText string
	// now/loc anchor the turn in the user's timezone. Receipts print local
	// wall-clock time with no zone, so parsing needs the location.
	now time.Time
	loc *time.Location

	// App-only knobs (see ProcessInput); all zero for the bot.
	channel    Channel
	unattended bool // no ask_user, no direct writes, report_not_food offered
	draftOnly  bool // nothing written to the diary; edits come back as a proposal
	// defaultEatenAt anchors a proposal's eaten_at instead of "now".
	defaultEatenAt time.Time
	// editing are the meal snapshots of an edit turn (the bot pre-loads them),
	// so an update can keep the target's eaten_at without another query.
	editing []*domain.MealEntry
	// said is what the person wrote this turn (ProcessInput.Caption): an
	// update moves a meal to around «now» only when it names a time.
	said string
	// visionNotesIn is the description of photos from earlier turns that are
	// not attached again; visionNotes collects this turn's analyze_images output.
	visionNotesIn string
	visionNotes   []string
	// notFood is set by report_not_food.
	notFood string
	// proposedQuestion is the question asked inside propose_meal_entry.
	proposedQuestion *Question

	// containers are the person's live water containers this turn sees (ADR-0005; default first, ≤ 20);
	// containerPhoto loads a container's reference photo for match_container (nil = no such tool), and
	// matchCalls counts its calls. lang is the person's language (the app's; Russian for the bot).
	containers     []postgres.Container
	containerPhoto func(ctx context.Context, key string, crop postgres.Rect) (domain.ImageBlob, error)
	matchCalls     int
	lang           i18n.Lang
}

// pick returns the Telegram or the app wording of a text the model reads.
func (d *toolDeps) pick(telegram, app string) string {
	if d.channel == ChannelApp {
		return app
	}
	return telegram
}

// toolAllowed reports whether a tool of the bot's set is offered in this
// turn's mode. Unattended and DraftOnly runs never write the diary directly;
// the bot (both false) gets every tool, exactly as before.
func (d *toolDeps) toolAllowed(name string) bool {
	switch name {
	case "ask_user":
		return !d.unattended
	case "update_meal_entry":
		// DraftOnly keeps it only for an edit, where it prepares the change.
		return !d.unattended && (!d.draftOnly || len(d.allowedMealIDs) > 0)
	case "delete_meal_entry", "move_meal_to_day", "log_water", "log_activity":
		return !d.unattended && !d.draftOnly
	case "propose_water_entry":
		// The app's drafts of a new entry; an edit of a saved meal stays an edit.
		return d.channel == ChannelApp && len(d.allowedMealIDs) == 0
	case "match_container":
		if d.containerPhoto == nil || len(d.images) == 0 {
			return false
		}
		for _, c := range d.containers {
			if c.PhotoKey != "" {
				return true
			}
		}
		return false
	}
	return true
}

func buildTools(d *toolDeps) ([]tool.Tool, error) {
	analyze, err := functiontool.New(functiontool.Config{
		Name:        "analyze_images",
		Description: "Запросить описание присланных пользователем фото у vision-модели. Это ЕДИНСТВЕННЫЙ способ узнать, что на фото — ты сам картинки не видишь. image_ids — индексы фото от 0 до N-1 (см. подсказку в сообщении пользователя; пустой массив = все). prompt — подробная инструкция vision-модели на русском: что определить, оценить, прочитать.",
	}, makeAnalyzeImagesHandler(d))
	if err != nil {
		return nil, fmt.Errorf("analyze_images tool: %w", err)
	}

	recent, err := functiontool.New(functiontool.Config{
		Name:        "get_recent_meals",
		Description: "Получить список последних приёмов пищи пользователя за N дней. Используй в начале разговора, чтобы понять контекст и решить, нужно ли задавать уточнения.",
	}, makeGetRecentMealsHandler(d))
	if err != nil {
		return nil, fmt.Errorf("get_recent_meals tool: %w", err)
	}

	similar, err := functiontool.New(functiontool.Config{
		Name:        "find_similar_past_meals",
		Description: "Найти похожие записи в дневнике пользователя по подстроке описания (например, 'овсянка'). Используй для ориентира на цифры из прошлых записей.",
	}, makeFindSimilarHandler(d))
	if err != nil {
		return nil, fmt.Errorf("find_similar_past_meals tool: %w", err)
	}

	barcode, err := functiontool.New(functiontool.Config{
		Name:        "lookup_off_barcode",
		Description: "Запросить продукт в Open Food Facts по штрихкоду (EAN/UPC). Возвращает КБЖУ на 100 г. Используй для упакованных продуктов когда виден штрихкод.",
	}, makeLookupBarcodeHandler(d))
	if err != nil {
		return nil, fmt.Errorf("lookup_off_barcode tool: %w", err)
	}

	search, err := functiontool.New(functiontool.Config{
		Name:        "search_off_product",
		Description: "Поиск продуктов в Open Food Facts по тексту (название/бренд). Возвращает до 5 кандидатов с КБЖУ на 100 г.",
	}, makeSearchOFFHandler(d))
	if err != nil {
		return nil, fmt.Errorf("search_off_product tool: %w", err)
	}

	proposeSch, err := proposeSchema(d.channel)
	if err != nil {
		return nil, fmt.Errorf("propose_meal_entry schema: %w", err)
	}
	updateSchema, err := mealSchema[UpdateMealInput]()
	if err != nil {
		return nil, fmt.Errorf("update_meal_entry schema: %w", err)
	}

	proposeMeal, err := functiontool.New(functiontool.Config{
		InputSchema: proposeSch,
		Name:        "propose_meal_entry",
		Description: d.pick(
			"Подготовить НОВУЮ запись приёма пищи (не сохраняет — пользователь подтвердит кнопкой). Зови ровно один раз, когда определил состав. items — массив компонентов с КБЖУ на КОНКРЕТНУЮ массу (не на 100 г). После вызова твой текст-ответ НЕ нужен: бот сам покажет пользователю расклад и кнопки. Если еда куплена/приготовлена на несколько дней («это на 3 дня») — передай split_days=N и считай КБЖУ на ВЕСЬ объём: бот сам разложит поровну по дням. water_ml — вклад приёма в норму воды (мл): любой безалкогольный напиток (вода, кофе, чай, молоко, сок, газировка) и лёгкое пиво ≤4% — полный объём; суп/бульон — ~80% объёма; твёрдая еда — 0; вино/крепкий алкоголь — 0. У каждого item указывай fiber_g (клетчатка, г): с этикетки (Ballaststoffe/Fibre) или по справочным значениям на данную массу.",
			"Подготовить НОВУЮ запись приёма пищи (не сохраняет — человек подтвердит её в приложении). Зови ровно один раз, когда определил состав. items — массив компонентов с КБЖУ на КОНКРЕТНУЮ массу (не на 100 г). После вызова твой текст-ответ НЕ нужен: приложение само покажет черновик. Если еда куплена/приготовлена на несколько дней («это на 3 дня») — передай split_days=N и считай КБЖУ на ВЕСЬ объём: приложение само разложит поровну по дням. water_ml — вклад приёма в норму воды (мл): любой безалкогольный напиток (вода, кофе, чай, молоко, сок, газировка) и лёгкое пиво ≤4% — полный объём; суп/бульон — ~80% объёма; твёрдая еда — 0; вино/крепкий алкоголь — 0. У каждого item указывай fiber_g (клетчатка, г): с этикетки (Ballaststoffe/Fibre) или по справочным значениям на данную массу. Если оценить можно, но одна вещь заметно меняет цифры, — задай вопрос прямо в черновике: question и question_options. Каждое уточнение в refinements и каждый вариант в question_options — объект: label и готовая поправка (set_grams, scale_all, scale_items, remove_items, add_items, replace_items, water_ml, confidence после поправки; позиции — индексы в items этого вызова), приложение применит её по нажатию без тебя."),
	}, makeProposeMealHandler(d))
	if err != nil {
		return nil, fmt.Errorf("propose_meal_entry tool: %w", err)
	}

	// In DraftOnly mode an edit is prepared, not saved: the person confirms it.
	updateCfg := functiontool.Config{
		InputSchema: updateSchema,
		Name:        "update_meal_entry",
		Description: "Обновить СУЩЕСТВУЮЩИЙ приём пищи в режиме редактирования. Полностью заменяет description/items (передавай ПОЛНЫЙ новый состав, не дельту). meal_id берётся из контекста — НЕ передавай его параметром.",
	}
	updateHandler := makeUpdateMealHandler(d)
	if d.draftOnly {
		updateCfg.Description = "Подготовить ПРАВКУ сохранённого приёма пищи (не сохраняет — человек подтвердит её в приложении). Полностью заменяет description/items (передавай ПОЛНЫЙ новый состав, не дельту). eaten_at передавай, только если человек просит другое время — без него время приёма останется прежним. meal_id берётся из контекста — НЕ передавай его параметром. После вызова текст не нужен."
		updateHandler = makeProposeEditHandler(d)
	}
	updateMeal, err := functiontool.New(updateCfg, updateHandler)
	if err != nil {
		return nil, fmt.Errorf("update_meal_entry tool: %w", err)
	}

	deleteMeal, err := functiontool.New(functiontool.Config{
		Name:        "delete_meal_entry",
		Description: "Удалить приём пищи из дневника. Только в режиме редактирования. Если меню сводки содержит несколько блюд — обязательно передай meal_id (выбери нужное по описанию пользователя). Если редактируется один приём — meal_id не нужен.",
	}, makeDeleteMealHandler(d))
	if err != nil {
		return nil, fmt.Errorf("delete_meal_entry tool: %w", err)
	}

	moveMeal, err := functiontool.New(functiontool.Config{
		Name:        "move_meal_to_day",
		Description: "Сдвинуть дату приёма пищи на days_back дней назад (1 = вчера, 2 = позавчера). Время суток (HH:MM) сохраняется. Только в режиме редактирования. meal_id обязателен в multi-edit.",
	}, makeMoveMealHandler(d))
	if err != nil {
		return nil, fmt.Errorf("move_meal_to_day tool: %w", err)
	}

	today, err := functiontool.New(functiontool.Config{
		Name:        "get_today_summary",
		Description: "Получить сумму ккал/Б/Ж/У за сегодня плюс цели пользователя. Зови сразу после save_meal_entry, чтобы построить итоговый ответ.",
	}, makeGetTodayHandler(d))
	if err != nil {
		return nil, fmt.Errorf("get_today_summary tool: %w", err)
	}

	profile, err := functiontool.New(functiontool.Config{
		Name:        "get_user_profile",
		Description: "Получить профиль пользователя: дневные цели по КБЖУ, часовой пояс. Используй редко — обычно достаточно get_today_summary.",
	}, makeGetProfileHandler(d))
	if err != nil {
		return nil, fmt.Errorf("get_user_profile tool: %w", err)
	}

	// Tool set:
	//   - propose_meal_entry → доступен только в NEW-mode (не имеет
	//     смысла внутри сводки-редактирования, там пользователь правит
	//     существующие, а не добавляет).
	//   - update/delete/move → доступны ВЕЗДЕ. В edit-mode meal_id
	//     ограничивается allowedMealIDs (см. handlers). В NEW-mode
	//     агент должен сам найти meal_id через get_recent_meals и
	//     передать его явно — это разблокирует случай "перенеси
	//     завтрак на вчера" без reply на запись.
	logWaterDesc := "Записать выпитую ВОДУ (не еду и не калорийные напитки) в мл. Стакан ≈ 250, кружка ≈ 300, бутылка ≈ 500, литр = 1000. Возвращает итог за сегодня и дневную цель."
	if len(d.containers) > 0 {
		logWaterDesc += " Вода из ёмкости человека (список в сообщении) — container_id и fraction (1 — целая, 0.5 — половина), ml тогда можно не передавать."
	}
	logWater, err := functiontool.New(functiontool.Config{
		Name:        "log_water",
		Description: logWaterDesc,
	}, makeLogWaterHandler(d))
	if err != nil {
		return nil, fmt.Errorf("log_water tool: %w", err)
	}

	askUser, err := functiontool.New(functiontool.Config{
		Name: "ask_user",
		Description: d.pick(
			"Задать пользователю ОДИН уточняющий вопрос с 2–4 короткими вариантами ответа — бот покажет их кнопками. Используй ВМЕСТО текстового вопроса. Варианты — конкретные альтернативы с цифрами, напр. «Всю упаковку (190 г, ~456 ккал)», «Половину (~228 ккал)», «Другое количество». После вызова ничего не пиши.",
			"Задать человеку ОДИН уточняющий вопрос с 2–4 короткими вариантами ответа — приложение покажет их кнопками. Только когда без ответа оценить совсем нельзя; если можно — лучше черновик с question. Варианты — конкретные альтернативы с цифрами, напр. «Всю упаковку (190 г, ~456 ккал)», «Половину (~228 ккал)», «Другое количество». После вызова ничего не пиши."),
	}, makeAskUserHandler(d))
	if err != nil {
		return nil, fmt.Errorf("ask_user tool: %w", err)
	}

	saveReceipt, err := functiontool.New(functiontool.Config{
		Name: "save_receipt",
		Description: d.pick(
			"Сохранить КАССОВЫЙ ЧЕК из магазина в отдельный журнал покупок (это НЕ приём пищи и НЕ калории). Зови, когда analyze_images вернула описание, начинающееся с «ТИП: ЧЕК», или когда в сообщении есть блок «ТЕКСТ ЧЕКА». store — КОРОТКОЕ название сети или магазина («REWE», «Пятёрочка», «Ozon»), без адреса, юрлица и ИНН. items — все позиции чека: raw_name как напечатано в чеке (дословно, с сокращениями, на языке чека), name — читаемое название ПО-РУССКИ (переведи, если чек не на русском: «VOLLKORNTOAST» → «Тост цельнозерновой»), brand, category — обязательно, одно обиходное РУССКОЕ слово («хлеб», «молочное», «овощи», «мясо», «напитки», «сладкое»): именно по нему потом находится покупка, когда пользователь пишет «кусок хлеба», quantity+unit («шт»/«кг»/«л»/«уп»), pack_g — масса/объём одной упаковки в граммах или мл, если она есть в названии («400г» → 400), price. not_food=true для несъедобного (пакет, бытовая химия). purchased_at — дата и время с чека. Потом НИЧЕГО не пиши: бот сам покажет карточку чека.",
			"Сохранить КАССОВЫЙ ЧЕК из магазина в отдельный журнал покупок (это НЕ приём пищи и НЕ калории). Зови, когда analyze_images вернула описание, начинающееся с «ТИП: ЧЕК», или когда в сообщении есть блок «ТЕКСТ ЧЕКА». store — КОРОТКОЕ название сети или магазина («REWE», «Пятёрочка», «Ozon»), без адреса, юрлица и ИНН. items — все позиции чека: raw_name как напечатано в чеке (дословно, с сокращениями, на языке чека), name — читаемое название ПО-РУССКИ (переведи, если чек не на русском: «VOLLKORNTOAST» → «Тост цельнозерновой»), brand, category — обязательно, одно обиходное РУССКОЕ слово («хлеб», «молочное», «овощи», «мясо», «напитки», «сладкое»): именно по нему потом находится покупка, когда пользователь пишет «кусок хлеба», quantity+unit («шт»/«кг»/«л»/«уп»), pack_g — масса/объём одной упаковки в граммах или мл, если она есть в названии («400г» → 400), price. not_food=true для несъедобного (пакет, бытовая химия). purchased_at — дата и время с чека. Чек сохраняется сразу, без подтверждения. Потом НИЧЕГО не пиши: приложение само покажет карточку чека."),
	}, makeSaveReceiptHandler(d))
	if err != nil {
		return nil, fmt.Errorf("save_receipt tool: %w", err)
	}

	findPurchases, err := functiontool.New(functiontool.Config{
		Name:        "find_recent_purchases",
		Description: "Найти продукт в ЧЕКАХ пользователя (что он реально покупал). Зови ВСЕГДА, когда еда названа обобщённо («хлеб», «сыр», «йогурт», «молоко») — в чеке может быть указан конкретный продукт (цельнозерновой, 5%, бренд, вес упаковки), и тогда КБЖУ будет точнее. query — ключевое слово в начальной форме, одно-два слова («хлеб», «молоко»); пустой query = последние покупки списком. days — глубина поиска, по умолчанию 30. У найденной покупки обычно уже есть КБЖУ на 100 г (поля kcal_per_100g, protein_g_per_100g, …) — бери их и просто пересчитай на съеденную массу, ничего дополнительно искать не нужно.",
	}, makeFindPurchasesHandler(d))
	if err != nil {
		return nil, fmt.Errorf("find_recent_purchases tool: %w", err)
	}

	logActivity, err := functiontool.New(functiontool.Config{
		Name:        "log_activity",
		Description: "Записать ФИЗИЧЕСКУЮ АКТИВНОСТЬ, чтобы отработать перенесённый калорийный долг (когда пользователь говорит «прошёл час пешком», «покатался 40 минут на велике», «полчаса на лестничном тренажёре»). kind — вид: ходьба, быстрая ходьба, бег, велосипед, лестничный тренажёр, эллипс, плавание, силовая. Объём передавай в той единице, в которой сказал пользователь: minutes — минуты; km — километры для ходьбы, бега, велосипеда и плавания («пробежал 7 км»); floors — этажи для лестничного тренажёра («прошёл 120 этажей»). Достаточно одного из трёх, пересчёт инструмент делает сам. Для ходьбы, быстрой ходьбы и бега можно передать speed_kmh и incline_percent (беговая дорожка или подъём: «5 км/ч, уклон 15%») — расход посчитается по уравнениям ACSM с учётом уклона. Тренировка записывается всегда и учитывается в расчёте веса; с дневной нормы списывает ТОЛЬКО существующий долг и никогда не создаёт запас сверх нормы. Не зови для еды и не зови, если пользователь просто упомянул спорт в прошедшем времени без намерения записать.",
	}, makeLogActivityHandler(d))
	if err != nil {
		return nil, fmt.Errorf("log_activity tool: %w", err)
	}

	proposeWater, err := functiontool.New(functiontool.Config{
		Name:        "propose_water_entry",
		Description: "Подготовить черновик ТОЛЬКО ВОДЫ (не сохраняет — человек подтвердит в приложении): «выпил бутылку», «стакан воды», фото своей бутылки или стакана без еды. container_id — ёмкость из списка «Ёмкости человека» (#12 → 12) и fraction (1 — целая, 0.5 — половина, 2 — две; мл посчитает сервер); без ёмкости — ml (10–5000). Вода к еде — это propose_meal_entry с water_container_id, а не этот инструмент; калорийный напиток (сок, латте, какао) — тоже propose_meal_entry. confidence — уверенность в объёме. refinements — до 3 поправок, каждая label и set_water ({container_id, fraction} или {ml}): «Половина · 375 мл», «Две · 1,5 л», «Это «Синий стакан» · 300 мл». После вызова текст не нужен.",
	}, makeProposeWaterHandler(d))
	if err != nil {
		return nil, fmt.Errorf("propose_water_entry tool: %w", err)
	}
	matchContainer, err := functiontool.New(functiontool.Config{
		Name:        "match_container",
		Description: "Сравнить фото этого хода с эталонными фото ёмкостей человека (у которых в списке «есть эталонное фото»), когда на фото бутылка, стакан или кружка и неясно, его ли это ёмкость. image_id — индекс фото хода, container_ids — 1–3 кандидата. Возвращает по каждому yes / no / unsure и насколько полна ёмкость на фото. Не больше двух вызовов за ход.",
	}, makeMatchContainerHandler(d))
	if err != nil {
		return nil, fmt.Errorf("match_container tool: %w", err)
	}

	// The bot's order is kept (the model sees the tools in this order); the
	// app's modes only leave some out.
	all := []tool.Tool{analyze, recent, similar, barcode, search, today, profile, updateMeal, deleteMeal, moveMeal, logWater, askUser, saveReceipt, findPurchases, logActivity, matchContainer}
	tools := make([]tool.Tool, 0, len(all)+4)
	for _, t := range all {
		if d.toolAllowed(t.Name()) {
			tools = append(tools, t)
		}
	}
	if len(d.allowedMealIDs) == 0 {
		tools = append(tools, proposeMeal)
	}
	if d.toolAllowed("propose_water_entry") {
		tools = append(tools, proposeWater)
	}
	if d.unattended {
		notFood, err := functiontool.New(functiontool.Config{
			Name:        "report_not_food",
			Description: "Сообщить, что на фото нет ничего съеденного или выпитого (люди, пейзаж, документ, скриншот, животное, пустая тарелка без признаков еды). reason — короткая причина по-русски для человека, одна фраза («на фото кот, а не ужин»). Зови вместо propose_meal_entry; кассовый чек — это save_receipt, а не report_not_food. После вызова ничего не пиши.",
		}, makeReportNotFoodHandler(d))
		if err != nil {
			return nil, fmt.Errorf("report_not_food tool: %w", err)
		}
		tools = append(tools, notFood)
	}
	// search_nutrition виден только если ключ настроен. В обоих режимах
	// (новый приём + редактирование) — иногда полезно дёрнуть веб для
	// экзотики, для которой OFF не даёт цифр.
	if d.tavily != nil {
		searchNutrition, err := functiontool.New(functiontool.Config{
			Name:        "search_nutrition",
			Description: "Поиск информации о продукте в интернете через Tavily. Используй, когда OFF ничего не нашла, а продукт нетривиальный (региональный бренд, ресторанное меню, малоизвестная кухня). Запрос лучше на нативном языке продукта. Возвращает топ-N сниппетов с URL.",
		}, makeSearchNutritionHandler(d))
		if err != nil {
			return nil, fmt.Errorf("search_nutrition tool: %w", err)
		}
		tools = append(tools, searchNutrition)
	}
	return tools, nil
}

// mealSchema is the input schema of a meal tool with confidence limited to
// the scale: the model is offered the three values, not a free string (it
// used to leave the field out, and the server filled in "medium").
func mealSchema[T any]() (*jsonschema.Schema, error) {
	s, err := jsonschema.For[T](nil)
	if err != nil {
		return nil, err
	}
	p := s.Properties["confidence"]
	if p == nil {
		return nil, errors.New("no confidence property")
	}
	p.Enum = make([]any, 0, len(domain.Confidences))
	for _, c := range domain.Confidences {
		p.Enum = append(p.Enum, string(c))
	}
	return s, nil
}

// --- analyze_images ---

// visionPolicy is prepended to EVERY vision prompt. It exists because the
// reasoning model's own prompt wording is not reliable enough: without it the
// vision model happily described the serving-suggestion picture printed on a
// herring tub as "mashed potatoes and broccoli on the table", and the agent
// then billed them on top of the label's calories.
const visionPolicy = `ПРАВИЛА ОПИСАНИЯ (обязательны, важнее задания ниже):
1. Описывай только РЕАЛЬНУЮ еду, физически присутствующую в кадре. Изображения еды, напечатанные на упаковке (картинка сервировки / Serviervorschlag / фото блюда на этикетке), — это печать, а не еда: НЕ перечисляй их как продукты. Можно одной фразой отметить «на упаковке напечатана картинка сервировки».
2. Упакованный продукт — это ОДИН продукт. Укажи: тип/название с этикетки, массу нетто, ДОСЛОВНО панель пищевой ценности (ккал, белки, жиры, углеводы) с указанием базы (на 100 г / на порцию / на упаковку), штрихкод. Список ингредиентов (Zutaten/состав) — одной строкой «состав: …», НЕ как отдельные продукты.
3. Если в кадре весы — точная масса с дисплея. Если рядом с упаковкой на столе/тарелке реально лежит другая еда — опиши её отдельно с оценкой массы.
4. Если на фото КАССОВЫЙ ЧЕК, счёт из кафе, накладная или скриншот заказа доставки — это НЕ еда на столе. Первой строкой напиши ровно «ТИП: ЧЕК», затем перепиши чек как есть и ничего не додумывай: магазин, дату и время, потом КАЖДУЮ позицию отдельной строкой в виде «название дословно | количество с единицей | цена», в конце строку «ИТОГО: …». Сокращения с чека («ХЛЕБ ЦЕЛЬНОЗЕРН.ХАР.400Г») сохраняй дословно, не расшифровывай. Что не читается — пиши «?».

Задание: `

type AnalyzeImagesInput struct {
	ImageIDs []int  `json:"image_ids,omitempty"`
	Prompt   string `json:"prompt"`
}

type AnalyzeImagesOutput struct {
	Description string `json:"description"`
}

func makeAnalyzeImagesHandler(d *toolDeps) func(tool.Context, AnalyzeImagesInput) (AnalyzeImagesOutput, error) {
	return func(ctx tool.Context, in AnalyzeImagesInput) (AnalyzeImagesOutput, error) {
		if len(d.images) == 0 {
			if d.visionNotesIn != "" {
				return AnalyzeImagesOutput{}, errors.New("в этот ход фото не приложены — их описание уже есть в сообщении (блок «Описание фото этого приёма»), опирайся на него")
			}
			return AnalyzeImagesOutput{}, errors.New("к этому сообщению фото не приложены")
		}
		if d.vision == nil {
			return AnalyzeImagesOutput{}, errors.New("vision client not configured")
		}

		// Empty/missing ImageIDs == "all images". Otherwise validate every id
		// and pick the corresponding image. We keep the ids so each photo can
		// be labelled in the combined description.
		var ids []int
		if len(in.ImageIDs) == 0 {
			for i := range d.images {
				ids = append(ids, i)
			}
		} else {
			seen := make(map[int]struct{}, len(in.ImageIDs))
			for _, id := range in.ImageIDs {
				if id < 0 || id >= len(d.images) {
					return AnalyzeImagesOutput{}, fmt.Errorf("неверный image_id %d (всего фото: %d)", id, len(d.images))
				}
				if _, dup := seen[id]; dup {
					continue
				}
				seen[id] = struct{}{}
				ids = append(ids, id)
			}
		}

		// Always prepend the vision policy: the vision model must not turn
		// packaging artwork or ingredient lists into "food", regardless of how
		// the reasoning model phrased its prompt.
		prompt := visionPolicy + strings.TrimSpace(in.Prompt) + visionContainersLine(d.containers)

		// Recognise photos IN PARALLEL, one vision call per image: a single call
		// over many images is slow and timeout-prone, and separate calls let us
		// fan out, stream "распознано k/N" progress, and survive a single failure.
		// Concurrency is capped so we don't hammer the endpoint into 429s.
		total := len(ids)
		type result struct {
			text string
			err  error
		}
		results := make([]result, total)

		const maxConcurrent = 6
		sem := make(chan struct{}, maxConcurrent)
		var wg sync.WaitGroup
		var done int64
		var pmu sync.Mutex // serialises progress edits (the callback isn't concurrency-safe)

		if d.progress != nil {
			d.progress(fmt.Sprintf("🔍 Распознаю фото (0/%d)…", total))
		}
		for i, id := range ids {
			wg.Add(1)
			go func(i, id int) {
				defer wg.Done()
				sem <- struct{}{}
				defer func() { <-sem }()

				text, err := d.vision.Describe(asCtx(ctx), prompt, []domain.ImageBlob{d.images[id]})
				results[i] = result{text: text, err: err}

				if d.progress != nil {
					k := atomic.AddInt64(&done, 1)
					pmu.Lock()
					d.progress(fmt.Sprintf("🔍 Распознаю фото (%d/%d)…", k, total))
					pmu.Unlock()
				}
			}(i, id)
		}
		wg.Wait()

		// Assemble in original id order so the reasoning model reads them
		// deterministically.
		var b strings.Builder
		var firstErr error
		okCount := 0
		for i, id := range ids {
			r := results[i]
			if r.err != nil {
				if firstErr == nil {
					firstErr = r.err
				}
				fmt.Fprintf(&b, "Фото %d: (не удалось распознать: %v)\n\n", id, r.err)
				continue
			}
			okCount++
			if total > 1 {
				fmt.Fprintf(&b, "Фото %d:\n%s\n\n", id, strings.TrimSpace(r.text))
			} else {
				b.WriteString(strings.TrimSpace(r.text))
			}
		}
		if okCount == 0 {
			return AnalyzeImagesOutput{}, fmt.Errorf("vision: %w", firstErr)
		}
		if d.progress != nil {
			d.progress("🧠 Свожу состав воедино…")
		}
		out := strings.TrimSpace(b.String())
		// A receipt transcript is worth keeping verbatim: save_receipt stores
		// it as the receipt's raw_text, so a bad parse can be re-read later
		// without asking the user to photograph the receipt again.
		if d.receiptRawText == "" && strings.Contains(out, "ТИП: ЧЕК") {
			d.receiptRawText = out
			d.receiptSource = domain.ReceiptSourcePhoto
		}
		d.visionNotes = append(d.visionNotes, out)
		return AnalyzeImagesOutput{Description: out}, nil
	}
}

// --- get_recent_meals ---

type GetRecentMealsInput struct {
	Days int `json:"days,omitempty"`
}
type GetRecentMealsOutput struct {
	Meals []postgres.RecentMealRow `json:"meals"`
}

func makeGetRecentMealsHandler(d *toolDeps) func(tool.Context, GetRecentMealsInput) (GetRecentMealsOutput, error) {
	return func(ctx tool.Context, in GetRecentMealsInput) (GetRecentMealsOutput, error) {
		days := in.Days
		if days <= 0 {
			days = 7
		}
		meals, err := d.store.RecentMeals(asCtx(ctx), d.userID, days, 20)
		if err != nil {
			return GetRecentMealsOutput{}, err
		}
		return GetRecentMealsOutput{Meals: meals}, nil
	}
}

// --- find_similar_past_meals ---

type FindSimilarInput struct {
	Query string `json:"query"`
}
type FindSimilarOutput struct {
	Meals []postgres.RecentMealRow `json:"meals"`
}

func makeFindSimilarHandler(d *toolDeps) func(tool.Context, FindSimilarInput) (FindSimilarOutput, error) {
	return func(ctx tool.Context, in FindSimilarInput) (FindSimilarOutput, error) {
		if in.Query == "" {
			return FindSimilarOutput{}, nil
		}
		meals, err := d.store.FindSimilarMeals(asCtx(ctx), d.userID, in.Query, 3)
		if err != nil {
			return FindSimilarOutput{}, err
		}
		return FindSimilarOutput{Meals: meals}, nil
	}
}

// --- lookup_off_barcode ---

type LookupBarcodeInput struct {
	Barcode string `json:"barcode"`
}
type LookupBarcodeOutput struct {
	Found   bool                   `json:"found"`
	Product *openfoodfacts.Product `json:"product,omitempty"`
	Message string                 `json:"message,omitempty"`
}

func makeLookupBarcodeHandler(d *toolDeps) func(tool.Context, LookupBarcodeInput) (LookupBarcodeOutput, error) {
	return func(ctx tool.Context, in LookupBarcodeInput) (LookupBarcodeOutput, error) {
		p, err := d.off.LookupBarcode(asCtx(ctx), in.Barcode)
		if errors.Is(err, openfoodfacts.ErrNotFound) {
			return LookupBarcodeOutput{Found: false, Message: "not found in Open Food Facts"}, nil
		}
		if err != nil {
			return LookupBarcodeOutput{Found: false, Message: err.Error()}, nil
		}
		return LookupBarcodeOutput{Found: true, Product: p}, nil
	}
}

// --- search_off_product ---

type SearchOFFInput struct {
	Query string `json:"query"`
}
type SearchOFFOutput struct {
	Products []openfoodfacts.Product `json:"products"`
}

func makeSearchOFFHandler(d *toolDeps) func(tool.Context, SearchOFFInput) (SearchOFFOutput, error) {
	return func(ctx tool.Context, in SearchOFFInput) (SearchOFFOutput, error) {
		if in.Query == "" {
			return SearchOFFOutput{}, nil
		}
		products, err := d.off.Search(asCtx(ctx), in.Query, 5)
		if err != nil {
			return SearchOFFOutput{}, err
		}
		return SearchOFFOutput{Products: products}, nil
	}
}

// --- save_meal_entry ---

type SaveMealItem struct {
	Name     string  `json:"name"`
	Grams    float64 `json:"grams"`
	Kcal     float64 `json:"kcal"`
	ProteinG float64 `json:"protein_g"`
	FatG     float64 `json:"fat_g"`
	CarbsG   float64 `json:"carbs_g"`
	FiberG   float64 `json:"fiber_g,omitempty"` // dietary fibre, g (label "Ballaststoffe"/"Fibre" first)
	Source   string  `json:"source,omitempty"`  // "model" | "openfoodfacts" | "user"
}

type SaveMealInput struct {
	// EatenAt is an RFC3339 timestamp. If empty, "now" is used.
	EatenAt     string         `json:"eaten_at,omitempty"`
	Description string         `json:"description"`
	Items       []SaveMealItem `json:"items"`
	// "high" | "medium" | "low", required: the model reads the scale here
	// (and in the prompt's «Уверенность»); mealSchema limits it to the enum.
	Confidence string `json:"confidence" jsonschema:"обязательно: уверенность в оценке КБЖУ по самому слабому звену (масса и состав). high — масса известна (весы, масса нетто съеденной целиком упаковки, граммы или штуки назвал человек) и КБЖУ известны (этикетка, штрихкод/OFF, покупка из чека, его прошлая такая же запись, простой продукт со стабильным составом), неточность до ~10%; medium — масса на глаз по референсу (тарелка, ложка, рука, стандартная порция) или в блюде угаданы масло, соус, жирность, неточность ~20%; low — нет референса, порция и состав угаданы"`
	// "photo" | "text" | "barcode"
	Source string `json:"source,omitempty"`
	// Refinements: up to 3 SHORT alternative-assumption options the agent is
	// unsure about (e.g. "На сливочном масле", "Порция 300 г", "Молоко 3.2%").
	// The bot renders them as tap-to-correct buttons under the proposal. Omit
	// when fully confident.
	//
	// In the app (ADR-0004) each one is an object: the label plus the correction it makes, which the
	// server applies without the AI when tapped (PatchInput; a plain string is still accepted).
	Refinements []PatchInput `json:"refinements,omitempty" jsonschema:"необязательно: до 3 готовых поправок, в которых ты сомневаешься; каждая — label (≤40 символов, итог с цифрами) и что именно меняется (scale_all, replace_items, set_grams, scale_items, remove_items, add_items, water_ml) плюс confidence после поправки; позиции — индексы в items этого вызова (с 0)"`
	// SplitDays: when the user bought/cooked food to eat over several days
	// ("это на 3 дня"), set N (2..14). items must then describe the WHOLE
	// amount; the bot splits it evenly into N daily entries starting today.
	SplitDays int `json:"split_days,omitempty"`
	// WaterML: hydration contribution of this meal in ml (science: any
	// non-alcoholic drink and light beer ≤4% count 1:1, soups ~80% of volume,
	// solid food 0, wine/spirits 0). Logged into the water diary on save.
	WaterML int `json:"water_ml,omitempty"`
	// WaterContainerID / WaterFraction (ADR-0005): the meal's water came from one of the person's containers;
	// water_ml is then round(volume × fraction).
	WaterContainerID int64   `json:"water_container_id,omitempty" jsonschema:"необязательно: вода к еде из ёмкости человека (#12 → 12 из списка «Ёмкости человека»); water_ml тогда посчитает сервер"`
	WaterFraction    float64 `json:"water_fraction,omitempty" jsonschema:"необязательно: доля этой ёмкости (1 — целая, 0.5 — половина); по умолчанию 1"`
	// Question / QuestionOptions: one doubt asked inside the draft itself
	// (the draft can still be saved as is). Returned as ProcessResult.Question.
	Question        string       `json:"question,omitempty" jsonschema:"необязательно: один уточняющий вопрос прямо в черновике, когда оценить можно, но ответ заметно меняет КБЖУ (черновик всё равно можно сохранить как есть)"`
	QuestionOptions []PatchInput `json:"question_options,omitempty" jsonschema:"необязательно: 2–4 варианта ответа на question, каждый — label (≤48 символов, конкретная альтернатива с цифрами) и поправка, которую он делает (как у refinements); ПЕРВЫМ ставь тот вариант, из которого посчитан этот черновик: поправки у него нет, только confidence"`
}

// clampWaterML bounds the agent-supplied hydration contribution.
func clampWaterML(ml int) int {
	if ml < 0 {
		return 0
	}
	if ml > 5000 {
		return 5000
	}
	return ml
}

// clampSplitDays normalises the agent-supplied split: 0/1 = no split, max 14.
func clampSplitDays(n int) int {
	if n < 2 {
		return 0
	}
	if n > 14 {
		return 14
	}
	return n
}

type SaveMealOutput struct {
	ID            int64   `json:"id"`
	TotalKcal     float64 `json:"total_kcal"`
	TotalProteinG float64 `json:"total_protein_g"`
	TotalFatG     float64 `json:"total_fat_g"`
	TotalCarbsG   float64 `json:"total_carbs_g"`
	// Warnings name the chips whose correction could not be used (ADR-0004): they still show, but ask the
	// AI again when tapped. Not an error: the proposal stands.
	Warnings []string `json:"warnings,omitempty"`
}

func makeProposeMealHandler(d *toolDeps) func(tool.Context, SaveMealInput) (SaveMealOutput, error) {
	return func(_ tool.Context, in SaveMealInput) (SaveMealOutput, error) {
		if len(in.Items) == 0 {
			return SaveMealOutput{}, errors.New("items must not be empty")
		}
		entry := buildEntryFromInput(d, in)
		// Capture for the bot — DO NOT persist; the user confirms via button.
		copy := entry
		copy.WaterML = clampWaterML(in.WaterML)
		if in.WaterContainerID != 0 {
			c, ok := findContainer(d.containers, in.WaterContainerID)
			if !ok {
				return SaveMealOutput{}, fmt.Errorf("water_container_id %d: нет такой ёмкости (%s)", in.WaterContainerID, containerIDs(d.containers))
			}
			f := in.WaterFraction
			if f == 0 {
				f = 1
			}
			ml := domain.PourML(c.VolumeML, f)
			if ml == 0 {
				return SaveMealOutput{}, fmt.Errorf("water_fraction %v: нужна доля от 0.05 до 5", in.WaterFraction)
			}
			copy.WaterML = ml
			copy.Water = &domain.MealWater{ContainerID: c.ID, Name: c.Name, Fraction: f}
		}
		d.proposed = &copy
		refs := sanitizeChips(in.Refinements, 40, 3, false)
		d.proposedRefinements = labels(refs)
		d.proposedRefinementPatches = nil
		d.proposedSplitDays = clampSplitDays(in.SplitDays)
		// A later proposal in the same turn replaces the earlier one, its
		// question included.
		d.proposedQuestion = nil
		opts := sanitizeChips(in.QuestionOptions, 48, 4, true)
		if q := strings.TrimSpace(in.Question); q != "" {
			d.proposedQuestion = &Question{Text: truncateRunes(q, 300), Options: labels(opts)}
		}
		var warnings []string
		if d.channel == ChannelApp {
			// The chips carry their corrections (ADR-0004); the bot only shows the labels.
			var w []string
			d.proposedRefinementPatches, warnings = chipPatches(copy, refs, "refinement", -1, d.containers)
			if d.proposedQuestion != nil {
				d.proposedQuestion.OptionPatches, w = chipPatches(copy, opts, "question option", 0, d.containers)
				warnings = append(warnings, w...)
			}
		}
		// Return 0 id so the agent doesn't think it has a saved record.
		return SaveMealOutput{
			TotalKcal:     entry.TotalKcal,
			TotalProteinG: entry.TotalProteinG,
			TotalFatG:     entry.TotalFatG,
			TotalCarbsG:   entry.TotalCarbsG,
			Warnings:      warnings,
		}, nil
	}
}

// buildEntryFromInput converts the agent-supplied SaveMealInput into a
// domain.MealEntry, applying defaults and binding user_id / image_keys from
// the closure (which the agent can NOT override).
//
// Safety net on eaten_at: the model occasionally hallucinates dates from its
// training prior ("сегодняшний" завтрак on 24.05 last year, etc.). If the
// supplied timestamp is more than 24 h in the past or in the future, we
// silently snap it to now — better to log meals on the right day than to
// honour the model's bad guess. Explicit "I ate this yesterday" still works
// because it fits inside the 24 h window.
//
// With d.defaultEatenAt set (the app: capture time of the first photo) the
// window and the default move there: a photo from last week keeps its day,
// and the model echoing "now" does not drag it to today.
func buildEntryFromInput(d *toolDeps, in SaveMealInput) domain.MealEntry {
	base := time.Now().UTC()
	if !d.defaultEatenAt.IsZero() {
		base = d.defaultEatenAt.UTC()
	}
	eatenAt := base
	if in.EatenAt != "" {
		if t, err := time.Parse(time.RFC3339, in.EatenAt); err == nil {
			delta := base.Sub(t)
			if delta <= 24*time.Hour && delta >= -1*time.Hour {
				eatenAt = t
			}
		}
	}
	entry := domain.MealEntry{
		TGUserID:    d.userID,
		EatenAt:     eatenAt,
		Description: in.Description,
		Confidence:  domain.ParseConfidence(in.Confidence),
		Source:      domain.Source(in.Source),
		Items:       make([]domain.MealItem, 0, len(in.Items)),
		ImageKeys:   append([]string(nil), d.imageKeys...),
	}
	if entry.Source == "" {
		if len(d.imageKeys) > 0 {
			entry.Source = domain.SourcePhoto
		} else {
			entry.Source = domain.SourceText
		}
	}
	if entry.Confidence == "" {
		// The schema requires it; a model that still leaves it out (or
		// writes something off the scale) gets the middle, and a line in the
		// log, so a missing field shows up instead of hiding as "medium".
		slog.Warn("agent: meal proposal without a valid confidence, using medium", "got", in.Confidence, "user_id", d.userID)
		entry.Confidence = domain.ConfidenceMedium
	}
	for _, it := range in.Items {
		itemSrc := domain.ItemSource(it.Source)
		if itemSrc == "" {
			itemSrc = domain.ItemSourceModel
		}
		entry.Items = append(entry.Items, domain.MealItem{
			Name:     it.Name,
			Grams:    it.Grams,
			Kcal:     it.Kcal,
			ProteinG: it.ProteinG,
			FatG:     it.FatG,
			CarbsG:   it.CarbsG,
			FiberG:   it.FiberG,
			Source:   itemSrc,
		})
	}
	entry.SumTotals()
	return entry
}

func markSaved(d *toolDeps, mealID int64) {
	if d.saved != nil {
		*d.saved = true
	}
	if d.savedMealID != nil {
		*d.savedMealID = mealID
	}
}

// --- update_meal_entry ---

// UpdateMealInput's MealID field is REQUIRED when the run was started over a
// summary listing multiple meals (the agent must pick which to edit). When
// the run is a single-meal edit (button or single-meal reply), MealID is
// ignored — the closure already knows which meal.
//
// d.imageKeys is the FULL canonical photo set in single-edit mode (the bot
// pre-merges old + new). In multi-edit mode it's only newly-uploaded keys,
// and the handler fetches the target meal's existing keys to merge.
type UpdateMealInput struct {
	MealID      int64          `json:"meal_id,omitempty"`
	EatenAt     string         `json:"eaten_at,omitempty"`
	Description string         `json:"description"`
	Items       []SaveMealItem `json:"items"`
	Confidence  string         `json:"confidence" jsonschema:"обязательно: уверенность в НОВОЙ оценке по тем же правилам, что у propose_meal_entry (high — масса и КБЖУ известны, medium — масса или состав оценены, low — угаданы); правка с точными граммами или весами повышает её, не копируй прежнюю"`
	Source      string         `json:"source,omitempty"`
}

func (u UpdateMealInput) asSave() SaveMealInput {
	return SaveMealInput{
		EatenAt:     u.EatenAt,
		Description: u.Description,
		Items:       u.Items,
		Confidence:  u.Confidence,
		Source:      u.Source,
	}
}

type UpdateMealOutput = SaveMealOutput

func makeUpdateMealHandler(d *toolDeps) func(tool.Context, UpdateMealInput) (UpdateMealOutput, error) {
	return func(ctx tool.Context, in UpdateMealInput) (UpdateMealOutput, error) {
		if len(in.Items) == 0 {
			return UpdateMealOutput{}, errors.New("items must not be empty")
		}
		targetID, err := pickTargetMealID(d, in.MealID)
		if err != nil {
			return UpdateMealOutput{}, err
		}
		// The target's current state: from the edit snapshot when the bot
		// pre-loaded it, else from the store (NEW-mode and multi-edit).
		target, err := d.targetMeal(asCtx(ctx), targetID)
		if err != nil {
			return UpdateMealOutput{}, err
		}

		entry := buildEntryFromInput(d, in.asSave())
		entry.ID = targetID
		// An omitted, implausible or echoed «Сейчас» time keeps the meal where
		// it is: editing an older meal used to move it to "now".
		entry.EatenAt = resolveUpdateEatenAt(in.EatenAt, target.EatenAt, d.turnNow(), d.said)

		// In NEW-mode and multi-edit mode the closure doesn't carry the
		// target meal's existing image_keys (we don't pre-load every meal
		// the agent might pick). Merge them with anything uploaded this turn
		// so we don't accidentally wipe the meal's photos on a text-only edit.
		if len(d.allowedMealIDs) != 1 {
			entry.ImageKeys = mergeStrings(target.ImageKeys, d.imageKeys)
		}

		if err := d.store.UpdateMeal(asCtx(ctx), entry); err != nil {
			return UpdateMealOutput{}, fmt.Errorf("update meal: %w", err)
		}
		markSaved(d, entry.ID)
		return UpdateMealOutput{
			ID:            entry.ID,
			TotalKcal:     entry.TotalKcal,
			TotalProteinG: entry.TotalProteinG,
			TotalFatG:     entry.TotalFatG,
			TotalCarbsG:   entry.TotalCarbsG,
		}, nil
	}
}

// makeProposeEditHandler is update_meal_entry in DraftOnly mode: the same
// input and the same rules, but the result goes back in Proposed (ID = the
// meal) for the person to confirm instead of into the diary.
func makeProposeEditHandler(d *toolDeps) func(tool.Context, UpdateMealInput) (UpdateMealOutput, error) {
	return func(ctx tool.Context, in UpdateMealInput) (UpdateMealOutput, error) {
		if len(in.Items) == 0 {
			return UpdateMealOutput{}, errors.New("items must not be empty")
		}
		targetID, err := pickTargetMealID(d, in.MealID)
		if err != nil {
			return UpdateMealOutput{}, err
		}
		target, err := d.targetMeal(asCtx(ctx), targetID)
		if err != nil {
			return UpdateMealOutput{}, err
		}
		entry := buildEntryFromInput(d, in.asSave())
		entry.ID = targetID
		entry.EatenAt = resolveUpdateEatenAt(in.EatenAt, target.EatenAt, d.turnNow(), d.said)
		if len(d.allowedMealIDs) != 1 {
			entry.ImageKeys = mergeStrings(target.ImageKeys, d.imageKeys)
		}
		proposal := entry
		d.proposed = &proposal
		d.proposedRefinements = nil
		d.proposedRefinementPatches = nil
		d.proposedSplitDays = 0
		d.proposedQuestion = nil
		return UpdateMealOutput{
			ID:            entry.ID,
			TotalKcal:     entry.TotalKcal,
			TotalProteinG: entry.TotalProteinG,
			TotalFatG:     entry.TotalFatG,
			TotalCarbsG:   entry.TotalCarbsG,
		}, nil
	}
}

// targetMeal is the current state of the meal an update is aimed at: the
// edit snapshot when the caller pre-loaded it, else a fresh read.
func (d *toolDeps) targetMeal(ctx context.Context, id int64) (domain.MealEntry, error) {
	for _, m := range d.editing {
		if m != nil && m.ID == id {
			return *m, nil
		}
	}
	m, err := d.store.GetMeal(ctx, id, d.userID)
	if err != nil {
		return domain.MealEntry{}, fmt.Errorf("load target meal: %w", err)
	}
	return m, nil
}

// turnNow is the turn's «Сейчас», the time the model was told, else the clock.
func (d *toolDeps) turnNow() time.Time {
	if !d.now.IsZero() {
		return d.now
	}
	return time.Now()
}

// echoWindow: an eaten_at this close to the turn's «Сейчас», for a meal that
// is not that recent, is the model copying «Сейчас» from the turn text (the
// bot's edit turns call it the default for eaten_at), not the person moving
// the meal.
const echoWindow = 10 * time.Minute

// resolveUpdateEatenAt decides the time of an edited meal. Omitted,
// unparseable or implausible values keep the meal's current time, and so
// does a value at «now» for an older meal unless the person's words name a
// time («это было только что», «в 14:30», «час назад»). Otherwise a new value
// is accepted within a day of the current one ("это было в 21:00", "вчера")
// or within the usual window around now ("это было час назад").
func resolveUpdateEatenAt(raw string, current, now time.Time, said string) time.Time {
	raw = strings.TrimSpace(raw)
	if raw == "" {
		return current
	}
	t, err := time.Parse(time.RFC3339, raw)
	if err != nil {
		return current
	}
	if !current.IsZero() && t.Sub(now).Abs() <= echoWindow && current.Sub(now).Abs() > echoWindow && !namesTime(said) {
		return current
	}
	if !current.IsZero() && t.Sub(current).Abs() <= 24*time.Hour {
		return t
	}
	if delta := now.Sub(t); delta <= 24*time.Hour && delta >= -time.Hour {
		return t
	}
	return current
}

var (
	// timeDigitsRE: a clock time or a date (14:30, 9.15, 25.12) or an amount
	// of time (2 часа, 10 мин).
	timeDigitsRE = regexp.MustCompile(`\d{1,2}[:.]\d{2}|\d+\s*(?:час|мин)`)
	// timeWordPrefixes begin the words that say when something was eaten.
	timeWordPrefixes = []string{"сейчас", "щас", "сегодн", "вчера", "позавчера", "недавн", "давно", "назад",
		"раньше", "позже", "утр", "вечер", "ноч", "полноч", "полуноч", "минут", "перенес", "перенос", "сдвин",
		"понедельник", "вторник", "четверг", "пятниц", "суббот", "воскресен",
		"январ", "феврал", "апрел", "июн", "июл", "август", "сентябр", "октябр", "ноябр", "декабр"}
	// timeWords say it only as whole words («час», not «часть»; «мая», not «майонез»).
	timeWords = map[string]bool{"час": true, "часа": true, "часов": true, "полчаса": true, "днём": true, "днем": true,
		"полдень": true, "время": true, "времени": true, "среда": true, "среду": true, "среды": true,
		"март": true, "марта": true, "май": true, "мая": true}
)

// namesTime reports whether the person's words say when the meal was: a
// clock time or a date, a day, a part of the day, how long ago, or a request
// to move it. Only then may an edit put a meal at about «now».
func namesTime(said string) bool {
	s := strings.ToLower(said)
	if strings.Contains(s, "только что") || timeDigitsRE.MatchString(s) {
		return true
	}
	for _, w := range strings.FieldsFunc(s, func(r rune) bool { return !unicode.IsLetter(r) }) {
		if timeWords[w] {
			return true
		}
		for _, p := range timeWordPrefixes {
			if strings.HasPrefix(w, p) {
				return true
			}
		}
	}
	return false
}

// --- report_not_food ---

type ReportNotFoodInput struct {
	Reason string `json:"reason"`
}

type ReportNotFoodOutput struct {
	OK bool `json:"ok"`
}

func makeReportNotFoodHandler(d *toolDeps) func(tool.Context, ReportNotFoodInput) (ReportNotFoodOutput, error) {
	return func(_ tool.Context, in ReportNotFoodInput) (ReportNotFoodOutput, error) {
		reason := strings.TrimSpace(in.Reason)
		if reason == "" {
			return ReportNotFoodOutput{}, errors.New("reason пустой — одной фразой напиши, что на фото")
		}
		d.notFood = truncateRunes(reason, 300)
		return ReportNotFoodOutput{OK: true}, nil
	}
}

// --- delete_meal_entry ---

type DeleteMealInput struct {
	MealID int64 `json:"meal_id,omitempty"`
}

type DeleteMealOutput struct {
	ID          int64   `json:"id"`
	Description string  `json:"description"`
	TotalKcal   float64 `json:"total_kcal"`
}

func makeDeleteMealHandler(d *toolDeps) func(tool.Context, DeleteMealInput) (DeleteMealOutput, error) {
	return func(ctx tool.Context, in DeleteMealInput) (DeleteMealOutput, error) {
		targetID, err := pickTargetMealID(d, in.MealID)
		if err != nil {
			return DeleteMealOutput{}, err
		}
		row, err := d.store.DeleteMeal(asCtx(ctx), targetID, d.userID)
		if err != nil {
			return DeleteMealOutput{}, fmt.Errorf("delete meal: %w", err)
		}
		markSaved(d, row.ID)
		return DeleteMealOutput{
			ID:          row.ID,
			Description: row.Description,
			TotalKcal:   row.TotalKcal,
		}, nil
	}
}

// --- move_meal_to_day ---

type MoveMealInput struct {
	MealID   int64 `json:"meal_id,omitempty"`
	DaysBack int   `json:"days_back"`
}

type MoveMealOutput struct {
	ID         int64  `json:"id"`
	NewEatenAt string `json:"new_eaten_at"`
}

func makeMoveMealHandler(d *toolDeps) func(tool.Context, MoveMealInput) (MoveMealOutput, error) {
	return func(ctx tool.Context, in MoveMealInput) (MoveMealOutput, error) {
		if in.DaysBack < 0 || in.DaysBack > 365 {
			return MoveMealOutput{}, fmt.Errorf("days_back должен быть 0..365 (получил %d)", in.DaysBack)
		}
		targetID, err := pickTargetMealID(d, in.MealID)
		if err != nil {
			return MoveMealOutput{}, err
		}
		newAt, err := d.store.MoveMeal(asCtx(ctx), targetID, d.userID, in.DaysBack)
		if err != nil {
			return MoveMealOutput{}, fmt.Errorf("move meal: %w", err)
		}
		markSaved(d, targetID)
		return MoveMealOutput{ID: targetID, NewEatenAt: newAt.Format(time.RFC3339)}, nil
	}
}

// --- search_nutrition (Tavily) ---

type SearchNutritionInput struct {
	Query      string `json:"query"`
	MaxResults int    `json:"max_results,omitempty"`
}

type SearchNutritionOutput struct {
	Results []tavily.Result `json:"results"`
}

func makeSearchNutritionHandler(d *toolDeps) func(tool.Context, SearchNutritionInput) (SearchNutritionOutput, error) {
	return func(ctx tool.Context, in SearchNutritionInput) (SearchNutritionOutput, error) {
		if d.tavily == nil {
			return SearchNutritionOutput{}, errors.New("search_nutrition недоступен (TAVILY_API_KEY не задан)")
		}
		if in.MaxResults <= 0 {
			in.MaxResults = 5
		}
		res, err := d.tavily.Search(asCtx(ctx), in.Query, in.MaxResults)
		if err != nil {
			return SearchNutritionOutput{}, fmt.Errorf("tavily: %w", err)
		}
		return SearchNutritionOutput{Results: res}, nil
	}
}

// pickTargetMealID разрешает meal_id согласно режиму:
//
//   - NEW (allowedMealIDs пусто): meal_id обязателен от агента. Защита от
//     случайной правки чужого приёма — store.GetMeal/UpdateMeal/etc.
//     scope-ит по tg_user_id, чужие id вернут ErrMealNotFound.
//   - SINGLE (allowedMealIDs = 1): фиксированный id из контекста, что бы
//     модель ни передала.
//   - MULTI (allowedMealIDs > 1): meal_id обязателен и должен входить
//     в список разрешённых.
func pickTargetMealID(d *toolDeps, inputID int64) (int64, error) {
	switch len(d.allowedMealIDs) {
	case 0:
		if inputID == 0 {
			return 0, errors.New("meal_id обязателен — найди приём через get_recent_meals и передай его id")
		}
		return inputID, nil
	case 1:
		return d.allowedMealIDs[0], nil
	default:
		if inputID == 0 {
			return 0, fmt.Errorf("meal_id обязателен (выбери из %v)", d.allowedMealIDs)
		}
		if !containsInt64(d.allowedMealIDs, inputID) {
			return 0, fmt.Errorf("meal_id %d не в разрешённом списке %v", inputID, d.allowedMealIDs)
		}
		return inputID, nil
	}
}

func containsInt64(s []int64, v int64) bool {
	for _, x := range s {
		if x == v {
			return true
		}
	}
	return false
}

func mergeStrings(a, b []string) []string {
	seen := make(map[string]struct{}, len(a)+len(b))
	out := make([]string, 0, len(a)+len(b))
	for _, s := range append(append([]string(nil), a...), b...) {
		if _, ok := seen[s]; ok {
			continue
		}
		seen[s] = struct{}{}
		out = append(out, s)
	}
	return out
}

// --- get_today_summary ---

type GetTodayInput struct{}
type GetTodayOutput struct {
	Day            string  `json:"day"`
	TotalKcal      float64 `json:"total_kcal"`
	TotalProteinG  float64 `json:"total_protein_g"`
	TotalFatG      float64 `json:"total_fat_g"`
	TotalCarbsG    float64 `json:"total_carbs_g"`
	TotalFiberG    float64 `json:"total_fiber_g"`
	TargetKcal     int     `json:"target_kcal"`
	TargetProteinG int     `json:"target_protein_g"`
	TargetFatG     int     `json:"target_fat_g"`
	TargetCarbsG   int     `json:"target_carbs_g"`
	TargetFiberG   int     `json:"target_fiber_g"` // 14 g per 1000 kcal, min 25 g
	TargetsSet     bool    `json:"targets_set"`
	RemainingKcal  float64 `json:"remaining_kcal"`
	// CarryoverKcal — today's kcal adjustment from redistributed surpluses
	// (negative lowers today's target). Already folded into TargetKcal.
	CarryoverKcal int `json:"carryover_kcal"`
	// Water drunk today and the daily goal, in ml.
	WaterML     int `json:"water_ml"`
	WaterGoalML int `json:"water_goal_ml"`
}

func makeGetTodayHandler(d *toolDeps) func(tool.Context, GetTodayInput) (GetTodayOutput, error) {
	return func(ctx tool.Context, _ GetTodayInput) (GetTodayOutput, error) {
		stdCtx := asCtx(ctx)
		summary, err := d.store.TodaySummary(stdCtx, d.userID)
		if err != nil {
			return GetTodayOutput{}, err
		}
		user, err := d.store.GetUser(stdCtx, d.userID)
		if err != nil {
			return GetTodayOutput{}, err
		}
		out := GetTodayOutput{
			Day:            summary.Day.Format("2006-01-02"),
			TotalKcal:      summary.TotalKcal,
			TotalProteinG:  summary.TotalProteinG,
			TotalFatG:      summary.TotalFatG,
			TotalCarbsG:    summary.TotalCarbsG,
			TotalFiberG:    summary.TotalFiberG,
			TargetKcal:     user.Targets.Kcal,
			TargetProteinG: user.Targets.ProteinG,
			TargetFatG:     user.Targets.FatG,
			TargetCarbsG:   user.Targets.CarbsG,
			TargetsSet:     user.Targets.IsSet(),
		}
		out.TargetFiberG = profile.FiberGoalG(user.Targets.Kcal)
		if out.TargetsSet {
			// Fold any carried-over surplus into today's effective kcal target.
			if adj, err := d.store.KcalAdjustmentForDay(stdCtx, d.userID, 0); err == nil && adj != 0 {
				out.CarryoverKcal = adj
				out.TargetKcal += adj
			}
			out.RemainingKcal = float64(out.TargetKcal) - out.TotalKcal
		}
		if ml, _, err := d.store.WaterForDay(stdCtx, d.userID, 0); err == nil {
			out.WaterML = ml
		}
		out.WaterGoalML = profile.WaterGoalML(user.Profile.WeightKG)
		return out, nil
	}
}

// --- log_water ---

type LogWaterInput struct {
	ML          int     `json:"ml,omitempty" jsonschema:"сколько мл (10–5000); с container_id можно не передавать"`
	ContainerID int64   `json:"container_id,omitempty" jsonschema:"необязательно: ёмкость человека (#12 → 12 из списка «Ёмкости человека»)"`
	Fraction    float64 `json:"fraction,omitempty" jsonschema:"необязательно: доля ёмкости (1 — целая, 0.5 — половина, 2 — две); по умолчанию 1"`
}

type LogWaterOutput struct {
	AddedML       int    `json:"added_ml"`
	TodayML       int    `json:"today_ml"`
	GoalML        int    `json:"goal_ml"`
	ContainerName string `json:"container_name,omitempty"`
}

func makeLogWaterHandler(d *toolDeps) func(tool.Context, LogWaterInput) (LogWaterOutput, error) {
	return func(ctx tool.Context, in LogWaterInput) (LogWaterOutput, error) {
		ml, from, name, err := d.pour(in.ContainerID, in.Fraction, in.ML)
		if err != nil {
			return LogWaterOutput{}, err
		}
		stdCtx := asCtx(ctx)
		if _, _, err := d.store.AddWaterFrom(stdCtx, d.userID, ml, time.Now(), "manual", "", from); err != nil {
			return LogWaterOutput{}, err
		}
		in.ML = ml
		total, _, _ := d.store.WaterForDay(stdCtx, d.userID, 0)
		goal := 2000
		if u, err := d.store.GetUser(stdCtx, d.userID); err == nil {
			goal = profile.WaterGoalML(u.Profile.WeightKG)
		}
		return LogWaterOutput{AddedML: in.ML, TodayML: total, GoalML: goal, ContainerName: name}, nil
	}
}

// --- ask_user ---

// Question is a clarifying question with tap-able answers, produced by the
// ask_user tool. The bot renders Text with one button per option and feeds
// the chosen option back into the same session as the user's reply.
type Question struct {
	Text    string
	Options []string
	// OptionPatches (the app's propose_meal_entry question, ADR-0004) are the corrections the options make,
	// parallel to Options; the first is the default option (only a confidence). Empty for ask_user.
	OptionPatches []domain.Patch
}

type AskUserInput struct {
	Question string   `json:"question"`
	Options  []string `json:"options"`
}

type AskUserOutput struct {
	OK bool `json:"ok"`
}

func makeAskUserHandler(d *toolDeps) func(tool.Context, AskUserInput) (AskUserOutput, error) {
	return func(_ tool.Context, in AskUserInput) (AskUserOutput, error) {
		q := strings.TrimSpace(in.Question)
		if q == "" {
			return AskUserOutput{}, errors.New("question пустой")
		}
		opts := sanitizeOptions(in.Options)
		if len(opts) < 2 {
			return AskUserOutput{}, errors.New("нужно 2–4 разных коротких варианта в options")
		}
		d.asked = &Question{Text: q, Options: opts}
		return AskUserOutput{OK: true}, nil
	}
}

// sanitizeOptions trims, de-duplicates and caps answer options (≤4 items,
// ≤48 runes each — inline button labels get truncated by clients anyway).
func sanitizeOptions(in []string) []string {
	seen := make(map[string]struct{}, len(in))
	out := make([]string, 0, 4)
	for _, o := range in {
		o = strings.TrimSpace(o)
		if o == "" {
			continue
		}
		if r := []rune(o); len(r) > 48 {
			o = string(r[:47]) + "…"
		}
		if _, dup := seen[o]; dup {
			continue
		}
		seen[o] = struct{}{}
		out = append(out, o)
		if len(out) == 4 {
			break
		}
	}
	return out
}

// --- get_user_profile ---

type GetProfileInput struct{}
type GetProfileOutput struct {
	FirstName      string `json:"first_name"`
	Timezone       string `json:"timezone"`
	TargetKcal     int    `json:"target_kcal"`
	TargetProteinG int    `json:"target_protein_g"`
	TargetFatG     int    `json:"target_fat_g"`
	TargetCarbsG   int    `json:"target_carbs_g"`
	TargetsSet     bool   `json:"targets_set"`
}

func makeGetProfileHandler(d *toolDeps) func(tool.Context, GetProfileInput) (GetProfileOutput, error) {
	return func(ctx tool.Context, _ GetProfileInput) (GetProfileOutput, error) {
		user, err := d.store.GetUser(asCtx(ctx), d.userID)
		if err != nil {
			return GetProfileOutput{}, err
		}
		return GetProfileOutput{
			FirstName:      user.FirstName,
			Timezone:       user.Timezone,
			TargetKcal:     user.Targets.Kcal,
			TargetProteinG: user.Targets.ProteinG,
			TargetFatG:     user.Targets.FatG,
			TargetCarbsG:   user.Targets.CarbsG,
			TargetsSet:     user.Targets.IsSet(),
		}, nil
	}
}

// asCtx is a tiny helper so we don't have to remember whether tool.Context is
// itself a context.Context (it is, but explicit > implicit here for clarity).
func asCtx(c tool.Context) context.Context { return c }

// --- save_receipt ---

// receiptTimeLayouts are the shapes a model plausibly returns after reading a
// receipt: ISO first, then the Russian day-first printing found on the paper.
var receiptTimeLayouts = []string{
	time.RFC3339,
	"2006-01-02T15:04:05",
	"2006-01-02 15:04:05",
	"2006-01-02 15:04",
	"2006-01-02",
	"02.01.2006 15:04:05",
	"02.01.2006 15:04",
	"02.01.2006",
	"02.01.06 15:04",
	"02/01/2006 15:04",
}

// parseReceiptTime reads the printed timestamp in the USER's timezone (the
// receipt was printed where they were standing, and a bare "19:42" carries no
// zone). Unparseable or implausible values fall back to now — unlike a meal
// we accept old dates here, because the user may well be feeding in a receipt
// from last week; we only reject the model's training-prior fantasies.
func parseReceiptTime(s string, loc *time.Location, now time.Time) time.Time {
	s = strings.TrimSpace(s)
	if s == "" {
		return now
	}
	if loc == nil {
		loc = time.UTC
	}
	for _, layout := range receiptTimeLayouts {
		t, err := time.ParseInLocation(layout, s, loc)
		if err != nil {
			continue
		}
		if t.After(now.Add(24*time.Hour)) || t.Before(now.AddDate(-1, 0, 0)) {
			return now
		}
		return t
	}
	return now
}

type SaveReceiptItemInput struct {
	RawName  string  `json:"raw_name"`
	Name     string  `json:"name"`
	Brand    string  `json:"brand,omitempty"`
	Category string  `json:"category,omitempty"`
	Quantity float64 `json:"quantity,omitempty"`
	Unit     string  `json:"unit,omitempty"`
	PackG    float64 `json:"pack_g,omitempty"`
	Price    float64 `json:"price,omitempty"`
	NotFood  bool    `json:"not_food,omitempty"`
}

type SaveReceiptInput struct {
	Store       string                 `json:"store,omitempty"`
	PurchasedAt string                 `json:"purchased_at,omitempty"`
	Total       float64                `json:"total,omitempty"`
	Currency    string                 `json:"currency,omitempty"`
	Items       []SaveReceiptItemInput `json:"items"`
}

type SaveReceiptOutput struct {
	ID        int64  `json:"id"`
	Items     int    `json:"items"`
	Duplicate bool   `json:"duplicate"`
	Message   string `json:"message"`
}

// maxReceiptItems bounds one receipt; a weekly grocery run is ~30 lines.
const maxReceiptItems = 80

func makeSaveReceiptHandler(d *toolDeps) func(tool.Context, SaveReceiptInput) (SaveReceiptOutput, error) {
	return func(ctx tool.Context, in SaveReceiptInput) (SaveReceiptOutput, error) {
		if len(in.Items) == 0 {
			return SaveReceiptOutput{}, errors.New("items пустой — перечисли позиции чека")
		}
		if len(in.Items) > maxReceiptItems {
			in.Items = in.Items[:maxReceiptItems]
		}
		now := time.Now()
		if !d.now.IsZero() {
			now = d.now
		}
		r := domain.Receipt{
			TGUserID:    d.userID,
			PurchasedAt: parseReceiptTime(in.PurchasedAt, d.loc, now),
			Store:       shortStore(in.Store),
			Total:       in.Total,
			Currency:    strings.TrimSpace(in.Currency),
			Source:      d.receiptSource,
			ImageKeys:   append([]string(nil), d.imageKeys...),
			RawText:     d.receiptRawText,
			Items:       make([]domain.ReceiptItem, 0, len(in.Items)),
		}
		if r.Source == "" {
			r.Source = domain.ReceiptSourceText
		}
		for _, it := range in.Items {
			name := strings.TrimSpace(it.Name)
			raw := strings.TrimSpace(it.RawName)
			// A name in the wrong script is worse than the till's own
			// abbreviation: the user cannot read 碎牛肉, but can read
			// "Rinderhackfleisch". Enrichment will decode it properly later.
			if name != "" && !validNameRU(name) && containsCJK(name) {
				name = raw
			}
			// Either field alone is enough: models routinely fill one of them.
			if name == "" {
				name = raw
			}
			if raw == "" {
				raw = name
			}
			if name == "" {
				continue
			}
			r.Items = append(r.Items, domain.ReceiptItem{
				RawName:  raw,
				Name:     name,
				Brand:    strings.TrimSpace(it.Brand),
				Category: strings.TrimSpace(it.Category),
				Quantity: it.Quantity,
				Unit:     strings.TrimSpace(it.Unit),
				PackG:    it.PackG,
				Price:    it.Price,
				NotFood:  it.NotFood,
			})
		}
		if len(r.Items) == 0 {
			return SaveReceiptOutput{}, errors.New("во всех позициях пустые названия")
		}

		id, dup, err := d.store.InsertReceipt(asCtx(ctx), r)
		if err != nil {
			return SaveReceiptOutput{}, fmt.Errorf("сохранить чек: %w", err)
		}
		r.ID = id
		if !dup {
			// Only hand the bot a receipt it should draw a card for; a repeat
			// send must not produce a second card.
			d.receipt = &r
		}
		msg := fmt.Sprintf("чек сохранён, %d позиц.", len(r.Items))
		if dup {
			msg = "этот чек уже занесён раньше — ничего не дублировал"
		}
		return SaveReceiptOutput{ID: id, Items: len(r.Items), Duplicate: dup, Message: msg}, nil
	}
}

// shortStore keeps the shop name card-sized. Models like to hand over the
// whole letterhead ("Rewe Markt, Erika Mustermann oHG, Musterstraße 1,
// 12345 Musterstadt"); the first comma-separated part is the name.
func shortStore(s string) string {
	s = strings.TrimSpace(s)
	if i := strings.IndexAny(s, ",\n"); i > 0 {
		s = strings.TrimSpace(s[:i])
	}
	if r := []rune(s); len(r) > 48 {
		s = strings.TrimSpace(string(r[:48]))
	}
	return s
}

// --- find_recent_purchases ---

type FindPurchasesInput struct {
	Query string `json:"query,omitempty"`
	Days  int    `json:"days,omitempty"`
}

type FindPurchasesOutput struct {
	Purchases []postgres.PurchaseRow `json:"purchases"`
	Message   string                 `json:"message,omitempty"`
}

func makeFindPurchasesHandler(d *toolDeps) func(tool.Context, FindPurchasesInput) (FindPurchasesOutput, error) {
	return func(ctx tool.Context, in FindPurchasesInput) (FindPurchasesOutput, error) {
		days := in.Days
		if days <= 0 {
			days = 30
		}
		rows, err := d.store.FindPurchases(asCtx(ctx), d.userID, in.Query, days, 20)
		if err != nil {
			return FindPurchasesOutput{}, err
		}
		if len(rows) == 0 {
			return FindPurchasesOutput{Message: "в чеках за этот период ничего похожего нет — оценивай как обычно"}, nil
		}
		return FindPurchasesOutput{Purchases: rows}, nil
	}
}

// --- log_activity ---

// A calorie debt can be worked off instead of eaten off. The credit is
// deliberately modest (net of resting metabolism, trimmed for what the
// profile's activity multiplier already assumes) and can only CANCEL an
// existing debt — never create a surplus, which would turn a workout into
// permission to overeat.

type LogActivityInput struct {
	Kind    string `json:"kind"`
	Minutes int    `json:"minutes,omitempty"`
	// Km and Floors let the user speak in the unit their activity is
	// actually measured in — "пробежал 7 км", "прошёл 120 этажей". Exactly
	// one of Minutes, Km or Floors is needed.
	Km     float64 `json:"km,omitempty"`
	Floors int     `json:"floors,omitempty"`
	// SpeedKmh and InclinePercent describe a treadmill (or a hill) for
	// walking and running: «5 км/ч, уклон 15%». Either may be given alone.
	SpeedKmh       float64 `json:"speed_kmh,omitempty"`
	InclinePercent float64 `json:"incline_percent,omitempty"`
}

type LogActivityOutput struct {
	Activity   string `json:"activity"`
	Minutes    int    `json:"minutes"`
	EarnedKcal int    `json:"earned_kcal"`
	AppliedTo  int    `json:"applied_to_debt_kcal"`
	DebtLeft   int    `json:"debt_left_kcal"`
	Message    string `json:"message"`
}

const activityHorizonDays = 14

func makeLogActivityHandler(d *toolDeps) func(tool.Context, LogActivityInput) (LogActivityOutput, error) {
	return func(ctx tool.Context, in LogActivityInput) (LogActivityOutput, error) {
		act, ok := profile.MatchActivity(in.Kind)
		if !ok {
			return LogActivityOutput{}, fmt.Errorf("не знаю активность %q — выбери из: ходьба, быстрая ходьба, бег, велосипед, лестничный тренажёр, эллипс, плавание, силовая", in.Kind)
		}
		if in.SpeedKmh > 0 || in.InclinePercent > 0 {
			onFoot, ok := profile.OnFoot(act, in.SpeedKmh, in.InclinePercent)
			if !ok {
				return LogActivityOutput{}, fmt.Errorf("скорость и уклон считаются только для ходьбы, быстрой ходьбы и бега, скорость 1–25 км/ч, уклон 0–40%%; получено %q, %v км/ч, %v%%",
					act.Name, in.SpeedKmh, in.InclinePercent)
			}
			act = onFoot
		}
		// Distances and flights are what people actually report; everything
		// downstream works in minutes, so convert once, here.
		if in.Minutes <= 0 && in.Km > 0 {
			if act.SpeedKmh <= 0 {
				return LogActivityOutput{}, fmt.Errorf("километры не считаются для %q — передай minutes", act.Name)
			}
			if in.Km > 500 {
				return LogActivityOutput{}, fmt.Errorf("km должно быть от 0.1 до 500, получено %v", in.Km)
			}
			in.Minutes = profile.MinutesForDistance(act, in.Km)
		}
		if in.Minutes <= 0 && in.Floors > 0 {
			if !act.Floors {
				return LogActivityOutput{}, fmt.Errorf("этажи считаются только для лестничного тренажёра, а не для %q — передай minutes", act.Name)
			}
			if in.Floors > 2000 {
				return LogActivityOutput{}, fmt.Errorf("floors должно быть от 1 до 2000, получено %d", in.Floors)
			}
			in.Minutes = profile.MinutesForFloors(act, in.Floors)
		}
		if in.Minutes <= 0 || in.Minutes > 600 {
			return LogActivityOutput{}, fmt.Errorf("нужен объём: minutes (1..600), либо km для ходьбы/бега/велосипеда/плавания, либо floors для лестничного тренажёра; получено minutes=%d km=%v floors=%d",
				in.Minutes, in.Km, in.Floors)
		}
		stdCtx := asCtx(ctx)
		user, err := d.store.GetUser(stdCtx, d.userID)
		if err != nil {
			return LogActivityOutput{}, err
		}
		if user.Profile.WeightKG <= 0 {
			return LogActivityOutput{}, errors.New("для расчёта нужен вес — пользователю надо заполнить профиль (/profile)")
		}

		adj, err := d.store.UpcomingAdjustments(stdCtx, d.userID, activityHorizonDays)
		if err != nil {
			return LogActivityOutput{}, err
		}
		debt := 0
		for _, a := range adj {
			if a.DeltaKcal < 0 {
				debt -= a.DeltaKcal
			}
		}
		earned := profile.BurnedKcal(act, in.Minutes, user.Profile.WeightKG)
		out := LogActivityOutput{Activity: act.Title(), Minutes: in.Minutes, EarnedKcal: earned}
		applied := 0
		if debt > 0 {
			if applied, err = d.store.RepayDebt(stdCtx, d.userID, earned,
				activityHorizonDays, fmt.Sprintf("burn:%s:%d", act.Kind, in.Minutes)); err != nil {
				return LogActivityOutput{}, err
			}
		}
		// The workout goes into the journal either way: the progress charts
		// count it in the energy balance whether or not it paid a debt.
		if err := d.store.LogActivity(stdCtx, d.userID, postgres.ActivityEntry{
			Kind: act.Kind, Title: act.Title(), Minutes: in.Minutes, Kcal: earned, CreditedKcal: applied,
		}); err != nil {
			return LogActivityOutput{}, err
		}
		if debt <= 0 {
			out.Message = fmt.Sprintf("записал %d ккал движения — они войдут в расчёт веса на графиках; долга нет, так что дневная норма не меняется", earned)
			return out, nil
		}
		out.AppliedTo = applied
		out.DebtLeft = debt - applied
		switch {
		case applied < earned:
			out.Message = fmt.Sprintf("насчитал %d ккал, но долга оставалось только %d — записал по долгу, долг закрыт", earned, applied)
		case out.DebtLeft > 0:
			out.Message = fmt.Sprintf("списал %d ккал долга, осталось %d", applied, out.DebtLeft)
		default:
			out.Message = fmt.Sprintf("списал %d ккал — долг закрыт полностью", applied)
		}
		return out, nil
	}
}
