package agent

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// The person's water containers in the agent (docs/app/ADR-0005-water-containers.md §3): the vision call that
// reads a photo of a new container, the block of the turn's message that lists them, the vision prompt's
// line about them and the helpers of the water tools.

// Bounds of a container (water_containers, ADR-0005 §1.2).
const (
	MinContainerML       = 30
	MaxContainerML       = 5000
	MaxContainerName     = 40
	MaxContainerFeatures = 400
	// maxTurnContainers are the containers a turn's message lists; their features are cut to
	// maxTurnFeatures runes.
	maxTurnContainers = 20
	maxTurnFeatures   = 300
	// ContainerAnalyzeTimeout bounds AnalyzeContainer's vision call.
	ContainerAnalyzeTimeout = 45 * time.Second
)

// ContainerSuggestion is the AI's reading of a container photo (AnalyzeContainerPhoto). Every field is a
// suggestion the person edits; the numbers are within bounds (0 = could not tell).
type ContainerSuggestion struct {
	IsContainer      bool
	Kind             string // one of postgres.ContainerKinds
	Name             string
	VolumeML         int
	VolumeConfidence domain.Confidence // "" = no volume
	VolumeBasis      string
	Features         string
	Crop             postgres.Rect
	Note             string
	SameAs           int64 // one of the person's containers it looks like; 0 = new
}

// containerAnswer is the JSON the vision model answers with.
type containerAnswer struct {
	IsContainer      bool    `json:"is_container"`
	Kind             string  `json:"kind"`
	Name             string  `json:"name"`
	VolumeML         float64 `json:"volume_ml"`
	VolumeConfidence string  `json:"volume_confidence"`
	VolumeBasis      string  `json:"volume_basis"`
	Features         string  `json:"features"`
	Crop             *struct {
		X float64 `json:"x"`
		Y float64 `json:"y"`
		W float64 `json:"w"`
		H float64 `json:"h"`
	} `json:"crop"`
	Note   string `json:"note"`
	SameAs int64  `json:"same_as"`
}

const containerPromptRU = `На фото — ёмкость, из которой человек пьёт воду (бутылка, стакан, кружка, термос…). Он хочет её запомнить, чтобы потом записывать воду одним нажатием и чтобы ты узнавала её на других фото.
Ответь ТОЛЬКО JSON-объектом, без текста до и после:
{"is_container": true, "kind": "bottle", "name": "Зелёная бутылка", "volume_ml": 750, "volume_confidence": "high", "volume_basis": "на дне выбито 750 ml", "features": "матовая тёмно-зелёная сталь, бамбуковая крышка с петлёй, наклейка с котом сбоку", "crop": {"x": 0.31, "y": 0.08, "w": 0.36, "h": 0.86}, "note": "", "same_as": 0}
Правила:
- Одна ёмкость. Если их несколько — самая крупная ближе к центру; в note коротко скажи, какую взяла.
- kind — одно из: bottle (бутылка), glass (стакан), mug (кружка), cup (чашка), can (банка), flask (термос, спортивная фляга, тамблер с крышкой), jug (кувшин, графин), other.
- volume_ml — полный объём в мл. Сначала напечатанный или выбитый на ней объём (volume_confidence "high"), затем узнанная модель (известный бренд и размер — "medium"), иначе на глаз по пропорциям и предметам рядом ("low"). volume_basis — коротко, откуда объём.
- name — цвет и вид, 2–3 слова, с заглавной буквы («Синий стакан», «Белая кружка с котом»), не совпадает ни с одним из уже имеющихся имён (список ниже).
- features — 1–2 строки того, что отличает её от похожих: цвет, материал, форма, крышка, рисунок, надписи, вмятины. Без объёма и без слов «бутылка для воды».
- crop — где ёмкость на фото, в долях ширины и высоты (0..1), x и y — левый верхний угол.
- same_as — id ёмкости из списка ниже, если на фото, похоже, именно она; иначе 0.
- Если на фото нет ничего, из чего пьют (еда, человек, документ), — {"is_container": false, "note": "что на фото"}.
Пиши name, features, volume_basis и note по-русски.`

