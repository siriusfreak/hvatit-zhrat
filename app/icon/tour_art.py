#!/usr/bin/env python3
"""The pictures of the tour (S48): `crates/hz-ui/assets/art/tour-<card>-{light,dark}.svg`.

Drawn from the app's own things (the dishes of the login's tablecloth, the enamel plate, the water, the round
buttons) in the colours of `design/tokens.rs`. Run it after changing a colour there:

    python3 app/icon/tour_art.py
"""
import math
import pathlib
import re

ART = pathlib.Path(__file__).resolve().parents[1] / "crates/hz-ui/assets/art"
LOGIN = (ART / "login-light.svg").read_text()
SYMBOLS = {m.group(1): m.group(0) for m in re.finditer(r'(?s)<symbol id="d-(\w+)".*?</symbol>', LOGIN)}

LIGHT = dict(
    surface="#FFFFFF", subtle="#D9E2EB", line="#AEBCCC", rim="#223E94", ink="#121B33", bar="#AEBCCC",
    accent="#D9381E", accent_on="#FFFFFF", accent_tint="#FADDD5", good="#298C61", water="#2B87D3",
    water_level="#A4CBEE", water_tint="#D3E7F8", water_ink="#14548C", shade=".10",
)
DARK = dict(
    surface="#1F2942", subtle="#33405F", line="#475779", rim="#7D9BFF", ink="#EDF1FA", bar="#475779",
    accent="#E66147", accent_on="#200B04", accent_tint="#45221B", good="#50C08E", water="#4E9FE0",
    water_level="#275074", water_tint="#17314A", water_ink="#9CCFF7", shade=".35",
)


def dish(name, cx, cy, d):
    """A dish of the login whose plate is `d` across (the plate is 92 of the drawing's 120)."""
    s = d * 120 / 92
    return f'<use href="#d-{name}" x="{cx - s / 2:.1f}" y="{cy - s / 2:.1f}" width="{s:.1f}" height="{s:.1f}"/>'


def rect(x, y, w, h, r, fill, stroke=None, sw=1.5):
    s = f' stroke="{stroke}" stroke-width="{sw}"' if stroke else ""
    return f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{r}" fill="{fill}"{s}/>'


def bar(x, y, w, fill, h=7):
    return rect(x, y, w, h, h / 2, fill)


def circle(cx, cy, r, fill, stroke=None, sw=1.5):
    s = f' stroke="{stroke}" stroke-width="{sw}"' if stroke else ""
    return f'<circle cx="{cx}" cy="{cy}" r="{r}" fill="{fill}"{s}/>'


def line(d, stroke, sw):
    return (f'<path d="{d}" fill="none" stroke="{stroke}" stroke-width="{sw}" stroke-linecap="round" '
            'stroke-linejoin="round"/>')


def shadow(c, shape_x, shape_y, w, h, r):
    return f'<rect x="{shape_x + 2}" y="{shape_y + 5}" width="{w}" height="{h}" rx="{r}" fill="#121B33" opacity="{c["shade"]}"/>'


def check(c, cx, cy, r):
    return (circle(cx, cy, r + 3, c["surface"]) + circle(cx, cy, r, c["good"])
            + line(f"M{cx - r * .42} {cy + r * .04} l{r * .3} {r * .3} {r * .52} {-r * .6}", c["accent_on"], r * .2))


def plus(c, cx, cy, r, fill, ink):
    a = r * .42
    return circle(cx, cy, r, fill) + line(f"M{cx - a} {cy} h{2 * a} M{cx} {cy - a} v{2 * a}", ink, r * .17)


def ring(c, cx, cy, r, share, width):
    """The day's plate: white enamel, the cobalt rim, the eaten arc in its groove."""
    g = r - width * 1.15
    a = 2 * math.pi * share
    x, y = cx + g * math.sin(a), cy - g * math.cos(a)
    return (f'<circle cx="{cx + 2}" cy="{cy + 5}" r="{r}" fill="#121B33" opacity="{c["shade"]}"/>'
            + circle(cx, cy, r, c["surface"], c["rim"], 2)
            + circle(cx, cy, g, "none", c["subtle"], width)
            + f'<path d="M{cx} {cy - g} A{g} {g} 0 {1 if share > .5 else 0} 1 {x:.2f} {y:.2f}" fill="none" '
              f'stroke="{c["good"]}" stroke-width="{width}" stroke-linecap="round"/>'
            + f'<circle cx="{cx}" cy="{cy}" r="{g - width * .95}" fill="none" stroke="{c["rim"]}" stroke-width="1" '
              'opacity=".35"/>')


