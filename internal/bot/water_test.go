package bot

import (
	"testing"

	"github.com/siriusfreak/hvatit-zhrat/internal/store/postgres"
)

func TestWaterKeyboardContainers(t *testing.T) {
	plain := waterKeyboard()
	if len(plain.InlineKeyboard) != 2 || plain.InlineKeyboard[0][0].CallbackData != "water:add:250" {
		t.Fatalf("without containers the keyboard stays: %+v", plain)
	}
	kb := waterKeyboard(
		postgres.Container{ID: 12, Name: "Зелёная бутылка", VolumeML: 750},
		postgres.Container{ID: 13, Name: "Синий стакан", VolumeML: 300},
		postgres.Container{ID: 14, Name: "Кружка с очень длинным названием для кнопки", VolumeML: 350},
		postgres.Container{ID: 15, Name: "Четвёртая", VolumeML: 500},
	)
	if len(kb.InlineKeyboard) != 3 {
		t.Fatalf("rows %+v", kb.InlineKeyboard)
	}
	row := kb.InlineKeyboard[0]
	if len(row) != 4 || row[0].Text != "Зелёная бутылка · 750" || row[0].CallbackData != "water:c:12" ||
		row[3].Text != "½" || row[3].CallbackData != "water:c:12:0.5" || len([]rune(row[2].Text)) > 24+6 {
		t.Fatalf("container row %+v", row)
	}
	if kb.InlineKeyboard[1][0].CallbackData != "water:add:250" {
		t.Fatalf("the amounts follow: %+v", kb.InlineKeyboard[1])
	}
	for _, d := range []string{"water:c:12", "water:c:12:0.5"} {
		if len(d) > 64 {
			t.Fatalf("callback data %q too long", d)
		}
	}
}

func TestParseContainerCallback(t *testing.T) {
	for _, c := range []struct {
		data string
		id   int64
		f    float64
		ok   bool
	}{
		{"water:c:12", 12, 1, true},
		{"water:c:12:0.5", 12, 0.5, true},
		{"water:c:12:9", 0, 0, false},
		{"water:c:x", 0, 0, false},
		{"water:c:-3", 0, 0, false},
		{"water:c:1:2:3", 0, 0, false},
	} {
		id, f, ok := parseContainerCallback(c.data)
		if id != c.id || f != c.f || ok != c.ok {
			t.Errorf("%s: %d %v %v", c.data, id, f, ok)
		}
	}
}