const containerPromptEN = `The photo shows a container the person drinks water from (a bottle, a glass, a mug, a flask…). They want to remember it, to log water with one tap later and so that you recognise it in other photos.
Answer with ONLY a JSON object, no text before or after:
{"is_container": true, "kind": "bottle", "name": "Green bottle", "volume_ml": 750, "volume_confidence": "high", "volume_basis": "750 ml embossed on the bottom", "features": "matte dark green steel, bamboo lid with a loop, cat sticker on the side", "crop": {"x": 0.31, "y": 0.08, "w": 0.36, "h": 0.86}, "note": "", "same_as": 0}
Rules:
- One container. If there are several, the largest one nearest the centre; say briefly in note which one you took.
- kind is one of: bottle, glass, mug, cup, can, flask (thermos, sports flask, tumbler with a lid), jug (jug, carafe, pitcher), other.
- volume_ml is the full volume in ml. First a volume printed or embossed on it (volume_confidence "high"), then a recognised model (a known brand and size: "medium"), else by eye from its proportions and the things next to it ("low"). volume_basis says briefly where the volume comes from.
- name is the colour and the kind, 2–3 words, capitalised ("Blue glass", "White mug with a cat"), different from every name the person already has (the list below).
- features are 1–2 lines of what tells it apart from similar ones: colour, material, shape, lid, print, writing, dents. No volume, no words like "water bottle".
- crop is where the container is in the photo, as shares of the width and the height (0..1); x and y are the top-left corner.
- same_as is the id of a container from the list below if the photo seems to show exactly that one; else 0.
- If nothing on the photo is something to drink from (food, a person, a document): {"is_container": false, "note": "what the photo shows"}.
Write name, features, volume_basis and note in English.`

// AnalyzeContainer reads a photo of a container (ADR-0005 §3.1): one vision call, in the language of ctx.
// existing are the person's live containers (their names are not to be repeated; one of them may be the one
// on the photo). The answer's numbers are checked: a volume outside 30..5000 ml is 0, a crop outside the
// photo is none, a long name is cut at a word.
func (n *Nutritionist) AnalyzeContainer(ctx context.Context, img domain.ImageBlob, existing []postgres.Container) (ContainerSuggestion, error) {
	if n.vision == nil {
		return ContainerSuggestion{}, errors.New("vision client not configured")
	}
	lang := i18n.From(ctx)
	prompt := lang.Pick(containerPromptRU, containerPromptEN)
	if len(existing) > 0 {
		var b strings.Builder
		b.WriteString(lang.Pick("\n\nЁмкости, которые у человека уже есть:\n", "\n\nContainers the person already has:\n"))
		for i, c := range existing {
			if i == maxTurnContainers {
				break
			}
			fmt.Fprintf(&b, "- id %d: «%s», %d %s, %s", c.ID, c.Name, c.VolumeML, lang.Pick("мл", "ml"), kindName(lang, c.Kind))
			if f := strings.TrimSpace(c.Features); f != "" {
				b.WriteString(lang.Pick("; приметы: ", "; features: ") + truncateRunes(f, maxTurnFeatures))
			}
			b.WriteString("\n")
		}
		prompt += b.String()
	} else {
		prompt += lang.Pick("\n\nДругих ёмкостей у человека пока нет: same_as = 0.", "\n\nThe person has no other containers yet: same_as = 0.")
	}
	vctx, cancel := context.WithTimeout(ctx, ContainerAnalyzeTimeout)
	defer cancel()
	var lastErr error
	for attempt := 0; attempt < 2; attempt++ {
		p := prompt
		if attempt > 0 {
			p += lang.Pick("\n\nОтвет — ТОЛЬКО JSON-объект, от { до }.", "\n\nThe answer is ONLY a JSON object, from { to }.")
		}
		out, err := n.vision.Describe(vctx, p, []domain.ImageBlob{img})
		if err != nil {
			if vctx.Err() != nil {
				return ContainerSuggestion{}, err
			}
			lastErr = err
			continue
		}
		s, err := ParseContainerAnswer(out, existing)
		if err != nil {
			lastErr = err
			continue
		}
		return s, nil
	}
	return ContainerSuggestion{}, lastErr
}

