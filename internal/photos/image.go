package photos

import (
	"bytes"
	"encoding/binary"
	"image"
	"image/color"
	"image/jpeg"
	"math"

	// Decoders for image.DecodeConfig / image.Decode.
	_ "image/png"

	"golang.org/x/image/draw"
	_ "golang.org/x/image/webp"
)

// dimensions reads the pixel size without decoding the image and refuses
// what is broken or too large to decode safely.
func dimensions(data []byte) (int, int, error) {
	cfg, _, err := image.DecodeConfig(bytes.NewReader(data))
	if err != nil {
		return 0, 0, errorf(KindInvalid, err, msgBroken)
	}
	if cfg.Width <= 0 || cfg.Height <= 0 {
		return 0, 0, errorf(KindInvalid, nil, msgBroken)
	}
	if int64(cfg.Width)*int64(cfg.Height) > MaxPixels {
		return 0, 0, errorf(KindTooLarge, nil, msgTooManyPx)
	}
	return cfg.Width, cfg.Height, nil
}

// decodeCost estimates the bytes a render of a w×h image of this type to fit edge holds at its peak: the
// decoded image (a progressive JPEG keeps its coefficients too, 4 bytes a pixel per component; a 16-bit PNG
// is 8 bytes a pixel), the halvings of the scaler, the scaled and the turned copies, and the scaler's
// own buffer.
func decodeCost(data []byte, mime string, w, h, edge int) int64 {
	px := int64(w) * int64(h)
	perPx := int64(4)
	switch mime {
	case "image/jpeg":
		comps, progressive := jpegLayout(data)
		perPx = int64(max(comps, 3))
		if progressive {
			perPx += 4 * int64(max(comps, 3))
		}
		if comps == 4 {
			perPx += 4 // CMYK is converted to RGBA after decoding
		}
	case "image/png":
		if len(data) > 24 && data[24] == 16 { // IHDR bit depth
			perPx = 8
		}
	case "image/webp":
		perPx = 8 // a lossless WebP decodes through a 32-bit buffer into NRGBA
	}
	tw, th := fit(w, h, edge)
	out := int64(tw) * int64(th) * 4
	return px*perPx + px + 2*out + scalerBuffer + out/2
}

// jpegLayout reads the frame header of a JPEG: its number of components and whether it is progressive.
// Unreadable headers count as the most expensive kind.
func jpegLayout(data []byte) (comps int, progressive bool) {
	if len(data) < 4 || data[0] != 0xFF || data[1] != 0xD8 {
		return 4, true
	}
	for i := 2; i+4 <= len(data); {
		if data[i] != 0xFF {
			return 4, true
		}
		marker := data[i+1]
		if marker == 0xFF {
			i++
			continue
		}
		if marker == 0xD8 || marker == 0x01 || (marker >= 0xD0 && marker <= 0xD7) {
			i += 2
			continue
		}
		size := int(binary.BigEndian.Uint16(data[i+2:]))
		if size < 2 || i+2+size > len(data) {
			return 4, true
		}
		// SOF0..SOF15 except DHT (C4), JPG (C8) and DAC (CC); progressive ones are C2, C6, CA and CE.
		if marker >= 0xC0 && marker <= 0xCF && marker != 0xC4 && marker != 0xC8 && marker != 0xCC {
			if size < 8 {
				return 4, true
			}
			return int(data[i+9]), marker == 0xC2 || marker == 0xC6 || marker == 0xCA || marker == 0xCE
		}
		if marker == 0xDA || marker == 0xD9 {
			return 4, true
		}
		i += 2 + size
	}
	return 4, true
}

// encodeStep is one size and quality to encode a JPEG at.
type encodeStep struct {
	edge, quality int
}

// render decodes data, turns it upright (EXIF orientation of a JPEG), scales
// it to fit edge on its long side (never up) and encodes a JPEG. Transparent
// pixels (PNG, WebP) end up on white, as a viewer would show them.
func render(data []byte, orient, edge int) ([]byte, int, int, error) {
	return renderFitting(data, orient, []encodeStep{{edge, JPEGQuality}}, 0)
}

