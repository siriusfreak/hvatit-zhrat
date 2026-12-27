package progress

import (
	"bytes"
	_ "embed"
	"fmt"
	"image/color"
	"math"
	"strconv"
	"sync"
	"time"

	"github.com/fogleman/gg"
	"golang.org/x/image/font"
	"golang.org/x/image/font/opentype"
)

// Noto Sans (SIL OFL, fonts/OFL.txt): it has Cyrillic, and it ships inside
// the binary — the container has no fonts of its own.
var (
	//go:embed fonts/NotoSans-Regular.ttf
	notoRegularTTF []byte
	//go:embed fonts/NotoSans-Bold.ttf
	notoBoldTTF []byte

	fontsOnce             sync.Once
	fontRegular, fontBold *opentype.Font
	fontsErr              error
)

func parseFonts() error {
	fontsOnce.Do(func() {
		if fontRegular, fontsErr = opentype.Parse(notoRegularTTF); fontsErr != nil {
			return
		}
		fontBold, fontsErr = opentype.Parse(notoBoldTTF)
	})
	return fontsErr
}

// Geometry. 1080 px across survives Telegram's photo pipeline without
// resampling on a phone; everything else is laid out from it.
const (
	canvasW = 1080
	pad     = 56.0
	cardPad = 32.0
	gap     = 28.0
	plotL   = pad + cardPad + 84 // room for the y labels
	plotR   = canvasW - pad - cardPad
)

// A dark card reads the same in light and dark Telegram themes.
var (
	colBgTop   = rgb(0x0B, 0x0F, 0x14)
	colBgBot   = rgb(0x11, 0x17, 0x20)
	colCard    = rgb(0x16, 0x1D, 0x26)
	colChip    = rgb(0x1D, 0x26, 0x31)
	colText    = rgb(0xF2, 0xF5, 0xF8)
	colMuted   = rgb(0x8C, 0x97, 0xA6)
	colFaint   = rgb(0x52, 0x5D, 0x6B)
	colGreen   = rgb(0x10, 0xB9, 0x81)
	colGreenHi = rgb(0x6E, 0xE7, 0xB7)
	colAmber   = rgb(0xF5, 0x9E, 0x0B)
	colAmberHi = rgb(0xFD, 0xE6, 0x8A)
	colRed     = rgb(0xEF, 0x44, 0x44)
	colRedHi   = rgb(0xFC, 0xA5, 0xA5)
	colWeight  = rgb(0x7D, 0xD3, 0xFC)
)

func rgb(r, g, b uint8) color.NRGBA { return color.NRGBA{R: r, G: g, B: b, A: 0xFF} }

func withAlpha(c color.NRGBA, a float64) color.NRGBA {
	c.A = uint8(math.Round(math.Max(0, math.Min(1, a)) * 255))
	return c
}

// Render draws the report as a PNG.
func Render(r Report) (png []byte, err error) {
	if err := parseFonts(); err != nil {
		return nil, fmt.Errorf("progress fonts: %w", err)
	}
	// gg panics on a nil face and the like; a broken picture must not take
	// the bot down with it.
	defer func() {
		if rec := recover(); rec != nil {
			png, err = nil, fmt.Errorf("render progress chart: %v", rec)
		}
	}()

	l := layout(r)
	p := &painter{dc: gg.NewContext(canvasW, int(l.height)), faces: map[faceKey]font.Face{}}
	p.background(r, l.height)
	p.header(r)
	p.chips(r, l.chipsY)
	p.calories(r, l.calY, l.calH)
	p.weight(r, l.weightY, l.weightH)
	p.footer(r, l.footerY)

	var buf bytes.Buffer
	if err := p.dc.EncodePNG(&buf); err != nil {
		return nil, fmt.Errorf("encode progress chart: %w", err)
	}
	return buf.Bytes(), nil
}

// What gets printed follows from the room a bar gets, not from the
// period's name: two weeks of a nine-day-old diary draw like a week.

func slotWidth(n int) float64 {
	if n == 0 {
		return plotR - plotL
	}
	return (plotR - plotL) / float64(n)
}