// ParseContainerAnswer reads the vision model's JSON (with the fences and preambles models add) and checks
// it (see AnalyzeContainer). same_as must name one of existing.
func ParseContainerAnswer(text string, existing []postgres.Container) (ContainerSuggestion, error) {
	start, end := strings.Index(text, "{"), strings.LastIndex(text, "}")
	if start < 0 || end <= start {
		return ContainerSuggestion{}, errors.New("no JSON object in the answer")
	}
	var a containerAnswer
	if err := json.Unmarshal([]byte(text[start:end+1]), &a); err != nil {
		return ContainerSuggestion{}, fmt.Errorf("unparsable JSON: %w", err)
	}
	s := ContainerSuggestion{IsContainer: a.IsContainer, Note: truncateRunes(oneLine(a.Note), 200)}
	if !a.IsContainer {
		return s, nil
	}
	s.Kind = ParseContainerKind(a.Kind)
	s.Name = ClipName(a.Name, MaxContainerName)
	s.Features = clipRunesPlain(oneLine(a.Features), MaxContainerFeatures)
	s.VolumeBasis = truncateRunes(oneLine(a.VolumeBasis), 120)
	if v := math.Round(a.VolumeML); v >= MinContainerML && v <= MaxContainerML {
		s.VolumeML = int(v)
		s.VolumeConfidence = domain.ParseConfidence(a.VolumeConfidence)
		if s.VolumeConfidence == "" {
			s.VolumeConfidence = domain.ConfidenceLow
		}
	}
	if c := a.Crop; c != nil {
		r := postgres.Rect{X: c.X, Y: c.Y, W: c.W, H: c.H}
		if RectValid(r) {
			s.Crop = r
		}
	}
	for _, c := range existing {
		if c.ID == a.SameAs && a.SameAs > 0 {
			s.SameAs = c.ID
		}
	}
	return s, nil
}

// RectValid reports whether r lies within a photo (shares 0..1, a little rounding allowed) or is the zero Rect.
func RectValid(r postgres.Rect) bool {
	if r.IsZero() {
		return true
	}
	for _, v := range []float64{r.X, r.Y, r.W, r.H} {
		if math.IsNaN(v) || math.IsInf(v, 0) {
			return false
		}
	}
	const eps = 1e-4
	return r.X >= 0 && r.Y >= 0 && r.W > 0 && r.H > 0 && r.X+r.W <= 1+eps && r.Y+r.H <= 1+eps
}

// ParseContainerKind reads a kind as the model or the API names it; anything else is "other".
func ParseContainerKind(s string) string {
	s = strings.ToLower(strings.TrimSpace(s))
	for _, k := range postgres.ContainerKinds {
		if s == k {
			return k
		}
	}
	return "other"
}

// ClipName trims a name to one line and cuts it to max runes at a word boundary when it can.
func ClipName(s string, max int) string {
	s = oneLine(s)
	if utf8.RuneCountInString(s) <= max {
		return s
	}
	r := []rune(s)[:max]
	if i := strings.LastIndexFunc(string(r), unicode.IsSpace); i > 0 {
		return strings.TrimSpace(string(r)[:i])
	}
	return strings.TrimSpace(string(r))
}

func clipRunesPlain(s string, max int) string {
	r := []rune(s)
	if len(r) <= max {
		return s
	}
	return strings.TrimSpace(string(r[:max]))
}

// oneLine collapses whitespace (newlines included) to single spaces.
func oneLine(s string) string { return strings.Join(strings.Fields(s), " ") }

// kindName is a container kind in words.
func kindName(l i18n.Lang, kind string) string {
	switch kind {
	case "bottle":
		return l.Pick("бутылка", "bottle")
	case "glass":
		return l.Pick("стакан", "glass")
	case "mug":
		return l.Pick("кружка", "mug")
	case "cup":
		return l.Pick("чашка", "cup")
	case "can":
		return l.Pick("банка", "can")
	case "flask":
		return l.Pick("термос / фляга", "flask")
	case "jug":
		return l.Pick("кувшин / графин", "jug")
	}
	return l.Pick("другое", "other")
}

// WaterItemName is the one item of a water-only proposal: «Вода · Зелёная бутылка», «Вода» without a container.
func WaterItemName(l i18n.Lang, container string) string {
	if c := strings.TrimSpace(container); c != "" {
		return l.Pick("Вода · ", "Water · ") + c
	}
	return l.Pick("Вода", "Water")
}

// WaterDescription is the title of a water-only proposal: «Вода · Зелёная бутылка · 750 мл».
func WaterDescription(l i18n.Lang, container string, ml int) string {
	return WaterItemName(l, container) + " · " + l.Unit(ml, "мл", "ml")
}

