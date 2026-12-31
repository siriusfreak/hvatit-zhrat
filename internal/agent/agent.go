// Package agent wires the ADK LLMAgent for the nutritionist bot.
//
// Process is the only externally interesting method: given a user message
// (caption + 0..N images), it runs the agent (with tools bound to that user)
// and returns the final response. The agent decides itself whether it has
// enough information to call save_meal_entry or whether to ask one clarifying
// question.
package agent

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"regexp"
	"strconv"
	"strings"
	"time"

	"google.golang.org/adk/agent"
	"google.golang.org/adk/agent/llmagent"
	adkmodel "google.golang.org/adk/model"
	"google.golang.org/adk/runner"
	"google.golang.org/adk/session"
	"google.golang.org/genai"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/nutrition/openfoodfacts"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
	"github.com/siriusfreak/hvatit-zhrat/internal/web/tavily"
)

const appName = "foodbot"

type Nutritionist struct {
	llm adkmodel.LLM
	// fast is an optional cheaper, quicker model for bulk structured work
	// (decoding receipts, extracting figures) where reasoning only costs time.
	fast         adkmodel.LLM
	vision       Vision
	tavily       *tavily.Client
	sessvc       session.Service
	store        *postgres.Store
	off          *openfoodfacts.Client
	registry     *SessionRegistry
	maxToolCalls int
	logger       *slog.Logger
}

func New(
	llm adkmodel.LLM,
	vision Vision,
	tav *tavily.Client,
	store *postgres.Store,
	off *openfoodfacts.Client,
	registry *SessionRegistry,
	maxToolCalls int,
	logger *slog.Logger,
) *Nutritionist {
	return &Nutritionist{
		llm:          llm,
		vision:       vision,
		tavily:       tav,
		sessvc:       session.InMemoryService(),
		store:        store,
		off:          off,
		registry:     registry,
		maxToolCalls: maxToolCalls,
		logger:       logger,
	}
}

// Vision describes images on request — the backend of analyze_images and of
// the receipt probe. visionclient.Client (Token Factory) and claude.Vision
// implement it.
type Vision interface {
	Describe(ctx context.Context, prompt string, images []domain.ImageBlob) (string, error)
}

// SetFastModel installs the model used for receipt enrichment. Without one
// the reasoning model does that work too, just slowly.
func (n *Nutritionist) SetFastModel(m adkmodel.LLM) { n.fast = m }

// ProcessResult is what the bot layer needs back from a single agent turn.
type ProcessResult struct {
	// Response is the message text to send to the user (Telegram HTML allowed).
	Response string
	// Finalized is true if the agent successfully called update_meal_entry or
	// delete_meal_entry during this run. When false, the agent is likely
	// asking a clarifying question and we should keep the session alive for
	// the user's next text reply.
	Finalized bool
	// MealID is the id of the meal updated/deleted this turn (0 if none).
	MealID int64
	// Proposed is the draft NEW-meal entry from propose_meal_entry. Bot
	// presents it to the user for confirmation before persisting.
	Proposed *domain.MealEntry
	// Refinements are up to 3 short tap-to-correct options the agent offered
	// alongside the proposal (things it's unsure about).
	Refinements []string
	// RefinementPatches (the app only, ADR-0004) are the corrections of Refinements, parallel to them, with
	// items named by keys of the proposal (domain.EnsureItemKeys: i1..iN in order); a chip whose correction
	// could not be used has no ops. Empty in the bot.
	RefinementPatches []domain.Patch
	// SplitDays > 1 means the agent understood the food is for several days
	// and Proposed describes the whole amount to be split evenly.
	SplitDays int
	// Question is set when the agent called ask_user: render it with buttons
	// and ignore Response (the model's own text is often inner monologue).
	Question *Question
	// Receipt is a store receipt that save_receipt has ALREADY persisted
	// this turn (purchases are reference data, not diary entries). The bot
	// draws a card with an undo button. nil when the receipt was a re-send.
	Receipt *domain.Receipt
	// SessionID is the ADK session used for this turn (so the bot can keep
	// continuing it for follow-up messages). Callers that never continue a
	// session drop it with EndSession.
	SessionID string
	// VisionNotes is everything analyze_images returned this turn, in call
	// order. The app keeps it with the draft, so a later re-run can reason
	// about the same photos without sending them to vision again.
	VisionNotes string
	// NotFood is the reason given to report_not_food (unattended runs only):
	// nothing eaten or drunk on the photos.
	NotFood string
	// Usage is what the reasoning model spent on this turn (zero when the
	// provider reports nothing). For telemetry only.
	Usage Usage
}

// Usage sums the token counts of every reasoning-model call of one turn.
type Usage struct {
	PromptTokens int // including cached ones
	CachedTokens int
	OutputTokens int
	ModelCalls   int
	ToolCalls    int
}

// Channel is where the person sees the agent's work. It picks the prompt
// addendum and the wording of a few tool descriptions.
type Channel int

const (
	// ChannelTelegram is the bot: inline buttons, Telegram HTML. The default.
	ChannelTelegram Channel = iota
	// ChannelApp is the mobile app: it renders drafts itself, the text is plain.
	ChannelApp
)

