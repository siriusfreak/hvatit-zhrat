package bot

import (
	"bytes"
	"image"
	"image/color"
	"image/jpeg"
	"math/rand"
	"os"
	"testing"
)

// The gate decides whether the bot may spend a vision call asking "is this a
// receipt?" — and, on yes, close the user's photo window by itself. So the
// contract has two halves: recognise paper (including under a colour cast,
// which every kitchen light produces), and never mistake food for it.
func TestLooksLikeReceiptImage(t *testing.T) {
	shot := readFixture(t, "testdata/receipt_screenshot.png")

	tests := []struct {
		name string
		data []byte
		want bool
	}{
		{"e-receipt screenshot", shot, true},
		{"same receipt under a warm bulb", jpegOf(t, tint(decode(t, shot), 1.18, 1.0, 0.72)), true},
		{"same receipt under cold light", jpegOf(t, tint(decode(t, shot), 0.82, 0.95, 1.2)), true},
		{"plate of food", jpegOf(t, colourfulImage(600, 800)), false},
		{"dark scene", jpegOf(t, flatImage(600, 800, color.RGBA{28, 26, 24, 255})), false},
		{"blank wall (no print on it)", jpegOf(t, flatImage(600, 800, color.RGBA{243, 243, 243, 255})), false},
		{"landscape document", jpegOf(t, rotate90(decode(t, shot))), false},
		{"not an image at all", []byte("certainly not a jpeg"), false},
		{"tiny thumbnail", jpegOf(t, flatImage(64, 96, color.RGBA{250, 250, 250, 255})), false},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			got, st := looksLikeReceiptImage(tc.data)
			if got != tc.want {
				t.Fatalf("looksLikeReceiptImage = %v, want %v (%s)", got, tc.want, st)
			}
		})
	}
}

func readFixture(t *testing.T, path string) []byte {
	t.Helper()
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("read fixture: %v", err)
	}
	return data
}

func decode(t *testing.T, data []byte) image.Image {
	t.Helper()
	img, _, err := image.Decode(bytes.NewReader(data))
	if err != nil {
		t.Fatalf("decode fixture: %v", err)
	}
	return img
}

func jpegOf(t *testing.T, img image.Image) []byte {
	t.Helper()
	var buf bytes.Buffer
	if err := jpeg.Encode(&buf, img, &jpeg.Options{Quality: 88}); err != nil {
		t.Fatalf("encode jpeg: %v", err)
	}
	return buf.Bytes()
}

// tint applies a per-channel gain — a stand-in for the colour cast of indoor
// lighting, which is exactly what the grey-world balancing has to undo.
func tint(src image.Image, gr, gg, gb float64) image.Image {
	b := src.Bounds()
	out := image.NewRGBA(b)
	ch := func(v uint32, g float64) uint8 {
		f := float64(v>>8) * g
		if f > 255 {
			f = 255
		}
		return uint8(f)
	}
	for y := b.Min.Y; y < b.Max.Y; y++ {
		for x := b.Min.X; x < b.Max.X; x++ {
			r, g, bl, _ := src.At(x, y).RGBA()
			out.Set(x, y, color.RGBA{ch(r, gr), ch(g, gg), ch(bl, gb), 255})
		}
	}
	return out
}

func rotate90(src image.Image) image.Image {
	b := src.Bounds()
	out := image.NewRGBA(image.Rect(0, 0, b.Dy(), b.Dx()))
	for y := b.Min.Y; y < b.Max.Y; y++ {
		for x := b.Min.X; x < b.Max.X; x++ {
			out.Set(b.Max.Y-1-y, x-b.Min.X, src.At(x, y))
		}
	}
	return out
}

func flatImage(w, h int, c color.RGBA) image.Image {
	out := image.NewRGBA(image.Rect(0, 0, w, h))
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			out.Set(x, y, c)
		}
	}
	return out
}

// colourfulImage stands in for a plate: saturated, varied hues, portrait
// framing — so only the COLOUR can be what rejects it.
func colourfulImage(w, h int) image.Image {
	palette := []color.RGBA{
		{198, 42, 30, 255},   // tomato
		{86, 140, 44, 255},   // greens
		{226, 168, 44, 255},  // egg yolk
		{120, 74, 38, 255},   // meat
		{238, 226, 198, 255}, // plate
	}
	rnd := rand.New(rand.NewSource(7))
	out := image.NewRGBA(image.Rect(0, 0, w, h))
	block := 40
	for by := 0; by < h; by += block {
		for bx := 0; bx < w; bx += block {
			c := palette[rnd.Intn(len(palette))]
			for y := by; y < by+block && y < h; y++ {
				for x := bx; x < bx+block && x < w; x++ {
					out.Set(x, y, c)
				}
			}
		}
	}
	return out
}