// dayLabels: weekday and date under every bar.
func dayLabels(r Report) bool { return !r.Period.Weekly() && slotWidth(len(r.Bars)) >= 50 }

// valueLabels: the kcal figure above every bar.
func valueLabels(r Report) bool { return !r.Period.Weekly() && slotWidth(len(r.Bars)) >= 90 }

// pointMarkers: a dot per counted bar on the weight curve.
func pointMarkers(r Report) bool { return slotWidth(len(r.Bars)) >= 50 }

type frame struct {
	chipsY, calY, calH, weightY, weightH, footerY, height float64
}

func layout(r Report) frame {
	var f frame
	f.chipsY = 204
	f.calY = f.chipsY + 128 + gap
	xLabels := 64.0
	if dayLabels(r) {
		xLabels = 100 // weekday and date on two lines
	}
	f.calH = 100 + 380 + xLabels
	f.weightY = f.calY + f.calH + gap
	f.weightH = 100 + 220 + 40
	f.footerY = f.weightY + f.weightH + 48
	f.height = f.footerY + 84
	return f
}

// --- painter: gg plus the text helpers it lacks ---

type faceKey struct {
	bold bool
	size float64
}

type painter struct {
	dc    *gg.Context
	faces map[faceKey]font.Face // per render: an opentype face is not safe to share
}

func (p *painter) use(bold bool, size float64) {
	k := faceKey{bold, size}
	f, ok := p.faces[k]
	if !ok {
		src := fontRegular
		if bold {
			src = fontBold
		}
		var err error
		f, err = opentype.NewFace(src, &opentype.FaceOptions{Size: size, DPI: 72, Hinting: font.HintingNone})
		if err != nil {
			panic(fmt.Sprintf("font face %v: %v", k, err))
		}
		p.faces[k] = f
	}
	p.dc.SetFontFace(f)
}

func (p *painter) measure(s string, bold bool, size float64) float64 {
	p.use(bold, size)
	w, _ := p.dc.MeasureString(s)
	return w
}

// text draws s with its baseline at y; align 0 = left, .5 = centre, 1 = right.
func (p *painter) text(s string, x, y float64, bold bool, size float64, c color.Color, align float64) {
	w := p.measure(s, bold, size)
	p.dc.SetColor(c)
	p.dc.DrawString(s, x-align*w, y)
}

// fit is the largest size ≤ size at which s fits into maxW.
func (p *painter) fit(s string, bold bool, size, maxW float64) float64 {
	for size > 20 && p.measure(s, bold, size) > maxW {
		size -= 2
	}
	return size
}

func (p *painter) card(x, y, w, h float64) {
	p.dc.DrawRoundedRectangle(x, y, w, h, 32)
	p.dc.SetColor(colCard)
	p.dc.Fill()
}

func (p *painter) hline(x1, x2, y float64, c color.Color, width float64, dash ...float64) {
	p.dc.SetColor(c)
	p.dc.SetLineWidth(width)
	p.dc.SetLineCap(gg.LineCapButt)
	p.dc.SetDash(dash...)
	p.dc.DrawLine(x1, y, x2, y)
	p.dc.Stroke()
	p.dc.SetDash()
}

// --- sections ---

func (p *painter) background(r Report, h float64) {
	g := gg.NewLinearGradient(0, 0, 0, h)
	g.AddColorStop(0, colBgTop)
	g.AddColorStop(1, colBgBot)
	p.dc.SetFillStyle(g)
	p.dc.DrawRectangle(0, 0, canvasW, h)
	p.dc.Fill()

	// A faint glow behind the verdict, tinted by it.
	if r.HasEstimate() {
		glow := gg.NewRadialGradient(canvasW-210, 110, 0, canvasW-210, 110, 380)
		glow.AddColorStop(0, withAlpha(verdictColor(r), 0.13))
		glow.AddColorStop(1, withAlpha(verdictColor(r), 0))
		p.dc.SetFillStyle(glow)
		p.dc.DrawRectangle(0, 0, canvasW, 420)
		p.dc.Fill()
	}
}