// ProcessInput bundles the per-turn knobs so we don't grow Process's
// positional argument list every time we add an optional one.
//
// Editing modes:
//   - nil / empty Editing → NEW meal.
//   - len(Editing)==1     → SINGLE-meal edit (button or single-meal reply).
//     The bot pre-loads the meal and its photos; ImageKeys is the FULL
//     canonical set (existing + any new this turn).
//   - len(Editing)>1      → MULTI-meal edit (reply to a summary listing N
//     meals). Agent must pick which one to update via the meal_id input
//     on update_meal_entry. ImageKeys is only this turn's NEW uploads;
//     the tool handler merges with the chosen meal's existing keys.
//
// Now is the current time IN the user's timezone, used to anchor the agent
// against hallucinating dates from training-data context.
type ProcessInput struct {
	UserID          int64
	ContinueSession string
	Caption         string
	Images          []domain.ImageBlob
	ImageKeys       []string
	Editing         []*domain.MealEntry
	Now             time.Time
	Timezone        string
	// ReceiptText is the text layer of a PDF receipt the user sent. When set,
	// the turn is about PURCHASES, not food: the agent reads it directly (no
	// vision call) and calls save_receipt.
	ReceiptText string
	// Draft is the unsaved proposal currently on the user's screen, if any.
	// Anything they say next is almost always about it ("и медальоны тоже
	// половину"), and it is not in the diary yet — so update_meal_entry
	// cannot reach it and get_recent_meals will not find it. It is handed
	// over explicitly rather than left to session memory, which a model
	// reads selectively and which the bot clears on several paths.
	Draft *domain.MealEntry
	// DraftSplitDays is the draft's "spread over N days", kept so that an
	// amendment re-proposes it instead of quietly dropping it.
	DraftSplitDays int
	// ReplyContext is the text of the bot message the user replied to, when
	// that reply isn't routed anywhere special — so "а если 5 км?" under a
	// bank message still has something to refer to.
	ReplyContext string
	// Progress, if set, is called with a ready-to-show status line (e.g.
	// "🔍 Распознаю фото 2/8…") as the agent works — the bot streams it into a
	// live "thinking…" message. Called both on tool invocations and from inside
	// long-running tools (per-photo recognition).
	Progress func(status string)

	// The fields below are for the app's draft pipeline (internal/diary). Their
	// zero values keep the bot's behaviour exactly as it was.

	// Unattended: nobody is in a chat — the photos were found in the phone's
	// library and sent without being asked. No ask_user and no tool that
	// writes the diary directly; doubts go into the draft (refinements, its
	// question); report_not_food is offered for pictures without food.
	// Implies DraftOnly.
	Unattended bool
	// DraftOnly: nothing is written to the diary during the turn. In an edit
	// (one meal in Editing) update_meal_entry hands its result back in
	// Proposed (ID = that meal) instead of saving it; delete_meal_entry,
	// move_meal_to_day, log_water and log_activity are not offered.
	// save_receipt still saves: receipts are a purchase log, not the diary.
	DraftOnly bool
	// PhotoTimes are the capture times of Images (parallel; zero = unknown).
	PhotoTimes []time.Time
	// DefaultEatenAt is the default eaten_at of a new proposal — the capture
	// time of the first photo, or when the person said they ate. Zero = now.
	DefaultEatenAt time.Time
	// VisionNotes is analyze_images output of earlier turns about photos that
	// are not attached again this turn.
	VisionNotes string
	// Channel picks the prompt addendum (Telegram by default).
	Channel Channel

	// Containers are the person's water containers (ADR-0005): the turn's message lists the live ones (the
	// default first, ≤ 20) and the water tools take them by id. nil = Process loads them; an empty slice =
	// none.
	Containers []postgres.Container
	// ContainerPhoto loads a container's reference photo, cut to its crop, for match_container; nil = no
	// such tool (the bot).
	ContainerPhoto func(ctx context.Context, key string, crop postgres.Rect) (domain.ImageBlob, error)
}

// Process runs one turn of the nutritionist agent for the given user.
// See ProcessInput for the per-turn parameters.
func (n *Nutritionist) Process(ctx context.Context, in ProcessInput) (ProcessResult, error) {
	// Per-call: bind tools to this user via closures so the model cannot
	// log meals for a different account. The image set is also bound here —
	// the reasoning model never sees raw bytes; analyze_images is the only
	// way to read them.
	saved := false
	var savedMealID int64
	allowedIDs := make([]int64, 0, len(in.Editing))
	for _, m := range in.Editing {
		if m != nil && m.ID > 0 {
			allowedIDs = append(allowedIDs, m.ID)
		}
	}
	// The app's calls name the person's language (internal/i18n): status lines in it too. The bot's never do.
	in.Progress = localizeProgress(ctx, in.Progress)
	if in.Containers == nil && n.store != nil {
		cs, _, err := n.store.Containers(ctx, in.UserID, false)
		if err != nil {
			n.logger.Warn("agent: the person's containers", "user", in.UserID, "err", err)
		}
		in.Containers = cs
	}
	in.Containers = turnContainers(in.Containers)
	deps := &toolDeps{
		store:          n.store,
		off:            n.off,
		vision:         n.vision,
		tavily:         n.tavily,
		images:         in.Images,
		imageKeys:      in.ImageKeys,
		userID:         in.UserID,
		allowedMealIDs: allowedIDs,
		saved:          &saved,
		savedMealID:    &savedMealID,
		progress:       in.Progress,
		now:            in.Now,
		loc:            in.Now.Location(),
		receiptRawText: strings.TrimSpace(in.ReceiptText),
		channel:        in.Channel,
		unattended:     in.Unattended,
		draftOnly:      in.DraftOnly || in.Unattended,
		defaultEatenAt: in.DefaultEatenAt,
		editing:        in.Editing,
		said:           strings.TrimSpace(in.Caption),
		visionNotesIn:  strings.TrimSpace(in.VisionNotes),
		containers:     in.Containers,
		containerPhoto: in.ContainerPhoto,
		lang:           i18n.From(ctx),
	}
	if deps.receiptRawText != "" {
		deps.receiptSource = domain.ReceiptSourcePDF
	}
	tools, err := buildTools(deps)
	if err != nil {
		return ProcessResult{}, fmt.Errorf("build tools: %w", err)
	}

	a, err := llmagent.New(llmagent.Config{
		Name:        "nutritionist",
		Model:       n.llm,
		Description: "Nutritionist that logs meals from photos and text.",
		Instruction: instructionFor(in.Channel) + langInstruction(ctx),
		Tools:       tools,
	})
	if err != nil {
		return ProcessResult{}, fmt.Errorf("create agent: %w", err)
	}

	r, err := runner.New(runner.Config{
		AppName:        appName,
		Agent:          a,
		SessionService: n.sessvc,
	})
	if err != nil {
		return ProcessResult{}, fmt.Errorf("create runner: %w", err)
	}

	adkUserID := strconv.FormatInt(in.UserID, 10)

	sessionID := in.ContinueSession
	if sessionID == "" {
		sess, err := n.sessvc.Create(ctx, &session.CreateRequest{
			AppName: appName,
			UserID:  adkUserID,
		})
		if err != nil {
			return ProcessResult{}, fmt.Errorf("create session: %w", err)
		}
		sessionID = sess.Session.ID()
	}

	input := buildUserContent(in, deps.receiptRawText)
	if block := containersBlock(in.Containers, in.Channel, in.Unattended, deps.toolAllowed("match_container")); block != "" {
		input.Parts = append(input.Parts, &genai.Part{Text: block})
	}

	var usage Usage
	finalText, hitToolLimit := n.runOnce(ctx, r, adkUserID, sessionID, in.UserID, input, in.Progress, &usage)
	if !saved && finalText == "" && hitToolLimit {
		n.logger.Warn("tool-call limit reached without final text; asking for text answer", "user", in.UserID)
		nudge := genai.NewContentFromText(
			"Ты уже собрал достаточно информации. Сформулируй финальный ответ пользователю без новых вызовов инструментов.",
			genai.RoleUser,
		)
		finalText, _ = n.runOnce(ctx, r, adkUserID, sessionID, in.UserID, nudge, in.Progress, &usage)
	}

	// A question asked inside the proposal belongs to that proposal; ask_user
	// stays the question when there is no proposal (or it carries none).
	question := deps.asked
	if deps.proposed != nil && deps.proposedQuestion != nil {
		question = deps.proposedQuestion
	}

	// Leave finalText empty here if the model didn't produce any. The bot
	// layer can synthesize a deterministic ack from the saved meal — that's
	// nicer than a generic "model failed" string when the save actually
	// succeeded and we just ran out of tool-call budget for the wrap-up.
	return ProcessResult{
		Response:          cleanFinalText(finalText),
		Finalized:         saved,
		MealID:            savedMealID,
		Proposed:          deps.proposed,
		Refinements:       deps.proposedRefinements,
		RefinementPatches: deps.proposedRefinementPatches,
		SplitDays:         deps.proposedSplitDays,
		Question:          question,
		Receipt:           deps.receipt,
		SessionID:         sessionID,
		VisionNotes:       strings.Join(deps.visionNotes, "\n\n"),
		NotFood:           deps.notFood,
		Usage:             usage,
	}, nil
}

