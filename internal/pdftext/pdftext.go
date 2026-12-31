// Package pdftext pulls the text layer out of a PDF.
//
// Electronic receipts (ОФД, доставка, банковские чеки) приходят PDF-ом с
// настоящим текстовым слоем — прочитать его точнее и на порядок дешевле, чем
// рендерить страницу и звать vision-модель. У скана/фотки, завёрнутой в PDF,
// текстового слоя нет: такой файл отдаёт ErrNoTextLayer, и бот просит
// прислать чек картинкой.
//
// Пакет держит ровно один внешний вход — Extract (ExtractContext) — и обязан
// переживать любой мусор: PDF-парсеры охотно паникуют на битых файлах, поэтому
// паника ловится и превращается в ошибку. И любую враждебность: файл приходит
// от человека, а ledongthuc/pdf верит ему на слово (GetPlainText обходит
// столько страниц, сколько написано в /Count, и собирает весь текст в памяти).
// Поэтому страницы обходятся по-настоящему, их не больше maxPages, содержимое
// страницы и CMap шрифтов меряются до разбора, текста собирается не больше
// maxOut, на разбор есть время (parseTimeout) и он идёт по одному за раз.
package pdftext

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"regexp"
	"strconv"
	"strings"
	"time"
	"unicode"

	"github.com/ledongthuc/pdf"
	"github.com/pdfcpu/pdfcpu/pkg/api"
	"github.com/pdfcpu/pdfcpu/pkg/pdfcpu/model"
)

func init() {
	// pdfcpu creates ~/.config/pdfcpu on first use. In a container there may
	// be no writable HOME, and we need none of it.
	api.DisableConfigDir()
}

// ErrNoTextLayer means the file parsed fine but carries no readable text —
// almost always a scan (or a photo) wrapped into a PDF container.
var ErrNoTextLayer = errors.New("в PDF нет текстового слоя")

// ErrTooComplex: the document is beyond what a receipt can be (too many pages
// or parts, a page or a font map too large, a parse that takes too long).
var ErrTooComplex = errors.New("PDF слишком сложный для чека")

const (
	// MaxBytes caps the input we are willing to parse at Telegram's own
	// bot-download limit.
	MaxBytes = 20 << 20
	// maxRunes caps the OUTPUT so a 40-page statement can't blow up the
	// model prompt. A store receipt is a few hundred characters.
	maxRunes = 20000
	// minUseful is the shortest output we still consider a text layer: a
	// couple of stray glyphs from a scanned page are not one.
	minUseful = 24

	// Bounds of one parse. A receipt is a page or two of a few KB.
	maxPages        = 20        // pages read; the rest of a longer document is cut, as maxRunes would
	maxTreeNodes    = 512       // nodes of the page tree visited (a tree may loop back on itself)
	maxContentParts = 16        // streams of one page's /Contents array
	maxPageContent  = 1 << 20   // decompressed content of one page
	maxPageFonts    = 64        // fonts of one page that get their own decoding
	maxCMap         = 256 << 10 // decompressed ToUnicode map of one font
	maxDifferences  = 1024      // entries of a font's /Differences (each decoded byte walks them)
	maxColumns      = 1 << 16   // /Columns of a predictor (the reader allocates two rows of it)
	maxOut          = 4 * maxRunes
	parseTimeout    = 15 * time.Second
)

// parseTurn lets one parse run at a time per process: each may use a CPU and tens of MB.
var parseTurn = make(chan struct{}, 1)

// Extract is ExtractContext without a caller's deadline.
func Extract(data []byte) (string, error) {
	return ExtractContext(context.Background(), data)
}