func verdictColor(r Report) color.NRGBA {
	switch kg := math.Round(r.KgChange*10) / 10; {
	case kg < 0:
		return colGreenHi
	case kg > 0:
		return colRedHi
	}
	return colText
}

func (p *painter) header(r Report) {
	p.text(r.Period.Title(), pad, 112, true, 60, colText, 0)
	if r.Days > 0 {
		p.text(dateRange(r.From, r.To), pad, 160, false, 30, colMuted, 0)
	}
	if !r.HasEstimate() {
		return
	}
	big := signedKg(r.KgChange, minusImage) + " кг"
	p.text(big, canvasW-pad, 118, true, p.fit(big, true, 76, 460), verdictColor(r), 1)
	sub := "сброшено по расчёту"
	switch kg := math.Round(r.KgChange*10) / 10; {
	case kg > 0:
		sub = "набрано по расчёту"
	case kg == 0:
		sub = "вес на месте по расчёту"
	}
	p.text(sub, canvasW-pad, 160, false, 26, colMuted, 1)
}

func (p *painter) chips(r Report, y float64) {
	type chip struct {
		value, label string
		c            color.Color
	}
	dash := "—"
	avg, bal := dash, dash
	balLabel := "баланс, ккал"
	balColor := color.Color(colMuted)
	if r.Counted > 0 {
		avg = groupInt(int(math.Round(r.AvgKcal)), minusImage)
	}
	if r.HasEstimate() {
		bal = signedInt(int(math.Round(r.Balance)), minusImage)
		balLabel, balColor = "дефицит, ккал", colGreenHi
		if r.Balance > 0 {
			balLabel, balColor = "профицит, ккал", colRedHi
		}
	}
	burn := dash
	if r.Burn > 0 {
		burn = "+" + groupInt(int(math.Round(r.Burn)), minusImage)
	}
	chips := []chip{
		{avg, "ккал в день", colText},
		{bal, balLabel, balColor},
		{burn, "движение, ккал", colText},
		{fmt.Sprintf("%d из %d", r.Counted, r.Days), "дней в расчёте", colText},
	}
	const n, between = 4, 16.0
	w := (canvasW - 2*pad - (n-1)*between) / n
	for i, c := range chips {
		x := pad + float64(i)*(w+between)
		p.dc.DrawRoundedRectangle(x, y, w, 128, 26)
		p.dc.SetColor(colCard)
		p.dc.Fill()
		p.text(c.value, x+24, y+64, true, p.fit(c.value, true, 42, w-48), c.c, 0)
		p.text(c.label, x+24, y+102, false, p.fit(c.label, false, 22, w-48), colMuted, 0)
	}
}

// barColors picks the hue a day earns: under the norm, over it but still
// below maintenance (weight still going down, only slower), or above
// maintenance — the only days that put weight on.
func barColors(r Report, b Bar) (base, hi color.NRGBA) {
	switch {
	case b.Kcal <= r.Norm || r.Norm <= 0:
		return colGreen, colGreenHi
	case r.Maintenance <= 0 || b.Kcal <= r.Maintenance+b.Burn:
		return colAmber, colAmberHi
	default:
		return colRed, colRedHi
	}
}

// kcalScale picks the axis top and step: at most seven steps, from a
// ladder of round numbers.
func kcalScale(maxV float64) (top, step float64) {
	maxV = math.Max(maxV*1.06, 1000)
	for _, s := range []float64{250, 500, 1000, 2000, 2500, 5000} {
		if math.Ceil(maxV/s) <= 7 {
			return math.Ceil(maxV/s) * s, s
		}
	}
	return math.Ceil(maxV/10000) * 10000, 10000
}