// EndSession forgets an ADK session that will not be continued. The app's
// drafts re-run statelessly, so every one of their sessions is dead the
// moment Process returns; without this the in-memory session store would
// grow with every call. An empty id is a no-op.
func (n *Nutritionist) EndSession(ctx context.Context, userID int64, sessionID string) error {
	if sessionID == "" {
		return nil
	}
	return n.sessvc.Delete(ctx, &session.DeleteRequest{
		AppName:   appName,
		UserID:    strconv.FormatInt(userID, 10),
		SessionID: sessionID,
	})
}

// receiptProbePrompt is a yes/no classification, deliberately narrow. It
// runs on ONE photo, in the background, only for pictures that already look
// like paper (see bot.looksLikeReceiptImage), and its whole job is to decide
// whether the bot may close the photo window by itself.
const receiptProbePrompt = `Ответь ОДНИМ словом, без пояснений.
Это изображение — кассовый чек, счёт из кафе, товарная накладная или скриншот заказа из доставки/магазина?
«ДА» — если да.
«НЕТ» — если это что-то другое: еда, тарелка, упаковка продукта, этикетка с составом, человек, документ не о покупках.`

// IsReceiptPhoto asks the vision model whether the photo is a receipt.
//
// A false answer is the safe one everywhere it is used: the caller only ever
// ACCELERATES on true (closing the photo window without waiting for the
// user), and a receipt that slips through is still recognised by the normal
// pipeline once the user taps «Готово».
func (n *Nutritionist) IsReceiptPhoto(ctx context.Context, img domain.ImageBlob) (bool, error) {
	if n.vision == nil {
		return false, errors.New("vision client not configured")
	}
	out, err := n.vision.Describe(ctx, receiptProbePrompt, []domain.ImageBlob{img})
	if err != nil {
		return false, err
	}
	return parseYesNo(out), nil
}

// parseYesNo reads the model's answer conservatively: only a clear yes is a
// yes, and an explicit no anywhere in the opening words wins over it
// ("Нет, это не чек" must not match on the «ДА» inside another word).
func parseYesNo(s string) bool {
	head := strings.ToUpper(strings.TrimSpace(s))
	if r := []rune(head); len(r) > 60 {
		head = string(r[:60])
	}
	if strings.Contains(head, "НЕТ") || strings.Contains(head, "NO") {
		return false
	}
	return strings.HasPrefix(head, "ДА") || strings.HasPrefix(head, "YES")
}

// RecipeInput carries the remaining daily budget and today's context so the
// model can suggest something that actually fits.
type RecipeInput struct {
	RemainingKcal    int
	RemainingProtein int
	RemainingFat     int
	RemainingCarbs   int
	RemainingFiber   int       // grams of dietary fibre still to reach the daily goal
	EatenToday       []string  // short descriptions of today's meals (for variety)
	Now              time.Time // user-local current time (for meal planning)
	Pantry           string    // free-text: what the user has to cook from (may be empty / "куплю" / "закажу")
	// Purchases are recent receipt lines — what the user demonstrably has in
	// the kitchen. They complement Pantry rather than replace it: a receipt
	// proves a purchase, not that the food is still there.
	Purchases []string
}