// ExtractContext returns the document's plain text in reading order: one line
// per text-showing operation, blank lines collapsed. Errors are for the caller
// to show the user — they are already in a sane shape. It waits for its turn
// (one parse at a time) and stops at ctx's end or parseTimeout, whichever
// comes first.
func ExtractContext(ctx context.Context, data []byte) (string, error) {
	if len(data) == 0 {
		return "", errors.New("пустой файл")
	}
	if len(data) > MaxBytes {
		return "", fmt.Errorf("файл слишком большой (%d МБ, максимум %d МБ)", len(data)>>20, MaxBytes>>20)
	}
	select {
	case parseTurn <- struct{}{}:
	case <-ctx.Done():
		return "", ctx.Err()
	}
	defer func() { <-parseTurn }()
	lim := &limits{ctx: ctx, deadline: time.Now().Add(parseTimeout)}
	if d, ok := ctx.Deadline(); ok && d.Before(lim.deadline) {
		lim.deadline = d
	}
	if err := prescan(data); err != nil {
		return "", err
	}
	raw, err := extractWith(data, lim)
	if err != nil && (errors.Is(err, ErrTooComplex) || ctx.Err() != nil || !bytes.Contains(data, []byte("/Encrypt"))) {
		// Hostile, cut short, or simply broken: no second parser gets to chew on it. Only a document that
		// says it is encrypted is worth decrypting.
		return "", err
	}
	if err != nil {
		// Retail e-receipts are routinely encrypted with an EMPTY user
		// password (REWE's tills do it): the reader then tries to inflate
		// ciphertext and dies on "zlib: invalid header". Strip the
		// encryption in memory and read it again.
		plain, derr := decrypted(data)
		switch {
		case derr == nil:
			if err := prescan(plain); err != nil {
				return "", err
			}
			if raw, err = extractWith(plain, lim); err != nil {
				return "", err
			}
		case errors.Is(derr, errNeedsPassword):
			return "", derr
		default:
			// Not encrypted (or pdfcpu can't read it either) — the first
			// failure is the honest one to report.
			return "", err
		}
	}
	text := normalize(raw)
	if !hasUsefulText(text) {
		return "", ErrNoTextLayer
	}
	return text, nil
}

// limits is the budget of one parse.
type limits struct {
	ctx      context.Context
	deadline time.Time
}

func (l *limits) check() error {
	if err := l.ctx.Err(); err != nil {
		return err
	}
	if time.Now().After(l.deadline) {
		return fmt.Errorf("%w: разбор занял больше %v", ErrTooComplex, parseTimeout)
	}
	return nil
}

// stop unwinds a content stream's interpretation from inside its callback.
type stop struct{ err error }

// errEnough: maxOut of text is collected, the rest is not needed.
var errEnough = errors.New("enough text")

// prescan refuses what would make the parser allocate by the file's word: a predictor's /Columns (two
// rows of it are allocated before a byte is decoded) larger than any real image or cross-reference row,
// or given indirectly, where it cannot be seen before it is used.
var (
	columnsRe     = regexp.MustCompile(`/Columns\s+(\d+)(\s+\d+\s+R)?`)
	indirectParms = regexp.MustCompile(`/DecodeParms\s*(\d+\s+\d+\s+R|\[[^\]]*\sR[\s\]])`)
)

func prescan(data []byte) error {
	for _, m := range columnsRe.FindAllSubmatch(data, -1) {
		n, err := strconv.Atoi(string(m[1]))
		if len(m[2]) > 0 || err != nil || n > maxColumns {
			return fmt.Errorf("%w: /Columns %s", ErrTooComplex, m[1])
		}
	}
	if indirectParms.Match(data) {
		return fmt.Errorf("%w: indirect /DecodeParms", ErrTooComplex)
	}
	return nil
}

// extract parses with a default budget (tests).
func extract(data []byte) (string, error) {
	return extractWith(data, &limits{ctx: context.Background(), deadline: time.Now().Add(parseTimeout)})
}

// extractWith is the only code that touches the PDF parser. It recovers from
// panics: ledongthuc/pdf indexes into slices it decoded from the file, so a
// truncated or hand-crafted document can take the whole bot down otherwise.
// It never uses the reader's GetPlainText: pages are walked for real, every
// page and font map is measured before it is interpreted, and the text is
// collected up to maxOut.
func extractWith(data []byte, lim *limits) (out string, err error) {
	defer func() {
		if r := recover(); r != nil {
			out, err = "", fmt.Errorf("не смог разобрать PDF (файл битый или нестандартный): %v", r)
		}
	}()
	r, err := pdf.NewReader(bytes.NewReader(data), int64(len(data)))
	if err != nil {
		return "", fmt.Errorf("не смог открыть PDF: %w", err)
	}
	pages, err := pageList(r)
	if err != nil {
		return "", err
	}
	text := &budget{max: maxOut}
	for _, p := range pages {
		if err := lim.check(); err != nil {
			return "", err
		}
		if err := pageText(p, text, lim); err != nil {
			if errors.Is(err, errEnough) {
				break
			}
			return "", err
		}
	}
	return text.String(), nil
}

