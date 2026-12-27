package pdftext

import (
	"bytes"
	"compress/zlib"
	"context"
	"errors"
	"fmt"
	"runtime"
	"strings"
	"testing"
	"time"
)

// buildPDF writes a minimal PDF with the given objects (object i+1 is objs[i]; object 1 must be the
// catalog) and a correct cross-reference table.
func buildPDF(objs ...string) []byte {
	var b bytes.Buffer
	b.WriteString("%PDF-1.4\n")
	offsets := make([]int, len(objs)+1)
	for i, o := range objs {
		offsets[i+1] = b.Len()
		fmt.Fprintf(&b, "%d 0 obj\n%s\nendobj\n", i+1, o)
	}
	xref := b.Len()
	fmt.Fprintf(&b, "xref\n0 %d\n0000000000 65535 f \n", len(objs)+1)
	for i := 1; i <= len(objs); i++ {
		fmt.Fprintf(&b, "%010d 00000 n \n", offsets[i])
	}
	fmt.Fprintf(&b, "trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n", len(objs)+1, xref)
	return b.Bytes()
}

// flateStream is a stream object of data, deflated.
func flateStream(data string, extra string) string {
	var z bytes.Buffer
	w := zlib.NewWriter(&z)
	_, _ = w.Write([]byte(data))
	_ = w.Close()
	return fmt.Sprintf("<< /Length %d /Filter /FlateDecode %s >>\nstream\n%s\nendstream", z.Len(), extra, z.String())
}

// receiptPDF is one page of a few text lines with the standard Helvetica (no embedded font): pages are
// the page objects to put under /Kids, count the /Count to claim, contents the page's /Contents value.
func receiptPDF(count string, contents string, content string) []byte {
	return buildPDF(
		"<< /Type /Catalog /Pages 2 0 R >>",
		"<< /Type /Pages /Kids [3 0 R] /Count "+count+" >>",
		"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 400] /Resources << /Font << /F1 5 0 R >> >> /Contents "+contents+" >>",
		flateStream(content, ""),
		"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
	)
}

const receiptLines = "BT /F1 10 Tf 20 380 Td (KASSOVYJ CHEK 18.09.2026 19:42) Tj T* (Hleb 89.90) Tj T* (Moloko 112.50) Tj T* (ITOG 202.40) Tj ET\n"

// textBomb: one page whose /Contents lists the same stream `refs` times; the stream inflates to
// `lines` lines of a 1000-character string.
func textBomb(refs, lines int) []byte {
	contents := "[" + strings.Repeat("4 0 R ", refs) + "]"
	return receiptPDF("1", contents, strings.Repeat("BT /F1 12 Tf ("+strings.Repeat("A", 1000)+") Tj ET\n", lines))
}

// Security regression (high): ledongthuc's GetPlainText believed the file. A 14 KB PDF whose only page
// lists one 10 MB text stream 200 times made it build ~2 GB of text (the pod was OOM-killed); a 638-byte
// one whose page tree claims 2^31 pages kept a CPU busy for hours, past the caller's deadline. Every
// hostile shape below ends at once, with a bounded allocation; the real page of the count bomb is read.
func TestExtractHostilePDFs(t *testing.T) {
	loop := buildPDF(
		"<< /Type /Catalog /Pages 2 0 R >>",
		"<< /Type /Pages /Kids [2 0 R 3 0 R] /Count 2 >>",
		"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
		flateStream(receiptLines, ""),
	)
	columns := buildPDF(
		"<< /Type /Catalog /Pages 2 0 R >>",
		"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
		"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>",
		flateStream(receiptLines, "/DecodeParms << /Predictor 12 /Columns 2000000000 >>"),
	)
	cases := []struct {
		name     string
		data     []byte
		tooBig   bool   // ErrTooComplex
		contains string // or text with this
	}{
		{"count bomb", receiptPDF("2147483647", "4 0 R", receiptLines), false, "ITOG 202.40"},
		{"text bomb", textBomb(200, 2000), true, ""},
		{"text bomb in 16 parts", textBomb(16, 2000), true, ""},
		{"a page tree that loops", loop, true, ""},
		{"a predictor of 2e9 columns", columns, true, ""},
		{"a page of text within the bounds", textBomb(1, 900), false, "AAAA"},
		{"operands without operators", receiptPDF("1", "4 0 R", strings.Repeat("1 ", 400_000)), false, ""},
	}
	for _, c := range cases {
		runtime.GC()
		var before, after runtime.MemStats
		runtime.ReadMemStats(&before)
		start := time.Now()
		got, err := Extract(c.data)
		took := time.Since(start)
		runtime.ReadMemStats(&after)
		if took > 3*time.Second {
			t.Errorf("%s: took %v", c.name, took)
		}
		if alloc := after.TotalAlloc - before.TotalAlloc; alloc > 256<<20 {
			t.Errorf("%s: allocated %d MiB", c.name, alloc>>20)
		}
		switch {
		case c.tooBig && !errors.Is(err, ErrTooComplex):
			t.Errorf("%s: want ErrTooComplex, got %v", c.name, err)
		case c.contains != "" && (err != nil || !strings.Contains(got, c.contains)):
			t.Errorf("%s: want text with %q, got %v %q", c.name, c.contains, err, cut(got, 80))
		case len([]rune(got)) > maxRunes+40:
			t.Errorf("%s: %d characters, more than maxRunes", c.name, len([]rune(got)))
		}
	}
}

// A parse waits its turn and gives up with the caller: one at a time per process, never past ctx.
func TestExtractWaitsItsTurn(t *testing.T) {
	parseTurn <- struct{}{} // another parse is running
	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	_, err := ExtractContext(ctx, receiptPDF("1", "4 0 R", receiptLines))
	<-parseTurn
	if !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("a parse behind another, past its deadline: %v", err)
	}
	if got, err := ExtractContext(context.Background(), receiptPDF("1", "4 0 R", receiptLines)); err != nil || !strings.Contains(got, "Hleb 89.90") {
		t.Fatalf("its turn: %q %v", got, err)
	}
}

func cut(s string, n int) string {
	if len(s) > n {
		return s[:n] + "…"
	}
	return s
}