func (p *painter) calories(r Report, y, h float64) {
	p.card(pad, y, canvasW-2*pad, h)
	title := "Калории по дням"
	if r.Period.Weekly() {
		title = "Калории в день, по неделям"
	}
	p.text(title, pad+cardPad, y+62, true, 30, colText, 0)

	plotT, plotB := y+100, y+100+380
	maxV := math.Max(r.Norm, r.Maintenance)
	for _, b := range r.Bars {
		maxV = math.Max(maxV, b.Kcal)
	}
	top, step := kcalScale(maxV)
	yOf := func(v float64) float64 { return plotB - v/top*(plotB-plotT) }

	// The two reference lines first, so their labels can claim the gutter.
	normY, maintY := yOf(r.Norm), yOf(r.Maintenance)
	clash := func(ty float64) bool {
		return (r.Norm > 0 && math.Abs(ty-normY) < 28) || (r.Maintenance > 0 && math.Abs(ty-maintY) < 28)
	}
	for v := 0.0; v <= top+1e-6; v += step {
		ty := yOf(v)
		c := withAlpha(colText, 0.06)
		if v == 0 {
			c = withAlpha(colText, 0.16)
		}
		p.hline(plotL, plotR, ty, c, 1.5)
		if !clash(ty) {
			p.text(groupInt(int(v), minusImage), plotL-16, ty+8, false, 22, colFaint, 1)
		}
	}

	var labels []valueLabel
	if n := len(r.Bars); n > 0 {
		slot := slotWidth(n)
		fill := 0.62
		switch {
		case slot >= 90:
			fill = 0.56
		case slot < 20:
			fill = 0.68
		}
		bw := math.Min(slot*fill, 76)
		var months []axisLabel
		for i, b := range r.Bars {
			cx := plotL + slot*(float64(i)+0.5)
			if l, ok := p.bar(r, b, cx, bw, yOf, plotB); ok && valueLabels(r) {
				labels = append(labels, l)
			}
			if r.Period.Weekly() {
				if l, ok := monthLabel(r, i, cx); ok {
					months = append(months, l)
				}
				continue
			}
			p.xLabel(r, i, b, cx, plotB)
		}
		// Of two month names crowding each other, the later one stays: the
		// earlier is the tail of a month cut off at the left edge.
		for i, l := range months {
			if i+1 < len(months) && months[i+1].x-l.x < 52 {
				continue
			}
			p.text(l.s, l.x, plotB+42, false, 22, colMuted, 0.5)
		}
	}

	// Reference lines over the bars: they are what the bars are read against.
	if r.Maintenance > 0 {
		p.hline(plotL, plotR, maintY, withAlpha(colRedHi, 0.85), 2.5, 12, 9)
		p.text(groupInt(int(math.Round(r.Maintenance)), minusImage), plotL-16, maintY+8, true, 22, colRedHi, 1)
	}
	if r.Norm > 0 {
		p.hline(plotL, plotR, normY, withAlpha(colText, 0.7), 2.5)
		p.text(groupInt(int(math.Round(r.Norm)), minusImage), plotL-16, normY+8, true, 22, colText, 1)
	}
	// Values last, each on a patch of card colour so a line under it
	// stops short instead of striking the digits through.
	for _, l := range labels {
		w := p.measure(l.s, true, 22) + 14
		p.dc.DrawRoundedRectangle(l.x-w/2, l.y-23, w, 31, 8)
		p.dc.SetColor(colCard)
		p.dc.Fill()
		p.text(l.s, l.x, l.y, true, 22, l.c, 0.5)
	}

	// Line legend in the title row.
	x := plotR
	if r.Maintenance > 0 {
		x = p.lineKey(x, y+56, "поддержание", withAlpha(colRedHi, 0.85), true)
		x -= 28
	}
	if r.Norm > 0 {
		p.lineKey(x, y+56, "норма", withAlpha(colText, 0.7), false)
	}
}

// lineKey draws «—— label» right-aligned at x and returns where it began.
func (p *painter) lineKey(x, y float64, label string, c color.Color, dashed bool) float64 {
	w := p.measure(label, false, 22)
	p.text(label, x, y, false, 22, colMuted, 1)
	x -= w + 12
	if dashed {
		p.hline(x-36, x, y-7, c, 2.5, 8, 6)
	} else {
		p.hline(x-36, x, y-7, c, 2.5)
	}
	return x - 36
}

// valueLabel is a number printed above its bar.
type valueLabel struct {
	s    string
	x, y float64 // centre, baseline
	c    color.Color
}

