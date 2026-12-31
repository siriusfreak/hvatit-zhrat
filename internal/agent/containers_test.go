package agent

import (
	"context"
	"errors"
	"slices"
	"strings"
	"testing"

	"github.com/siriusfreak/hvatit-zhrat/internal/domain"
	"github.com/siriusfreak/hvatit-zhrat/internal/i18n"
	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

var testContainers = []postgres.Container{
	{ID: 12, Name: "Зелёная бутылка", VolumeML: 750, Kind: "bottle", IsDefault: true, Features: "матовая сталь", PhotoKey: "meals/1/g.jpg"},
	{ID: 13, Name: "Синий стакан", VolumeML: 300, Kind: "glass"},
}

func TestParseContainerAnswer(t *testing.T) {
	s, err := ParseContainerAnswer("Вот ответ:\n```json\n{\"is_container\": true, \"kind\": \"Bottle\", \"name\": \"Зелёная   бутылка\", \"volume_ml\": 749.6, "+
		"\"volume_confidence\": \"high\", \"volume_basis\": \"на дне 750 ml\", \"features\": \"сталь,\\nбамбуковая крышка\", "+
		"\"crop\": {\"x\": 0.3, \"y\": 0.1, \"w\": 0.4, \"h\": 0.8}, \"same_as\": 12}\n```", testContainers)
	if err != nil {
		t.Fatal(err)
	}
	if !s.IsContainer || s.Kind != "bottle" || s.Name != "Зелёная бутылка" || s.VolumeML != 750 || s.VolumeConfidence != domain.ConfidenceHigh ||
		s.Features != "сталь, бамбуковая крышка" || s.Crop.W != 0.4 || s.SameAs != 12 {
		t.Fatalf("suggestion %+v", s)
	}
	s, err = ParseContainerAnswer(`{"is_container": true, "kind": "vase", "name": "Огромная прозрачная стеклянная бутыль для воды с краником", "volume_ml": 19000,
		"volume_confidence": "low", "crop": {"x": 0.8, "y": 0, "w": 0.5, "h": 1}, "same_as": 99}`, testContainers)
	if err != nil {
		t.Fatal(err)
	}
	if s.Kind != "other" || s.VolumeML != 0 || s.VolumeConfidence != "" || !s.Crop.IsZero() || s.SameAs != 0 ||
		[]rune(s.Name)[0] != 'О' || len([]rune(s.Name)) > MaxContainerName || strings.HasSuffix(s.Name, " ") {
		t.Fatalf("checked bounds %+v (%d runes)", s, len([]rune(s.Name)))
	}
	if s, err := ParseContainerAnswer(`{"is_container": false, "note": "на фото кот"}`, nil); err != nil || s.IsContainer || s.Note != "на фото кот" || s.Name != "" {
		t.Fatalf("not a container %+v %v", s, err)
	}
	if _, err := ParseContainerAnswer("Это зелёная бутылка на 750 мл.", nil); err == nil {
		t.Fatal("prose is an error")
	}
	// A 5 l jug is a container too.
	if s, _ := ParseContainerAnswer(`{"is_container": true, "kind": "jug", "name": "Бутыль", "volume_ml": 5000}`, nil); s.VolumeML != 5000 || s.VolumeConfidence != domain.ConfidenceLow {
		t.Fatalf("5 l %+v", s)
	}
}

type scriptVision struct {
	answers []string
	prompts []string
	images  []int
}

func (v *scriptVision) Describe(_ context.Context, prompt string, images []domain.ImageBlob) (string, error) {
	v.prompts = append(v.prompts, prompt)
	v.images = append(v.images, len(images))
	if len(v.answers) == 0 {
		return "", errors.New("no answer")
	}
	a := v.answers[0]
	v.answers = v.answers[1:]
	return a, nil
}

func TestAnalyzeContainer(t *testing.T) {
	v := &scriptVision{answers: []string{"Похоже на бутылку.", `{"is_container": true, "kind": "glass", "name": "Red glass", "volume_ml": 330, "volume_confidence": "medium"}`}}
	n := &Nutritionist{vision: v}
	ctx := i18n.WithLang(context.Background(), i18n.EN)
	s, err := n.AnalyzeContainer(ctx, domain.ImageBlob{MimeType: "image/jpeg", Data: []byte{1}}, testContainers)
	if err != nil || s.Name != "Red glass" || s.VolumeML != 330 || s.Kind != "glass" {
		t.Fatalf("analyze %+v %v", s, err)
	}
	if len(v.prompts) != 2 || !strings.Contains(v.prompts[0], "Write name, features") || !strings.Contains(v.prompts[0], "«Зелёная бутылка»") ||
		!strings.Contains(v.prompts[1], "ONLY a JSON object, from {") {
		t.Fatalf("prompts %q", v.prompts)
	}
	ru := &scriptVision{answers: []string{`{"is_container": false, "note": "еда"}`}}
	if s, err := (&Nutritionist{vision: ru}).AnalyzeContainer(context.Background(), domain.ImageBlob{}, nil); err != nil || s.IsContainer ||
		!strings.Contains(ru.prompts[0], "по-русски") || !strings.Contains(ru.prompts[0], "same_as = 0") {
		t.Fatalf("russian %+v %v %q", s, err, ru.prompts)
	}
	if _, err := (&Nutritionist{}).AnalyzeContainer(context.Background(), domain.ImageBlob{}, nil); err == nil {
		t.Fatal("no vision")
	}
}

func TestProposeWaterEntry(t *testing.T) {
	d := &toolDeps{channel: ChannelApp, draftOnly: true, containers: testContainers, lang: i18n.RU, userID: 7}
	out, err := makeProposeWaterHandler(d)(nil, ProposeWaterInput{ContainerID: 12, Confidence: "high",
		Refinements: []PatchInput{{Label: "Половина · 375 мл", SetWater: &PourIn{ContainerID: 12, Fraction: 0.5}},
			{Label: "Это «Синий стакан» · 300 мл", SetWater: &PourIn{ContainerID: 13, Fraction: 1}},
			{Label: "Чужая", SetWater: &PourIn{ContainerID: 99, Fraction: 1}}}})
	if err != nil || out.ML != 750 || out.ContainerName != "Зелёная бутылка" || len(out.Warnings) != 1 {
		t.Fatalf("propose %+v %v", out, err)
	}
	e := d.proposed
	if e == nil || !e.Water.WaterOnly || e.WaterML != 750 || e.Water.Fraction != 1 || e.Items[0].Name != "Вода · Зелёная бутылка" ||
		e.Items[0].Grams != 750 || e.Confidence != domain.ConfidenceHigh || e.TotalKcal != 0 {
		t.Fatalf("proposal %+v %+v", e, e.Water)
	}
	half := d.proposedRefinementPatches[0]
	if len(half.Ops) != 1 || half.Ops[0].Op != domain.OpPour || half.Ops[0].WaterML != 375 || half.Ops[0].Text != "Зелёная бутылка" {
		t.Fatalf("half %+v", half)
	}
	after, err := domain.ApplyPatch(*e, d.proposedRefinementPatches[1])
	if err != nil || after.WaterML != 300 || after.Water.ContainerID != 13 || after.Water.Name != "Синий стакан" || after.Items[0].Grams != 300 {
		t.Fatalf("glass %+v %v", after, err)
	}
	if len(d.proposedRefinementPatches[2].Ops) != 0 {
		t.Fatal("a foreign container's chip asks the AI")
	}

	// Found in the gallery by itself: never sure that it was drunk.
	auto := &toolDeps{channel: ChannelApp, draftOnly: true, unattended: true, containers: testContainers, lang: i18n.EN}
	if _, err := makeProposeWaterHandler(auto)(nil, ProposeWaterInput{ContainerID: 13, Fraction: 0.5, Confidence: "high"}); err != nil {
		t.Fatal(err)
	}
	if auto.proposed.Confidence != domain.ConfidenceMedium || auto.proposed.WaterML != 150 || auto.proposed.Items[0].Name != "Water · Синий стакан" {
		t.Fatalf("auto %+v", auto.proposed)
	}
	// Without a container: ml; a container not the person's is an error naming theirs.
	plain := &toolDeps{channel: ChannelApp, lang: i18n.RU}
	if _, err := makeProposeWaterHandler(plain)(nil, ProposeWaterInput{ML: 250, Confidence: "medium"}); err != nil || plain.proposed.Water.ContainerID != 0 ||
		plain.proposed.Items[0].Name != "Вода" {
		t.Fatalf("plain %+v %v", plain.proposed, err)
	}
	if _, err := makeProposeWaterHandler(d)(nil, ProposeWaterInput{ContainerID: 5}); err == nil || !strings.Contains(err.Error(), "#12 «Зелёная бутылка»") {
		t.Fatalf("unknown container: %v", err)
	}
	if _, err := makeProposeWaterHandler(plain)(nil, ProposeWaterInput{ML: 5}); err == nil {
		t.Fatal("5 ml")
	}
}

func TestMealWaterFromContainer(t *testing.T) {
	d := &toolDeps{channel: ChannelApp, draftOnly: true, containers: testContainers}
	in := SaveMealInput{Description: "Обед", Confidence: "medium", WaterContainerID: 13, WaterFraction: 0.5,
		Items: []SaveMealItem{{Name: "Суп", Grams: 300, Kcal: 150}}}
	if _, err := makeProposeMealHandler(d)(nil, in); err != nil {
		t.Fatal(err)
	}
	if d.proposed.WaterML != 150 || d.proposed.Water == nil || d.proposed.Water.WaterOnly || d.proposed.Water.ContainerID != 13 {
		t.Fatalf("meal water %+v %+v", d.proposed, d.proposed.Water)
	}
	in.WaterContainerID = 99
	if _, err := makeProposeMealHandler(d)(nil, in); err == nil {
		t.Fatal("unknown container")
	}
}

func TestContainerToolsAndBlock(t *testing.T) {
	photo := func(context.Context, string, postgres.Rect) (domain.ImageBlob, error) { return domain.ImageBlob{}, nil }
	app := toolNames(t, &toolDeps{draftOnly: true, channel: ChannelApp, containers: testContainers, containerPhoto: photo, images: []domain.ImageBlob{{}}})
	if !slices.Contains(app, "propose_water_entry") || !slices.Contains(app, "match_container") {
		t.Errorf("app with photos and containers: %v", app)
	}
	if edit := toolNames(t, &toolDeps{draftOnly: true, channel: ChannelApp, allowedMealIDs: []int64{5}}); slices.Contains(edit, "propose_water_entry") {
		t.Errorf("an edit offers water drafts: %v", edit)
	}
	if bot := toolNames(t, &toolDeps{containers: testContainers}); slices.Contains(bot, "propose_water_entry") || slices.Contains(bot, "match_container") {
		t.Errorf("bot: %v", bot)
	}

	block := containersBlock(turnContainers(testContainers), ChannelApp, true, true)
	for _, want := range []string{"#12 «Зелёная бутылка», 750 мл, бутылка, по умолчанию; приметы: матовая сталь; есть эталонное фото",
		"#13 «Синий стакан», 300 мл, стакан", "propose_water_entry", "water_container_id", "не выше medium", "match_container"} {
		if !strings.Contains(block, want) {
			t.Errorf("app block lacks %q:\n%s", want, block)
		}
	}
	// «выпил стакан» when the only container is a bottle: the usual 250 ml, never the default bottle (log_water
	// writes it straight into the diary).
	if strings.Contains(block, "иначе по умолчанию") || !strings.Contains(block, "Другого вида ёмкость не подставляй") ||
		!strings.Contains(block, "стакан ≈ 250") {
		t.Errorf("the kind rule:\n%s", block)
	}
	bot := containersBlock(testContainers, ChannelTelegram, false, false)
	if !strings.Contains(bot, "log_water с container_id") || strings.Contains(bot, "propose_water_entry") || strings.Contains(bot, "match_container") {
		t.Errorf("bot block:\n%s", bot)
	}
	if containersBlock(nil, ChannelApp, false, false) != "" {
		t.Error("no containers, no block")
	}
	// The default goes first.
	order := turnContainers([]postgres.Container{{ID: 1}, {ID: 2, IsDefault: true}, {ID: 3}})
	if order[0].ID != 2 || order[1].ID != 1 || order[2].ID != 3 {
		t.Errorf("order %+v", order)
	}
}

func TestPourFromContainer(t *testing.T) {
	d := &toolDeps{containers: testContainers}
	for _, c := range []struct {
		id       int64
		fraction float64
		ml       int
		want     int
		wantFrac float64
		wantErr  bool
	}{
		{12, 0, 0, 750, 1, false},
		{12, 0.5, 0, 375, 0.5, false},
		{12, 0, 500, 500, 500.0 / 750, false},
		{13, 2, 0, 600, 2, false},
		{0, 0, 250, 250, 0, false},
		{0, 0, 0, 0, 0, true},
		{14, 1, 0, 0, 0, true},
		{12, 9, 0, 0, 0, true},
	} {
		ml, from, _, err := d.pour(c.id, c.fraction, c.ml)
		if (err != nil) != c.wantErr || ml != c.want || from.Fraction != c.wantFrac {
			t.Errorf("pour(%d, %v, %d) = %d %+v %v", c.id, c.fraction, c.ml, ml, from, err)
		}
	}
}