const recipeInstruction = `Ты — нутрициолог-ассистент. Пользователь хочет знать, ЧТО ПРИГОТОВИТЬ на ОСТАВШУЮСЯ дневную норму калорий.

Учитывай ТЕКУЩЕЕ ВРЕМЯ (оно указано в сообщении) и распредели остаток по приёмам пищи, которые ещё осталось съесть до конца дня:
- Утро/день (примерно до 15:00): впереди ещё несколько приёмов — раздели остаток на обед + ужин (+ при необходимости перекус). Предложи по одному блюду на каждый приём, с примерным временем ("Обед ~14:00", "Ужин ~19:00"). Сумма КБЖУ всех приёмов должна укладываться в остаток.
- Вечер (примерно 18:00–22:00): скорее всего остался один приём — предложи 1–2 варианта ужина.
- Поздний вечер (после ~22:00) или очень маленький остаток (менее ~150 ккал): предложи лёгкий перекус (овощи, кефир, творог) или честно скажи, что на сегодня лучше остановиться.

Из чего готовить:
- Пользователь в сообщении пишет, что у него ЕСТЬ дома. Старайся составить блюда прежде всего из этих продуктов.
- Если приведён список «Недавно куплено по чекам» — это то, что человек реально купил: бери продукты оттуда в первую очередь и прямо отмечай, что блюдо из уже купленного («у тебя есть цельнозерновой тост»).
- Если для хорошего блюда чего-то не хватает — так и скажи: отметь, что <b>докупить</b> (короткий список), но основа должна быть из того, что есть.
- Если продуктов мало / пользователь написал «куплю», «на своё усмотрение» и т.п. — предлагай свободно, указав, что нужно купить.
- Можно также предложить <b>вариант «заказать»</b> из ресторана/доставки (тип блюда и примерные КБЖУ), если это уместно — например, когда готовить не из чего или лень. Не выдумывай конкретные названия заведений.

Общие правила:
- КАЛОРИИ — жёсткий потолок. Суммарные ккал ВСЕГО предложенного (все приёмы + перекусы) НЕ должны превышать остаток. Это важнее всего — лучше оставить немного запаса, чем выйти за лимит.
- Если остаток клетчатки заметный (>5 г) — по возможности добирай её: овощи, бобовые, цельнозерновое, ягоды; укажи клетчатку в КБЖУ блюд.
- Белок — цель по возможности, НЕ любой ценой. Если закрыть остаток белка в рамках калорий физически нельзя (а из скудных продуктов часто нельзя) — НЕ добавляй лишние приёмы сверх калоража. Вместо этого честно скажи, сколько белка получится, и предложи ДОКУПИТЬ (напр. протеин без сахара, творог, грудка) — но сам план держи в пределах остатка ккал.
- В конце сверься: сложи ккал всех блюд плана и убедись, что сумма ≤ остатка. Если превысил — убери/уменьши блюдо.
- Учитывай, что человек уже ел сегодня — предложи что-то другое, для разнообразия.
- Кратко, без вступлений и рассуждений. Пиши по-русски.

Формат ответа — Telegram Rich HTML (НЕ markdown, никаких ** или __):
- Каждый приём/блюдо — заголовок <h4>Обед ~14:00 — Название</h4>.
- Состав — список <ul><li>Продукт — 150 г</li>…</ul>.
- Шаги готовки — в сворачиваемом блоке: <details><summary>Приготовление</summary><ol><li>шаг</li>…</ol></details>.
- КБЖУ блюда — одной строкой <p><b>~439 ккал</b> · Б 50 · Ж 24 · У 5</p>.
- В самом конце — сводная таблица: <table compact><tr><th>Приём</th><th align="right">ккал</th><th align="right">Б</th><th align="right">Ж</th><th align="right">У</th></tr>…<tr><td><b>Итого</b></td>…</tr></table>, где сумма ккал ≤ остатка.
- Что докупить / вариант заказать — отдельным абзацем <p>🛒 <b>Докупить:</b> …</p>.
- Разрешённые теги: h4, h5, p, ul, ol, li, details, summary, table, tr, th, td, b, i, hr, br. Другие не используй.`

// SuggestRecipe asks the reasoning model for a meal that fits the remaining
// budget (one-shot convenience over RunRecipe).
func (n *Nutritionist) SuggestRecipe(ctx context.Context, in RecipeInput) (string, error) {
	return n.RunRecipe(ctx, []RecipeTurn{{Role: "user", Text: BuildRecipePrompt(in)}})
}

// BuildRecipePrompt renders the opening user message of a recipe conversation
// from the remaining budget, current time, today's meals and the pantry.
func BuildRecipePrompt(in RecipeInput) string {
	var sb strings.Builder
	if !in.Now.IsZero() {
		fmt.Fprintf(&sb, "Сейчас %s (%s).\n", in.Now.Format("15:04"), ruWeekday(in.Now.Weekday()))
	}
	fmt.Fprintf(&sb, "Остаток на сегодня: %d ккал, белок %d г, жир %d г, углеводы %d г, клетчатка %d г.\n",
		in.RemainingKcal, in.RemainingProtein, in.RemainingFat, in.RemainingCarbs, in.RemainingFiber)
	if len(in.EatenToday) > 0 {
		fmt.Fprintf(&sb, "Уже съедено сегодня: %s.\n", strings.Join(in.EatenToday, "; "))
	} else {
		sb.WriteString("Сегодня пользователь ещё ничего не записал.\n")
	}
	if p := strings.TrimSpace(in.Pantry); p != "" {
		fmt.Fprintf(&sb, "Из чего готовить (со слов пользователя): %s\n", p)
	} else {
		sb.WriteString("Пользователь не указал продукты — предложи на своё усмотрение и отметь, что купить.\n")
	}
	if len(in.Purchases) > 0 {
		fmt.Fprintf(&sb, "Недавно куплено по чекам: %s.\n"+
			"Это подтверждённые покупки — опирайся в первую очередь на них, часть могла быть уже съедена, "+
			"так что не строй весь план на одном продукте и не утверждай, что он точно есть.\n",
			strings.Join(in.Purchases, ", "))
	}
	sb.WriteString("Предложи, что приготовить на этот остаток.")
	return sb.String()
}

// RecipeTurn is one message of a recipe conversation; Role is "user" or "model".
type RecipeTurn struct {
	Role string
	Text string
}

// RunRecipe runs a recipe conversation (system prompt + alternating turns,
// ending with the user's) through the reasoning model. Single completion,
// no tools — fast. Used both for the first suggestion and for follow-ups
// like "а если с мясом?".
func (n *Nutritionist) RunRecipe(ctx context.Context, turns []RecipeTurn) (string, error) {
	contents := make([]*genai.Content, 0, len(turns))
	for _, t := range turns {
		var role genai.Role = genai.RoleUser
		if t.Role == "model" || t.Role == "assistant" {
			role = genai.RoleModel
		}
		contents = append(contents, genai.NewContentFromText(t.Text, role))
	}
	req := &adkmodel.LLMRequest{
		Contents: contents,
		Config: &genai.GenerateContentConfig{
			SystemInstruction: genai.NewContentFromText(recipeInstruction+recipeLangInstruction(ctx), genai.RoleUser),
		},
	}

	var out string
	for resp, err := range n.llm.GenerateContent(ctx, req, false) {
		if err != nil {
			return "", err
		}
		if resp == nil || resp.Content == nil {
			continue
		}
		for _, p := range resp.Content.Parts {
			if p != nil && p.Text != "" {
				out = p.Text
			}
		}
	}
	out = strings.TrimSpace(out)
	if out == "" {
		return "", fmt.Errorf("empty recipe response")
	}
	return out, nil
}

// cleanFinalText strips the inner monologue some models (DeepSeek-V4 in
// particular) prepend to the visible answer. Two observed shapes:
//  1. "<thoughts> --- <answer>" — keep what follows the last separator;
//  2. leading third-person paragraphs ("Пользователь прислал…", "Задам
//     уточняющий вопрос…") before the actual reply — drop them.
//
// Legit replies (acks starting with ✅/🔄/🗑/📅/💧, questions in 2nd person)
// are left alone.
func cleanFinalText(s string) string {
	s = strings.TrimSpace(s)
	if s == "" {
		return s
	}
	if idx := lastThoughtSeparator(s); idx >= 0 {
		if tail := strings.TrimSpace(s[idx:]); tail != "" {
			s = tail
		}
	}
	paras := strings.Split(s, "\n\n")
	for len(paras) > 1 && looksLikeMonologue(paras[0]) {
		paras = paras[1:]
	}
	return markdownBoldToHTML(strings.TrimSpace(strings.Join(paras, "\n\n")))
}