// bar draws one column and returns the label that belongs above it.
func (p *painter) bar(r Report, b Bar, cx, bw float64, yOf func(float64) float64, plotB float64) (valueLabel, bool) {
	if b.State == Empty || b.Kcal <= 0 {
		p.dc.DrawCircle(cx, plotB-1, 4)
		p.dc.SetColor(colFaint)
		p.dc.Fill()
		return valueLabel{"—", cx, plotB - 18, colFaint}, true
	}
	top := math.Min(yOf(b.Kcal), plotB-8)
	x, hgt := cx-bw/2, plotB-top
	radius := math.Min(math.Min(bw/2, 14), hgt/2)
	p.dc.DrawRoundedRectangle(x, top, bw, hgt, radius)

	labelColor := color.Color(colText)
	switch b.State {
	case Partial:
		p.dc.SetColor(withAlpha(colFaint, 0.25))
		p.dc.FillPreserve()
		p.dc.SetColor(colFaint)
		p.dc.SetLineWidth(2.5)
		p.dc.Stroke()
		labelColor = colMuted
	default:
		base, hi := barColors(r, b)
		g := gg.NewLinearGradient(0, top, 0, plotB)
		g.AddColorStop(0, hi)
		g.AddColorStop(1, withAlpha(base, 0.85))
		p.dc.SetFillStyle(g)
		p.dc.Fill()
	}
	return valueLabel{groupInt(int(math.Round(b.Kcal)), minusImage), cx, top - 14, labelColor}, true
}

// axisLabel is a caption under the x axis.
type axisLabel struct {
	s string
	x float64
}

// monthLabel names the month where a weekly bar starts a new one; January
// shows the year instead, so a year view says which year it crosses into.
func monthLabel(r Report, i int, cx float64) (axisLabel, bool) {
	b := r.Bars[i]
	if i > 0 && b.From.Month() == r.Bars[i-1].From.Month() {
		return axisLabel{}, false
	}
	if b.From.Month() == time.January {
		return axisLabel{strconv.Itoa(b.From.Year()), cx}, true
	}
	return axisLabel{monthsShort[b.From.Month()-1], cx}, true
}

// xLabel captions a daily bar: weekday and date under each when there is
// room, else a date every seventh day counting back from the last one.
func (p *painter) xLabel(r Report, i int, b Bar, cx, plotB float64) {
	n := len(r.Bars)
	switch {
	case dayLabels(r):
		p.text(weekdaysShort[b.From.Weekday()], cx, plotB+40, false, 24, colMuted, 0.5)
		p.text(fmt.Sprint(b.From.Day()), cx, plotB+76, true, 26, colText, 0.5)
	default:
		if (n-1-i)%7 != 0 {
			return
		}
		// The last label sits on the right edge; keep it inside the card.
		label := shortDate(b.From)
		cx = math.Min(cx, plotR+12-p.measure(label, false, 22)/2)
		p.text(label, cx, plotB+42, false, 22, colMuted, 0.5)
	}
}

// kgStep picks a round step for the weight axis: at most five of them
// across the span.
func kgStep(span float64) float64 {
	for _, s := range []float64{0.1, 0.2, 0.25, 0.5, 1, 2, 2.5, 5, 10, 20, 25, 50} {
		if span/s <= 5 {
			return s
		}
	}
	return 100
}

// endLabelRoom is the space the end label needs beside its point, px.
const endLabelRoom = 72.0