// pageList walks the page tree, whatever /Count claims: at most maxPages pages, at most maxTreeNodes
// nodes (a /Kids that points back up ends there).
func pageList(r *pdf.Reader) ([]pdf.Page, error) {
	var out []pdf.Page
	visited := 0
	var walk func(n pdf.Value, depth int) error
	walk = func(n pdf.Value, depth int) error {
		if visited++; visited > maxTreeNodes || depth > 64 {
			return fmt.Errorf("%w: дерево страниц", ErrTooComplex)
		}
		if kids := n.Key("Kids"); n.Key("Type").Name() == "Pages" || kids.Kind() == pdf.Array {
			for i := 0; i < kids.Len() && len(out) < maxPages; i++ {
				if err := walk(kids.Index(i), depth+1); err != nil {
					return err
				}
			}
			return nil
		}
		out = append(out, pdf.Page{V: n})
		return nil
	}
	if err := walk(r.Trailer().Key("Root").Key("Pages"), 0); err != nil {
		return nil, err
	}
	return out, nil
}

// budget collects text up to max bytes, then stops the interpretation.
type budget struct {
	strings.Builder
	max int
}

func (b *budget) write(s string) {
	if b.Len()+len(s) > b.max {
		b.WriteString(s[:max(0, b.max-b.Len())])
		panic(stop{errEnough})
	}
	b.WriteString(s)
}

// pageText interprets one page's content, as ledongthuc's Page.GetPlainText does, inside the budget.
func pageText(p pdf.Page, text *budget, lim *limits) (err error) {
	defer func() {
		if r := recover(); r != nil {
			if s, ok := r.(stop); ok {
				err = s.err
				return
			}
			panic(r) // extractWith makes it an error
		}
	}()
	strm := p.V.Key("Contents")
	if p.V.IsNull() || strm.Kind() == pdf.Null {
		return nil
	}
	if err := checkContents(strm); err != nil {
		return err
	}
	fonts := &fontSet{page: p, encs: map[string]pdf.TextEncoding{}}
	var enc pdf.TextEncoding = nopEncoder{}
	ops := 0
	pdf.Interpret(strm, func(stk *pdf.Stack, op string) {
		if ops++; ops&1023 == 0 {
			if err := lim.check(); err != nil {
				panic(stop{err})
			}
		}
		args := make([]pdf.Value, stk.Len())
		for i := len(args) - 1; i >= 0; i-- {
			args[i] = stk.Pop()
		}
		switch op {
		case "BT", "T*": // a text object or a new line
			text.write("\n")
		case "Tf": // set text font and size
			if len(args) >= 1 {
				enc = fonts.encoder(args[0].Name())
			}
		case "Tj", "'": // show text (after a new line)
			if len(args) >= 1 {
				text.write(enc.Decode(args[len(args)-1].RawString()))
			}
		case "\"": // set spacing, new line, show text
			if len(args) >= 3 {
				text.write(enc.Decode(args[2].RawString()))
			}
		case "TJ": // show text with glyph positioning
			if len(args) >= 1 {
				v := args[len(args)-1]
				for i := 0; i < v.Len(); i++ {
					if x := v.Index(i); x.Kind() == pdf.String {
						text.write(enc.Decode(x.RawString()))
					}
				}
			}
		}
	})
	return nil
}

// checkContents measures a page's content before it is interpreted: at most maxContentParts streams and
// maxPageContent bytes once decompressed (the same stream listed twice counts twice).
func checkContents(strm pdf.Value) error {
	parts := []pdf.Value{strm}
	if strm.Kind() == pdf.Array {
		if strm.Len() > maxContentParts {
			return fmt.Errorf("%w: %d частей страницы", ErrTooComplex, strm.Len())
		}
		parts = parts[:0]
		for i := 0; i < strm.Len(); i++ {
			parts = append(parts, strm.Index(i))
		}
	}
	total := int64(0)
	for _, part := range parts {
		if part.Kind() != pdf.Stream {
			continue
		}
		n, err := measure(part, maxPageContent-total)
		if err != nil {
			return err
		}
		if total += n; total > maxPageContent {
			return fmt.Errorf("%w: страница больше %d КБ", ErrTooComplex, maxPageContent>>10)
		}
	}
	return nil
}

// measure reads a stream through its filters up to limit+1 bytes and says how long it is.
func measure(v pdf.Value, limit int64) (int64, error) {
	if err := checkFilters(v); err != nil {
		return 0, err
	}
	rd := v.Reader()
	defer rd.Close()
	n, err := io.Copy(io.Discard, io.LimitReader(rd, limit+1))
	if err != nil {
		return n, fmt.Errorf("не смог прочитать поток PDF: %w", err)
	}
	return n, nil
}