var mdBoldRE = regexp.MustCompile(`\*\*([^*\n]+?)\*\*`)

// markdownBoldToHTML rescues the one markdown habit models keep despite the
// prompt — **bold** — which Telegram would otherwise print as literal stars.
func markdownBoldToHTML(s string) string {
	return mdBoldRE.ReplaceAllString(s, "<b>$1</b>")
}

// lastThoughtSeparator returns the index just past the last "---" separator
// (a dashes-only line, or an inline " --- "), or -1 if there is none.
func lastThoughtSeparator(s string) int {
	best := -1
	// Inline " --- " (what DeepSeek emits between thoughts and the reply).
	if i := strings.LastIndex(s, " --- "); i >= 0 {
		best = i + len(" --- ")
	}
	// Dashes-only line.
	pos := 0
	for _, line := range strings.Split(s, "\n") {
		t := strings.TrimSpace(line)
		if len(t) >= 3 && strings.Trim(t, "-") == "" {
			if end := pos + len(line) + 1; end > best {
				best = end
			}
		}
		pos += len(line) + 1
	}
	if best > len(s) {
		best = len(s)
	}
	return best
}

var monologueMarkers = []string{
	"пользователь ", "пользователя ", "пользователю ",
	"задам уточня", "задам вопрос", "нужно понять", "нужно уточнить",
	"судя по контексту", "честно говоря", "лучше спросить",
	"на фото — упаковка", "приоритет — цифры",
}

func looksLikeMonologue(p string) bool {
	t := strings.ToLower(strings.TrimSpace(p))
	if t == "" {
		return false
	}
	// Never touch acks / structured replies.
	for _, pre := range []string{"✅", "🔄", "🗑", "📅", "💧", "⚠", "<b>", "<h"} {
		if strings.HasPrefix(t, pre) {
			return false
		}
	}
	for _, m := range monologueMarkers {
		if strings.Contains(t, m) {
			return true
		}
	}
	return false
}

func ruWeekday(w time.Weekday) string {
	return [...]string{"воскресенье", "понедельник", "вторник", "среда", "четверг", "пятница", "суббота"}[w]
}

// toolStatusRu maps a tool name to a short Russian status line shown to the
// user while the agent works.
func toolStatusRu(tool string) string {
	switch tool {
	case "analyze_images":
		return "🔍 Распознаю фото…"
	case "get_recent_meals", "find_similar_past_meals":
		return "📚 Смотрю историю питания…"
	case "lookup_off_barcode", "search_off_product":
		return "🛒 Ищу продукт в Open Food Facts…"
	case "search_nutrition":
		return "🌐 Ищу информацию в интернете…"
	case "propose_meal_entry":
		return "🧮 Считаю КБЖУ…"
	case "update_meal_entry":
		return "✏️ Обновляю запись…"
	case "delete_meal_entry":
		return "🗑 Удаляю запись…"
	case "move_meal_to_day":
		return "📅 Переношу запись…"
	case "get_today_summary", "get_user_profile":
		return "📊 Свожу итоги дня…"
	case "save_receipt":
		return "🧾 Заношу чек…"
	case "find_recent_purchases":
		return "🧾 Сверяюсь с чеками…"
	case "log_activity":
		return "🏃 Записываю активность…"
	case "log_water":
		return "💧 Записываю воду…"
	case "ask_user":
		return "❓ Формулирую вопрос…"
	default:
		return "🤔 Думаю…"
	}
}

// runOnce iterates the runner for a single user message and returns:
//   - the last text part the agent produced;
//   - whether we cancelled it because of the tool-call limit.
//
// usage, when not nil, accumulates the model's token counts and calls.
func (n *Nutritionist) runOnce(
	ctx context.Context,
	r *runner.Runner,
	adkUserID, sessionID string,
	userID int64,
	input *genai.Content,
	progress func(string),
	usage *Usage,
) (string, bool) {
	runCtx, cancel := context.WithCancel(ctx)
	defer cancel()

	var finalText string
	var toolCalls int
	if usage != nil {
		defer func() { usage.ToolCalls += toolCalls }()
	}

	for event, err := range r.Run(runCtx, adkUserID, sessionID, input, agent.RunConfig{}) {
		if err != nil {
			n.logger.Warn("agent event error", "user", userID, "err", err)
			continue
		}
		if event == nil {
			continue
		}
		if u := event.UsageMetadata; usage != nil && u != nil && !event.Partial {
			usage.ModelCalls++
			usage.PromptTokens += int(u.PromptTokenCount)
			usage.CachedTokens += int(u.CachedContentTokenCount)
			usage.OutputTokens += int(u.CandidatesTokenCount)
		}
		if event.Content == nil {
			continue
		}
		for _, part := range event.Content.Parts {
			if part == nil {
				continue
			}
			if part.Text != "" {
				finalText = part.Text
			}
			// A tool that keeps failing makes the model retry until the limit
			// (16 propose_meal_entry calls in a row, 2026-10-14) — and the
			// reason used to be invisible. Log what the tool answered.
			if fr := part.FunctionResponse; fr != nil {
				if e, ok := fr.Response["error"]; ok {
					n.logger.Warn("agent tool error", "user", userID, "tool", fr.Name, "err", truncateRunes(fmt.Sprint(e), 400))
				}
			}
			if part.FunctionCall != nil {
				toolCalls++
				n.logger.Info("agent tool call", "user", userID, "tool", part.FunctionCall.Name, "n", toolCalls)
				if progress != nil {
					progress(toolStatusRu(part.FunctionCall.Name))
				}
				if toolCalls >= n.maxToolCalls {
					n.logger.Warn("tool-call limit reached, stopping agent", "user", userID, "limit", n.maxToolCalls)
					cancel()
					return finalText, true
				}
			}
		}
	}
	return finalText, false
}