// renderCrop is render of a part of the photo: crop is in shares of the upright picture (x, y, w, h in 0..1),
// the part is cut out after turning it upright and then scaled to fit edge.
func renderCrop(data []byte, orient int, crop [4]float64, edge int) ([]byte, int, int, error) {
	src, _, err := image.Decode(bytes.NewReader(data))
	if err != nil {
		return nil, 0, 0, errorf(KindInvalid, err, msgBroken)
	}
	full := image.NewRGBA(image.Rect(0, 0, src.Bounds().Dx(), src.Bounds().Dy()))
	if !opaque(src) {
		draw.Draw(full, full.Bounds(), image.NewUniform(color.White), image.Point{}, draw.Src)
		draw.Draw(full, full.Bounds(), src, src.Bounds().Min, draw.Over)
	} else {
		draw.Draw(full, full.Bounds(), src, src.Bounds().Min, draw.Src)
	}
	up := orientRGBA(full, orient)
	w, h := up.Bounds().Dx(), up.Bounds().Dy()
	x0 := int(math.Floor(crop[0] * float64(w)))
	y0 := int(math.Floor(crop[1] * float64(h)))
	x1 := int(math.Ceil((crop[0] + crop[2]) * float64(w)))
	y1 := int(math.Ceil((crop[1] + crop[3]) * float64(h)))
	x0, y0 = min(max(x0, 0), w-1), min(max(y0, 0), h-1)
	x1, y1 = min(max(x1, x0+1), w), min(max(y1, y0+1), h)
	part := up.SubImage(image.Rect(x0, y0, x1, y1)).(*image.RGBA)
	return encodeUpright(part, 1, edge, JPEGQuality)
}

// renderFitting is render over a ladder of sizes and qualities, decoding
// once: the first JPEG of at most maxBytes wins (maxBytes 0: the first step).
// None fitting is KindTooLarge.
func renderFitting(data []byte, orient int, steps []encodeStep, maxBytes int) ([]byte, int, int, error) {
	src, _, err := image.Decode(bytes.NewReader(data))
	if err != nil {
		return nil, 0, 0, errorf(KindInvalid, err, msgBroken)
	}
	for _, st := range steps {
		out, w, h, err := encodeUpright(src, orient, st.edge, st.quality)
		if err != nil {
			return nil, 0, 0, err
		}
		if maxBytes <= 0 || len(out) <= maxBytes {
			return out, w, h, nil
		}
	}
	return nil, 0, 0, errorf(KindTooLarge, nil, msgTooBig)
}

// encodeUpright scales src to fit edge, applies the EXIF orientation and
// encodes a JPEG of the given quality.
func encodeUpright(src image.Image, orient, edge, quality int) ([]byte, int, int, error) {
	sw, sh := src.Bounds().Dx(), src.Bounds().Dy()
	// Upright size first: orientations 5-8 swap the axes.
	uw, uh := sw, sh
	if orient > 4 {
		uw, uh = sh, sw
	}
	tw, th := fit(uw, uh, edge)
	// Scale in the stored orientation, then rotate the small result.
	scaledW, scaledH := tw, th
	if orient > 4 {
		scaledW, scaledH = th, tw
	}
	dst := image.NewRGBA(image.Rect(0, 0, scaledW, scaledH))
	op := draw.Src
	if !opaque(src) {
		draw.Draw(dst, dst.Bounds(), image.NewUniform(color.White), image.Point{}, draw.Src)
		op = draw.Over
	}
	if scaledW == sw && scaledH == sh {
		draw.Draw(dst, dst.Bounds(), src, src.Bounds().Min, op)
	} else {
		scale(dst, src, op)
	}
	out := orientRGBA(dst, orient)
	var buf bytes.Buffer
	if err := jpeg.Encode(&buf, out, &jpeg.Options{Quality: quality}); err != nil {
		return nil, 0, 0, errorf(KindInvalid, err, msgBroken)
	}
	return buf.Bytes(), out.Bounds().Dx(), out.Bounds().Dy(), nil
}

// scalerBuffer bounds the temporary buffer of the Catmull-Rom scaler: x/image/draw keeps a row of 32 bytes
// per destination column for every row of the source (2576 × 5000 × 32 = 412 MB for a 25 MP photo).
const scalerBuffer = 16 << 20