// turnContainers orders the containers a turn sees: the default first, then by sort; at most maxTurnContainers.
func turnContainers(cs []postgres.Container) []postgres.Container {
	out := make([]postgres.Container, 0, min(len(cs), maxTurnContainers))
	for _, c := range cs {
		if c.IsDefault && !c.Deleted() {
			out = append(out, c)
		}
	}
	for _, c := range cs {
		if !c.IsDefault && !c.Deleted() && len(out) < maxTurnContainers {
			out = append(out, c)
		}
	}
	return out
}

// containersBlock is the part of a turn's message that lists the person's containers and how to use them
// (ADR-0005 §3.2); "" without containers. The app and the bot are told different tools.
func containersBlock(cs []postgres.Container, channel Channel, unattended, canMatch bool) string {
	if len(cs) == 0 {
		return ""
	}
	var b strings.Builder
	b.WriteString("Ёмкости человека (вода из них идёт в норму воды):\n")
	for _, c := range cs {
		fmt.Fprintf(&b, "- #%d «%s», %d мл, %s", c.ID, c.Name, c.VolumeML, kindName(i18n.RU, c.Kind))
		if c.IsDefault {
			b.WriteString(", по умолчанию")
		}
		if f := strings.TrimSpace(c.Features); f != "" {
			b.WriteString("; приметы: " + truncateRunes(oneLine(f), maxTurnFeatures))
		}
		if c.PhotoKey != "" {
			b.WriteString("; есть эталонное фото")
		}
		b.WriteString("\n")
	}
	b.WriteString("Как с ними работать:\n")
	b.WriteString("- «выпил бутылку / стакан / кружку» без имени — ёмкость по умолчанию, если она того же вида; иначе единственная ёмкость этого вида. Другого вида ёмкость не подставляй: «стакан», когда есть только бутылка, — это не бутылка. «полбутылки», «две бутылки», «треть стакана» — fraction 0.5 / 2 / 0.33 от неё. Не нашлось подходящей — обычные объёмы без ёмкости (стакан ≈ 250, кружка ≈ 300, бутылка ≈ 500).\n")
	if channel == ChannelApp {
		b.WriteString("- Только вода (из ёмкости или просто «выпил стакан воды») — propose_water_entry: container_id и fraction (мл посчитает сервер) или ml без ёмкости; propose_meal_entry для воды не нужен.\n")
		b.WriteString("- Вода к еде (на фото тарелка и рядом бутылка, «пообедал и выпил стакан») — propose_meal_entry с water_container_id и water_fraction.\n")
		b.WriteString("- Калорийный напиток в своей кружке (латте, сок, какао) — обычный приём пищи; объём ёмкости — мерка для граммов, water_ml по прежним правилам.\n")
		b.WriteString("- Ёмкость на фото: по фото не видно, сколько выпито, — по умолчанию целая (fraction 1), если она не явно полупустая; в refinements дай поправки set_water: «Половина · N мл», «Две · N мл» и, если похожа на другую ёмкость, «Это «…» · N мл».\n")
		if unattended {
			b.WriteString("- Эти фото нашлись в галерее сами: фото бутылки ещё не значит, что её выпили, — confidence воды не выше medium.\n")
		}
	} else {
		b.WriteString("- Вода из ёмкости — log_water с container_id и fraction (ml можно не передавать: посчитается из объёма). В ответе назови ёмкость: «➕ 750 мл · Зелёная бутылка записал.»\n")
	}
	if canMatch {
		b.WriteString("- Если на фото похоже на одну из ёмкостей с эталонным фото, но ты не уверен, — match_container (не больше двух раз за ход).\n")
	}
	return strings.TrimRight(b.String(), "\n")
}

// visionContainersLine is added to analyze_images' prompt when the person has containers: their names and
// features (no ids: the vision model only describes), and a request to name a match and how full it is.
func visionContainersLine(cs []postgres.Container) string {
	if len(cs) == 0 {
		return ""
	}
	parts := make([]string, 0, len(cs))
	for _, c := range cs {
		p := fmt.Sprintf("«%s» (%s, %d мл", c.Name, kindName(i18n.RU, c.Kind), c.VolumeML)
		if f := strings.TrimSpace(c.Features); f != "" {
			p += "; " + truncateRunes(oneLine(f), 200)
		}
		parts = append(parts, p+")")
	}
	return "\n\nЁмкости человека для воды: " + strings.Join(parts, "; ") +
		". Если в кадре бутылка, стакан, кружка или другая посуда для питья — скажи, похожа ли она на одну из них (какую и по каким приметам), " +
		"что в ней (вода, чай, сок…) и насколько она полная или пустая."
}
