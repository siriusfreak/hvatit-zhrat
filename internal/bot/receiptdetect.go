package bot

import (
	"bytes"
	"fmt"
	"image"
	_ "image/jpeg" // Telegram always re-encodes photos to JPEG
	_ "image/png"  // screenshots sent as files
)

// A receipt must land in the diary of purchases by itself — the user should
// not have to say "это чек" or press anything. Detection is two-stage:
//
//  1. this file: a free, local look at the pixels. Paper receipts and
//     e-receipt screenshots are tall, bright and essentially colourless with
//     a bit of dark ink; a plate of food is none of those. It is a GATE, not
//     a verdict — it only decides whether stage 2 is worth an API call.
//  2. the vision model is asked a yes/no question (Nutritionist.IsReceiptPhoto),
//     and only on "yes" does the bot close the photo window by itself and
//     process the receipt.
//
// Both stages are allowed to be wrong in the cheap direction: a missed
// receipt still gets recognised the moment the user taps «Готово» (the
// normal pipeline classifies it too), and a false alarm costs one small
// vision call and changes nothing.

type imageStats struct {
	Width, Height int
	Aspect        float64 // height / width
	MeanLuma      float64 // 0..1
	GreyFrac      float64 // share of colourless pixels after white balancing
	DarkFrac      float64 // share of "ink" pixels
}

func (s imageStats) String() string {
	return fmt.Sprintf("%dx%d aspect=%.2f luma=%.2f grey=%.2f dark=%.2f",
		s.Width, s.Height, s.Aspect, s.MeanLuma, s.GreyFrac, s.DarkFrac)
}

// Gate thresholds. Deliberately strict: the cost of a false positive is a
// prematurely closed photo window (bad — it is the meal UX), the cost of a
// false negative is one extra button press (harmless).
const (
	minAspect   = 1.10 // receipts are taller than they are wide
	minMeanLuma = 0.50 // paper is bright
	minGreyFrac = 0.85 // …and colourless
	minDarkFrac = 0.01 // there has to be SOME print on it
	maxDarkFrac = 0.50 // but a mostly dark frame is a photo, not paper
	minSide     = 160  // thumbnails tell us nothing
	sampleGrid  = 160  // at most 160×160 sampled pixels
)

// looksLikeReceiptImage is the local gate. It never errors: anything it
// cannot decode is simply "no".
func looksLikeReceiptImage(data []byte) (bool, imageStats) {
	st, err := analyzeImage(data)
	if err != nil {
		return false, st
	}
	if st.Width < minSide || st.Height < minSide {
		return false, st
	}
	ok := st.Aspect >= minAspect &&
		st.MeanLuma >= minMeanLuma &&
		st.GreyFrac >= minGreyFrac &&
		st.DarkFrac >= minDarkFrac && st.DarkFrac <= maxDarkFrac
	return ok, st
}

// analyzeImage samples the picture on a grid and measures brightness and
// colourfulness.
//
// Colourfulness is measured AFTER a grey-world white balance: a receipt shot
// under a kitchen bulb is strongly yellow, and without balancing that warm
// cast reads as "colour" and the receipt is missed. Balancing removes a
// global cast but leaves a real scene colourful — a salad stays green
// relative to the frame's own average.
func analyzeImage(data []byte) (imageStats, error) {
	img, _, err := image.Decode(bytes.NewReader(data))
	if err != nil {
		return imageStats{}, err
	}
	b := img.Bounds()
	w, h := b.Dx(), b.Dy()
	st := imageStats{Width: w, Height: h}
	if w <= 0 || h <= 0 {
		return st, fmt.Errorf("empty image")
	}
	st.Aspect = float64(h) / float64(w)

	stepX := max(1, w/sampleGrid)
	stepY := max(1, h/sampleGrid)

	type px struct{ r, g, bl float64 }
	samples := make([]px, 0, sampleGrid*sampleGrid)
	var sumR, sumG, sumB float64
	for y := b.Min.Y; y < b.Max.Y; y += stepY {
		for x := b.Min.X; x < b.Max.X; x += stepX {
			r16, g16, b16, _ := img.At(x, y).RGBA() // alpha-premultiplied, 0..65535
			p := px{float64(r16) / 65535, float64(g16) / 65535, float64(b16) / 65535}
			samples = append(samples, p)
			sumR += p.r
			sumG += p.g
			sumB += p.bl
		}
	}
	n := float64(len(samples))
	if n == 0 {
		return st, fmt.Errorf("no samples")
	}

	// Grey-world scale factors, clamped so a near-black channel can't blow up.
	meanR, meanG, meanB := sumR/n, sumG/n, sumB/n
	grey := (meanR + meanG + meanB) / 3
	scale := func(m float64) float64 {
		if m < 0.02 {
			return 1
		}
		return clamp(grey/m, 0.5, 2.0)
	}
	sR, sG, sB := scale(meanR), scale(meanG), scale(meanB)

	var greyCount, darkCount, lumaSum float64
	for _, p := range samples {
		luma := 0.299*p.r + 0.587*p.g + 0.114*p.bl
		lumaSum += luma
		if luma < 0.45 {
			darkCount++
		}
		r, g, bl := clamp(p.r*sR, 0, 1), clamp(p.g*sG, 0, 1), clamp(p.bl*sB, 0, 1)
		if maxOf(r, g, bl)-minOf(r, g, bl) <= 0.14 {
			greyCount++
		}
	}
	st.MeanLuma = lumaSum / n
	st.GreyFrac = greyCount / n
	st.DarkFrac = darkCount / n
	return st, nil
}

func clamp(v, lo, hi float64) float64 {
	if v < lo {
		return lo
	}
	if v > hi {
		return hi
	}
	return v
}

func maxOf(a, b, c float64) float64 {
	m := a
	if b > m {
		m = b
	}
	if c > m {
		m = c
	}
	return m
}

func minOf(a, b, c float64) float64 {
	m := a
	if b < m {
		m = b
	}
	if c < m {
		m = c
	}
	return m
}