def level(c, cx, cy, r, top, ident):
    """A round window with the water in it, `top` its surface."""
    w = r / 2
    def wave(y):
        return (f"M{cx - r - 4} {y} q{w / 2} -5 {w} 0 t{w} 0 t{w} 0 t{w} 0 t{w} 0 "
                f"V{cy + r + 4} H{cx - r - 4} Z")
    return (f'<clipPath id="{ident}"><circle cx="{cx}" cy="{cy}" r="{r}"/></clipPath>'
            + circle(cx, cy, r, c["water_tint"])
            + f'<g clip-path="url(#{ident})"><path d="{wave(top - 5)}" fill="{c["water_level"]}"/>'
              f'<path d="{wave(top + 2)}" fill="{c["water"]}"/></g>')


def rimmed(c, cx, cy, r, inner):
    return circle(cx, cy, r + 5, c["surface"], c["rim"], 1.8) + inner


def bottle(cx, top, s):
    """The green bottle with its bamboo lid, `s` tall."""
    k = s / 100
    return (f'<g transform="translate({cx} {top}) scale({k:.3f})">'
            '<path d="M-10 6 q10 -14 20 0" fill="none" stroke="#A8763F" stroke-width="5"/>'
            '<rect x="-14" y="6" width="28" height="15" rx="4" fill="#D3A368"/>'
            '<path d="M-13 22 h26 q14 8 14 24 v44 q0 10 -10 10 h-34 q-10 0 -10 -10 v-44 q0 -16 14 -24 Z" fill="#2F7A55"/>'
            '<path d="M-17 44 v42" stroke="#7DBB98" stroke-width="5" stroke-linecap="round" opacity=".8"/></g>')


def glass(cx, top, s, water="#4FA3E3"):
    k = s / 100
    return (f'<g transform="translate({cx} {top}) scale({k:.3f})">'
            '<path d="M-32 0 h64 l-8 94 q-1 6 -7 6 h-34 q-6 0 -7 -6 Z" fill="#FFFFFF" opacity=".75"/>'
            f'<path d="M-29 34 q14 -8 29 0 t29 0 l-5 58 q-1 5 -6 5 h-36 q-5 0 -6 -5 Z" fill="{water}"/>'
            '<path d="M-32 0 h64 l-8 94 q-1 6 -7 6 h-34 q-6 0 -7 -6 Z" fill="none" stroke="#14548C" stroke-width="4" '
            'stroke-linejoin="round"/></g>')


def phone(c, x, y, w, h, inner):
    return (shadow(c, x, y, w, h, 18) + rect(x, y, w, h, 18, c["surface"], c["rim"], 2.4)
            + bar(x + w / 2 - 11, y + 8, 22, c["ink"], 5) + inner)


def photo(c, cx, cy, s, name, turn, ground):
    """A print from the gallery with a dish on it."""
    x, y = cx - s / 2, cy - s / 2
    return (f'<g transform="rotate({turn} {cx} {cy})">' + shadow(c, x, y, s, s, 12) + rect(x, y, s, s, 12, ground)
            + dish(name, cx, cy, s * .82) + "</g>")


def photos(c):
    return (photo(c, 52, 58, 76, "salad", -9, "#C9A277") + photo(c, 56, 146, 72, "syrniki", 7, "#9DB4D6")
            + line("M101 100 h17 M111 93 l7 7 -7 7", c["ink"], 3.2)
            + dish("borscht", 182, 98, 108) + check(c, 219, 142, 17))


def fixes(c):
    chips = [(24, 62, True), (92, 50, False), (148, 66, False)]
    out = shadow(c, 12, 10, 216, 118, 20) + rect(12, 10, 216, 118, 20, c["surface"])
    out += dish("bread", 58, 53, 66)
    out += bar(100, 34, 104, c["ink"], 9) + bar(100, 53, 78, c["bar"]) + bar(100, 68, 54, c["bar"])
    for x, w, on in chips:
        out += rect(x, 94, w, 24, 12, c["accent_tint"] if on else c["surface"], c["accent"] if on else c["line"], 2)
        out += bar(x + 13, 103.5, w - 26, c["accent"] if on else c["bar"], 5)
    out += shadow(c, 12, 146, 216, 40, 20) + rect(12, 146, 216, 40, 20, c["surface"])
    out += bar(32, 162.5, 96, c["bar"]) + circle(207, 166, 15, c["accent"])
    out += line("M207 160 v5", c["accent_on"], 5) + line("M201 165.5 q0 6 6 6 t6 -6 M207 171.5 v3", c["accent_on"], 2.4)
    return out