func (p *painter) weight(r Report, y, h float64) {
	p.card(pad, y, canvasW-2*pad, h)
	p.text("Вес по расчёту", pad+cardPad, y+62, true, 30, colText, 0)

	plotT, plotB := y+100, y+100+220
	if !r.HasEstimate() {
		msg := "Пока нет ни одного законченного дня с записями"
		if r.Maintenance <= 0 {
			msg = "Чтобы оценить вес, заполни профиль: рост, вес, возраст"
		}
		p.text(msg, canvasW/2, (plotT+plotB)/2+10, false, 26, colMuted, 0.5)
		return
	}

	// The axis hugs the curve — round ticks fall inside it rather than
	// stretching it to the next round number.
	lo, hi := 0.0, 0.0
	for _, b := range r.Bars {
		lo = math.Min(lo, b.CumKg)
		hi = math.Max(hi, b.CumKg)
	}
	margin := math.Max(hi-lo, 0.3) * 0.08
	lo, hi = lo-margin, hi+margin
	// Room for the end label on the side the curve went: the end point has
	// to sit at least endLabelRoom px from that edge.
	k := endLabelRoom / (plotB - plotT)
	end := r.Bars[len(r.Bars)-1].CumKg
	if r.KgChange <= 0 {
		lo = math.Min(lo, (end-k*hi)/(1-k))
	} else {
		hi = math.Max(hi, (end-k*lo)/(1-k))
	}
	step := kgStep(hi - lo)
	yOf := func(v float64) float64 { return plotT + (hi-v)/(hi-lo)*(plotB-plotT) }

	for v := math.Ceil(lo/step-1e-9) * step; v <= hi+1e-9; v += step {
		ty := yOf(v)
		c := withAlpha(colText, 0.06)
		if math.Abs(v) < 1e-9 {
			c = withAlpha(colText, 0.22)
		}
		p.hline(plotL, plotR, ty, c, 1.5)
		p.text(tickKg(v), plotL-16, ty+8, false, 22, colFaint, 1)
	}

	// The curve starts from zero at the left edge and passes each bar's
	// centre with the running total through that bar.
	n := len(r.Bars)
	slot := (plotR - plotL) / float64(n)
	xs := []float64{plotL}
	mid := []float64{yOf(0)}
	for i, b := range r.Bars {
		xs = append(xs, plotL+slot*(float64(i)+0.5))
		mid = append(mid, yOf(b.CumKg))
	}
	zeroY := yOf(0)

	// Area between the curve and zero, densest at the curve.
	curve := smooth(xs, mid)
	far := zeroY
	for _, v := range mid {
		if math.Abs(v-zeroY) > math.Abs(far-zeroY) {
			far = v
		}
	}
	if far != zeroY {
		p.dc.MoveTo(xs[0], mid[0])
		curve.forward(p.dc)
		p.dc.LineTo(xs[len(xs)-1], zeroY)
		p.dc.LineTo(xs[0], zeroY)
		p.dc.ClosePath()
		g := gg.NewLinearGradient(0, zeroY, 0, far)
		g.AddColorStop(0, withAlpha(colWeight, 0.02))
		g.AddColorStop(1, withAlpha(colWeight, 0.30))
		p.dc.SetFillStyle(g)
		p.dc.Fill()
	}

	// Solid where days were counted; dotted across stretches that counted
	// nothing — a flat line there is an assumption, not a measurement.
	p.dc.SetColor(colWeight)
	p.dc.SetLineWidth(5)
	p.dc.SetLineCap(gg.LineCapRound)
	p.dc.SetLineJoin(gg.LineJoinRound)
	for i := range curve.c1 {
		p.dc.MoveTo(xs[i], mid[i])
		curve.segment(p.dc, i)
		if r.Bars[i].Counted == 0 {
			p.dc.SetDash(1, 12)
		}
		p.dc.Stroke()
		p.dc.SetDash()
	}

	if pointMarkers(r) {
		for i, b := range r.Bars {
			if b.State != Counted || i == n-1 {
				continue
			}
			p.dot(xs[i+1], mid[i+1], 6, colCard, colWeight)
		}
	}

	// The end point carries the verdict.
	ex, ey := xs[len(xs)-1], mid[len(mid)-1]
	p.dot(ex, ey, 9, colWeight, colCard)
	label := signedKg(r.KgChange, minusImage) + " кг"
	lw := p.measure(label, true, 26) + 28
	lx := math.Max(plotL, ex-lw+14)
	ly := ey + 22 // below the point: the side the curve went has the room
	if r.KgChange > 0 {
		ly = ey - 22 - 42
	}
	ly = math.Max(plotT-6, math.Min(ly, plotB-36))
	p.dc.DrawRoundedRectangle(lx, ly, lw, 42, 21)
	p.dc.SetColor(colChip)
	p.dc.Fill()
	p.text(label, lx+lw/2, ly+30, true, 26, colWeight, 0.5)
}