// buildUserContent builds the user-turn Content for the (text-only) reasoning
// model. The image bytes are intentionally NOT included here — the model
// can't see them; it must call the analyze_images tool, which fetches them
// from the per-call closure-bound image set.
//
// editing controls the mode: empty = new meal, one entry = single-meal
// edit (no meal_id needed on update_meal_entry), multiple = the user
// replied to a summary listing several meals and the agent must pick.
//
// now/tz are injected at the very top so the model has an explicit anchor
// for eaten_at instead of guessing dates from its training prior.
//
// The blocks driven by the app-only fields (DefaultEatenAt, PhotoTimes,
// Unattended, VisionNotes, DraftOnly) appear only when those are set, so the
// bot's turns read exactly as they always did.
func buildUserContent(in ProcessInput, receiptText string) *genai.Content {
	caption, images, editing := in.Caption, in.Images, in.Editing
	now, tz, draft, draftSplitDays, replyContext := in.Now, in.Timezone, in.Draft, in.DraftSplitDays, in.ReplyContext
	var b []string
	if !now.IsZero() {
		nowText := now.Format("2006-01-02 15:04")
		if tz != "" {
			nowText += " " + tz
		}
		if in.DefaultEatenAt.IsZero() {
			b = append(b, "Сейчас: "+nowText+". Это значение по умолчанию для eaten_at — не угадывай другую дату/время, если пользователь явно не сказал.")
		} else {
			b = append(b, "Сейчас: "+nowText+".")
		}
	}
	if !in.DefaultEatenAt.IsZero() {
		b = append(b, defaultEatenAtLine(in))
	}
	if in.Unattended {
		b = append(b, unattendedNote)
	}
	switch len(editing) {
	case 0:
		// New-meal mode — nothing to inject.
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
	// An edit prepared in an earlier app turn and not applied yet: the next
	// instruction refines it rather than starting over from the saved state.
	if len(editing) == 1 && draft != nil && in.DraftOnly {
		b = append(b, "Предложенная правка этого приёма — человек её видит, но в дневник она ещё НЕ записана:\n"+
			draftSnapshot(draft)+
			"\nЕсли сообщение ниже уточняет правку — снова вызови update_meal_entry с ПОЛНЫМ составом: правка плюс уточнение.")
	}
	if len(images) > 0 {
		ids := make([]string, len(images))
		for i := range images {
			ids[i] = fmt.Sprintf("%d", i)
		}
		switch {
		case len(editing) == 0 && draft != nil:
			b = append(b, fmt.Sprintf("Прикреплено %d новых фото с image_ids=[%s] — это дополнение к черновику ниже (тот же приём пищи). Чтобы их увидеть, вызови analyze_images.",
				len(images), strings.Join(ids, ",")))
		case len(editing) == 0:
			b = append(b, fmt.Sprintf("Прикреплено %d фото с image_ids=[%s] (часть одного приёма пищи). Чтобы их увидеть, вызови analyze_images.",
				len(images), strings.Join(ids, ",")))
		case in.DraftOnly:
			b = append(b, fmt.Sprintf("Прикреплено %d фото этого приёма с image_ids=[%s]. analyze_images — если нужно на них посмотреть.",
				len(images), strings.Join(ids, ",")))
		default:
			b = append(b, fmt.Sprintf("Прикреплено %d новых фото с image_ids=[%s] (дополнения к редактируемому приёму). analyze_images — чтобы их прочитать.",
				len(images), strings.Join(ids, ",")))
		}
		if line := photoTimesLine(in.PhotoTimes, len(images), now); line != "" {
			b = append(b, line)
		}
	}
	if notes := strings.TrimSpace(in.VisionNotes); notes != "" {
		b = append(b, "Описание фото этого приёма из прошлых ходов (сами эти фото сейчас не приложены — analyze_images по ним не нужен; "+
			"номера фото в описании прежние и к image_ids этого хода не относятся):\n---\n"+notes+"\n---")
	}
	if draft != nil && len(editing) == 0 {
		split := ""
		if draftSplitDays > 1 {
			split = fmt.Sprintf("split_days: %d (сохрани, если пользователь не просит иначе)\n", draftSplitDays)
		}
		other := "Если сообщение явно про ДРУГОЙ приём пищи — не затирай черновик молча: спроси через ask_user, " +
			"добавить к текущему или это отдельный приём."
		if in.Unattended {
			other = "Если новые фото явно про ДРУГОЙ приём пищи — всё равно предложи один черновик со всем составом, " +
				"а сомнение вынеси в question черновика."
		}
		b = append(b, "На экране у пользователя НЕСОХРАНЁННЫЙ ЧЕРНОВИК — его ещё нет в дневнике:\n"+
			draftSnapshot(draft)+split+
			"\nЕсли сообщение ниже дополняет или исправляет этот приём («и ещё …», «тоже половину …», «соус не ел», "+
			"«порция больше») — снова вызови propose_meal_entry с ПОЛНЫМ составом: всё, что было в черновике, плюс правка. "+
			"Новый черновик заменит этот. update_meal_entry и get_recent_meals тут не помогут: записи в дневнике ещё нет. "+
			other)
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
	return &genai.Content{
		Role:  genai.RoleUser,
		Parts: []*genai.Part{{Text: text}},
	}
}

// unattendedNote tells the model that nobody will answer a question soon:
// the app found these photos in the library on its own.
const unattendedNote = "Человека сейчас нет в чате: эти фото приложение само нашло в его галерее и прислало без просьбы, " +
	"ответит он нескоро. Поэтому ask_user нет: предложи лучшую оценку через propose_meal_entry, а в чём сомневаешься — " +
	"вынеси в refinements или задай вопрос прямо в черновике (question и question_options). " +
	"Фото одной упаковки без тарелки — предложи всю упаковку и спроси в question, сколько съедено. " +
	"Если на фото нет ничего съеденного или выпитого (люди, пейзаж, документ, экран, животное) — вызови report_not_food " +
	"с короткой причиной и ничего не предлагай. Кассовый чек — как обычно, save_receipt."

// defaultEatenAtLine names the default eaten_at of this turn and why it is
// the default, in the user's zone and as RFC 3339 for copying. In an edit of
// a saved meal anchored at that meal's own time the default is to leave the
// time alone: the meal is not moved to «now» by being corrected.
func defaultEatenAtLine(in ProcessInput) string {
	loc := time.UTC
	if !in.Now.IsZero() {
		loc = in.Now.Location()
	}
	t := in.DefaultEatenAt.In(loc)
	if len(in.Editing) == 1 && in.Editing[0] != nil && in.Editing[0].EatenAt.Equal(in.DefaultEatenAt) {
		return fmt.Sprintf("По умолчанию eaten_at = %s — время этого приёма в дневнике. В update_meal_entry eaten_at не передавай: "+
			"время останется прежним. Другое время — только если человек сам его назвал (RFC 3339, например %s); "+
			"«Сейчас» — это не время еды.",
			t.Format("2006-01-02 15:04"), t.Format(time.RFC3339))
	}
	why := "время, к которому человек отнёс этот приём"
	if len(in.Images) > 0 && len(in.PhotoTimes) > 0 && !in.PhotoTimes[0].IsZero() && in.PhotoTimes[0].Equal(in.DefaultEatenAt) {
		why = "время съёмки первого фото"
	}
	return fmt.Sprintf("По умолчанию eaten_at = %s (%s). Передавай в eaten_at именно его (RFC 3339: %s), "+
		"если человек не назвал другое время; «Сейчас» — это не время еды.",
		t.Format("2006-01-02 15:04"), why, t.Format(time.RFC3339))
}

// photoTimesLine lists when each attached photo was taken ("" when no time
// is known). The date is repeated only when it changes.
func photoTimesLine(times []time.Time, n int, now time.Time) string {
	loc := time.UTC
	if !now.IsZero() {
		loc = now.Location()
	}
	known := false
	for i := 0; i < n && i < len(times); i++ {
		if !times[i].IsZero() {
			known = true
		}
	}
	if !known {
		return ""
	}
	parts := make([]string, 0, n)
	lastDay := ""
	for i := 0; i < n; i++ {
		if i >= len(times) || times[i].IsZero() {
			parts = append(parts, fmt.Sprintf("фото %d — неизвестно", i))
			continue
		}
		t := times[i].In(loc)
		day := t.Format("2006-01-02")
		if day != lastDay {
			parts = append(parts, fmt.Sprintf("фото %d — %s", i, t.Format("2006-01-02 15:04")))
			lastDay = day
			continue
		}
		parts = append(parts, fmt.Sprintf("фото %d — %s", i, t.Format("15:04")))
	}
	return "Время съёмки: " + strings.Join(parts, ", ") + "."
}

// appInstruction is the system prompt for the app. The Telegram prompt stays
// byte-for-byte what the bot has always used; the app gets the same text with
// the opening re-addressed and an addendum that overrides the Telegram
// specifics (buttons, keyboard, commands, HTML).
var appInstruction = strings.Replace(nutritionistInstruction, "в Telegram-боте", "в мобильном приложении «Хватит жрать»", 1) +
	"\n" + appAddendum

const appAddendum = `# Канал: мобильное приложение (эти правила важнее всего, что выше сказано про Telegram)

Ты работаешь не в Telegram-боте, а внутри мобильного приложения. Чата с кнопками нет: каждый твой ход — фоновая обработка одного черновика, человек увидит результат позже.
- Приложение само покажет черновик: состав, КБЖУ, варианты из ` + "`refinements`" + `, деление на дни и кнопки «Подтвердить» и «Отклонить». Не пересказывай их текстом. Кнопок в чате, постоянной клавиатуры и команд (/profile, «📊 Сегодня», «✅ Сохранить») здесь нет — не упоминай их.
- Ничего не записывается в дневник без подтверждения: ` + "`propose_meal_entry`" + ` готовит черновик, а в режиме редактирования ` + "`update_meal_entry`" + ` готовит правку — человек подтвердит их сам. Выпитую воду (без еды: «выпил бутылку», «стакан воды», фото своей бутылки) предлагай черновиком через ` + "`propose_water_entry`" + `. Записать тренировку, удалить или перенести сохранённую запись отсюда нельзя: если просят именно это, ответь одной фразой, что это делается в приложении на экране «Активность» или в карточке приёма, и ничего не предлагай.
- Уточнение: если без ответа совсем нельзя оценить — ` + "`ask_user`" + ` (вопрос и 2–4 варианта, приложение покажет их кнопками). Если оценить можно, но одна вещь заметно меняет цифры — предложи черновик и задай вопрос прямо в нём: ` + "`question`" + ` и ` + "`question_options`" + ` у ` + "`propose_meal_entry`" + `.
- Каждое уточнение в ` + "`refinements`" + ` и каждый вариант в ` + "`question_options`" + ` — готовая поправка, которую приложение применит само, без тебя, в момент нажатия. Поэтому кроме ` + "`label`" + ` укажи, что именно меняется: ` + "`set_grams`" + ` (новая масса позиции — КБЖУ пересчитаются по ней), ` + "`scale_all`" + ` или ` + "`scale_items`" + ` (множитель 0.1–5), ` + "`remove_items`" + ` (чего не было), ` + "`add_items`" + ` (что добавилось, с КБЖУ на его массу), ` + "`replace_items`" + ` (другой продукт вместо позиции), ` + "`water_ml`" + `, и ` + "`confidence`" + ` — уверенность ПОСЛЕ этой поправки. Позиции называй индексом в ` + "`items`" + ` этого же вызова (с 0), каждую не больше одного раза. В ` + "`label`" + ` пиши итог с цифрами: «Со сметаной +50 г», «Порция 300 г», «Все 8 (~790 ккал)». Первый вариант вопроса — тот, из которого посчитан черновик: поправки у него нет (можно только ` + "`confidence`" + `). Пример: ` + "`{\"label\": \"4 штуки (~395 ккал)\", \"scale_items\": [{\"item\": 0, \"factor\": 0.5}], \"confidence\": \"high\"}`" + `. Если поправку цифрами не выразить (нужен новый взгляд на фото) — дай только ` + "`label`" + `: кнопка вернётся к тебе. В ответе инструмента ` + "`warnings`" + ` назовут кнопки, поправку которых применить нельзя, — переделывать черновик из-за них не нужно.
- Текст ответа — коротко и простым текстом: без markdown, без ` + "`<code>`" + ` и других тегов, выделить можно только ` + "`<b>`" + ` и ` + "`<i>`" + `. После ` + "`propose_meal_entry`" + `, ` + "`update_meal_entry`" + `, ` + "`save_receipt`" + ` и ` + "`ask_user`" + ` текст не нужен вовсе.
- Если цели не заданы — так и скажи: их можно задать в профиле приложения.
- ` + "`eaten_at`" + `: если в сообщении есть строка «По умолчанию eaten_at = …» — бери это время, а не «Сейчас»: это момент съёмки фото или время, к которому человек отнёс приём.
`

// instructionFor returns the system prompt of the channel.
func instructionFor(c Channel) string {
	if c == ChannelApp {
		return appInstruction
	}
	return nutritionistInstruction
}

// draftSnapshot renders an unsaved proposal for the model: what it already
// contains, so an amendment is a correction to it rather than a guess.
func draftSnapshot(m *domain.MealEntry) string {
	var b strings.Builder
	fmt.Fprintf(&b, "description: %s\n", m.Description)
	fmt.Fprintf(&b, "totals: %.0f ккал, Б %.0f / Ж %.0f / У %.0f г\n", m.TotalKcal, m.TotalProteinG, m.TotalFatG, m.TotalCarbsG)
	if len(m.Items) > 0 {
		b.WriteString("items:\n")
		for _, it := range m.Items {
			fmt.Fprintf(&b, "  - %s, %.0f г, %.0f ккал (Б/Ж/У/Кл %.1f/%.1f/%.1f/%.1f), source=%s\n",
				it.Name, it.Grams, it.Kcal, it.ProteinG, it.FatG, it.CarbsG, it.FiberG, it.Source)
		}
	}
	if m.WaterML > 0 {
		fmt.Fprintf(&b, "water_ml: %d\n", m.WaterML)
	}
	if w := m.Water; w != nil {
		b.WriteString("water: ")
		if w.ContainerID > 0 {
			fmt.Fprintf(&b, "#%d «%s»", w.ContainerID, w.Name)
			if w.Fraction > 0 {
				fmt.Fprintf(&b, " × %s", strconv.FormatFloat(w.Fraction, 'f', -1, 64))
			}
			b.WriteString(" = ")
		}
		fmt.Fprintf(&b, "%d мл", m.WaterML)
		if w.WaterOnly {
			b.WriteString(" (только вода: черновик воды, правится через propose_water_entry)")
		}
		b.WriteString("\n")
	}
	return b.String()
}

// mealSnapshot serialises a MealEntry into a compact text block the agent
// can read on entry to edit mode.
func mealSnapshot(m *domain.MealEntry) string {
	var b strings.Builder
	fmt.Fprintf(&b, "meal_id=%d\n", m.ID)
	fmt.Fprintf(&b, "description: %s\n", m.Description)
	fmt.Fprintf(&b, "eaten_at: %s\n", m.EatenAt.Format("2006-01-02 15:04 MST"))
	fmt.Fprintf(&b, "totals: %.0f ккал, Б %.0f / Ж %.0f / У %.0f г\n", m.TotalKcal, m.TotalProteinG, m.TotalFatG, m.TotalCarbsG)
	fmt.Fprintf(&b, "confidence: %s, source: %s\n", m.Confidence, m.Source)
	if len(m.Items) > 0 {
		b.WriteString("items:\n")
		for _, it := range m.Items {
			fmt.Fprintf(&b, "  - %s, %.0f г, %.0f ккал (Б/Ж/У %.1f/%.1f/%.1f), source=%s\n",
				it.Name, it.Grams, it.Kcal, it.ProteinG, it.FatG, it.CarbsG, it.Source)
		}
	}
	if len(m.ImageKeys) > 0 {
		fmt.Fprintf(&b, "stored photos in MinIO: %d (доступны через analyze_images если перекинуты в этот ход)\n", len(m.ImageKeys))
	}
	return b.String()
}

func truncateRunes(s string, n int) string {
	r := []rune(s)
	if len(r) <= n {
		return s
	}
	return string(r[:n]) + "…"
}

// langInstruction is the end of the agent's prompt for a call that names the person's language (the app's,
// internal/i18n): write everything the person reads in it. Nothing for the bot (no language in its context:
// the prompt's Russian stays as it was).
func langInstruction(ctx context.Context) string {
	if !i18n.Has(ctx) {
		return ""
	}
	return "\n\n" + i18n.From(ctx).Instruction()
}

// recipeLangInstruction overrides the recipe prompt's «Пиши по-русски» for an English call.
func recipeLangInstruction(ctx context.Context) string {
	if !i18n.Has(ctx) || i18n.From(ctx) != i18n.EN {
		return ""
	}
	return "\n\nOverride: write the whole answer in natural US English — headings, dish names, steps, the table's " +
		"headers (Meal, kcal, P, F, C, Total) and the shopping line (🛒 <b>To buy:</b>); metric units (g, ml, kcal)."
}

// progressEN are the agent's status lines (toolStatusRu, the tools' own) in English.
var progressEN = map[string]string{
	"🔍 Распознаю фото…":                "🔍 Recognizing the photos…",
	"📚 Смотрю историю питания…":        "📚 Looking at your meal history…",
	"🛒 Ищу продукт в Open Food Facts…": "🛒 Looking up the product in Open Food Facts…",
	"🌐 Ищу информацию в интернете…":    "🌐 Searching the web…",
	"🧮 Считаю КБЖУ…":                   "🧮 Counting calories and macros…",
	"✏️ Обновляю запись…":              "✏️ Updating the entry…",
	"🗑 Удаляю запись…":                 "🗑 Deleting the entry…",
	"📅 Переношу запись…":               "📅 Moving the entry…",
	"📊 Свожу итоги дня…":               "📊 Summing up the day…",
	"🧾 Заношу чек…":                    "🧾 Saving the receipt…",
	"🧾 Сверяюсь с чеками…":             "🧾 Checking your receipts…",
	"🏃 Записываю активность…":          "🏃 Logging the activity…",
	"💧 Записываю воду…":                "💧 Logging water…",
	"❓ Формулирую вопрос…":             "❓ Putting a question together…",
	"🤔 Думаю…":                         "🤔 Thinking…",
	"🧠 Свожу состав воедино…":          "🧠 Putting the ingredients together…",
}

// progressPhotoRU is the per-photo status line of analyze_images.
var progressPhotoRU = regexp.MustCompile(`^🔍 Распознаю фото \((\d+)/(\d+)\)…$`)

// localizeProgress wraps a status-line callback for a call in English (the lines are written in Russian, the
// reference); a Russian call or the bot's gets it as it is.
func localizeProgress(ctx context.Context, progress func(string)) func(string) {
	if progress == nil || !i18n.Has(ctx) || i18n.From(ctx) != i18n.EN {
		return progress
	}
	return func(line string) {
		if en, ok := progressEN[line]; ok {
			line = en
		} else if m := progressPhotoRU.FindStringSubmatch(line); m != nil {
			line = "🔍 Recognizing photos (" + m[1] + "/" + m[2] + ")…"
		}
		progress(line)
	}
}
