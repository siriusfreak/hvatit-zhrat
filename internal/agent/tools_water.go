package agent

import (
	"errors"
	"fmt"
	"strings"
	"time"

	"google.golang.org/adk/tool"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

// The water tools of ADR-0005: propose_water_entry (the app's water drafts) and match_container (a photo of
// the turn against the containers' reference photos); log_water's container is pour below.

// maxMatchCalls bounds match_container per turn, maxMatchCandidates its candidates per call.
const (
	maxMatchCalls      = 2
	maxMatchCandidates = 3
	matchPhotoEdge     = 512
)

// pour resolves an amount of water: from a container of the person (id > 0; fraction 0 = full, ml given wins
// over the fraction) or plain ml. The error is for the model: it names the person's containers.
func (d *toolDeps) pour(containerID int64, fraction float64, ml int) (int, postgres.WaterFrom, string, error) {
	if containerID == 0 {
		if ml < domain.MinPourML || ml > domain.MaxPatchWaterML {
			return 0, postgres.WaterFrom{}, "", fmt.Errorf("ml должно быть от 10 до 5000, получено %d", ml)
		}
		return ml, postgres.WaterFrom{}, "", nil
	}
	c, ok := findContainer(d.containers, containerID)
	if !ok {
		return 0, postgres.WaterFrom{}, "", fmt.Errorf("нет ёмкости #%d (%s)", containerID, containerIDs(d.containers))
	}
	if ml != 0 {
		if ml < domain.MinPourML || ml > domain.MaxPatchWaterML {
			return 0, postgres.WaterFrom{}, "", fmt.Errorf("ml должно быть от 10 до 5000, получено %d", ml)
		}
		if fraction == 0 {
			fraction = float64(ml) / float64(c.VolumeML)
			if fraction < domain.MinPourFraction || fraction > domain.MaxPourFraction {
				fraction = 0
			}
		}
		return ml, postgres.WaterFrom{ContainerID: c.ID, Fraction: fraction}, c.Name, nil
	}
	if fraction == 0 {
		fraction = 1
	}
	if ml = domain.PourML(c.VolumeML, fraction); ml == 0 {
		return 0, postgres.WaterFrom{}, "", fmt.Errorf("fraction %v: нужна доля от 0.05 до 5", fraction)
	}
	return ml, postgres.WaterFrom{ContainerID: c.ID, Fraction: fraction}, c.Name, nil
}

// --- propose_water_entry ---

type ProposeWaterInput struct {
	ContainerID     int64        `json:"container_id,omitempty" jsonschema:"ёмкость человека (#12 → 12 из списка «Ёмкости человека»); 0 — без ёмкости, тогда нужен ml"`
	Fraction        float64      `json:"fraction,omitempty" jsonschema:"доля ёмкости: 1 — целая (по умолчанию), 0.5 — половина, 2 — две (0.05–5)"`
	ML              int          `json:"ml,omitempty" jsonschema:"мл (10–5000): без ёмкости, или когда объём назван явно"`
	DrunkAt         string       `json:"drunk_at,omitempty" jsonschema:"когда выпито, RFC 3339; по умолчанию — как eaten_at у приёма (строка «По умолчанию eaten_at = …»)"`
	Confidence      string       `json:"confidence" jsonschema:"обязательно: уверенность в объёме — high (ёмкость узнана, сказано «целую»), medium (узнана, но сколько выпито — догадка), low (ёмкость или объём угаданы)"`
	Refinements     []PatchInput `json:"refinements,omitempty" jsonschema:"необязательно: до 3 поправок, каждая — label с цифрами («Половина · 375 мл») и set_water"`
	Question        string       `json:"question,omitempty" jsonschema:"необязательно: один вопрос в черновике («Сколько выпил?»)"`
	QuestionOptions []PatchInput `json:"question_options,omitempty" jsonschema:"необязательно: 2–4 варианта ответа, каждый — label и set_water; первым — тот, из которого посчитан черновик (без поправки)"`
}

type ProposeWaterOutput struct {
	ML            int      `json:"ml"`
	ContainerName string   `json:"container_name,omitempty"`
	Warnings      []string `json:"warnings,omitempty"`
}

func makeProposeWaterHandler(d *toolDeps) func(tool.Context, ProposeWaterInput) (ProposeWaterOutput, error) {
	return func(_ tool.Context, in ProposeWaterInput) (ProposeWaterOutput, error) {
		ml, from, name, err := d.pour(in.ContainerID, in.Fraction, in.ML)
		if err != nil {
			return ProposeWaterOutput{}, err
		}
		conf := domain.ParseConfidence(in.Confidence)
		if conf == "" {
			conf = domain.ConfidenceMedium
		}
		if d.unattended && conf == domain.ConfidenceHigh {
			conf = domain.ConfidenceMedium // a photo of a bottle is not yet a bottle drunk (ADR-0005 §3.2)
		}
		at := d.defaultEatenAt
		if at.IsZero() {
			at = time.Now().UTC()
		}
		if in.DrunkAt != "" {
			if t, err := time.Parse(time.RFC3339, in.DrunkAt); err == nil {
				if delta := at.Sub(t); delta <= 24*time.Hour && delta >= -time.Hour {
					at = t
				}
			}
		}
		e := domain.MealEntry{
			TGUserID:    d.userID,
			EatenAt:     at,
			Description: WaterDescription(d.lang, name, ml),
			Confidence:  conf,
			Source:      domain.SourceText,
			Items:       []domain.MealItem{{Name: WaterItemName(d.lang, name), Grams: float64(ml), Source: domain.ItemSourceModel}},
			ImageKeys:   append([]string(nil), d.imageKeys...),
			WaterML:     ml,
			Water:       &domain.MealWater{ContainerID: from.ContainerID, Name: name, Fraction: from.Fraction, WaterOnly: true},
		}
		if len(d.imageKeys) > 0 {
			e.Source = domain.SourcePhoto
		}
		d.proposed = &e
		d.proposedSplitDays = 0
		refs := sanitizeChips(in.Refinements, 40, 3, false)
		d.proposedRefinements = labels(refs)
		d.proposedRefinementPatches = nil
		d.proposedQuestion = nil
		opts := sanitizeChips(in.QuestionOptions, 48, 4, true)
		if q := strings.TrimSpace(in.Question); q != "" {
			d.proposedQuestion = &Question{Text: truncateRunes(q, 300), Options: labels(opts)}
		}
		var warnings, w []string
		d.proposedRefinementPatches, warnings = chipPatches(e, refs, "refinement", -1, d.containers)
		if d.proposedQuestion != nil {
			d.proposedQuestion.OptionPatches, w = chipPatches(e, opts, "question option", 0, d.containers)
			warnings = append(warnings, w...)
		}
		return ProposeWaterOutput{ML: ml, ContainerName: name, Warnings: warnings}, nil
	}
}

// --- match_container ---

type MatchContainerInput struct {
	ImageID      int     `json:"image_id" jsonschema:"индекс фото этого хода (с 0)"`
	ContainerIDs []int64 `json:"container_ids" jsonschema:"1–3 ёмкости-кандидата из списка (с эталонным фото)"`
}

type MatchContainerOutput struct {
	Answer string `json:"answer"`
}

func makeMatchContainerHandler(d *toolDeps) func(tool.Context, MatchContainerInput) (MatchContainerOutput, error) {
	return func(ctx tool.Context, in MatchContainerInput) (MatchContainerOutput, error) {
		if d.matchCalls >= maxMatchCalls {
			return MatchContainerOutput{}, errors.New("уже сравнивал дважды за этот ход — решай по тому, что есть")
		}
		if d.vision == nil || d.containerPhoto == nil {
			return MatchContainerOutput{}, errors.New("сравнение фото сейчас недоступно")
		}
		if in.ImageID < 0 || in.ImageID >= len(d.images) {
			return MatchContainerOutput{}, fmt.Errorf("неверный image_id %d (всего фото: %d)", in.ImageID, len(d.images))
		}
		if len(in.ContainerIDs) == 0 || len(in.ContainerIDs) > maxMatchCandidates {
			return MatchContainerOutput{}, fmt.Errorf("container_ids: от 1 до %d кандидатов", maxMatchCandidates)
		}
		d.matchCalls++
		images := []domain.ImageBlob{d.images[in.ImageID]}
		var b strings.Builder
		b.WriteString("Первое изображение — фото человека. Следующие — эталонные фото его ёмкостей для воды:\n")
		seen := map[int64]bool{}
		n := 0
		for _, id := range in.ContainerIDs {
			if seen[id] {
				continue
			}
			seen[id] = true
			c, ok := findContainer(d.containers, id)
			if !ok {
				return MatchContainerOutput{}, fmt.Errorf("нет ёмкости #%d (%s)", id, containerIDs(d.containers))
			}
			if c.PhotoKey == "" {
				return MatchContainerOutput{}, fmt.Errorf("у ёмкости #%d нет эталонного фото — сравни по приметам", id)
			}
			img, err := d.containerPhoto(asCtx(ctx), c.PhotoKey, c.Crop)
			if err != nil {
				return MatchContainerOutput{}, fmt.Errorf("эталонное фото #%d не загрузилось: %v", id, err)
			}
			images = append(images, img)
			n++
			fmt.Fprintf(&b, "Изображение %d — #%d «%s», %s, %d мл", n+1, c.ID, c.Name, kindName(d.lang, c.Kind), c.VolumeML)
			if f := strings.TrimSpace(c.Features); f != "" {
				b.WriteString("; приметы: " + truncateRunes(oneLine(f), maxTurnFeatures))
			}
			b.WriteString("\n")
		}
		b.WriteString("Для каждой ёмкости ответь одной строкой: «#id: yes|no|unsure — почему (цвет, форма, крышка, рисунок)». " +
			"Последней строкой: «наполнение: полная | примерно половина | почти пустая | пустая | не видно» для ёмкости на фото человека и что в ней (вода, чай, сок…). " +
			"Одинаковые модели разных цветов — это разные ёмкости.")
		if d.progress != nil {
			d.progress("🔍 Распознаю фото…")
		}
		out, err := d.vision.Describe(asCtx(ctx), b.String(), images)
		if err != nil {
			return MatchContainerOutput{}, fmt.Errorf("vision: %w", err)
		}
		out = strings.TrimSpace(out)
		d.visionNotes = append(d.visionNotes, "Сравнение с ёмкостями: "+out)
		return MatchContainerOutput{Answer: out}, nil
	}
}