def water(c):
    return (rimmed(c, 92, 100, 80, level(c, 92, 100, 80, 104, "lvl")) + bottle(92, 34, 118)
            + rimmed(c, 202, 54, 24, circle(202, 54, 24, c["water_tint"]) + glass(202, 40, 28))
            + plus(c, 202, 132, 24, c["water"], "#FFFFFF"))


def water_plain(c):
    out = rimmed(c, 120, 74, 62, level(c, 120, 74, 62, 88, "lvl")) + glass(120, 38, 74)
    for x in (22, 90, 158):
        out += rect(x, 156, 60, 34, 17, c["water_tint"])
        out += line(f"M{x + 23} 173 h14 M{x + 30} 166 v14", c["water_ink"], 3)
    return out


def day(c):
    out = ring(c, 78, 98, 70, .68, 13)
    out += bar(54, 88, 48, c["ink"], 11) + bar(62, 106, 32, c["bar"], 6)
    for y, name, w in ((36, "cappuccino", 40), (98, "salad", 32), (160, "borscht", 40)):
        out += dish(name, 178, y, 46) + bar(207, y - 7, min(w, 29), c["ink"], 6) + bar(207, y + 5, 20, c["bar"], 5)
    return out


def screen(c, x, y):
    return (ring(c, x + 42, y + 52, 26, .6, 5) + rect(x + 7, y + 92, 70, 55, 12, c["accent_tint"])
            + bar(x + 16, y + 103, 42, c["accent"], 6) + bar(x + 16, y + 116, 50, c["bar"], 5)
            + bar(x + 16, y + 127, 34, c["bar"], 5))


def shake(c):
    waves = "".join(line(d, c["accent"], w) for d, w in (
        ("M58 62 q-14 38 0 76", 4), ("M38 50 q-22 50 0 100", 4),
        ("M182 62 q14 38 0 76", 4), ("M202 50 q22 50 0 100", 4)))
    return waves + '<g transform="rotate(-8 120 100)">' + phone(c, 78, 22, 84, 156, screen(c, 78, 22)) + "</g>"


def sheet(c):
    out = phone(c, 50, 22, 84, 156, screen(c, 50, 22))
    out += shadow(c, 122, 52, 86, 52, 18)
    out += f'<path d="M140 52 h50 q18 0 18 18 v16 q0 18 -18 18 h-44 l-18 14 v-18 q-6 -5 -6 -14 v-16 q0 -18 18 -18 Z" fill="{c["rim"]}"/>'
    out += bar(140, 68, 50, c["surface"], 6) + bar(140, 82, 34, c["surface"], 6)
    return out


def mail(c):
    out = shadow(c, 40, 42, 160, 112, 18) + rect(40, 42, 160, 112, 18, c["surface"], c["rim"], 2.4)
    out += line("M48 142 l50 -42 M192 142 l-50 -42", c["line"], 2.4)
    out += f'<path d="M46 50 l64 54 q10 8 20 0 l64 -54" fill="{c["accent_tint"]}" stroke="{c["rim"]}" stroke-width="2.4" stroke-linejoin="round"/>'
    return out + check(c, 194, 148, 17)


CARDS = {"photos": photos, "fixes": fixes, "water": water, "water-plain": water_plain, "day": day, "shake": shake,
         "sheet": sheet, "mail": mail}

for name, draw in CARDS.items():
    for theme, colours in (("light", LIGHT), ("dark", DARK)):
        body = draw(colours)
        used = "".join(s for k, s in SYMBOLS.items() if f"#d-{k}" in body)
        svg = ('<svg xmlns="http://www.w3.org/2000/svg" width="360" height="300" viewBox="0 0 240 200">'
               + (f"<defs>{used}</defs>" if used else "") + body + "</svg>\n")
        (ART / f"tour-{name}-{theme}.svg").write_text(svg)