// dot is a filled circle with a ring around it.
func (p *painter) dot(x, y, radius float64, fill, ring color.Color) {
	p.dc.DrawCircle(x, y, radius+3)
	p.dc.SetColor(ring)
	p.dc.Fill()
	p.dc.DrawCircle(x, y, radius)
	p.dc.SetColor(fill)
	p.dc.Fill()
}

func (p *painter) footer(r Report, y float64) {
	type key struct {
		label   string
		base    color.NRGBA
		outline bool
	}
	keys := []key{{"до нормы", colGreen, false}, {"выше нормы", colAmber, false}}
	if r.Maintenance > 0 {
		keys = append(keys, key{"выше поддержания", colRed, false})
	}
	keys = append(keys, key{"записано не всё", colFaint, true})
	x := pad
	for _, k := range keys {
		p.dc.DrawRoundedRectangle(x, y-17, 20, 20, 6)
		if k.outline {
			p.dc.SetColor(withAlpha(k.base, 0.25))
			p.dc.FillPreserve()
			p.dc.SetColor(k.base)
			p.dc.SetLineWidth(2)
			p.dc.Stroke()
		} else {
			p.dc.SetColor(k.base)
			p.dc.Fill()
		}
		p.text(k.label, x+30, y, false, 22, colMuted, 0)
		x += 30 + p.measure(k.label, false, 22) + 34
	}

	if r.Maintenance > 0 {
		note := fmt.Sprintf("Поддержание %s ккал: Миффлин–Сан Жеор %s · 1 кг жира = 7 700 ккал",
			groupInt(int(math.Round(r.Maintenance)), minusImage), multiplier(r.Activity))
		p.text(note, pad, y+40, false, 22, colFaint, 0)
	}
}

// --- monotone curve ---

// path is a run of cubic segments through points; monotone between
// neighbours, so a cumulative total never appears to swing back.
type path struct {
	x, y   []float64
	c1, c2 [][2]float64 // control points of segment i
}

// smooth fits a Fritsch–Carlson monotone cubic through the points.
func smooth(x, y []float64) path {
	n := len(x)
	p := path{x: x, y: y}
	if n < 2 {
		return p
	}
	d := make([]float64, n-1)
	for i := range d {
		d[i] = (y[i+1] - y[i]) / (x[i+1] - x[i])
	}
	m := make([]float64, n)
	m[0], m[n-1] = d[0], d[n-2]
	for i := 1; i < n-1; i++ {
		if d[i-1]*d[i] > 0 {
			m[i] = (d[i-1] + d[i]) / 2
		}
	}
	for i := range d {
		if d[i] == 0 {
			m[i], m[i+1] = 0, 0
			continue
		}
		a, b := m[i]/d[i], m[i+1]/d[i]
		if s := a*a + b*b; s > 9 {
			t := 3 / math.Sqrt(s)
			m[i], m[i+1] = t*a*d[i], t*b*d[i]
		}
	}
	for i := range d {
		h := (x[i+1] - x[i]) / 3
		p.c1 = append(p.c1, [2]float64{x[i] + h, y[i] + m[i]*h})
		p.c2 = append(p.c2, [2]float64{x[i+1] - h, y[i+1] - m[i+1]*h})
	}
	return p
}

// forward continues the current path from the first point to the last.
func (p path) forward(dc *gg.Context) {
	for i := range p.c1 {
		dc.CubicTo(p.c1[i][0], p.c1[i][1], p.c2[i][0], p.c2[i][1], p.x[i+1], p.y[i+1])
	}
}

// segment continues the current path along segment i only.
func (p path) segment(dc *gg.Context, i int) {
	dc.CubicTo(p.c1[i][0], p.c1[i][1], p.c2[i][0], p.c2[i][1], p.x[i+1], p.y[i+1])
}
