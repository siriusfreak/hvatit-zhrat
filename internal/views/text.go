package views

import (
	"html"
	"regexp"
	"strconv"
	"strings"
)

// PlainText turns the Telegram rich HTML that the bot's texts and the recipe model produce into plain
// text for the app: line breaks for blocks, «• » and «1. » for list items, **…** for bold and headings,
// table rows as «cell · cell», entities decoded, every other tag dropped with its content kept.
func PlainText(s string) string {
	var out strings.Builder
	type list struct {
		ordered bool
		n       int
	}
	var lists []list
	var row []string          // cells of the table row being read
	var cell *strings.Builder // the cell being read; nil outside a cell
	write := func(text string) {
		if cell != nil {
			cell.WriteString(text)
			return
		}
		out.WriteString(text)
	}
	newline := func() {
		if cell != nil {
			cell.WriteString(" ")
			return
		}
		out.WriteString("\n")
	}
	bold := 0
	openBold := func() {
		if bold == 0 {
			write("**")
		}
		bold++
	}
	closeBold := func() {
		if bold == 0 {
			return
		}
		bold--
		if bold == 0 {
			write("**")
		}
	}
	endCell := func() {
		if cell != nil {
			row = append(row, strings.TrimSpace(cell.String()))
			cell = nil
		}
	}

	for len(s) > 0 {
		lt := strings.IndexByte(s, '<')
		if lt < 0 {
			write(decode(s))
			break
		}
		if lt > 0 {
			write(decode(s[:lt]))
			s = s[lt:]
		}
		gt := strings.IndexByte(s, '>')
		if gt < 0 { // a stray "<" at the end: text
			write(decode(s))
			break
		}
		name, closing, ok := parseTag(s[1:gt])
		if !ok { // not a tag after all
			write(decode(s[:gt+1]))
			s = s[gt+1:]
			continue
		}
		s = s[gt+1:]
		switch name {
		case "b", "strong":
			if closing {
				closeBold()
			} else {
				openBold()
			}
		case "h1", "h2", "h3", "h4", "h5", "h6":
			if closing {
				closeBold()
				newline()
			} else {
				newline()
				openBold()
			}
		case "br":
			newline()
		case "p", "div", "footer", "blockquote", "details", "summary", "pre", "section", "article", "header", "table":
			newline()
		case "hr":
			newline()
			newline()
		case "ul", "ol":
			// A nested list continues its item's block; only the outer one is a block of its own.
			if closing {
				if len(lists) > 0 {
					lists = lists[:len(lists)-1]
				}
				if len(lists) == 0 {
					newline()
				}
			} else {
				if len(lists) == 0 {
					newline()
				}
				lists = append(lists, list{ordered: name == "ol"})
			}
		case "li":
			if closing {
				continue
			}
			newline()
			marker := "• "
			if len(lists) > 0 {
				l := &lists[len(lists)-1]
				l.n++
				switch {
				case l.ordered:
					marker = strconv.Itoa(l.n) + ". "
				case len(lists) > 1:
					marker = "– "
				}
			}
			write(marker)
		case "tr":
			endCell()
			if closing {
				writeRow(&out, row)
			}
			row = nil
		case "td", "th":
			endCell()
			if !closing {
				cell = &strings.Builder{}
			}
		}
	}
	endCell()
	writeRow(&out, row) // a row left open at the end
	if bold > 0 {
		out.WriteString("**")
	}
	return tidy(out.String())
}

// parseTag reads `b`, `/b`, `td align="right"`, `br/` into the tag name and whether it closes.
func parseTag(raw string) (name string, closing, ok bool) {
	raw = strings.TrimSpace(raw)
	if strings.HasPrefix(raw, "/") {
		closing = true
		raw = strings.TrimSpace(raw[1:])
	}
	raw = strings.TrimSuffix(raw, "/")
	end := strings.IndexAny(raw, " \t\n/")
	if end < 0 {
		end = len(raw)
	}
	name = strings.ToLower(raw[:end])
	if name == "" || name[0] < 'a' || name[0] > 'z' {
		return "", false, false
	}
	for _, r := range name {
		if !(r >= 'a' && r <= 'z' || r >= '0' && r <= '9' || r == '-') {
			return "", false, false
		}
	}
	return name, closing, true
}

func decode(s string) string {
	return strings.ReplaceAll(html.UnescapeString(s), "\u00a0", " ")
}

// writeRow puts a table row on a line of its own, rows of one table on consecutive lines.
func writeRow(out *strings.Builder, cells []string) {
	line := joinCells(cells)
	if line == "" {
		return
	}
	if out.Len() > 0 && !strings.HasSuffix(out.String(), "\n") {
		out.WriteString("\n")
	}
	out.WriteString(line + "\n")
}

func joinCells(cells []string) string {
	parts := make([]string, 0, len(cells))
	for _, c := range cells {
		if c = strings.TrimSpace(spacesRE.ReplaceAllString(c, " ")); c != "" {
			parts = append(parts, c)
		}
	}
	return strings.Join(parts, " · ")
}

var (
	spacesRE    = regexp.MustCompile(`[ \t\r]+`)
	blankRE     = regexp.MustCompile(`\n{3,}`)
	emptyBoldRE = regexp.MustCompile(`\*\*[ \t]*\*\*`)
	// boldEdgeRE pulls spaces out of the marks: "** жирный **" → " **жирный** ".
	boldEdgeRE = regexp.MustCompile(`\*\*([ \t]*)([^*\n]*?[^*\s])([ \t]*)\*\*`)
)

// tidy collapses whitespace: single spaces, no spaces at line ends, at most one blank line between
// blocks, no empty bold marks.
func tidy(s string) string {
	lines := strings.Split(s, "\n")
	for i, l := range lines {
		l = strings.TrimSpace(spacesRE.ReplaceAllString(l, " "))
		l = emptyBoldRE.ReplaceAllString(l, "")
		l = boldEdgeRE.ReplaceAllString(l, "$1**$2**$3")
		lines[i] = strings.TrimSpace(l)
	}
	return strings.TrimSpace(blankRE.ReplaceAllString(strings.Join(lines, "\n"), "\n\n"))
}