// checkFilters refuses a stream whose predictor would allocate by /Columns (prescan sees the plain ones;
// this, the ones that came from an object stream).
func checkFilters(v pdf.Value) error {
	parms := []pdf.Value{v.Key("DecodeParms")}
	if parms[0].Kind() == pdf.Array {
		if parms[0].Len() > 8 {
			return fmt.Errorf("%w: фильтры потока", ErrTooComplex)
		}
		arr := parms[0]
		parms = parms[:0]
		for i := 0; i < arr.Len(); i++ {
			parms = append(parms, arr.Index(i))
		}
	}
	for _, p := range parms {
		if c := p.Key("Columns").Int64(); c < 0 || c > maxColumns {
			return fmt.Errorf("%w: /Columns %d", ErrTooComplex, c)
		}
	}
	if f := v.Key("Filter"); f.Kind() == pdf.Array && f.Len() > 8 {
		return fmt.Errorf("%w: фильтры потока", ErrTooComplex)
	}
	return nil
}

// fontSet decodes the text of one page: a font's encoding is built when the font is first used, after its
// ToUnicode map and /Differences are measured; one beyond the bounds reads its bytes as they are.
type fontSet struct {
	page pdf.Page
	encs map[string]pdf.TextEncoding
}

func (f *fontSet) encoder(name string) pdf.TextEncoding {
	if e, ok := f.encs[name]; ok {
		return e
	}
	if len(f.encs) >= maxPageFonts {
		return nopEncoder{}
	}
	font := f.page.Font(name)
	e := safeEncoder(&font)
	f.encs[name] = e
	return e
}

func safeEncoder(font *pdf.Font) (enc pdf.TextEncoding) {
	defer func() {
		if r := recover(); r != nil {
			if _, ok := r.(stop); ok {
				panic(r)
			}
			enc = nopEncoder{} // a broken font map: its bytes as they are
		}
	}()
	if tu := font.V.Key("ToUnicode"); tu.Kind() == pdf.Stream {
		if n, err := measure(tu, maxCMap); err != nil || n > maxCMap {
			return nopEncoder{}
		}
	}
	if e := font.V.Key("Encoding"); e.Kind() == pdf.Dict && e.Key("Differences").Len() > maxDifferences {
		return nopEncoder{}
	}
	return font.Encoder()
}

// nopEncoder shows the bytes of a string as they are.
type nopEncoder struct{}

func (nopEncoder) Decode(raw string) string { return raw }

// errNeedsPassword means the document is locked with a real password, which
// no amount of retrying will open.
var errNeedsPassword = errors.New("PDF защищён паролем")

// decrypted returns the document without its encryption layer. It fails for
// documents that aren't encrypted at all — the caller treats that as "the
// original error stands".
func decrypted(data []byte) (out []byte, err error) {
	defer func() {
		if r := recover(); r != nil {
			out, err = nil, fmt.Errorf("panic while decrypting: %v", r)
		}
	}()
	conf := model.NewDefaultConfiguration()
	// Real-world receipts are sloppy about the spec; refusing them on a
	// validation technicality would help nobody.
	conf.ValidationMode = model.ValidationRelaxed
	var buf bytes.Buffer
	if err := api.Decrypt(context.Background(), bytes.NewReader(data), &buf, conf); err != nil {
		if strings.Contains(strings.ToLower(err.Error()), "password") {
			return nil, errNeedsPassword
		}
		return nil, err
	}
	if buf.Len() == 0 {
		return nil, errors.New("decrypt produced an empty document")
	}
	return buf.Bytes(), nil
}

var blankRuns = regexp.MustCompile(`\n{3,}`)

// normalize trims every line, drops empty ones at the edges, collapses runs
// of blank lines and bounds the length.
func normalize(s string) string {
	lines := strings.Split(strings.ReplaceAll(s, "\r\n", "\n"), "\n")
	for i, l := range lines {
		lines[i] = strings.TrimSpace(l)
	}
	out := strings.TrimSpace(blankRuns.ReplaceAllString(strings.Join(lines, "\n"), "\n\n"))
	if r := []rune(out); len(r) > maxRunes {
		out = string(r[:maxRunes]) + "\n…(текст обрезан)"
	}
	return out
}

// hasUsefulText rejects the "scan wrapped in a PDF" case: a handful of glyphs
// from a logo or a page number is not a text layer.
func hasUsefulText(s string) bool {
	letters := 0
	for _, r := range s {
		if unicode.IsLetter(r) || unicode.IsDigit(r) {
			letters++
			if letters >= minUseful {
				return true
			}
		}
	}
	return false
}