// scale draws src into all of dst, smaller. Big reductions halve first (bilinear at exactly one half is the
// average of 2×2 pixels, with no buffer of its own), so the last step is at most 2×; that step is
// Catmull-Rom when its buffer fits scalerBuffer, bilinear otherwise.
func scale(dst *image.RGBA, src image.Image, op draw.Op) {
	tw, th := dst.Bounds().Dx(), dst.Bounds().Dy()
	cur := src
	for cur.Bounds().Dx() >= 2*tw && cur.Bounds().Dy() >= 2*th && cur.Bounds().Dx() >= 2 && cur.Bounds().Dy() >= 2 {
		half := image.NewRGBA(image.Rect(0, 0, cur.Bounds().Dx()/2, cur.Bounds().Dy()/2))
		draw.ApproxBiLinear.Scale(half, half.Bounds(), cur, cur.Bounds(), draw.Src, nil)
		cur = half
	}
	if int64(tw)*int64(cur.Bounds().Dy())*32 <= scalerBuffer {
		draw.CatmullRom.Scale(dst, dst.Bounds(), cur, cur.Bounds(), op, nil)
		return
	}
	draw.ApproxBiLinear.Scale(dst, dst.Bounds(), cur, cur.Bounds(), op, nil)
}

// fit scales w×h down to fit edge on the long side, keeping the aspect.
func fit(w, h, edge int) (int, int) {
	if edge <= 0 || (w <= edge && h <= edge) {
		return w, h
	}
	if w >= h {
		return edge, max(1, int(math.Round(float64(h)*float64(edge)/float64(w))))
	}
	return max(1, int(math.Round(float64(w)*float64(edge)/float64(h)))), edge
}

func opaque(img image.Image) bool {
	if o, ok := img.(interface{ Opaque() bool }); ok {
		return o.Opaque()
	}
	return false
}

// orientRGBA applies an EXIF orientation (1-8) to an image.
func orientRGBA(src *image.RGBA, orient int) *image.RGBA {
	if orient < 2 || orient > 8 {
		return src
	}
	w, h := src.Bounds().Dx(), src.Bounds().Dy()
	dw, dh := w, h
	if orient > 4 {
		dw, dh = h, w
	}
	dst := image.NewRGBA(image.Rect(0, 0, dw, dh))
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			var nx, ny int
			switch orient {
			case 2: // mirrored
				nx, ny = w-1-x, y
			case 3: // upside down
				nx, ny = w-1-x, h-1-y
			case 4: // mirrored upside down
				nx, ny = x, h-1-y
			case 5: // transposed
				nx, ny = y, x
			case 6: // needs 90° clockwise
				nx, ny = h-1-y, x
			case 7: // transversed
				nx, ny = h-1-y, w-1-x
			case 8: // needs 90° counter-clockwise
				nx, ny = y, w-1-x
			}
			si := src.PixOffset(x, y)
			di := dst.PixOffset(nx, ny)
			copy(dst.Pix[di:di+4], src.Pix[si:si+4])
		}
	}
	return dst
}

// jpegOrientation reads the EXIF orientation tag of a JPEG (1 when absent).
// Phones store photos sideways with a tag; Go's decoder ignores it.
func jpegOrientation(data []byte) int {
	if len(data) < 4 || data[0] != 0xFF || data[1] != 0xD8 {
		return 1
	}
	i := 2
	for i+4 <= len(data) {
		if data[i] != 0xFF {
			return 1
		}
		marker := data[i+1]
		if marker == 0xFF { // fill byte
			i++
			continue
		}
		if marker == 0xD9 || marker == 0xDA { // end of image, start of scan: no metadata after
			return 1
		}
		size := int(binary.BigEndian.Uint16(data[i+2:]))
		if size < 2 || i+2+size > len(data) {
			return 1
		}
		if marker == 0xE1 {
			if o := exifOrientation(data[i+4 : i+2+size]); o > 0 {
				return o
			}
		}
		i += 2 + size
	}
	return 1
}

// exifOrientation reads tag 0x0112 of IFD0 in an APP1 Exif segment (0 when
// absent or malformed).
func exifOrientation(seg []byte) int {
	if len(seg) < 14 || string(seg[:6]) != "Exif\x00\x00" {
		return 0
	}
	tiff := seg[6:]
	var bo binary.ByteOrder
	switch string(tiff[:2]) {
	case "II":
		bo = binary.LittleEndian
	case "MM":
		bo = binary.BigEndian
	default:
		return 0
	}
	if bo.Uint16(tiff[2:]) != 42 {
		return 0
	}
	ifd := int(bo.Uint32(tiff[4:]))
	if ifd < 8 || ifd+2 > len(tiff) {
		return 0
	}
	n := int(bo.Uint16(tiff[ifd:]))
	for k := 0; k < n; k++ {
		e := ifd + 2 + 12*k
		if e+12 > len(tiff) {
			return 0
		}
		if bo.Uint16(tiff[e:]) == 0x0112 {
			if v := int(bo.Uint16(tiff[e+8:])); v >= 1 && v <= 8 {
				return v
			}
			return 0
		}
	}
	return 0
}
