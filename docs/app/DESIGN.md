# «Хватит жрать» — design system and screen specs (final)

Direction **A «Кухонный стол»** (winner: 23.5 points against 23 for B «Табло» and 21.5 for C «Журнал»; two of three
judges ranked it first) with the grafts and every must-fix of the review applied. This file is the contract for
`app/crates/hz-ui` (gpui-pre 0.3.10 + gpui-component 0.8.1 + gpui-mobile): an engineer should be able to build every
screen from it without opening the board. UI copy is Russian and final; everything else is English.

| File | What |
|---|---|
| `DESIGN.md` | this spec |
| `board.html` | the whole board, self-contained (fonts, icons, photos inline, no network); `?part=1…10` shows one part |
| `design/board-01-cover.jpg` … `design/board-10-icon-a11y.jpg` (in this repo, JPEG copies) | the board rendered (1 720 px wide, ≤ 2 600 tall) |
| `icon.svg`, `icon-dark.svg`, `icon-mono.svg`, `icon-android-foreground.svg`, `icon-android-background.svg`, `splash-mark.svg` | app icon set, 1 024 × 1 024 |
| `fonts/` | `Rubik-Regular.ttf`, `Rubik-Medium.ttf`, `Vollkorn-SemiBold.ttf`, `Vollkorn-MediumItalic.ttf` + `OFL-Rubik.txt`, `OFL-Vollkorn.txt` |
| `tools/` | generators: `fonts.py` (font pipeline + checks), `palette.py` (roles, WCAG and colour-vision check, exit 1 on failure), `data.py` (mock numbers from the bot's formulas), `icon.py`, `kit.py`/`comps.py`/`screens.py`/`panels.py`/`build.py` (board) |

PNG map: 01 cover (concept, palette, type, plate, navigation, voice, spacing, icons) · 02 components · 03 every draft
status + inbox rules + real-photo check · 04 screens 01–08 · 05 screens 09–16 · 06 screens 17–24 · 07 screens 25–32 ·
08 screens 33–40 · 09 dark theme (inbox, today, draft, meal, charts, settings, login, photo primer) · 10 icon, splash,
large text, accessibility, motion.

---

## 0. What changed against direction A (review → where it is fixed)

| Review item | Fix | Where |
|---|---|---|
| Letter-spacing in tokens (gpui has none) | Tracking is 0 everywhere; overlines are real Cyrillic small caps (Vollkorn `smcp`+`c2sc`), source text lower case | §4, every board |
| 11 px overline/tab, 12 px caption | Overline 16/20 small caps (≈ Rubik 12 caps), TAB 12/16 minimum, CAPTION 13/18; system text scale with reflow rules | §4.4 |
| Raised «+» collides with «Подтвердить все»; FAB covers the last row | Flat «+» key 56 × 40 inside the tab bar; sticky dock above the bar; nothing floats over content | §2, S13 |
| Bank bite = 3 px mustard sliver | Hatched rim segment (`pattern_slash`) with notches and a numeric tag «банк −128»; Bank day rows use the same hatch | §9.14, S17, S27 |
| Mustard meter 2,64 : 1 relief exception | `warn` darkened to #A06F00: 3,56 : 1 on its track, 3,44 on linen; no exceptions left | §3.2 |
| Herb vs mustard / beet nearly equal for protan/deutan | Herb moved to #348965 (light) / #54A684 (dark): every status pair ΔE ≥ 8 under Machado simulation | §3.3 |
| Danger looks like action | Destructive = beet outline or beet text + trash icon, never a filled or tinted chip; never next to a tomato tint | §9.1 |
| Role leaks (herb tint on corrected row, tomato weight line) | Corrected row = linen + 3 px tomato rule («your edit»); weight estimate = ink2 line + band, weigh-ins = ink dots | §9.11, S16, S26 |
| Loud charts | Neutral bars; colour only on the part above the bank-adjusted target; dashed step target, dotted maintenance | §9.20, S25 |
| Number formatting inconsistent | One formatter (`hz-core::format`): U+202F thousands, U+00A0 before units, U+2212 minus; fonts patched so U+202F is 0,20 em | §4.3, §13 |
| 58 px photo pile | Photo strip 92 px tall (2–3 tiles) or 84 px tile; full-bleed 300 px header on the meal | §9.12, S13, S21 |
| Question draft had no own buttons, default only in caption | Default answer preselected (`DraftQuestion.default_option`), caption says what is assumed, card keeps Подтвердить / Поправить / Не еда | §9.12, §14 |
| Missing DraftStatus states | QUEUED, PROCESSING (status_line + ETA), READY ± question, NEEDS_ANSWER, RECEIPT, NOT_FOOD, FAILED (server) ≠ local «ждут сети», collecting group, STALE_VERSION, +1 фото, EDIT, CONFIRMED, REJECTED, partial ConfirmDrafts failure | PNG 03, S13–S15 |
| Missing screens | AI consent, pending/blocked, key with preview + expiry error, photo limited/denied, Android Play flavor, notification primer, targets wizard (sex, PAL words, goal, manual, time zone), receipts list + detail, water, history + day, week summary, grams sheet, burn sheet, morning carry decision, reminders, deletion with hold, logout, admin users + announcement | S01–S40 |
| Health credit drawn as a manual button | Workouts from Health repay the debt automatically (×0,85): shown as done («Прогулка 25 мин погасила 72 ккал»), undo in the toast | S17, S27 |
| Privacy copy wrong | «Еда, чеки и весы — на сервер»; «Не еда» no longer claims the photo never left the phone | S05, §9.12 |
| Key format | 8 Crockford chars `XXXX-XXXX` (proto example «HZ7K-3MQ9»), 15 min, one use; no Telegram receipt count (not in LinkPreview) | S04 |
| Lock-screen notifications drawn as app UI | System-rendered: own text, thumbnail, action titles; iOS actions only after long press, hint in body; Android actions inline | S37–S39, §11 |
| Icon blurs at small sizes, no Android layers | Arc 64/1024, bite 1,5× larger; dark, monochrome and adaptive layers | §15 |
| Accessibility | Roles, labels, values and focus order per component (AccessKit); iOS VoiceOver gap documented | §12 |
| Server strings on «вы» and with ✅ | Exact replacements listed | §13.3 |
| Real photos never checked | «Фото как в жизни» panel: dim, steep, cluttered photos on cream and charcoal | PNG 03 |

Grafts taken: from C — drafts inside «Сегодня» with a dashed frame and «✓ ≈ 290», the arithmetic line under the plate,
small caps, the receipt footnote, ±10 % weight band and caveat, «Не в счёте», «Выйти», hatching, the in-bar «+»,
the header count «из 11 новых снимков еда на 6», text never on a photo. From B — «Подтвердить все» rules, the
preselected default, profile/targets with the BMR × PAL line and manual mode, receipts with sources, notification
primer with per-reminder toggles, grams stepper, «Повторить», iOS «Полный доступ» hint, photo-denied state,
odometer roll, motion token table, table twin of every chart, spread options with the price per day, monochrome icon,
«Уже взвесился». From A itself — the admin screens, «Ключ одноразовый и живёт 15 минут. В боте ничего не удалится»,
«Норму движение не поднимает…», «Всё подтверждено…», «Сервер не ответил. Фото целы.», the time span «13:05–13:20».

---

## 1. Concept

A kitchen table, not a gym. Cream tablecloth, porcelain cards, dish names set like a menu (Vollkorn), the app's
voice in Vollkorn italic, every number in Rubik. The signature is **the plate**: the day's calories drawn as its rim
— the herb arc is what was eaten, the hatched bite at the end of the rim is what the bank took for yesterday's
surplus, the number in the well is what is left. Each colour is an ingredient with exactly one job:

| Colour | Job | Never |
|---|---|---|
| Tomato `accent` | primary action, «+», selection, toggle on, focus, «my input» | status, danger |
| Herb `good` | within target, done, «уверенно» | decoration, charts of the past |
| Mustard `warn` | attention: the AI asks, the bank's cut (hatch), «примерно», a bit over | errors |
| Beet `bad` | over target, overage in charts, errors, destructive, «наугад» | primary action |
| Enamel `water` | water only | links |

Colour never speaks alone: there is always a word or a sign next to it (dots + «уверенно», «перебор 160»,
«банк −128»). The tone is «ты», short, jokes about situations, never about the person or their food; no emoji (none
of the four fonts has them, and gpui on Android has no colour-emoji fallback we want to rely on).

The core loop must be effortless: the phone finds food photos itself, groups them into meals, the server's AI builds
drafts, the person confirms one, or all in one tap with the kcal sum on the button, or corrects by voice.

---

## 2. Navigation

**Bottom tab bar, 4 tabs + a flat «+» key in the middle slot.**

| Slot | Tab | Icon (Lucide) | Root screen |
|---|---|---|---|
| 1 | Сегодня | `house` | S17 Today (S18 in the morning when yesterday can be carried) |
| 2 | Нашлось | `images` + badge `open_count` | S13 Inbox |
| 3 | «+» (no label, a11y «Добавить») | `plus` on a 56 × 40 tomato key | S19 add sheet (overlay) |
| 4 | Графики | `chart-column` | S25 Progress |
| 5 | Банк | `piggy-bank` | S27 Bank |

Why flat: a raised circle collided with the sticky «Подтвердить все» dock and covered the last list row; a flat key
keeps every bottom element in one band, needs no reserved inset, and is a plain rounded `div` in gpui.

Second-level screens are pushed **over** the tab bar (no tab bar, top bar with «‹ <parent>», iOS edge swipe /
Android back): S16 draft, S21 meal, S23 history, S24 day, S26 is a scroll position of S25 (same tab), S29/S30
receipts, S31 water, S32 settings and its children S33/S34, admin S35/S36, onboarding S01–S12. Sheets (S19, S20,
S22, S28 and the text sheet) slide over a scrim and keep the screen under them.

Entry points: Settings — the avatar in the Today header; History — the date under «Сегодня» and «История» on the
«Съедено» header; Water — the water card; Receipts — Settings, the receipt card in the inbox, the add sheet, a receipt
footnote; Bank — the formula line under the plate and the tab.

Deep links (from notifications and the bot): `hvatit://today`, `hvatit://inbox`, `hvatit://add`,
`hvatit://inbox/draft/<id>`, `https://hvatit.siriusfrk.me/link?code=XXXX-XXXX` → S04 with the code filled in.

Route guard on every cold start, in this order: no token → S01; `Me.access = PENDING` → S02; `BLOCKED` → S02b;
`ai_consent = false` and onboarding not finished → S03; onboarding steps not done → next step (S04 → S05/S07 → S08 →
S09 → S10, each skippable and remembered locally); otherwise the last tab (default Сегодня).

---

## 3. Colour

### 3.1 Roles

Every colour is a role in `Palette` (as in `ll/app/crates/ll-ui/src/design/tokens.rs`); views read the active palette
with `pal(cx)` and never paint a raw hex value. Light = «Стол» (day), dark = «Тёплый уголь» (evening), following the
system appearance unless Settings → Тема says otherwise.

| Role | Light | Dark | Use |
|---|---|---|---|
| `bg` | #F4EBDD | #1A1613 | screen background (tablecloth / warm charcoal) |
| `surface` | #FFFAF3 | #24201C | cards, groups, tab bar, dock, sheets |
| `surface_raised` | #FFFFFF | #2C2621 | menus, the plate's highlight (gradient start) |
| `subtle` | #EDE2D0 | #2F2924 | chips fill, tracks, quiet panels, AI bubble, corrected row |
| `subtle_strong` | #E3D5BE | #3A322C | pressed quiet surfaces, calendar ring track |
| `well` | #FBF4EA | #2A2420 | the plate's well, end of its gradient |
| `line` | #E2D4BE | #3B332D | hairlines: borders, dividers |
| `line_strong` | #D7C7AF | #4A4038 | secondary button / chip border, empty-day dash, dashed «no norm» rim |
| `field` | #8F7E68 | #85776A | input border, toggle-off outline and knob (≥ 3 : 1) |
| `ink` (= text) | #2A2019 | #F3EADF | primary text, big numbers |
| `ink2` (= text_muted) | #57493D | #CDBFB1 | secondary text, icons |
| `ink3` (= text_subtle) | #6F6153 | #A89989 | captions, overlines, inactive tabs, axes |
| `ink_disabled` | #B4A898 | #6B5F55 | disabled text (exempt from contrast) |
| `accent` | #C13D1C | #EE7651 | tomato: primary button, «+» key, toggle on, selected chip border, focus |
| `accent_pressed` | #A5321A | #F58C6B | primary under the finger |
| `accent_on` | #FFFFFF | #1E120C | text/icons on `accent` (dark theme uses a dark label: 6,40 : 1) |
| `accent_ink` | #AE3519 | #F48B6A | links, active tab, accent text |
| `accent_tint` | #F8DDD1 | #46251A | selected chip, the person's bubble, tint buttons |
| `accent_tint_strong` | #F1C5B2 | #5A2F21 | pressed tint |
| `good` | #348965 | #54A684 | herb: plate arc, meters within target, «уверенно» dots |
| `good_ink` | #286A4E | #9AD3B5 | words «в норме», «уверенно», credits «+72 прогулка» |
| `good_tint` | #CDE4DB | #1D2C26 | plate track, herb meter track, «уверенно» chip, swipe-confirm ground |
| `warn` | #A06F00 | #B99232 | mustard: hatch stripes, mustard meter, dashed draft frame, question rule |
| `warn_ink` | #7D5600 | #E6BC66 | «маловато», «долг», «нужен ответ», «банк −128» |
| `warn_tint` | #F5E6C3 | #33291A | question panel, bank tag, hatch ground |
| `bad` | #9E2C4C | #AD5078 | beet: arc over +10 %, meter over budget, error ring |
| `bad_ink` | #8E2643 | #EE97B2 | error text, destructive text/outline, «перебор» |
| `bad_tint` | #F5DBE2 | #3A1E27 | error banner, Telegram-deletion warning |
| `water` | #346D9C | #6AA3D3 | enamel: water meter |
| `water_ink` | #2B5C85 | #90BCE3 | water words, «+250 мл» label |
| `water_tint` | #DCE7F1 | #1F2D3A | water buttons, water meter track |
| `chart_bar` | #9C8C7A | #7E7063 | kcal bar up to the target |
| `chart_over` | #9E2C4C | #EE97B2 | part of a bar above the bank-adjusted target |
| `chart_target` | #57493D | #CDBFB1 | dashed step line: target with the bank |
| `chart_maint` | #6F6153 | #A89989 | dotted line: maintenance (расход) |
| `chart_est` | #57493D | #CDBFB1 | weight estimate line |
| `chart_band` | #E3D5BE | #3A322C | ±10 % band of the estimate |
| `chart_scale` | #2A2019 | #F3EADF | weigh-in dots |
| `grid` | #EEE4D4 | #332C26 | chart grid hairline |
| `toast_bg` / `toast_fg` / `toast_act` | #2A2019 / #F4EBDD / #F4A386 | #F3EADF / #1A1613 / #AE3519 | toast and chart tooltip (inverse) |
| `photo_chip` / `photo_label` | #3B2F27 / #FFFFFF | #1A1613 / #FFFFFF | opaque chip on a photo («+2», «1 / 3», lock) |
| `focus` | #C13D1C | #F48B6A | focus ring 2 px + 4 px `accent_tint` halo |

**Macros (protein, fat, carbs, fiber) have no hue of their own.** They are always labelled by name («Белки»,
«Жиры», «Углеводы», «Клетчатка»; «Б · Ж · У · Кл» only in dense lines), and their meters take the *status* colour
(good / warn / bad) by the rules in §9.16. Tokens `protein`, `fat`, `carbs`, `fiber` exist as aliases of `ink2`
for their labels so code can name them; there is deliberately no 4-colour categorical set to learn or to fail for
colour-blind people.

Overlays (not contrast-checked): `scrim` light `rgba(38,24,14,.46)`, dark `rgba(0,0,0,.56)` — under sheets and
dialogs, never blur; `photo_scrim` 2-stop vertical gradient `rgba(20,12,6,.55)` → transparent over 96 px behind
status-bar glyphs on photo headers (S21); `toggle_knob` #FFFCF8 in both themes.

```rust
// hz-ui/src/design/tokens.rs — same shape as ll's Palette, roles above.
pub fn light() -> Palette { Palette {
    dark: false,
    bg: color(0xF4EBDD), surface: color(0xFFFAF3), surface_raised: color(0xFFFFFF), subtle: color(0xEDE2D0),
    subtle_strong: color(0xE3D5BE), well: color(0xFBF4EA), line: color(0xE2D4BE), line_strong: color(0xD7C7AF),
    field: color(0x8F7E68), ink: color(0x2A2019), ink2: color(0x57493D), ink3: color(0x6F6153), ink_disabled: color(0xB4A898),
    accent: color(0xC13D1C), accent_pressed: color(0xA5321A), accent_on: color(0xFFFFFF), accent_ink: color(0xAE3519),
    accent_tint: color(0xF8DDD1), accent_tint_strong: color(0xF1C5B2),
    good: color(0x348965), good_ink: color(0x286A4E), good_tint: color(0xCDE4DB),
    warn: color(0xA06F00), warn_ink: color(0x7D5600), warn_tint: color(0xF5E6C3),
    bad: color(0x9E2C4C), bad_ink: color(0x8E2643), bad_tint: color(0xF5DBE2),
    water: color(0x346D9C), water_ink: color(0x2B5C85), water_tint: color(0xDCE7F1),
    chart_bar: color(0x9C8C7A), chart_over: color(0x9E2C4C), chart_target: color(0x57493D), chart_maint: color(0x6F6153),
    chart_est: color(0x57493D), chart_band: color(0xE3D5BE), chart_scale: color(0x2A2019), grid: color(0xEEE4D4),
    toast_bg: color(0x2A2019), toast_fg: color(0xF4EBDD), toast_act: color(0xF4A386),
    photo_chip: color(0x3B2F27), photo_label: color(0xFFFFFF), focus: color(0xC13D1C),
}}
pub fn dark() -> Palette { Palette {
    dark: true,
    bg: color(0x1A1613), surface: color(0x24201C), surface_raised: color(0x2C2621), subtle: color(0x2F2924),
    subtle_strong: color(0x3A322C), well: color(0x2A2420), line: color(0x3B332D), line_strong: color(0x4A4038),
    field: color(0x85776A), ink: color(0xF3EADF), ink2: color(0xCDBFB1), ink3: color(0xA89989), ink_disabled: color(0x6B5F55),
    accent: color(0xEE7651), accent_pressed: color(0xF58C6B), accent_on: color(0x1E120C), accent_ink: color(0xF48B6A),
    accent_tint: color(0x46251A), accent_tint_strong: color(0x5A2F21),
    good: color(0x54A684), good_ink: color(0x9AD3B5), good_tint: color(0x1D2C26),
    warn: color(0xB99232), warn_ink: color(0xE6BC66), warn_tint: color(0x33291A),
    bad: color(0xAD5078), bad_ink: color(0xEE97B2), bad_tint: color(0x3A1E27),
    water: color(0x6AA3D3), water_ink: color(0x90BCE3), water_tint: color(0x1F2D3A),
    chart_bar: color(0x7E7063), chart_over: color(0xEE97B2), chart_target: color(0xCDBFB1), chart_maint: color(0xA89989),
    chart_est: color(0xCDBFB1), chart_band: color(0x3A322C), chart_scale: color(0xF3EADF), grid: color(0x332C26),
    toast_bg: color(0xF3EADF), toast_fg: color(0x1A1613), toast_act: color(0xAE3519),
    photo_chip: color(0x1A1613), photo_label: color(0xFFFFFF), focus: color(0xF48B6A),
}}
```

gpui-component's `Theme` is mapped as in `ll/design/mod.rs::apply`: `background = bg`, `foreground = ink`,
`border = line`, `input = field`, `ring = focus`, `primary* = accent*`, `primary_foreground = accent_on`,
`secondary = subtle`, `muted_foreground = ink3`, `accent = accent_tint`, `accent_foreground = accent_ink`,
`success = good`, `warning = warn`, `danger = bad`, `popover = surface_raised`, `list_active = accent_tint`,
`selection = accent_tint_strong`, `caret = accent`.

### 3.2 Contrast

WCAG 2.x ratio `(L1 + 0.05) / (L2 + 0.05)`; targets: text 4,5 : 1; large text, icons, arcs, bars, borders of inputs
3 : 1. `python3 -I tools/palette.py` recomputes all 65 pairs per theme and exits 1 on a failure; make it a unit test of
`tokens.rs` (port the 20-line function). **0 failures, no relief exceptions.** The full table is Appendix A; the
pairs people asked about:

| Pair | Light | Dark |
|---|---:|---:|
| `ink3` on `subtle` (captions on linen) | 4,67 | 5,18 |
| `accent_on` on `accent` (primary label) | 5,31 | 6,40 |
| `accent` on `bg` (button edge, «+» key) | 4,50 | 6,29 |
| `warn` on `warn_tint` (hatch stripes, mustard meter) | 3,56 | 4,90 |
| `warn` on `subtle` (mustard meter on linen) | 3,44 | 4,93 |
| `good` on `good_tint` (plate arc on its track) | 3,20 | 4,97 |
| `chart_bar` on `surface` (kcal bars) | 3,14 | 3,38 |
| `field` on `surface` (input border) | 3,78 | 3,73 |
| `toast_act` on `toast_bg` («Отменить») | 7,91 | 5,31 |

### 3.3 Colour vision

OKLab distance ×100 after the Machado 2009 simulation (severity 1); ≥ 8 reads as different. All status pairs pass in
both themes; everything is still doubled by words, signs, position or pattern.

| Pair | Mode | Normal | Protan | Deutan | Tritan |
|---|---|---:|---:|---:|---:|
| `accent` / `bad` (action vs danger; also fill vs outline) | light / dark | 10,5 / 17,6 | 10,8 / 16,6 | 10,8 / 18,2 | 8,3 / 14,6 |
| `good` / `warn` | light / dark | 14,9 / 13,9 | 8,7 / 9,4 | 9,8 / 10,5 | 19,9 / 18,2 |
| `good` / `bad` | light / dark | 26,1 / 24,8 | 19,8 / 19,8 | 8,2 / 10,0 | 29,2 / 26,1 |
| `warn` / `bad` | light / dark | 18,6 / 21,4 | 18,7 / 21,6 | 13,1 / 17,3 | 13,0 / 13,7 |
| `chart_bar` / `chart_over` | light / dark | 22,1 / 24,0 | 23,9 / 18,6 | 16,5 / 22,0 | 22,6 / 24,1 |

---

## 4. Typography

### 4.1 Files

Four static OFL TTFs, **687 KB** together, built by `tools/fonts.py` from `google/fonts` (`ofl/rubik/Rubik[wght].ttf`,
`ofl/vollkorn/Vollkorn[wght].ttf`, `ofl/vollkorn/Vollkorn-Italic[wght].ttf`; neither family has a Reserved Font Name,
licences in `fonts/`).

| File | Cut | Size | Notes |
|---|---|---:|---|
| `Rubik-Regular.ttf` | wght 400 | 106 KB | + U+202F (0,20 em) and U+2009 (0,16 em) added as empty glyphs; proportional digits |
| `Rubik-Medium.ttf` | wght 500 | 107 KB | same spaces; **tabular figures are the default digits** (cmap 0–9 → `*.tf`), so every column and the odometer are tabular even if a text system ignored `FontFeatures` |
| `Vollkorn-SemiBold.ttf` | wght 600 | 273 KB | headings, dish names, overlines with `smcp` + `c2sc` (full Cyrillic small caps, small-cap figures too) |
| `Vollkorn-MediumItalic.ttf` | wght 500 | 202 KB | the app's voice; no small caps in italic |

Subset: Basic Latin, Latin-1, Latin Ext-A/B, combining marks (U+0301 for stress), the **whole** Cyrillic block
U+0400–052F (+ the Cyrillic extension blocks), punctuation, currency (₽ €), letterlike (№), number forms, arrows,
math (− ≈ ± ×), geometric shapes; every OpenType layout feature kept; hinting dropped (phones render at 2–3×). The
script checks each file for `абв…я АБВ…Я іїєґў 0–9 U+202F U+00A0 U+2009 U+2212 ≈ ± × № ₽ € % « » „ “ — – · …`,
the features `tnum`, `locl` (+ `smcp`, `c2sc` in SemiBold), tabular Medium digits, weight class and names; exit 1 on a
failure. Port the character check into a `hz-ui` unit test over every role's font.

**Rubik has no arrows (→ ←) and no check marks (✓ ✕).** Never type them in Rubik text: use a Lucide icon
(`arrow-right`, `check`) or words («72 вместо 108», «было: …»).

Registration, as in `ll/design/mod.rs` (include the bytes, the iOS asset bug of gpui-mobile does not apply):

```rust
pub const UI_FONT: &str = "Rubik";      // text and every number
pub const BOOK_FONT: &str = "Vollkorn"; // headings, dish names, overlines, the app's voice
let fonts: Vec<Cow<'static, [u8]>> = vec![
    Cow::Borrowed(include_bytes!("../../assets/fonts/Rubik-Regular.ttf")),
    Cow::Borrowed(include_bytes!("../../assets/fonts/Rubik-Medium.ttf")),
    Cow::Borrowed(include_bytes!("../../assets/fonts/Vollkorn-SemiBold.ttf")),
    Cow::Borrowed(include_bytes!("../../assets/fonts/Vollkorn-MediumItalic.ttf")),
];
cx.text_system().add_fonts(fonts)?;
// Theme: font_family = UI_FONT, mono_font_family = UI_FONT (no system fallback on Android/web).
```

No synthetic bold or italic: every role names one of the four faces.

### 4.2 Roles

Sizes in pt (= gpui px on the phone). **Letter-spacing is 0 in every role** (gpui `TextStyle` has no tracking).
`(size, line_height)` tuples as in ll.

| Role | Face | Size / line | Features | Where |
|---|---|---|---|---|
| `DISPLAY` | Vollkorn SemiBold | 40 / 44 | — | «Хватит жрать» on login |
| `H1` | Vollkorn SemiBold | 28 / 34 | — | screen titles («Сегодня», «Нашлось на фото») |
| `H2` | Vollkorn SemiBold | 22 / 28 | — | sheet titles, dish name on S16/S21, empty-state titles |
| `H3` | Vollkorn SemiBold | 18 / 24 | — | dish name in a card, section titles in a screen |
| `OVERLINE` | Vollkorn SemiBold | 16 / 20 | `smcp`, `c2sc` | datelines and section labels; **source text lower case** («обед · 13:05–13:20 · 3 фото»), colour `ink3` |
| `ASIDE` / `ASIDE_S` | Vollkorn Medium Italic | 16 / 22 · 15 / 20 | — | the app's voice: AI replies, jokes, caveats, «Смотрю фото 2 из 2…» |
| `BODY` | Rubik Regular | 15 / 22 | — | text, list titles |
| `BODY_M` | Rubik Medium | 15 / 22 | — | emphasised list titles, meal names |
| `LABEL` | Rubik Medium | 14 / 18 | — | chips, values, field labels |
| `CAPTION` / `CAPTION_M` | Rubik Regular / Medium | 13 / 18 | — | secondary lines, meta, macro lines, axes (12 in chart SVG only) |
| `TAB` | Rubik Medium | 12 / 16 | — | tab labels, badges (the minimum size anywhere) |
| `BUTTON_L` / `_M` / `_S` | Rubik Medium | 17 / 22 · 16 / 20 · 15 / 20 | — | buttons 56 / 48 / 40 |
| `NUM_HERO` | Rubik Medium | 48 / 52 (38 / 42 for ≥ 4 digits in a plate ≤ 180) | tabular (baked) | plate centre, bank debt, wizard result, grams stepper |
| `NUM_L` | Rubik Medium | 28 / 32 | tabular | meal total, week average, admin counters |
| `NUM_M` | Rubik Medium | 20 / 24 | tabular | draft total, water, steps, key field |
| `NUM_S` | Rubik Medium | 18 / 22 | tabular | kcal in meal rows |

Small-caps fallback: at startup measure «обед» in `OVERLINE` with and without the features; if the widths are equal
(features ignored), switch `OVERLINE` to Rubik Medium 12 / 16 with `to_uppercase()` (no tracking). Both iOS (CoreText
`kCTFontFeatureSettingsAttribute`) and Android (cosmic-text `font_features`) apply features in gpui-mobile
`7548ebc4b2`, so this is insurance, not the plan.

Vollkorn's default figures are old-style: fine in headings («26 декабря», «Декабрь 2026»), **never used for data**:
every number a person compares (kcal, grams, ml, kg, times in lists) is Rubik.

### 4.3 Numbers and units

One formatter, `hz-core::format` (already in the repo), for UI, notifications and server messages:

- thousands: U+202F NARROW NO-BREAK SPACE — «1 840», «−10 666»; never for 4-digit years («2026»);
- number + unit: U+00A0 — «1 840 ккал», «250 мл», «84,1 кг», «41,80 €», «2 318,40 ₽»;
- minus: U+2212 «−128», plus sign for credits «+72»; decimal comma «1,25 л», «−1,4 кг»;
- approximations: «≈ 430» (≈, NBSP, number), «±90» (no space), «±0,8»;
- water: «750 мл» below a litre, «1,25 л» from a litre (`format::water`);
- units: ккал, г, мл, л, кг, км, мин, ч, шагов (plural forms via `format::count`);
- percent with NBSP: «15 %», «−15 %».

Dates and times: «сегодня, 13:20», «вчера, 21:40», «вт, 24 дек», «суббота, 26 декабря», ranges «13:05–13:20» (en
dash, no spaces); 24 h; leading zero in lists and datelines («08:40»), none in settings and sentences («9:00»).

### 4.4 Text scale and reflow

The system text size is read through a new bridge op `ui.text_scale` → `{"scale": 1.18}` (iOS
`UIContentSizeCategory` → 0,85 … 1,35, accessibility sizes up to 1,6; Android `Configuration.fontScale`) and an event
`text_scale_changed`. Every role's size and line height is multiplied (rounded to 0,5 pt); fixed heights of buttons,
chips, fields and rows grow with their text (min heights stay as specified). Reflow rules, from scale ≥ 1,2:

| Element | At ×1,0 | From ×1,2 |
|---|---|---|
| Macro meters on Today | 4 columns | 2 × 2 grid |
| Water + Movement cards | side by side | stacked |
| Draft action row | Подтвердить · Поправить · Не еда in one row | Подтвердить full width; Поправить · Не еда in a second row |
| Settings row value / trailing text | right-aligned | second line under the title |
| Answer chips, refinement chips | wrap | wrap (`flex_wrap`) |
| Plate | 200 | 240, `NUM_HERO` never below 48 × scale |
| Tab labels | 12 | 12 × scale up to 15, then icons only + a11y labels |

The board shows Today at ×1,0 and ×1,3 (PNG 10).

---

## 5. Space, layout, radii, elevation

**Grid of 4.** `S1 4 · S2 8 · S3 12 · S4 16 · S5 20 · S6 24 · S8 32 · S10 40 · S12 48`.

- Frame 390 × 844 pt; status bar 54; home indicator 34. Android uses the same layouts with its own insets.
- Screen margins: 16 for cards and lists, 20 for running text and onboarding. Card padding 12–16; gap between cards
  8–10; between sections 14 (overline section headers have 14 above, 6 below).
- Tab bar 84 = 50 + 34; dock 72 above it (10 + 52 + 10); sheet grab 8 from the top edge.
- Every touch target ≥ 44 × 44 (40-tall buttons and 36-tall chips get a 44 hit area by padding the hit box).

| Radius | pt | Where |
|---|---:|---|
| `R_XS` | 6 | skeleton lines, highlighted number backgrounds |
| `R_SM` | 10 | photo tiles ≤ 52, small icon tiles |
| `R_MD` | 12 | button S, photo tiles 56–72, inner segment 9 |
| `R_LG` | 14 | button M, fields, question panel, photo strip, icon tiles 44 |
| `R_XL` | 16 | button L, toast, Today draft row |
| `R_GROUP` | 18 | list groups |
| `R_CARD` | 20 | cards, draft cards |
| `R_SHEET` | 28 | sheets (top corners only) |
| `R_PILL` | h / 2 | chips, tags, badges, toggles, composer, avatar |

| Elevation | Light | Dark | Where |
|---|---|---|---|
| `SH0` | 1 px `line` border only | same | flat panels inside cards |
| `SH1` | `0 1 2 rgba(74,48,24,.07)` + `0 2 8 rgba(74,48,24,.05)` + 1 px `line` border | `0 1 2 rgba(0,0,0,.35)` + border | cards, groups |
| `SH2` | `0 2 6 rgba(74,48,24,.10)` + `0 12 28 rgba(74,48,24,.13)` | `0 2 6 rgba(0,0,0,.40)` + `0 12 28 rgba(0,0,0,.38)` | the plate, toasts, menus, floating photo buttons |
| `SH3` | `0 −8 32 rgba(40,24,12,.20)` | `0 −8 32 rgba(0,0,0,.55)` | sheets, the dock (upward) |
| `SH_BTN` | `0 2 6 rgba(150,45,20,.22)` | none | primary buttons, «+» key |

gpui: `.shadow(vec![BoxShadow { color, offset: point(px(0.), px(2.)), blur_radius: px(6.), spread_radius: px(0.), inset: false }, …])`;
an inset rule (the question panel's 3 px left stripe) is `BoxShadow { inset: true, offset: point(px(3.), px(0.)), .. }`
or a 3 px child div. No backdrop blur anywhere.

---

## 6. Icons

Lucide (ISC), stroke 2 (1,9 in the tab bar, 2,4–2,6 for checks and «+»), round caps and joins, one colour
(`text_color`). Sizes: 14 (in a tag), 16 (in a caption line, chip check), 18 (in a chip / small button), 20 (row icon,
button M), 22 (icon button), 24 (tab, back, «+»), 26–28 (tiles, empty states), 40 (plate illustration). Always inside a
44 × 44 hit area. Embedded with `include_bytes!`, `enum Ic` implementing `IconNamed`, a test that every file exists
(as in ll). Names as in current Lucide (2026): `trash` (not trash-2), `circle-question-mark`, `triangle-alert`,
`rotate-ccw-clock` (history).

Used: `activity`, `arrow-left`, `arrow-right`, `arrow-up`, `ban`, `bell`, `bike`, `calendar`, `camera`, `chart-column`,
`check`, `check-check`, `chef-hat`, `chevron-down`, `chevron-left`, `chevron-right`, `circle-check`,
`circle-question-mark`, `circle-x`, `clipboard-paste`, `clock`, `ellipsis`, `external-link`, `eye-off`, `file-text`,
`footprints`, `glass-water`, `heart`, `heart-pulse`, `hourglass`, `house`, `images`, `info`, `key-round`, `keyboard`,
`loader-circle`, `lock`, `log-in`, `log-out`, `megaphone`, `message-circle`, `mic`, `minus`, `moon`, `pencil`,
`person-standing`, `piggy-bank`, `plus`, `receipt`, `refresh-cw`, `rotate-ccw`, `scale`, `scan-eye`, `send`,
`send-horizontal`, `settings`, `share-2`, `sparkles`, `square-pen`, `sun-moon`, `target`, `trash`, `triangle-alert`,
`users`, `utensils`, `waves`, `wifi-off`, `x`.

Activity kinds (`ActivityKind.emoji` must not be rendered: no emoji font): walk `footprints`, walk_fast `footprints`,
run `person-standing`, bike `bike`, swim `waves`, stairs `activity`, elliptical `activity`, strength `activity`.

---

## 7. Motion

| Token | Duration | Curve | Used for | Reduce motion |
|---|---|---|---|---|
| `FAST` | 120 ms | ease-out | press state, chip select, check stamp «записано» | instant |
| `BASE` | 200 ms | ease-out | card collapse, scrim fade, AI reply appears (8 px up + fade) | opacity 120 ms |
| `SHEET` | 280 ms open / 200 ms close | `SpringAnimation` (damping 0,9, stiffness 300) | sheets | opacity 120 ms |
| `SCORE` | 600 ms | `ease_out_quint()` | plate arc grows to its new value; centre number rolls digit by digit | new value at once |
| `STAGGER` | 60 ms step | — | «Подтвердить все»: cards leave top to bottom | all at once |
| `PULSE` | 1,2 s, repeat | `ease_in_out` | skeleton of «ИИ считает»: opacity 1 → 0,5 → 1 | static skeleton |

Transitions:
- **Confirm a draft:** button → check (FAST); the card collapses in height and fades (BASE); toast in (BASE); on Today
  the arc grows and the odometer rolls (SCORE). Each digit is a 0–9 column in an `overflow_hidden` box one line tall,
  shifted by `with_animation`; digits are tabular so the width never jumps.
- **Plate on open:** the arc grows from 12 o'clock (SCORE); the hatched bite fades in after it (FAST); over target the
  arc colour cross-fades (BASE). **No shake, no haptic on going over target** — colour and the word «перебор» only.
- **Recognition:** skeleton pulses (PULSE); no moving shimmer gradients; a real upload fraction may show a 3 px bar.
- **Swipe past the threshold:** one light haptic tick, the ground under the card turns `good_tint` with «Подтвердить»
  (or `subtle` with «Не еда»); release before the threshold springs back (SHEET spring).
- Reduce motion comes from the bridge (`ui.reduce_motion`, iOS `UIAccessibility.isReduceMotionEnabled`, Android
  `ANIMATOR_DURATION_SCALE == 0`).

---

## 8. gpui map

| Need | gpui-pre 0.3.10 API |
|---|---|
| Layout | `div().flex().flex_col().gap(px(..))`, `.flex_wrap()`, `.min_w_0()` on text in rows |
| Fills, borders, radii | `.bg(Hsla)`, `.border_1()` / `.border_2()`, `.border_color`, `.border_dashed()` (Today draft row, collecting card), `.rounded(px(..))` |
| Gradient (2 stops max) | `linear_gradient(145., linear_color_stop(surface_raised, 0.), linear_color_stop(well, 1.))` (plate disc); photo scrim 180° |
| Hatching | `pattern_slash(warn, 2.2, 6.)` over a `warn_tint` quad / path (bank bite, bank day bars) |
| Shadows | `.shadow(vec![BoxShadow{..}])`, inset for the question rule |
| Rings and charts | `canvas(prepaint, paint)` + `PathBuilder::stroke(px(w))` with `arc_to`, `LineCap::Round`; dashed lines `PathBuilder::stroke(..).dash_array(&[px(5.), px(3.)])`; bars `window.paint_quad` |
| Text | `TextStyle { font_family, font_features: FontFeatures(vec![("smcp".into(),1),("c2sc".into(),1)]), font_size, line_height, .. }`, `.text_ellipsis()`, `.line_clamp(2)`, strikethrough for «было» values |
| Images | `img(source).object_fit(ObjectFit::Cover).rounded(..)`; thumbnails from `GetPhoto(max_edge 320)`, full from 1280 |
| Icons | `gpui_component::Icon::new(Ic::Check).size(px(20.)).text_color(..)` |
| Animation | `.with_animation(id, Animation::new(Duration::from_millis(600)).with_easing(ease_out_quint()), move \|el, t\| ..)`, `SpringAnimation` for sheets |
| Accessibility | `.role(accesskit::Role::..)`, `.aria_label`, `.aria_value`, `.aria_numeric_value`, `.aria_selected`, `.aria_toggled` |
| Keyboard | `gpui_mobile::show_keyboard` (numeric for grams, km), as in the ADR's workaround |

Nothing in the design needs backdrop blur, CSS filters, masks, transforms on divs, letter-spacing or text-transform.
(The icon's bite uses an SVG mask, but the icon is a prerendered asset, not drawn by gpui.)

---

## 9. Components

Sizes in pt. «Inner width» of a card in a 390 frame = 390 − 2 × 16 − 2 × 12 − 2 (border) = 332. Every component below
is a plain function returning a `Div` (as `ll/design/components.rs`), taking `Palette` and data.

### 9.1 Buttons

| Kind | Height / radius / text | Fill / text / border | Use |
|---|---|---|---|
| Primary L | 56 / 16 / `BUTTON_L` | `accent` / `accent_on`, `SH_BTN` | the screen's main action (onboarding, «Подтвердить · 517 ккал») |
| Primary M | 48 / 14 / `BUTTON_M` | same | sheets, dialogs |
| Primary S | 40 / 12 / `BUTTON_S` (44 tall inside cards) | same | card actions («✓ Подтвердить») |
| Dock primary | 52 / 16 / 17 | same, full width | «Подтвердить все · 2 · 983 ккал» |
| Secondary | as size | `surface` / `ink`, 1,5 px inset `line_strong` | «Поправить», «Повторить», «Открыть» |
| Tertiary | as size, padding 0 12 | transparent / `ink2` | «Не еда», «Не сейчас», «Начать с чистого листа» |
| Tint | as size | `accent_tint` / `accent_ink` | «Вставить», «Ввести ключ», Today draft «✓ ≈ 290» |
| Water | as size | `water_tint` / `water_ink` | «+250 мл» |
| Danger outline | as size | transparent / `bad_ink`, 1,5 px inset `bad_ink`, icon `trash` | the hold-to-delete button, «Удалить чек» in a dialog |
| Danger text | as size | transparent / `bad_ink`, icon `trash` | «Удалить», «Убрать из приёма», «Удалить аккаунт и данные» row |
| Icon button | 44 × 44, radius 22 | transparent or `subtle` / `ink2`, icon 22 | mic, «…», close (36 visual in sheets) |
| «+» key | 56 × 40, radius 14 | `accent` / `accent_on`, `plus` 24 stroke 2,4, `SH_BTN` | tab bar slot 3 |

Padding: L 0 20, M 0 20, S 0 10–14; icon 20 (S: 18) + gap 8 (S: 6). States: **pressed** `accent_pressed` (others:
`subtle_strong` behind); **disabled** `subtle` + `ink_disabled`, no shadow; **busy** the label is replaced by
`loader-circle` spinning (width locked, no jump); **focus** 2 px `focus` ring + 4 px `accent_tint` halo. A destructive
action never sits next to a tint button; it is the last item of its group and always carries the trash icon.

### 9.2 Tab bar and «+» key

84 tall (50 + 34 home area), `surface` fill (`tab`), 1 px `line` top border, padding 6 4 34. Five equal slots;
a tab = icon 24 (stroke 1,9) + gap 2 + `TAB` label; inactive `ink3`, active `accent_ink` (icon and label). Badge on
«Нашлось»: min 20 × 20, radius 10, `accent` fill, `accent_on` `TAB` text, padding 0 6, 2 px ring of the bar colour,
offset top −5 right −11; shows `open_count` (READY + NEEDS_ANSWER + FAILED), hidden at 0, «99+» above 99. The «+»
key sits in slot 3, top padding 3. a11y: tab = `Role::Tab` with label and «выбрано»; «+» = button «Добавить».

### 9.3 Dock

Sticky band directly above the tab bar (or the home indicator on pushed screens): `bg` fill, 1 px `line` top border,
`SH3`, padding 10 16; content: one full-width primary 52. Lists under it get bottom padding = dock + tab bar + 16 so
the last row can scroll clear. Shown on S13 only while ≥ 1 draft is confirmable; on S16 it carries the composer and
the actions (§10 S16).

### 9.4 Top bar and header

Top bar 44: back = `chevron-left` 24 + parent name `BUTTON_M` `accent_ink` (min width 88, hit 44); centred title
16/20 Medium `ink`; right slot min 88 (icon button «…» or step dots). Step dots (onboarding): 8 × 8 dots, gap 5,
`line_strong`; done = `accent` at 45 % opacity; current = 22 × 8 pill `accent`.
Header (root screens): `H1` + optional sub 14/20 `ink3`, padding 8 20 0; right element (avatar 40, «Таблица» link,
help icon) aligned to the top.

### 9.5 Card, group, list row

Card: `surface`, 1 px `line`, radius 20, `SH1`, padding 12–16. Group: radius 18, overflow hidden, rows separated by
1 px `line`. Row: min height 52 (two lines: 56), padding 0 16, gap 12: leading icon 20 `ink2` (or 40 avatar / 44–48
photo), title `BODY` `ink`, subtitle `CAPTION` `ink3`, trailing value `LABEL` `ink3` / toggle / `chevron-right` 18
`ink3`. Pressed: `subtle`. Danger row: icon + title `bad_ink`, no chevron. At text scale ≥ 1,2 the trailing value moves
under the title.

### 9.6 Chips, tags, badges, confidence

- **Answer chip** (AI question): 36 tall, radius 18, padding 0 14, `LABEL`; default `surface` + 1,5 px inset
  `line_strong`; **selected** `accent_tint` + 1,5 px inset `accent` + `check` 16 stroke 2,6 + `accent_ink` text;
  voice chip = 36 × 40 with `mic` 18. Rows wrap (`flex_wrap`, gap 6). a11y radio group.
- **Refinement chip** (`Draft.refinements`): 32 tall, radius 16, 13/18 Medium, `plus` 14 + text («хлеба больше»,
  «без сметаны»); tap = `ApplyRefinement(index)` → the card goes to PROCESSING.
- **Filter chip / spread option**: 50–52 tall two-line chip radius 14 («3 дня / −176»), selected as above.
- **Tag**: 24 tall, radius 12, padding 0 9, 12/16 Medium, optional icon 14; kinds: `good` («в норме»), `warn`
  («маловато», «нужен ответ», «банк −128», «долг»), `bad` («перебор 160», «закрыт»), `water` («1,25 л»), `acc`
  («ИИ пересчитал», «+1 фото»), `plain` («в калории не идёт», «админ»).
- **Confidence**: tag with three 5 px dots (gap 2; filled = opacity 1, empty 0,28) + word: 3 dots `good` «уверенно»,
  2 `warn` «примерно», 1 `bad` «наугад» (`Confidence` HIGH / MEDIUM / LOW). a11y reads only the word.
- **Badge**: see tab bar; in rows a static 20 × 20 badge before the chevron.

### 9.7 Toggle, segmented control, stepper, radio row

- Toggle 50 × 30, radius 15. On: `accent` fill, knob 24 `toggle_knob` with `0 1 3 rgba(60,20,5,.3)`, at x 23.
  Off: `surface` fill, 1,5 px inset `field`, knob 18 `field` at x 6 (state readable without colour: position and knob
  size). Disabled: 40 % opacity. a11y `Role::Switch` + `aria_toggled`.
- Segmented: `subtle` track radius 12 padding 3 gap 2; segments 36 tall radius 9, 14/18 Medium `ink2`; selected
  `surface` + `SH1` + `ink`. Periods (Неделя · Месяц · 3 мес · Полгода · Год), Неделя/Месяц (history), Пол, Километры/Минуты, Тема.
- Stepper (grams, km): two 56 × 56 round `subtle` buttons (`minus` / `plus` 26 stroke 2,4) around a 150-wide value
  (`NUM_HERO` + `LABEL` unit); long-press repeats (every 120 ms, step ×5 after 1 s); presets as chips under it.
- Radio row (PAL): row 50 with a 22 radio (off: 2 px inset `field`; on: `accent` with 6 px inner ring of
  `accent_tint`), selected row tinted `accent_tint`.

### 9.8 Fields

Text/number field 56 (52 in the wizard), radius 14, `surface`, 1,5 px inset `field`, padding 0 8 0 16, value
`NUM_M` for codes and numbers, unit `LABEL` `ink3` at the right. Focus: 2 px `focus` + 4 px `accent_tint` halo, caret
2 × 22 `accent`. Error: 2 px `bad`, trailing `circle-x` 20 `bad_ink`, message `LABEL` `bad_ink` under the field.
Success: `circle-check` 18 + `LABEL` `good_ink` under the field. Placeholder `ink3`.

Key field (S04): placeholder «XXXX-XXXX»; input upper-cased, dash inserted after 4, spaces/dashes ignored, Crockford
aliases folded (O→0, I/L→1) before `LinkTelegram`; «Вставить» tint button inside (clipboard; on paste the call fires).

### 9.9 Composer (correction by text or voice)

Pill, min 48, radius 24, `surface`, 1,5 px inset `field`, padding 0 4 0 16; placeholder «Поправить словами…» `ink3`;
trailing mic icon button 44. Typing: the mic becomes `arrow-up` send (40 round `accent`). Recording: 2 px inset
`accent`, red 9 px dot `bad` + timer `LABEL` + live level bars (3 px, `accent`), trailing send; release or tap send →
`Transcribe` (inline correction) or `SubmitVoice` (new draft). Max 15 min (server limit), auto-stop after 2 min
silence-free.

### 9.10 Sheet, scrim, dialog

Sheet: `surface`, top radius 28, `SH3`, padding 0 16 40, grab 40 × 5 radius 3 `line_strong` 8 from the top; title
`H2` + close icon button (36 visual, `subtle`). Opens with `SHEET` spring over a `scrim` (no blur); drag down or
scrim tap closes. Dialog (logout, discard): centred card radius 20, `surface_raised`, title `H3`, body `BODY`, buttons
stacked (primary or danger first, «Отмена» tertiary).

### 9.11 Correction thread

- The person's bubble: right-aligned, max 270, `accent_tint`, radius 16 4 16 16, padding 8 12; voice marker: no
  emoji — `mic` 13 + «голосом · 0:03» 13/18 Medium `accent_ink`, then the transcript `BODY`.
- The AI: 30 round avatar (`surface` + 1 px `line`, `chef-hat` 16 `accent_ink`) + bubble `subtle` radius 4 16 16 16,
  text in `ASIDE` (Vollkorn italic, the app's voice), max 300.
- Changed item row in the list above: `subtle` fill + 3 px left rule `accent` (an edit made by the person), subtitle
  «было: <s>сельдь слабосолёная</s>», old kcal struck in `ink3` before the new one. Stays until the draft is confirmed.
- Receipt footnote: a superscript «¹» after the item name and a `CAPTION` `ink3` line under the list: «¹ по чеку
  «Mix Markt», 22 дек — «Бородинский», 400 г» (from the agent's use of the purchase log).

### 9.12 Draft card (`Draft`, the core component)

Container: `surface`, 1 px `line`, radius 20, `SH1`, padding 12, vertical gap 10. Parts, top to bottom:

1. **Photos.** 2–3 photos: strip 92 tall (S16: 76), tiles of equal width, gap 4, outer radius 14, `ObjectFit::Cover`;
   more than 3: a `photo_chip` «+N» 24 tall at bottom-right of the last tile. 1 photo: «single head» — tile 84 × 84
   radius 14 on the left, the overline / title / confidence to its right. Compact states use 56 or 72.
2. **Meta row:** `OVERLINE` «обед · 13:05–13:20 · 3 фото» (meal type from the first photo's local hour like
   `MealType`; time = `captured_from`–`captured_to`; «только что» under 2 min) + confidence tag at the right.
3. **Title:** `H3`, `line_clamp(2)`, the proposal's `description`.
4. **Dish lines** (max 3 visible): name `BODY` 14/20 `ink2` with ellipsis · grams 13 `ink3` · kcal 14 Medium `ink`
   right-aligned in 40; with more than 3 items the third line is «ещё N · <names>» in `accent_ink` (tap opens S16).
5. **Totals:** `NUM_M` kcal + «ккал» `LABEL` `ink2`; «≈» before and «±90» after when confidence < HIGH; macro line
   `CAPTION` `ink3` right-aligned «Б 30 · Ж 24 · У 52 · Кл 10».
6. **Refinement chips** (optional, ≤ 3, from `Draft.refinements`).
7. **Question panel** (optional): `warn_tint`, radius 14, padding 12, gap 10, 3 px inset `warn` rule on the left;
   `chef-hat` 18 `warn_ink` + question `BODY` `ink` (the AI writes what is at stake: «От этого ±90 ккал»); answer
   chips with the **default preselected** (`DraftQuestion.default_option`, §14); caption `CAPTION` `ink2`:
   «Сейчас посчитано «на масле». Не ответишь — так и запишу.» Tapping the default = no-op; another chip =
   `AnswerDraftQuestion(option_index)` → PROCESSING; mic or free text = `AnswerDraftQuestion(-1, text)`.
8. **Actions:** `[✓ Подтвердить]` primary S, grows · `[Поправить]` secondary S (opens S16 with the composer focused)
   · `[Не еда]` tertiary S. 44 tall. At text scale ≥ 1,2: Подтвердить on its own row.
9. **Auto-confirm line** (only when the setting is on and `confident`): `clock` 15 + «Подтвердится само в 19:05 ·
   уверенный черновик» `CAPTION` `ink3`.

States (Draft.status → card):

| Status | Card | Actions | In «Подтвердить все» |
|---|---|---|---|
| local **collecting** (group not settled: < 20 min of silence) | dashed 1 px `line_strong` card on `bg`, no shadow; 48 tile + «2»; «Собираю ужин» / «2 фото · отправлю через 14 мин» | «Отправить» (secondary S): submit now | no |
| local **waiting for network** (upload queue, `REASON_STORAGE_UNAVAILABLE` too) | `bg` card; `wifi-off` + «3 фото ждут сети» / «Уйдут сами, как появится связь. На телефоне целы.» | «Повторить» (tertiary, `accent_ink`) | no |
| `QUEUED` | 56 tile at 55 %; `hourglass` + `ASIDE_S` «В очереди, начну через минуту…» | — («…»: Удалить) | no |
| `PROCESSING` | 72 tile at 55 % + count chip; `loader-circle` + `status_line` in `ASIDE_S` («Смотрю фото 2 из 2…»); «ИИ считает · ≈ 40 с» `CAPTION`; two skeleton lines pulsing | — | no |
| `READY`, confident | full card (1–9) | Подтвердить · Поправить · Не еда | yes |
| `READY` with question | full card with the question panel and the default chip selected | same | yes, **with the default answer** |
| `READY`, LOW confidence («наугад») | full card, conf tag `bad` | same | **no** (must be confirmed one by one) |
| `NEEDS_ANSWER` | 56 tile + title «Что в кружке?» + tag «нужен ответ»; question panel, no default; caption «В «Подтвердить все» не входит, пока нет ответа.»; **no kcal, no Подтвердить** | answer chips, mic, «Не еда» | no |
| `RECEIPT` | 52 receipt tile; «Чек записан» + tag «в калории не идёт»; «REWE · 23 позиции · 41,80 € · вчера, 18:12» | «Открыть» (S30) · «Понятно» (`RejectDraft(OTHER)`, hides the card) · «Удалить» danger text (`RejectDraft(delete_receipt=true)`) | no |
| `NOT_FOOD` (proposed by the AI) | 52 tile; «Похоже, не еда» + `agent_text` in quotes | «Скрыть» (`RejectDraft(NOT_FOOD)`) · «Это еда» (opens the composer: `AmendDraft`) | no |
| `FAILED` (server, after 3 attempts) | 56 tile; `circle-x` + «Сервер не ответил» `bad_ink` / «Три попытки не вышли. Фото целы — повторю по кнопке.» | «Повторить» (`RetryDraft`) · «Не еда» | no |
| STALE (`REASON_STALE_VERSION` on confirm) | card with a `warn_tint` banner «Черновик обновился — проверь» + 2 px inset `warn` border; changed numbers highlighted on `warn_tint`, old value struck | buttons re-enabled with the new version | yes, after a look |
| +1 photo (`AddPhotosToDraft`) | tag «+1 фото» + «ИИ пересчитал» | — | yes |
| EDIT (`EditMealWithText`, kind of a saved meal) | overline «правка приёма · обед 13:05», the request in quotes, old total struck → new | «Сохранить правку» · «Ещё» · «Не еда» | no |
| `CONFIRMED` | card collapses (BASE), toast «Записал обед · 553 ккал — Отменить» | toast | — |
| `REJECTED` | card collapses, toast «Не еда — убрал. Это фото больше не загружу — Вернуть» | toast | — |

**Order in the inbox:** section «ждут тебя» (NEEDS_ANSWER, FAILED) first; then per day («сегодня», «вчера», «чт, 24
дек») the drafts in meal-time order (earliest first), each day's in-flight ones (collecting, waiting for network,
QUEUED, PROCESSING) after that day's ready ones; section «без калорий» (RECEIPT, NOT_FOOD) last.

**«Подтвердить все»** (dock): READY drafts, including those with a question (with the default answer) and excluding
LOW confidence; never NEEDS_ANSWER, QUEUED, PROCESSING, FAILED, RECEIPT, NOT_FOOD or local items. Label «Подтвердить
все · N · X ккал» (X = Σ proposal kcal, «≈» if any is approximate). One `ConfirmDrafts` with the versions shown;
cards leave with STAGGER; one toast «Записал 2 приёма · 983 ккал — Отменить» (8 s). Partial failure: toast «Записал
2 · 1 не вышло — Повторить»; the failed card stays with a `bad_ink` line («Не записалось: черновик изменился, пока ты
смотрел.» — the server's Russian `ConfirmDraftResult.error`).

**Undo window:** the client holds `ConfirmDraft(s)` / `RejectDraft` locally for 6 s (one) or 8 s (all) and sends them
when the toast ends, when the app goes to the background, or on navigation away; «Отменить» / «Вернуть» simply
restores the card. If the process dies in the window the drafts are still open on the server — nothing is lost.
Actions from a notification (`confirm_all`) are sent at once; the next open shows the toast.

**Swipe:** right = Подтвердить (only for confirmable states), left = Не еда. Threshold 96 pt or 40 % of the width;
horizontal capture only if |dx| > 2·|dy| and |dx| > 24 pt before the list starts scrolling; disabled while the list
has scroll velocity; one haptic tick at the threshold. Buttons always remain (swipes are an accelerator, not the only
way).

**«…» menu** (top-right on S16, long-press on a card): «Разбить на дни» (S16 sheet: stepper 2–14 days, «Кастрюля
борща на 4 дня — по 612 ккал в день», `SetDraftSplit`), «Изменить время» (time picker → `ConfirmDraft.eaten_at`),
«Не моё» (`RejectDraft(NOT_MINE)`), «Уже записано» (`DUPLICATE`), «Удалить черновик» (`OTHER`).

### 9.13 Today draft row

In S17 under the formula line, one row per open draft captured today (READY or NEEDS_ANSWER, ≤ 3, then «ещё 2 в
«Нашлось» ›»): `surface`, 1,5 px **dashed** `warn` border (`border_dashed`), radius 16, padding 8 10; tile 44 radius
10; caption 13 Medium `warn_ink` «13:25 · черновик ждёт» / «16:40 · нужен ответ»; title `BODY_M` ellipsis; trailing
tint button S «✓ ≈ 290» (= `ConfirmDraft`, same undo toast) or secondary «Ответить» (opens S16). Not counted in the
plate until confirmed.

### 9.14 The plate

| Size | Ring | Where |
|---|---|---|
| 200 (240 at text ×1,2+) | 14 | S17 Today |
| 176 | 13 | S18 morning |
| 150 | 11 | component sheet |
| 128 | 10 | S24 day |
| 30 | 3 | S23 calendar «mini ring» (rim and arc only) |

Geometry: ring centre radius `r = size/2 − 11 − ring/2`; well diameter `size − 2·(11 + ring) − 14`; full rim =
**base norm** (`DayTargets.base_kcal`), or the effective target when the bank *added* (then a 2 px `ink2` tick marks
the base). Layers: disc (`linear_gradient(145°, surface_raised, well)`, `SH2`, inset 1 px `line`) → well (`well`,
inset 1 px `line`) → track circle `good_tint` → **bite**: the rim segment from `effective/base` to the end, drawn as a
ring path filled with `pattern_slash(warn, 2.2, 6)` over `warn_tint`, separated from the track by 2,5 pt notches in the
well colour at both ends → eaten arc from 12 o'clock clockwise, `LineCap::Round`, colour `good` while
eaten ≤ effective, `warn` up to +10 %, `bad` above (the arc covers the bite when it goes over).

Bite tag: pill `warn_tint` / `warn_ink` 12/16 Medium «банк −128», padding 3 8, 2 px ring of `bg`, centred at the
bite's mid-angle at radius `r + ring/2 + 20` (outside the disc). Shown when the cut is ≥ 20 kcal.

Centre (stacked, centred): `NUM_HERO` value; `LABEL` `ink2` word; `CAPTION` `ink3` line. States:

| State | Value | Word | Line |
|---|---|---|---|
| within | `remaining_kcal` «905» | «ккал осталось» | «1 067 из 1 972» |
| over ≤ 10 % | «+58» | «перебор» | «2 030 из 1 972» |
| over > 10 % | «+368» | «перебор» | «2 340 из 1 972» |
| morning (nothing eaten) | «2 100» (38/42) | «ккал впереди» | «пока ничего не съедено» |
| bank added | «1 040» | «ккал осталось» | «банк +140» |
| no targets | — | «нормы нет» | tint S «Задать» → S10 |

**Formula line** under the plate (tap → Bank): `CAPTION` `ink2`, centred, «2 100 − 200 банк + 72 прогулка = 1 972 на
сегодня ›» — base `ink2`, «− 200 банк» `warn_ink` Medium, «+ 72 прогулка» `good_ink` Medium (each Health credit
of the day named by its title), result `ink` Medium. Without bank: «норма 2 100 · банк пуст».

a11y: one element, `Role::Image`, label «Тарелка дня», value «Осталось 905 ккал из 1 972. Съедено 1 067. Банк минус
128, прогулка вернула 72».

### 9.15 Bank day bar

Row in S27: date `BODY_M` + right `CAPTION` «−200 +72 прогулка = 1 972»; under it a 10 tall radius 5 bar: track
`good_tint` = the base norm, the cut as a hatched end (`pattern_slash(warn, 2, 6)` over `warn_tint`) with a 2 pt
`surface` separator. Same picture as the plate's bite, unrolled.

### 9.16 Macro meters

Name `CAPTION_M` `ink2` (full word), value `LABEL` «66 / 151 г», bar 6 tall radius 4, track = the status `*_tint`,
fill = status colour; word only when there is something to say («маловато», «чуть больше», «перебор») in `CAPTION`
status ink, with `triangle-alert` 14 in the dense layout. Rules (server `DayLights`, the bot's logic): **protein, fiber**
are goals against the pace of the day 07:00–22:00 (`day_progress`): ≥ 90 % of expected → `good` («по графику»),
≥ 60 % → `warn` «маловато», less → `bad`; **fat, carbs** are budgets: ≤ 100 % → `good`, ≤ 115 % → `warn` «чуть
больше», above → `bad` «перебор». Today: 4 columns at ×1,0, 2 × 2 from ×1,2.

### 9.17 Water

Card on Today: `glass-water` 16 + «Вода» `CAPTION_M` `water_ink`; «1,25» `NUM_M` + « из 2,7 л» `CAPTION` `ink3`;
meter 6 `water` on `water_tint`; water button S «+250 мл» full width (`AddWater(250)`, toast «+250 мл · Убрать»).
S31 has a 12 tall meter and the pace line («К 14:00 по плану 1 260 — ты в графике.» / «… отстаёшь на 300 мл»).

### 9.18 Toast

Min 52, radius 16, `toast_bg` / `toast_fg`, `SH2`, padding 0 6 0 14; icon 20 (stroke 2,4); text 14/18 Medium (2
lines max); action 15/18 Medium `toast_act` in a 44 hit area. Position: 12 above the tab bar / dock / home area,
16 side margins. Under it a 3 px progress bar (`line` track, `ink3` fill) showing the time left of an undo window.
Durations: info 4 s, undo 6 s, «Подтвердить все» 8 s; error toasts stay until tapped. Queue: one at a time, newest
replaces older info toasts but never an undo toast.

### 9.19 Banners and empty states

Banner: radius 14, padding 10–12, icon 18–20 + text `CAPTION`/`BODY_M` + optional action `LABEL` `accent_ink`;
kinds: `subtle` (offline «Нет связи — показываю сохранённое в 13:40. Фото уйдут сами.»), `bad_tint` (server error
«Повар задумался: сервер не ответил. Фото целы. · Повторить»), `warn_tint` (consent missing, photo access missing),
`water_tint` (Health Connect missing). Empty state: plate illustration (porcelain disc with a 40 icon in the well),
`H2` title, `BODY` `ink2`, optional `ASIDE_S` joke. Skeleton: `subtle` blocks radius 6 pulsing (PULSE).

### 9.20 Charts

**Calories by day** (S25), canvas 326 × 176 inside a card: plot width 286 + right gutter 40 for values; bars =
plot / days − 2,4 wide, radius 1,5; up to `min(eaten, target)` `chart_bar`, the part above the target `chart_over` with
a 2 pt gap; **today** = dashed 1,5 `ink3` outline (not finished); **partial** day (< 50 % of the norm,
`BAR_STATE_PARTIAL`) = 1,5 `ink3` outline; **empty** = 2 pt dash `line_strong` on the baseline; grid at 1 000 and
2 000 `grid`; **target with the bank** = dashed step line 1,5 (5 3) `chart_target`; **maintenance** = dotted 1,5
(1,5 3,5) `chart_maint`; gutter labels `CAPTION` 12 `ink3` (2 471, 2 100, 1 000); x labels «27 ноя · 4 дек · 11
дек · 18 дек · сегодня». Long-press and drag scrubs: the column gets an `ink` 6 % background and a tooltip (`toast_bg`,
radius 7, 22 tall, 12 Medium `toast_fg`) «пт, 25 дек · 2 700 · +600». Weekly bars from 3 months on (`Report.weekly`).
Legend under the chart with words for every mark. «Не в счёте: 2 дня без записей и 1 неполный» line.

**Weight** (S26): canvas 326 × 150; ±10 % band polygon `chart_band`; estimate line 2 `chart_est` (cumulative
`(eaten − maintenance − burn)/7700` from the first weigh-in, the server's `Bar.cum_kg`); weigh-ins = 4,5 radius dots
`chart_scale` with a 2 pt `surface` ring; y labels 84 / 85 / 86 кг; a line under it «Сегодня по расчёту 84,2 кг · на
весах 84,1 кг» and the caveat in `ASIDE_S`.

**Table twin:** «Таблица» in the header switches every chart to rows («пт, 25 дек · перебор 600 · 2 700»); screen
readers get the rows.

### 9.21 Photos

Raster only (`img`), never text on a photo. Any label over a photo sits on an opaque `photo_chip` («1 / 3», «+2»,
lock). Floating buttons on a photo header are 44 `surface` circles with `SH2`. On the dark theme a 1 px `line`
border around tiles keeps dark photos from melting into the charcoal. Thumbnails: `GetPhoto(max_edge 320)` cached;
full: 1280. Placeholder while loading: `subtle` block radius as the tile.

---

## 10. Screens

Mock data everywhere (computed by `tools/data.py` with the bot's formulas): Saturday 26 December 2026, Berlin. Саша,
41, 180 cm, 84 kg, «лёгкий» ×1,4, «похудеть» −15 % → BMR 1 765, расход 2 471, норма **2 100** (Б 151 · Ж 63 · У 232,
клетчатка 29 г, вода 2,7 л). Yesterday 2 700 → перебор 600, carried this morning over 3 days at −200; a 25-minute
walk from Apple Health (active energy 85 × 0,85 = 72) repaid 72 of today's cut → today's target **1 972**; eaten 1 067
(сырники 430, капучино 120, обед 517) → **905 left**; debt in the bank 528.

Each spec: route · purpose · layout top → bottom · copy · states · API. «→» in this file means «opens / calls».

### S01 · Вход — `/login`
Full-bleed tablecloth illustration (raster, 390 × 400; light: cream gingham with borscht, сырники, coffee, bread,
salad; dark: charcoal gingham, same dishes), status bar dark glyphs on light. A `bg` sheet overlaps from y 356 with
top radius 28 and `SH3`, padding 28 20: `DISPLAY` «Хватит жрать»; `ASIDE` «Фотографируй еду как обычно — дневник
заполнится сам.»; two promise rows (40 round `subtle` icon + `BODY`): `images` «Сам находит еду в галерее»,
`check-check` «Ты только подтверждаешь черновики»; bottom: primary L full width «Войти» (`log-in`); `CAPTION` `ink3`
centred: «Откроется страница входа в браузере — Google, Яндекс или пароль — и вернёт сюда. Доступ по приглашению.»
States: busy (spinner in the button while the system browser is open); cancelled → toast «Вход отменён»; network
error → banner «Нет связи с сервером входа. Проверь интернет или VPN.» (Keycloak is not reachable from Russia without
a VPN — ADR risk). API: `AuthService.GetAuthConfig` → PKCE in `ASWebAuthenticationSession` / Custom Tabs → `GetMe`.

### S02 · Ждём доступа — `/access/pending`; S02b · Доступ закрыт — `/access/blocked`
Top bar right «Выйти». Plate illustration with `hourglass`; `H1` «Ждём, пока откроют доступ»; `BODY` `ink2` «Саша,
заявка у администратора — обычно он отвечает в тот же день. Как откроет, пришлю уведомление.»; card: `key-round`
«Есть ключ из Telegram?» / «Напиши боту «Хватит жрать» /app — ключ откроет доступ сразу и перенесёт дневник.» / tint
«Ввести ключ» → S04; bottom: secondary L «Проверить ещё раз» (`refresh-cw`, `GetMe`), `CAPTION` «Вошёл как sasha@… ·
Google». Polls `GetMe` on foreground; on approval: toast «Доступ открыт» → S03.
Blocked (`ACCESS_BLOCKED`, `REASON_BLOCKED`): `lock` 24 `bad_ink`, `H3` «Доступ закрыт», «Администратор закрыл
доступ. Если это ошибка — напиши ему; дневник никуда не делся.», secondary «Выйти». No retry button.

### S03 · Согласие на ИИ — `/onboarding/consent` (step 1 of 6)
App Store 5.1.2(i), ADR A16; required before any upload (`REASON_CONSENT_REQUIRED`). 56 tile `accent_tint` with
`scan-eye` 28; `H1` «Еду распознаёт ИИ»; `BODY` `ink2` «Чтобы посчитать калории, на сервер «Хватит жрать» и в Claude
(Anthropic) уходят:»; three rows: `camera` «Фото еды, чеков и весов» / «только те, что телефон сам узнал как еду, чек
или весы»; `message-circle` «Твои тексты и расшифровки голосовых» / «поправки, ответы на вопросы, «два яйца и тост»»;
`lock` «Больше ничего» / «остальные фото, контакты и место остаются на телефоне»; link `CAPTION_M` `accent_ink` «Как
Anthropic хранит данные — в политике ›» (`GetServerInfo.privacy_url`). Bottom: primary L «Согласен»
(`SetConsent(ai_photos=true)`), tertiary «Не сейчас», `CAPTION` «Без согласия ИИ не видит ни фото, ни текстов:
останутся вода, вес и движение.» Without consent the app runs in limited mode: the inbox and the «+» sheet show the
banner «ИИ не видит фото · Согласиться» (§9.19), photos stay queued locally, nothing is uploaded. Consent can be
withdrawn in Settings (→ `SetConsent(false)`, uploads stop).

### S04 · Переезд из Telegram — `/onboarding/telegram` (step 2; also Settings → Telegram)
`H1` «Переезд из Telegram»; `BODY` `ink2` «Всё, что записано в боте, переедет сюда: еда, норма, банк и чеки. Бот
продолжит работать.»; a `subtle` panel imitating the chat: my bubble «/app», the bot's bubble «Ключ для приложения:
7K3M-Q9PX» (`NUM_M`) / «Действует 15 минут, один раз.»; label «Ключ из бота»; key field (§9.8) with «Вставить».
Results under the field: valid → `good_ink` «Нашёл дневник «Саша»: 412 приёмов пищи с 3 марта, профиль, норма и
банк.» (`LinkPreview.telegram_name`, `telegram_meals`, `telegram_since`; **no receipt count — not in the API**); if
the app account already has data (`NEEDS_CONFIRM`): `info` «Из приложения туда переедут 3 приёма и 2 записи воды,
сделанные до привязки.» (`app_meals`, `app_water`, `app_activities`, `app_receipts`, zero counts omitted). `CAPTION`
`ink3` «Ключ одноразовый и живёт 15 минут. В боте ничего не удалится.» Bottom: primary L «Перенести данные»
(`LinkTelegram(code, confirm=true)`; busy «Переношу…»; success toast «Готово: 412 приёмов здесь»), tertiary «Начать с
чистого листа». Errors (`hz-reason`): `LINK_CODE_INVALID` «Ключ устарел или уже использован: он живёт 15 минут.
Попроси новый — /app в боте.»; `ALREADY_LINKED` «Этот Telegram уже привязан к другому аккаунту.»; rate limit
(`LIMIT`) «Слишком много попыток — подожди минуту.» The link `https://hvatit.siriusfrk.me/link?code=…` opens this
screen with the code filled in.

### S05 · Фото: автопоиск — `/onboarding/photos` (step 3; iOS and the Android `auto` flavor)
4 × 2 grid of 80 tiles (gap 8): food, receipt and scale photos with a `accent` check badge 22; cat, sunset, screenshot,
document dimmed to 55 % with a `photo_chip` lock badge. Legend `CAPTION` `ink3`: «✓ еда, чеки, весы — на сервер ·
остальное — здесь» (icons, not the ✓ glyph). `H1` «Еду в галерее найду сам»; rows: `scan-eye` «Смотрю фото на
телефоне, без интернета»; `check-check` «Записываешь ты: каждый приём ждёт твоего «Подтвердить»»; `calendar` «Начинаю
с сегодняшних снимков, старые не трогаю» (`AutoImport.since_ms`). iOS hint (`subtle` banner, `info`): «В окне iOS
выбери «Разрешить полный доступ»: с «выбранными фото» новые снимки не найдутся.» Bottom: primary L «Разрешить доступ
к фото» (`photos.request`), tertiary «Добавлять фото вручную» (auto-import off). Result `limited` / `denied` → S06.

### S06 · Фото: только выбранные — `/onboarding/photos/limited` (also a banner in S13)
Grid: 3 accessible tiles and 5 `subtle` placeholders with `eye-off`; `H1` «Видно только выбранные фото»; `BODY` «Ты
открыл 12 снимков. Новые фото еды туда не попадут — искать их будет негде.»; group: `settings` «Открыть настройки» /
«Фото, затем «Полный доступ»»; `images` «Выбрать ещё фото» / «поможет только с теми, что уже сняты»
(`photos.manage_limited`); `CAPTION` «Совсем без доступа тоже можно: камера, «Из галереи» и «Поделиться» работают и
так, просто без автопоиска.» Bottom: primary «Открыть настройки», tertiary «Продолжить вручную». Denied: same screen,
title «Доступа к фото нет», no «Выбрать ещё».

### S07 · Фото через «Поделиться» — `/onboarding/photos` (Android `play` flavor, ADR A13)
A share-sheet mock (1 photo · Галерея, targets: «Хватит жрать», Telegram, WhatsApp, Ещё). `H1` «Фото — через
«Поделиться»»; `BODY` «В версии из Google Play я не читаю галерею сам — так требуют правила магазина.»; rows: `camera`
«Сфотографируй в приложении — кнопка «+»»; `share-2` «Или поделись снимком из Галереи или Google Фото»; `images`
«Несколько фото сразу соберу в один приём». Primary «Понятно»; `CAPTION` «Автопоиск в галерее есть в версии с сайта
hvatit.siriusfrk.me.» No permission is requested (Photo Picker needs none).

### S08 · Здоровье — `/onboarding/health` (step 4)
App icon ↔ Health icon (64 tiles, arrows). `H1` «Подружимся со Здоровьем»; card with two columns, `OVERLINE` «запишу
туда»: «Еду: ккал, Б/Ж/У, клетчатку», «Воду» | «возьму оттуда»: «Вес», «Тренировки», «Шаги и активную энергию»;
rows: `piggy-bank` «Тренировки гасят долг в банке сами» / «засчитываю 85 % активной энергии»; `footprints` «Шаги —
только показать» / «норму движение не поднимает: обычная активность уже в ней, но в расчёт веса войдёт». Bottom:
primary «Подключить Здоровье» (`health.request` with `HealthSettings::all().scopes()`), tertiary «Не сейчас»,
`CAPTION` «В окне системы каждое разрешение — свой переключатель. На Android — Health Connect.» Android without
Health Connect (`needs_install`): the button reads «Установить Health Connect» and opens the store.

### S09 · Напоминания — `/onboarding/notifications` (step 5)
Two preview notifications in system style (app icon 30, title, time, body): «Обед? — Одно фото — и обед в дневнике.
Считать калории — моя работа.» (13:30); «Черновики ждут — Я разобрал фото: 2 черновика ждут твоего «да».» (18:00).
`H1` «Напомню без занудства»; group of toggles (the person picks **before** the OS prompt): `images` «Черновики ждут»
/ «в 12:00 и 18:00, если есть» on; `utensils` «Приёмы пищи» / «9:00 · 13:30 · 19:30, если ещё пусто» on;
`glass-water` «Вода» / «раз в 2 часа, только если отстаёшь» on; `moon` «Итог дня» / «21:30» on; `scale` «Утреннее
взвешивание» / «8:30» off (defaults of `ReminderSettings`). `CAPTION` «Ночью — тишина, 22:30–7:30. Время меняется в
настройках.» Primary «Разрешить уведомления» (`bell`; `notify.request`, then `notify.schedule`), tertiary «Без
уведомлений» (all off).

### S10–S12 · Норма — `/onboarding/targets/1…3` (step 6; also Settings → Профиль)
**S10 «Посчитаем норму»:** `BODY` «По формуле Миффлина — Сан Жеора, как в боте. Цифры видишь только ты.»; «Пол»
segmented «Мужской / Женский» + `CAPTION` «От пола зависит формула расхода.»; «Возраст» (лет) and «Рост» (см) fields
side by side; «Вес» (кг) field; row with toggle «Брать вес из Здоровья» / «норма пересчитается сама после взвешивания»
(`Profile.weight_from_health`). Validation messages from the server, in «ты» (§13.3): «Рост — от 100 до 250 см.»,
«Вес — от 30 до 300 кг.», «Возраст — от 10 до 100 лет.» Primary «Дальше».
**S11:** `H2` «Сколько двигаешься?» — radio rows with the word, the factor and an example: «Сидячий ×1,2 — офис, мало
хожу», «Лёгкий ×1,4 — прогулки, 1–2 тренировки в неделю», «Средний ×1,55 — 3–4 тренировки», «Высокий ×1,725 — почти
каждый день», «Очень высокий ×1,9 — физическая работа или спорт»; `H2` «Что хочется?» — chips «Похудеть мягко −10 %»,
«Похудеть −15 %», «Похудеть быстро −25 %», «Держать вес», «Набрать +10 %». Primary «Посчитать» (`PreviewTargets`).
**S12 «Твоя норма»:** `OVERLINE` «твоя норма»; `NUM_HERO` «2 100» + `H3` «ккал в день»; formula card `CAPTION`: «Обмен
1 765 × 1,4 (лёгкий) = расход 2 471» / «Расход 2 471 − 15 % (похудеть) = **2 100 ккал**»; card Б 151 г («1,8 г на кг»)
· Ж 63 г («27 % ккал») · У 232 г («остальное»); card Клетчатка 29 г («14 г на 1 000 ккал») · Вода 2,7 л («33 мл на
кг»); group: `square-pen` «Задать вручную» / «ккал и Б/Ж/У своими числами» (→ sheet with four numeric fields,
`SetManualTargets`; note «Мастер потом заменит ручные цифры»), `clock` «Часовой пояс» / «Берлин, UTC+1 · как на
телефоне» (`UpdateMe.timezone`; list of the bot's zones + «как на телефоне»); `ASIDE_S` «Пересчитать можно в любой
момент — в профиле.» For «Похудеть быстро» add `CAPTION` `warn_ink` «Не дольше 8 недель подряд.» Primary «Сохранить и
начать» (`UpdateProfile`). Skipped automatically when the Telegram import brought a profile (`Me.targets_set`).

### S13 · Нашлось на фото — `/inbox` (tab 2)
Header `H1` «Нашлось на фото», sub «из 11 новых снимков еда на 6 · 3 черновика» (client scan stats + `open_count`).
List (padding 4 16, bottom inset dock + tab bar): sections and order per §9.12; mock: section `OVERLINE` «сегодня · по
времени»: READY with question «Сырники со сметаной и малиной» (08:40, 1 photo, «примерно», ≈ 430 ±90, question «Сырники
жарили на масле или пекли в духовке? От этого ±90 ккал.», default «На масле»); READY «Борщ, бутерброд с сельдью,
салат» (13:05–13:20, 3 photos, «уверенно», 553, Б 30 · Ж 24 · У 52 · Кл 10); PROCESSING «только что · 13:22»
«Смотрю фото 2 из 2…» «ИИ считает · ≈ 40 с». Dock: «Подтвердить все · 2 · 983 ккал» (`check-check`).
Banners at the top when relevant: no consent, photo access limited/denied, offline. Loading: three skeleton cards.
Empty: S15. Error: banner «Сервер не ответил. Показываю сохранённое.» with «Повторить».
Data: `WatchDrafts` stream (snapshot then changes; heartbeat 30 s; on `UNAUTHENTICATED` refresh and resubscribe),
`ListDrafts` on pull-to-refresh; local queue for collecting / uploading items (`hz-core` storage). ETA = median of the
last 10 processing durations on this device, default 40 s.

### S14 · Нашлось: другие состояния (same route, evening)
Mock at 20:10, header sub «2 ждут тебя · 2 в пути»: section «ждут тебя»: NEEDS_ANSWER «Что в кружке?» (16:40, options
«Кофе с молоком», «Какао», mic, «Не еда»), FAILED «Сервер не ответил» (ужин 19:30, «Повторить», «Не еда»); section «в
пути»: collecting «Собираю ужин · 2 фото · отправлю через 14 мин» («Отправить»), waiting «3 фото ждут сети» («Повторить»).
No dock (nothing confirmable). The board PNG 03 draws every other status.

### S15 · Всё подтверждено (same route)
Header sub «галерею проверил в 21:38». Card: plate illustration 112 with `check-check`, `H2` «Всё подтверждено»,
`BODY` «Новые фото еды появятся здесь сами. Если что-то не нашлось — «+» внизу.», `ASIDE_S` «Котики и скриншоты
остались на телефоне.» Section «без калорий»: RECEIPT and NOT_FOOD cards (they wait until dismissed). Toast «Записал
ужин · 640 ккал — Отменить» with its progress bar.

### S16 · Черновик и поправка — `/inbox/draft/:id`
Top bar «‹ Нашлось» · «Черновик» · «…» (§9.12 menu). Strip 76; meta `OVERLINE` «обед · сегодня, 13:05–13:20» + tag
«ИИ пересчитал»; `H2` «Борщ, бутерброд с индейкой, салат»; «517 ккал» `NUM_M` + macro line; group of items (rows 42,
tap → grams sheet S22 variant for drafts): Борщ с говядиной 350 г 245 · Сметана 15 % 30 г 48 · Хлеб бородинский¹
60 г 125 · **Индейка запечённая 50 г <s>108</s> 72** (changed row §9.11, «было: сельдь слабосолёная») · Огурцы и
помидоры 140 г 27; footnote «¹ по чеку «Mix Markt», 22 дек — «Бородинский», 400 г»; thread: my voice bubble «Это была
индейка, а не сельдь» (голосом · 0:03), the AI in italic «Понял, индейка. Бутерброд теперь 72 вместо 108, весь обед —
517 вместо 553, белка на 4 г больше.» Bottom band (`bg`, top hairline, padding 10 16 40): composer «Поправить
словами…» + mic; row: tertiary L «Не еда» + primary L «✓ Подтвердить · 517 ккал» (grows).
While the AI re-runs: the items fade to 55 %, `ASIDE_S` «Пересчитываю…» in the AI bubble, buttons disabled.
API: `AmendDraft(version, text)` / `Transcribe` → `WatchDrafts` update; confirm `ConfirmDraft(id, version)`.

### S17 · Сегодня — `/today` (tab 1)
Header `H1` «Сегодня», sub «сб, 26 декабря» (tap → S23), avatar 40 «С» (→ S32). Unread announcement: a `subtle` banner
on top «Новости: …» with close (`ListAnnouncements(after_id)`). Plate 200 (§9.14) with the bite tag «банк −128»;
formula line «2 100 − 200 банк + 72 прогулка = 1 972 на сегодня ›»; draft rows (§9.13) «13:25 · черновик ждёт · Эклер
и чай с лимоном · ✓ ≈ 290»; macro card (4 meters: Белки 66 / 151, Жиры 46 / 63, Углеводы 93 / 232, Клетчатка 12 / 29);
two cards: water («1,25 из 2,7 л», «+250 мл») and movement (`heart-pulse` «Движение», «6 480 шагов», «Прогулка 25
мин погасила 72 ккал долга», «из Здоровья, 10:05» — steps and active energy are display only); `H3` «Съедено» + link
«История»; meal rows (48 photo, name, «08:40 · завтрак», kcal): Сырники со сметаной 430 · Капучино 120 · Борщ,
бутерброд с индейкой, салат 517. Optional at the end when ≥ 300 kcal left: row «Что приготовить на 905 ккал? ›»
(RecipeService, v1.1). Pull to refresh.
States: morning before the carry decision → S18; no targets → plate «нормы нет · Задать»; nothing eaten → morning
plate + card «Завтрак ещё впереди / Сфотографируй тарелку — остальное посчитаю сам. Фото из галереи найдутся и без
тебя.»; offline → banner + cached day (`hz-core` keeps the last `Day`). A Health credit appearing while open → toast
«Прогулка 25 мин погасила 72 ккал долга — Отменить» (undo = `DeleteActivity` + local exclusion of its `external_id`).
API: `GetDay` (targets, totals, lights, `carry_offer`, `open_drafts`, steps), `ListDrafts` for the rows.

### S18 · Утро: перенос вчерашнего (Today with `GetDay.carry_offer`)
A card on top (inset 3 px top `warn` rule): `OVERLINE` «вчера, пт 25 декабря» + tag «перебор 600»; `H3` «Ужин у друзей
удался — бывает»; `CAPTION` «2 700 из 2 100 ккал. Разложить 600 на следующие дни? Норма станет ниже, пока не вернёшь —
тренировки вернут часть сами.»; three option chips «2 дня / −300 в день», «3 дня / −200 в день» (default
`CarryDefaultDays`), «5 дней / −120 в день»; primary S «Разложить на 3 дня» (`ApplyCarry(spread_days)`), tertiary
«Не переносить» (hides the card for today; nothing is carried). Below: plate 176 «2 100 ккал впереди», `CAPTION` «норма
2 100 · банк пока пуст», breakfast prompt card.
Variants (PNG 02): **deficit** «Недобор 640 ккал / Добавлю не больше 525 — это 25 % нормы: пропущенный обед не повод
для пира.» → «Добавить на 3 дня · +175» / «Не надо» (`capped_from_kcal`); **incomplete day** (`CARRY_SKIP_INCOMPLETE_DAY`)
— no card, a line in Bank «Вчера одна запись — похоже, день записан не полностью: недобор не переношу.»; within
tolerance / already carried / no entries — no card. After applying: toast «Разложил 600 на 3 дня — по −200 · Изменить»
(→ S27 spread).

### S19 · Что добавим? — sheet over the current tab
`H2` «Что добавим?» + close. 2 × 2 tiles (`bg`, 1 px `line`, radius 18, padding 14; 44 tile `accent_tint` with icon
22): `camera` «Сфотографировать» / «до первой ложки» (system camera → `UploadPhoto` + `SubmitPhotoGroup(origin
CAMERA)`), `images` «Из галереи» / «если что-то не нашлось» (`photos.pick` → GALLERY), `keyboard` «Написать» /
«два яйца и 50 г хлеба» (text sheet), `mic` «Наговорить» / «голосом, как в Telegram» (S20). Group: `rotate-ccw`
«Повторить: как вчера утром» / «Овсянка с черникой и кофе · 376 ккал» (the most recent meal of the same meal type;
`SubmitText` with its description and items → a READY draft) · `receipt` «Чек из магазина» / «в покупки, не в калории»
(camera or PDF → receipt draft / `AddReceipt`). Water row: «Вода» + water buttons «+250», «+330», «+500 мл». Footer
`CAPTION` `sparkles` «Фото еды из галереи и так найдутся сами.» (play flavor: «Поделиться фото из любого приложения
тоже можно.»). After any action the sheet closes with a toast «Отправил — черновик появится в «Нашлось»».
**Text sheet:** `H2` «Напиши, что съел»; composer (multi-line, 3 lines visible) with placeholder «на обед тарелка борща
и два куска хлеба»; chips «сейчас» / «другое время» (time picker → `SubmitText.eaten_at`); primary «Отправить».

### S20 · Наговорить — sheet
`H2` «Наговори, что съел» + «Отмена»; transcript panel (`subtle`, radius 14, min 96) with the live text and caret,
`CAPTION` «расшифровываю на сервере, текст можно поправить»; recording row: red dot + «0:06» + level bars; `info`
«Можно назвать время: «вчера в восемь вечера».»; buttons: secondary L «Заново» (`rotate-ccw`), primary L «Отправить»
(`arrow-up`) → `SubmitVoice` (or `SubmitText` if the transcript was edited). Mic permission primer on first use:
«Нужен микрофон, чтобы наговорить еду. Запись уходит на сервер для расшифровки и не хранится.»

### S21 · Приём пищи — `/meal/:id`
Photo header 300 tall full-bleed (`ObjectFit::Cover`, swipe between photos, `photo_chip` «1 / 3»), `photo_scrim`
behind light status-bar glyphs; floating 44 `surface` buttons: back and «…» (Изменить время · Разбить на дни ·
Удалить приём). Content sheet `bg` from y 232, top radius 24, padding 18 16: `OVERLINE` «обед · сб, 26 декабря,
13:05»; `H2` title + `NUM_L` «517» / «ккал»; macro line + confidence tag; items group (rows 48 with chevrons → S22);
footnote; `CAPTION` `heart` «Записано в Здоровье · вода с борщом +250 мл»; composer «Поправить словами…» →
`EditMealWithText` → an EDIT draft shown inline (old total struck, new one, «Сохранить правку»). Delete: danger text in
the menu → toast «Удалил обед · 517 ккал — Вернуть» (re-create is not in the API: undo = delayed `DeleteMeal`, 6 s).
States: loading → skeleton; photo failed → `subtle` block with `image` icon.

### S22 · Граммы — sheet over S21 / S16
`H2` item name + close; `CAPTION` «144 ккал на 100 г · Б 26 · Ж 4 · оценка ИИ» (source: model / Open Food Facts /
поправлено тобой); stepper 100 г (step 5 g, long-press repeats); preset chips 30 / 50 / 75 / 100 / 150 г; before/after
card «было 50 г · 72 ккал» → «станет 100 г · 144 ккал / Б 26 · Ж 4 · обед 589»; danger text L «Убрать из приёма»
(`trash`) + primary L «Сохранить» (`UpdateMeal(items)` — totals recomputed from items on the server).

### S23 · История — `/history`
Top bar «‹ Сегодня» · «История»; segmented «Неделя / Месяц». Week summary card: `OVERLINE` «неделя · 19–25 декабря»;
`NUM_L` «2 090» + «ккал в день в среднем»; `CAPTION` «В норме 5 из 6 дней · 1 день без записей · вода 2,3 л в день ·
движение 3 раза». Month card: `H3` «Декабрь 2026» + chevrons; weekday row «пн … вс»; 7-column grid of 42-tall cells:
the day number in a 30 mini ring (§9.14 30/3): `good` ≤ target, `warn` ≤ +10 %, `bad` above, dashed `ink3` partial,
plain track empty, today in `accent_ink`; legend «в норме · до +10 % · перебор · не всё записано». Week mode: 7 rows
«пт, 25 дек · 2 700 · перебор 600». Tap a day → S24. API: `ListDays(from, to)`.

### S24 · День — `/day/:date`
Top bar «‹ История» · «пт, 25 декабря». Card: plate 128 (state by the day: «+600 перебор»), `NUM_L` «2 700» «из 2 100
ккал», macro line, tag «перебор 600»; bank card `piggy-bank` «Перебор разложен на 3 дня по −200 — сегодня, завтра и в
пн.» + link «Банк»; meal rows (Овсянка с черникой и кофе 376, Гречка с курицей и огурцом 612, Эклер и чай 290, Ужин у
друзей: утка, салаты, торт 1 422); water and steps line; secondary «Добавить в этот день» (`plus`; text sheet with
`eaten_at` on that date). API: `GetDay(date)`.

### S25 · Графики: калории — `/charts` (tab 4)
Header `H1` «Графики» + link «Таблица»; segmented periods «Неделя · Месяц · 3 мес · Полгода · Год» (`Period` WEEK,
MONTH, QUARTER, HALF_YEAR, YEAR; 2–3 weeks and 2 months reachable from «…» if wanted). Summary card: `OVERLINE` «27
ноября — 26 декабря · по расчёту»; `NUM_HERO` 40 «−1,4 кг» + `LABEL` «±0,8»; right «на весах −1,5 кг»; `CAPTION` «В
среднем 2 061 ккал в день при расходе 2 471: дефицит 10 666 ккал за 26 дней.» Chart card «Калории по дням» + hint «удержи
и веди» (§9.20), legend, «Не в счёте: 2 дня без записей и 1 неполный (меньше половины нормы).» Empty: «Пока нет ни одного
законченного дня — первый столбец появится завтра утром.» No profile: card «Чтобы оценить вес, заполни профиль ·
Заполнить профиль». API: `GetReport(period)` (+ `weights`).

### S26 · Графики: вес и таблица (S25 scrolled)
Card «Вес» with legend «расчёт ±10 %» / «весы»; chart (§9.20); line «Сегодня по расчёту 84,2 кг · на весах 84,1 кг»;
`ASIDE_S` «Это расчёт, а не весы: расход живого человека бывает на 10 % выше или ниже — итог сдвинется на 0,8 кг.»
Section «По дням» + «то же, что на графике»: rows «пт, 25 дек · перебор 600 · 2 700», «чт, 24 дек · в норме · 1 960»…
Weight entry: «…» → «Записать вес» (sheet with a stepper, `AddWeight(update_profile)`).

### S27 · Банк — `/bank` (tab 5)
Header `H1` «Банк» + help (`circle-question-mark` → explainer sheet: «Перебор снижает норму следующих дней, недобор —
поднимает (не больше 25 % нормы). Тренировки из Здоровья гасят долг сами. Норму движение не поднимает.»). Card:
`OVERLINE` «в банке» + tag «долг»; `NUM_HERO` «−528» + `H3` «ккал»; `ASIDE` «Вчера перебор 600 — бывает. Разложили на
3 дня по −200, прогулка из Здоровья уже вернула 72.» Group of day rows (§9.15): «сегодня · −200 +72 прогулка = 1 972»,
«вс, 27 дек · −200 = 1 900», «пн, 28 дек · −200 = 1 900», «вт, 29 дек · обычная норма · 2 100». «Разложить заново» +
«поровну с сегодня»: option chips «3 дня / −176», «5 дней / −106», «7 дней / −75», «14 дней / −38»
(`PreviewSpread`); secondary full «Разложить на 5 дней · −106 в день» (`SpreadBank`). «Или погасить движением» +
link «Записать» (S28): rows Ходьба 14 км · 2 ч 50 мин, Бег 7,9 км · 53 мин, Велосипед 22 км · 1 ч 13 мин
(`burn_equivalents`). «Засчитано из Здоровья»: rows «Прогулка 25 мин · 2,1 км · −72» with «…» → «Не засчитывать».
Empty bank: plate illustration, «Банк пуст — норма обычная: 2 100 ккал.»

### S28 · Записать тренировку — sheet over S27
`H2` «Записать тренировку»; kind chips (wrap): Ходьба · Быстрая ходьба · Бег · Велосипед · Плавание · Лестница ·
Эллипс · Силовая (`ListActivityKinds`); segmented «Километры / Минуты» (or «Этажи» for stairs); stepper «5 км · ≈ 33
мин»; quote card (`QuoteActivity`, live): «330 ккал движения — это −330 долга, останется 198.» / `CAPTION` «Чистый
расход сверх покоя × 0,85: обычная активность уже в норме.»; chips «На весь долг · 7,9 км» (`to_clear_debt`),
«сейчас» (time); primary «Записать» → `LogActivity` → toast with the server message without emoji («−330 долга.
Осталось долга 198 ккал.»). No debt: quote says «Долга нет — запишу в расчёт веса, норма не меняется».

### S29 · Чеки и покупки — `/receipts`
Top bar «‹ Настройки» · «Чеки и покупки»; `CAPTION` «В калории не идут — по ним я узнаю твой хлеб и йогурт, когда
пишешь «кусок хлеба».»; section by month; rows 72: receipt thumbnail 44, «REWE · 41,80 €», «чт, 24 дек · 23 позиции ·
фото», `good_ink` «КБЖУ нашёл: 18 из 21 съедобной»; currency as printed («2 318,40 ₽»). Row «Добавить PDF или список
покупок» (`AddReceipt`). Composer for fixes across all receipts: «Что не так? «сельдь — это индейка»»
(`FixReceiptsByText`). Empty: «Чеков за последний месяц нет. Сфотографируй чек или пришли PDF — я разберу его на
позиции и буду понимать, какой продукт ты имеешь в виду.» API: `ListReceipts(days 30)`.

### S30 · Чек — `/receipts/:id`
Top bar «‹ Чеки» · store · «…»; header: thumbnail 56, `NUM_L` «41,80 €», «чт, 24 декабря, 18:12 · 23 позиции,
съедобных 21»; enrichment card `sparkles` «КБЖУ по реальным товарам — 18 из 21: база продуктов 11, сайты 4,
поправлено тобой 1, оценка 2.»; line rows 64: readable name, raw name in quotes + quantity and price, right «208
ккал/100 г» + source tag (Open Food Facts · сайт товара · поправлено тобой (`acc`, row marked like §9.11, old name
struck) · оценка — проверь (`warn`)); not-food lines in `ink3` «не еда»; «Все 23 позиции ⌄»; composer «огурцы — это
корнишоны»; danger text «Удалить чек» (dialog → `DeleteReceipt`, toast «Чек удалён — 23 позиции из журнала покупок»).
Tap a line → sheet with name, per-100 g fields and «не еда» toggle (`EditReceiptItem`).

### S31 · Вода — `/water`
Top bar «‹ Сегодня» · «Вода»; card: `NUM_HERO` «1 250» + `LABEL` «из 2 700 мл» + `LABEL` `water_ink` «46 %»; meter 12;
pace line `circle-check` «К 14:00 по плану 1 260 — ты в графике.»; water buttons «+250», «+330», «+500 мл», pencil
(custom amount sheet, 10–5 000 мл); «Сегодня выпито» + link «Убрать последний» (`UndoLastWater`); rows: icon, title,
«13:05 · из обеда», amount (meal-linked water cannot be deleted here: «удалится вместе с обедом»); `CAPTION` «Норма — 33
мл на кг веса. Чай и суп считаются; вода из Здоровья приходит сама.» Goal reached: tag «норма выполнена».

### S32 · Настройки — `/settings`
Top bar «‹ Сегодня»; `H1` «Настройки»; profile row (avatar, «Саша · норма 2 100 ккал», «180 см · 84 кг · 41 год ·
похудеть −15 %» → S10–S12); `OVERLINE` «напоминания»: row → S33; «фото и черновики»: toggle «Искать еду в галерее» /
«на телефоне; наружу — только еда, чеки и весы» (off → auto-import stops; play flavor: row hidden), toggle
«Подтверждать уверенные сами» / «через 6 часов, если не трогал» (`UpdateMe(auto_confirm_set, hours)`; on → sheet with
«через 2 / 6 / 12 / 24 ч»; default off), row «Здоровье» (→ sub-screen with five toggles: еда, вода → туда; вес,
тренировки, шаги и активная энергия → оттуда; «Брать вес из Здоровья»), row «Согласие на ИИ» (→ S03 text with
«Отозвать»), row «Чеки и покупки» (→ S29); «приложение»: «Тема» segmented «Авто · Светлая · Тёмная», «Telegram» /
«привязан @sasha · 412 приёмов перенесено» (→ S04; unlinked: «Перенести дневник из бота»), «Админ: люди и
объявления» with badge (only `Me.is_admin`); group: `log-out` «Выйти» (dialog «Выйти? Фото на телефоне и черновики на
сервере останутся.» → clears tokens and `forget_person`), danger row «Удалить аккаунт и данные» (→ S34); footer «Хватит
жрать 1.0 (42) · Политика конфиденциальности».

### S33 · Напоминания — `/settings/reminders`
Master toggle «Напоминать»; «приёмы пищи» + «если ещё не записано»: rows with a time chip and a toggle (Завтрак 9:00,
Обед 13:30, Ужин 19:30), «+ Добавить время» (label + time); «и ещё»: «Вода» / «раз в 2 часа, 10–20, только если
отстаёшь»; «Утреннее взвешивание» / «8:30 · не напомню, если вес уже есть»; «Итог дня» / «21:30»; «Черновики ждут» /
«12:00 и 18:00, если есть неподтверждённые»; «тишина»: «Ночью не беспокоить» 22:30–7:30. Every change re-plans
(`reminders::plan` → `notify.schedule`). Notifications denied: banner «Уведомления выключены в системе · Открыть
настройки».

### S34 · Удалить аккаунт — `/settings/delete`
`H1` «Удалить аккаунт?»; «Удалится всё, и вернуть не получится:»; rows with icons: «412 приёмов пищи, вода, движение и
вес», «1 263 фото на сервере и 38 чеков», «Профиль, норма и банк»; `bad_tint` warning (only when `telegram_linked`):
`triangle-alert` «Дневник в Telegram тоже удалится / Он привязан к этому аккаунту: бот начнёт с нуля.»; `CAPTION` «Фото
на телефоне и в Здоровье останутся. Вход через Google или Яндекс тоже останется — он общий для других приложений.»
Bottom: **hold-to-delete** danger outline L «Удерживай, чтобы удалить» — 2 s, a `bad_tint` fill grows left → right
(`with_animation`), release early cancels; with VoiceOver/TalkBack a double tap opens a confirm dialog «Удалить
навсегда?» instead; tertiary «Оставить всё как есть». On success: `DeleteAccount(confirm=true)` → sign-out → S01 with
toast «Аккаунт удалён». Web alternative: `https://hvatit.siriusfrk.me/delete-account`.

### S35 · Админ: люди — `/admin/users` (only `is_admin`)
Counters card «14 людей · 9 активны за неделю · 2 ждут» (`ListUsers`, counters only, never meals or photos); section
«ждут доступа»: rows 62 (avatar, name, «@lena_k · из Telegram · вчера, 21:14») with two 44 icon buttons: `check` on
`good_tint` (`SetAccess(APPROVED)`) and `x` outline (`SetAccess(BLOCKED)`), each with undo toast; section «все» +
«только счётчики, не еда»: rows with «приложение + Telegram · 26 приёмов за неделю» and an access tag («админ»,
«доступ», «закрыт»); tap → sheet «Открыть доступ / Закрыть доступ». System card `activity` «Сервер в порядке · ИИ:
Claude · очередь: 1 черновик · фото: хранилище доступно» (`GetSystemStatus`; failures in `bad_ink`).

### S36 · Админ: объявление — `/admin/announce`
Text field (multi-line, focus); section «так увидят» with the in-app banner preview (`megaphone`, «Новости · сегодня»);
toggle «И в Telegram» / «8 человек ещё в боте»; primary L «Отправить 14 людям» (`PublishAnnouncement(text, telegram)`;
result toast «Отправил: 14 в приложении, 8 в Telegram» or «… 1 не дошло»), tertiary «Отмена».

### S37–S39 · Уведомления (system UI, §11)
S37 iOS lock screen: system banners (app icon, title, time, body, thumbnail on the right) — «Итоги дня», «Нашлось на
фото» with a dish thumbnail and the hint «Удержи, чтобы подтвердить», «Черновики ждут», «Вода» with «Удержи, чтобы
добавить 250 мл». S38 iOS long-press: big thumbnail, full text, the category's action list «Подтвердить все»
(`check-check`), «Открыть». S39 Android shade: BigPicture style with inline action chips «Подтвердить все»,
«Открыть»; water «+250 мл»; weigh-in «Уже взвесился»; small monochrome icon in the app colour.

### S40 · Заставка
§15.

### Dark theme
Same layouts, only the palette changes (PNG 09: inbox, today, draft, meal, charts, settings, login, photo primer).
Photos and the meal header scrim do not change with the theme. The login tablecloth becomes charcoal gingham.

---

## 11. Notifications

Local notifications planned on the phone for 48 hours (`hz-core::reminders::plan`, ≤ 60 items, ids like
`meal-20261226-1330` so a re-plan replaces), recomputed on every open and background run; nothing inside the quiet hours
(default 22:30–7:30). The system draws them: our part is the title, the body, a thumbnail and action titles. **iOS
shows actions only after a long press**, so every notification with actions gets a one-line hint at the end of the
body («Удержи, чтобы …»); Android shows actions inline (no hint). Titles ≤ 30 characters, bodies ≤ 2 lines on the
lock screen (≈ 90 characters), no emoji, numbers through `format`.

| Type | Category / thread / Android channel | Title | Body (variants rotate by day) | Actions | Tap |
|---|---|---|---|---|---|
| Meal check-in (skipped if a meal was logged within 2 h before) | `reminder` / `reminders` / reminders | «Завтрак?», «Обед?», «Ужин?» (slot label + «?») | «Сфотографируй тарелку — остальное посчитаю сам.» · «Еда уже на столе? Сфоткай, пока не остыла, — дальше моя забота.» · «Одно фото — и обед в дневнике. Считать калории — моя работа.» · **new:** «Дневник ждёт. Даже одно печенье — уже запись: сфоткай, посчитаю сам.» (replaces «…я не осуждаю») · «Тарелка уже пустая? Расскажи парой слов, что на ней было.» | — | `hvatit://add` |
| Water (every 2 h 10–20, only while behind the pace by > 150 мл) | `water` / `water` / reminders | «Вода» | «Сегодня 1,25 л из 2,7 л. Стакан воды — и график снова в норме.» · «К этому часу по плану 1,62 л, а записано 1,25 л. Один стакан решает.» · «Пора попить: 1,25 л из 2,7 л. Чай тоже считается, если без сахара.»; without today's numbers: **new** «Стакан воды сейчас — и до нормы на стакан ближе.» (replaces «…минус к ложному голоду») · «Напоминаю про воду. Это быстрее, чем кажется.» + iOS hint «Удержи, чтобы добавить 250 мл.» | **new** `add_water_250` «+250 мл» (background `AddWater(250)`, then a silent update) | `hvatit://today` |
| Morning weigh-in (off by default; skipped if weighed today) | `weight` / `weight` / reminders | «Взвешивание» | «Утро — лучшее время для весов: до завтрака и кофе. Просто цифра, без оценок.» · «Встань на весы и сфоткай экран — запишу сам.» · «Весы ждут. Цифра — это просто данные, а не приговор.» | **new** `weight_done` «Уже взвесился» (dismiss; marks today as weighed for the planner) | `hvatit://today` (weight sheet) |
| Evening summary | `summary` / `summary` / summary | «Итоги дня» | «Сегодня 1 357 ккал из 1 972, осталось 615. Вода — 2,1 л из 2,7 л.» · over: «Сегодня 2 080 ккал из 1 972: перебор 108. Ничего страшного — банк разложит.» · no targets: «Сегодня 1 357 ккал, 3 приёма.» · nothing logged: «В дневнике сегодня пусто. Если что-то было — ещё не поздно записать.» | — | `hvatit://today` |
| Drafts waiting (12:00 and 18:00 while `open_count` > 0) | `drafts` / `drafts` / drafts | «Черновики ждут» | «2 черновика ждут подтверждения. Проверь — это быстрее, чем кажется.» · «Я разобрал фото: 2 черновика ждут твоего «да».» · «2 черновика висят во входящих. Одно касание — и всё в дневнике.» + iOS hint «Удержи, чтобы подтвердить все.» | `confirm_all` «Подтвердить все», `open` «Открыть» | `hvatit://inbox` |
| **Found on photos** (shown at once by the background run when new drafts become READY; ADR A11 text fixed to «ты») | `drafts` / `drafts` / drafts | «Нашлось на фото» | one: «Ужин: гречка с курицей и огурец, ≈ 612 ккал. Подтвердишь?»; several: «Обед и завтрак — 2 приёма, ≈ 983 ккал. Сырники посчитал «на масле».» (the defaults that «Подтвердить все» will use are named); + iOS hint «Удержи, чтобы подтвердить оба / все.»; thumbnail: the first photo (320 px JPEG attachment) | `confirm_all`, `open` | `hvatit://inbox` |
| Access approved (background run notices `GetMe` → APPROVED) | `reminder` | «Доступ открыт» | «Можно начинать: сфотографируй еду или открой приложение.» | — | app |

`confirm_all` from a notification confirms exactly what the notification named (the draft ids and versions are in its
payload; a changed draft is skipped and stays in the inbox). Badge = `open_count`. Bridge additions for the two new
actions are in §14.

---

## 12. Accessibility

gpui-pre 0.3.10 builds an AccessKit tree from `.role()` / `.aria_*`; gpui-mobile's Android adapter exposes it to
TalkBack. **gpui-mobile has no iOS VoiceOver bridge yet** — known gap: the semantics below are added now so a
UIAccessibility bridge in the Swift `SceneDelegate` (one `UIAccessibilityElement` per AccessKit node, frames from
the tree) lights them up later; until then iOS screen-reader support is missing and must be listed in the App Store
notes and the backlog.

| Element | Role | Label / value | Notes |
|---|---|---|---|
| Plate | `Image` | «Тарелка дня» · «Осталось 905 ккал из 1 972. Съедено 1 067. Банк минус 128, прогулка вернула 72» | one node, arcs hidden |
| Formula line | `Link` | «Норма на сегодня 1 972: 2 100 минус 200 банк плюс 72 прогулка. Открыть банк» | |
| Draft card | `Group` | «Обед, 13:05–13:20, 3 фото. Борщ, бутерброд с сельдью, салат. 553 ккал. Уверенно» | children in order: Подтвердить, Поправить, Не еда; custom actions «Подтвердить», «Не еда» (swipe equivalents) |
| Question panel | `RadioGroup` | the question text | chips `RadioButton` + `aria_selected`; default: «На масле, выбрано, ответ по умолчанию» |
| Confidence | `StaticText` | the word only («уверенно») | dots hidden |
| Macro meter | `ProgressIndicator` | «Белки» · `aria_numeric_value` 66, max 151, value text «66 из 151 грамма, по графику» | |
| Water meter | `ProgressIndicator` | «Вода, 1,25 литра из 2,7» | |
| Bank day bar | `StaticText` | «Воскресенье, 27 декабря: норма 1 900, банк минус 200» | |
| Chart | `Image` + list | «Калории за месяц, 26 дней в счёте, в среднем 2 061» | the «Таблица» rows are the readable twin; scrub tooltip is announced |
| Toggle | `Switch` | «Искать еду в галерее» + `aria_toggled` | |
| Segmented | `TabList` / `Tab` | «Месяц, выбрано» | |
| Tab bar | `TabList` | «Нашлось, 3 черновика» | «+» key: `Button` «Добавить» |
| Toast | live region (polite) | its text + action as a button | undo stays focusable for its whole window |
| Hold-to-delete | `Button` | «Удалить аккаунт и данные» | screen reader: double tap opens a confirm dialog instead of holding |
| Photo tile | `Image` | «Фото 1 из 3, обед 13:05» | decorative in rows (hidden) |

Focus order on every screen: top bar → header → content in reading order → dock → tab bar. Status changes of drafts
are announced politely («Черновик обеда готов», «Сервер не ответил»). Touch targets ≥ 44. Text scale and reflow §4.4;
reduce motion §7; colour never alone (every status has a word, sign, pattern or position); contrast §3.

---

## 13. Copy

### 13.1 Voice

- «Ты», short sentences, verbs on buttons («Подтвердить», «Разложить на 3 дня»). The app speaks in the first person
  («посчитаю», «найду сам»), the AI's replies in Vollkorn italic.
- Jokes about situations, never about the person, their body or their food; no moralising, no praise for not eating:
  «Вчера перебор 600 — бывает.» «Котики и скриншоты остались на телефоне.» «Повар задумался: сервер не ответил. Фото
  целы.» Never: «Признание — первый шаг», «Если не был — горжусь», shaking or buzzing on going over target.
- Numbers and errors carry no jokes. No emoji, no exclamation marks.
- Honest about precision: «≈ 430 ±90», «Это расчёт, а не весы», «Не в счёте: 2 дня без записей».
- Glossary: **черновик** (draft), **приём пищи** / «приём» (meal), **норма** (the day's kcal target), **банк** (carried
  balance), **долг** (cuts still ahead), **перебор / недобор**, **расход** (maintenance, not «поддержание»),
  **Здоровье** (Apple Health / Health Connect in prose), **Нашлось** (the inbox).

### 13.2 Format

§4.3. Plurals via `format::count` («1 черновик ждёт», «2 черновика ждут», «5 черновиков ждут» — the verb agrees).
Quotes «ёлочки», nested „лапки“; em dash with spaces « — »; ranges with an en dash without spaces «13:05–13:20»;
«ё» always.

### 13.3 Server strings to fix (they reach the app as error messages)

`internal/views` and the proto comments still use «вы» and ✅; replace:

| File:line | Now | Replace with |
|---|---|---|
| `views/activity.go:45` | «не знаю такую активность — выберите из списка» | «не знаю такую активность — выбери из списка» |
| `views/activity.go:82` | «Километры не считаются для «%s» — укажите минуты.» | «Километры не считаются для «%s» — укажи минуты.» |
| `views/activity.go:91` | «…а не для «%s» — укажите минуты.» | «…а не для «%s» — укажи минуты.» |
| `views/activity.go:164` | «✅ Долг закрыт.» | «Долг закрыт.» |
| `views/carry.go:113` | «Сначала задайте дневную норму в профиле — без неё не с чем сравнивать.» | «Сначала задай дневную норму в профиле — без неё не с чем сравнивать.» |
| `views/profile.go:51` | «Укажите пол — от него зависит формула расхода.» | «Укажи пол — от него зависит формула расхода.» |
| `views/profile.go:53` | «Выберите цель: похудеть, держать вес или набрать.» | «Выбери цель: похудеть, держать вес или набрать.» |
| `views/receipts.go:73` | «Укажите КБЖУ на 100 г — без цифр строку не поправить.» | «Укажи КБЖУ на 100 г — без цифр строку не поправить.» |
| `proto/hvatit/v1/activity.proto` (LogActivityResponse.message) | «✅ Долг закрыт» | «Долг закрыт» |
| ADR A11 notification | «Нашёл 2 приёма пищи — подтвердите» | §11 «Нашлось на фото» texts |

`ActivityKind.emoji` is never rendered (§6).

---

## 14. API and platform contracts this design relies on

| # | Need | Proposal | Fallback until it ships |
|---|---|---|---|
| 1 | The default answer of a question (preselected chip, «Сейчас посчитано «на масле»») | `DraftQuestion.default_option` (int32, index into `options`, −1 = none), filled from the agent's assumption | no chip preselected; caption «Сейчас посчитано по фото, без ответа.»; the draft is still in «Подтвердить все» |
| 2 | «Подтвердится само в 19:05» | `Draft.auto_confirm_at` (Timestamp; set when `confident` and `auto_confirm_hours` > 0) | `updated_at + auto_confirm_hours` |
| 3 | «Не еда» must not leave the photo on the server | `RejectDraft(NOT_FOOD / NOT_MINE / DUPLICATE)` deletes the draft's upload objects not referenced by a meal or receipt (same code path as account deletion, best effort) | copy says only «Это фото больше не загружу» (local exclusion list of asset ids — always kept) |
| 4 | A Health workout the person removed must not come back | server keeps `(source, external_id)` tombstones in `ImportWorkouts`; `DeleteActivity` adds one | client keeps a local list of removed external ids and never resends them |
| 5 | Undo of confirm / reject | none: client delays the calls 6 s / 8 s (§9.12) | — |
| 6 | Inbox header «из 11 новых снимков еда на 6» | client stats of the last `photos.scan` (assets seen vs exported) stored locally | header without the first half |
| 7 | Text scale | bridge `ui.text_scale` → `{"scale": f}` + event `text_scale_changed` | scale 1,0 |
| 8 | Reduce motion | bridge `ui.reduce_motion` → `{"on": bool}` + event | motion on |
| 9 | Status-bar glyphs over photos and the login art | bridge `ui.status_bar` with `{"style": "light"}` or `{"style": "dark"}` per screen | default by theme |
| 10 | Notification actions water / weight | categories `water` with `add_water_250`, `weight` with `weight_done` in `notify.*`; event `notification.action` carries them | no actions (hint text omitted) |
| 11 | ETA of PROCESSING | client median of the last 10 durations, default 40 s | — |
| 12 | Telegram receipt count in the key preview | optional `LinkPreview.telegram_receipts` | not shown (current design) |
| 13 | Consent before upload | already: `SetConsent`, `REASON_CONSENT_REQUIRED`; the client never uploads before consent | — |
| 14 | Server copy in «ты», no emoji | §13.3 | the app shows what comes |

---

## 15. App icon and splash

**Icon «Надкусанная тарелка»** — a porcelain plate on tomato (2-stop gradient #DA5A33 → #AE371B), the day's arc
along the rim in herb (#2F8463, 64/1 024 thick, from 86° to 346°) over a pale track (#D6E9E1), a bite out of the rim at
one o'clock (three circles r 86–104, 1,5× the previous version), the well with a soft highlight. No letters. Files
(1 024 × 1 024, full bleed — the OS applies its mask):

| File | For |
|---|---|
| `icon.svg` | iOS AppIcon (export 1 024 PNG, no alpha), Android legacy, store listings |
| `icon-dark.svg` | iOS 18 dark appearance: the plate on warm charcoal (#2B241F → #171310) |
| `icon-mono.svg` | Android 13+ themed icon (monochrome layer): the bitten rim as one band; iOS tinted icons use it too |
| `icon-android-foreground.svg` + `icon-android-background.svg` | adaptive icon, 108 dp canvas: plate scaled into the 66 dp safe circle; background = the tomato gradient |
| `splash-mark.svg` | the plate alone, transparent, for launch screens |

Legible down to 29 pt (PNG 10). Export sizes: iOS 1 024 (the asset catalog derives the rest); Android
`mipmap-anydpi-v26/ic_launcher.xml` with foreground/background/monochrome vector drawables (convert the SVGs) and
legacy PNGs 48–192 dp.

**Splash:** background = `bg` of the current theme (#F4EBDD light, #1A1613 dark), the plate mark 168 pt centred, no
text, no animation. iOS: `LaunchScreen.storyboard` with a named colour (light/dark variants) and the plate image.
Android 12+: `windowSplashScreenBackground` = bg, `windowSplashScreenAnimatedIcon` = the plate inside the 160 dp
circle (icon 240 dp), `postSplashScreenTheme` → the app theme; older Android: the same as a layer-list window
background. It stays only until gpui's first frame; the first frame is Today from the local cache (no spinner screen).

---

## 16. QA checklist

- [ ] `palette.py` contrast check ported as a test of `tokens.rs`: 65 pairs × 2 themes, 0 failures.
- [ ] Font test: every role's face covers §4.1's characters; Rubik Medium digits are tabular; Vollkorn SemiBold has
      `smcp`/`c2sc`; no role uses → ← ✓ ✕ in Rubik.
- [ ] No raw hex outside `tokens.rs`; no letter-spacing, no `to_uppercase()` except the small-caps fallback.
- [ ] Every number in UI and notifications goes through `hz-core::format` (grep for `format!("{}` with numbers).
- [ ] Every `DraftStatus` and the two local states render as in §9.12; «Подтвердить все» includes exactly the rule set.
- [ ] Undo windows: confirm 6 s / all 8 s, reject 6 s, deletion of a meal 6 s; background flush works.
- [ ] Text scale 0,85 / 1,0 / 1,3 / 1,6 on S13, S16, S17, S25, S32: no clipping, reflow rules applied.
- [ ] Reduce motion: no movement, only opacity.
- [ ] Dark theme on every screen; photos have a 1 px border in dark.
- [ ] AccessKit labels per §12 on Android with TalkBack; iOS gap tracked.
- [ ] Notifications per §11: ids stable, quiet hours, iOS hint only where actions exist.
- [ ] Play flavor: no photo permission request, S07 instead of S05, no auto-import row in Settings.

---

## Appendix A. Contrast, full table

Generated by `python3 -I tools/palette.py` (WCAG 2.x; «needs» 4,5 for text, 3 for non-text; the overage-vs-bar row
needs 1,4 because the two are also separated by a 2 pt gap and position; the empty-day dash is decorative).

**light**

| foreground | on | ratio | needs | use |
|---|---|---:|---:|---|
| `ink` #2A2019 | `bg` #F4EBDD | 13.47 | 4.5 | body text on the table |
| `ink` #2A2019 | `surface` #FFFAF3 | 15.33 | 4.5 | body text on cards |
| `ink` #2A2019 | `subtle` #EDE2D0 | 12.43 | 4.5 | text in chips, AI bubble |
| `ink` #2A2019 | `surface_raised` #FFFFFF | 15.92 | 4.5 | text on sheets |
| `ink2` #57493D | `bg` #F4EBDD | 7.33 | 4.5 | secondary text |
| `ink2` #57493D | `surface` #FFFAF3 | 8.34 | 4.5 | secondary text on cards |
| `ink2` #57493D | `subtle` #EDE2D0 | 6.76 | 4.5 | secondary text on linen |
| `ink3` #6F6153 | `bg` #F4EBDD | 5.06 | 4.5 | captions, overlines, tab labels |
| `ink3` #6F6153 | `surface` #FFFAF3 | 5.76 | 4.5 | captions on cards |
| `ink3` #6F6153 | `subtle` #EDE2D0 | 4.67 | 4.5 | captions on linen |
| `ink3` #6F6153 | `surface_raised` #FFFFFF | 5.98 | 4.5 | captions on sheets |
| `ink` #2A2019 | `well` #FBF4EA | 14.58 | 4.5 | «905» in the plate's well |
| `ink2` #57493D | `well` #FBF4EA | 7.93 | 4.5 | «ккал осталось» |
| `ink3` #6F6153 | `well` #FBF4EA | 5.48 | 4.5 | «1 067 из 1 972» |
| `accent_ink` #AE3519 | `bg` #F4EBDD | 5.35 | 4.5 | links, active tab |
| `accent_ink` #AE3519 | `surface` #FFFAF3 | 6.08 | 4.5 | accent text on cards |
| `accent_ink` #AE3519 | `subtle` #EDE2D0 | 4.93 | 4.5 | accent text on linen |
| `accent_ink` #AE3519 | `accent_tint` #F8DDD1 | 4.89 | 4.5 | selected chip label, tint button |
| `accent_on` #FFFFFF | `accent` #C13D1C | 5.31 | 4.5 | primary button label |
| `accent_on` #FFFFFF | `accent_pressed` #A5321A | 6.84 | 4.5 | primary button, pressed |
| `ink` #2A2019 | `accent_tint` #F8DDD1 | 12.32 | 4.5 | the person's own bubble |
| `good_ink` #286A4E | `bg` #F4EBDD | 5.45 | 4.5 | «в норме» |
| `good_ink` #286A4E | `surface` #FFFAF3 | 6.20 | 4.5 | status words on cards |
| `good_ink` #286A4E | `good_tint` #CDE4DB | 4.82 | 4.5 | «уверенно» chip |
| `warn_ink` #7D5600 | `bg` #F4EBDD | 5.55 | 4.5 | «маловато», «долг» |
| `warn_ink` #7D5600 | `surface` #FFFAF3 | 6.31 | 4.5 | attention words on cards |
| `warn_ink` #7D5600 | `warn_tint` #F5E6C3 | 5.30 | 4.5 | question panel label, bank chip |
| `ink` #2A2019 | `warn_tint` #F5E6C3 | 12.88 | 4.5 | question text |
| `ink2` #57493D | `warn_tint` #F5E6C3 | 7.00 | 4.5 | «Не ответишь — посчитаю как…» |
| `bad_ink` #8E2643 | `bg` #F4EBDD | 7.09 | 4.5 | «Удалить аккаунт» |
| `bad_ink` #8E2643 | `surface` #FFFAF3 | 8.06 | 4.5 | errors, «перебор» on cards |
| `bad_ink` #8E2643 | `bad_tint` #F5DBE2 | 6.42 | 4.5 | error banner |
| `ink` #2A2019 | `bad_tint` #F5DBE2 | 12.22 | 4.5 | text on the error banner |
| `water_ink` #2B5C85 | `bg` #F4EBDD | 5.98 | 4.5 | water words |
| `water_ink` #2B5C85 | `surface` #FFFAF3 | 6.80 | 4.5 | water words on cards |
| `water_ink` #2B5C85 | `water_tint` #DCE7F1 | 5.63 | 4.5 | «+250 мл» label |
| `ink` #2A2019 | `good_tint` #CDE4DB | 11.91 | 4.5 | text on herb tint |
| `photo_label` #FFFFFF | `photo_chip` #3B2F27 | 12.95 | 4.5 | «+2» over a photo |
| `toast_fg` #F4EBDD | `toast_bg` #2A2019 | 13.47 | 4.5 | toast text |
| `toast_act` #F4A386 | `toast_bg` #2A2019 | 7.91 | 4.5 | «Отменить» in a toast |
| `accent` #C13D1C | `bg` #F4EBDD | 4.50 | 3 | primary button edge, «+» key on the table |
| `accent` #C13D1C | `surface` #FFFAF3 | 5.12 | 3 | primary button on cards, toggle on, tab-bar «+» |
| `focus` #C13D1C | `bg` #F4EBDD | 4.50 | 3 | focus ring |
| `focus` #C13D1C | `surface` #FFFAF3 | 5.12 | 3 | focus ring on cards |
| `field` #8F7E68 | `bg` #F4EBDD | 3.32 | 3 | input border, toggle-off outline |
| `field` #8F7E68 | `surface` #FFFAF3 | 3.78 | 3 | input border on cards |
| `ink2` #57493D | `surface` #FFFAF3 | 8.34 | 3 | icons |
| `ink3` #6F6153 | `surface` #FFFAF3 | 5.76 | 3 | inactive tab icons |
| `good` #348965 | `surface` #FFFAF3 | 4.12 | 3 | plate arc, herb meter |
| `good` #348965 | `good_tint` #CDE4DB | 3.20 | 3 | plate arc against its track |
| `warn` #A06F00 | `surface` #FFFAF3 | 4.24 | 3 | mustard meter, dashed draft frame |
| `warn` #A06F00 | `warn_tint` #F5E6C3 | 3.56 | 3 | bank hatch stripes on their ground |
| `warn` #A06F00 | `subtle` #EDE2D0 | 3.44 | 3 | mustard meter on a linen track |
| `bad` #9E2C4C | `surface` #FFFAF3 | 6.93 | 3 | beet meter |
| `bad` #9E2C4C | `bad_tint` #F5DBE2 | 5.52 | 3 | beet meter on its track |
| `water` #346D9C | `surface` #FFFAF3 | 5.30 | 3 | water meter |
| `water` #346D9C | `water_tint` #DCE7F1 | 4.39 | 3 | water meter against its track |
| `chart_bar` #9C8C7A | `surface` #FFFAF3 | 3.14 | 3 | kcal bars |
| `chart_over` #9E2C4C | `surface` #FFFAF3 | 6.93 | 3 | overage segment |
| `chart_over` #9E2C4C | `chart_bar` #9C8C7A | 2.21 | 1.4 | overage vs the bar under it (also separated by a 2 px gap) |
| `chart_target` #57493D | `surface` #FFFAF3 | 8.34 | 3 | target step line |
| `chart_maint` #6F6153 | `surface` #FFFAF3 | 5.76 | 3 | maintenance dotted line |
| `chart_est` #57493D | `surface` #FFFAF3 | 8.34 | 3 | estimate line |
| `chart_scale` #2A2019 | `surface` #FFFAF3 | 15.33 | 3 | weigh-in dots |
| `line_strong` #D7C7AF | `surface` #FFFAF3 | 1.59 | 1.2 | empty-day dash (decorative, the day is also listed) |

**dark**

| foreground | on | ratio | needs | use |
|---|---|---:|---:|---|
| `ink` #F3EADF | `bg` #1A1613 | 15.11 | 4.5 | body text on the table |
| `ink` #F3EADF | `surface` #24201C | 13.59 | 4.5 | body text on cards |
| `ink` #F3EADF | `subtle` #2F2924 | 12.06 | 4.5 | text in chips, AI bubble |
| `ink` #F3EADF | `surface_raised` #2C2621 | 12.55 | 4.5 | text on sheets |
| `ink2` #CDBFB1 | `bg` #1A1613 | 10.00 | 4.5 | secondary text |
| `ink2` #CDBFB1 | `surface` #24201C | 9.00 | 4.5 | secondary text on cards |
| `ink2` #CDBFB1 | `subtle` #2F2924 | 7.98 | 4.5 | secondary text on linen |
| `ink3` #A89989 | `bg` #1A1613 | 6.49 | 4.5 | captions, overlines, tab labels |
| `ink3` #A89989 | `surface` #24201C | 5.84 | 4.5 | captions on cards |
| `ink3` #A89989 | `subtle` #2F2924 | 5.18 | 4.5 | captions on linen |
| `ink3` #A89989 | `surface_raised` #2C2621 | 5.39 | 4.5 | captions on sheets |
| `ink` #F3EADF | `well` #2A2420 | 12.86 | 4.5 | «905» in the plate's well |
| `ink2` #CDBFB1 | `well` #2A2420 | 8.52 | 4.5 | «ккал осталось» |
| `ink3` #A89989 | `well` #2A2420 | 5.53 | 4.5 | «1 067 из 1 972» |
| `accent_ink` #F48B6A | `bg` #1A1613 | 7.49 | 4.5 | links, active tab |
| `accent_ink` #F48B6A | `surface` #24201C | 6.74 | 4.5 | accent text on cards |
| `accent_ink` #F48B6A | `subtle` #2F2924 | 5.98 | 4.5 | accent text on linen |
| `accent_ink` #F48B6A | `accent_tint` #46251A | 5.68 | 4.5 | selected chip label, tint button |
| `accent_on` #1E120C | `accent` #EE7651 | 6.40 | 4.5 | primary button label |
| `accent_on` #1E120C | `accent_pressed` #F58C6B | 7.71 | 4.5 | primary button, pressed |
| `ink` #F3EADF | `accent_tint` #46251A | 11.46 | 4.5 | the person's own bubble |
| `good_ink` #9AD3B5 | `bg` #1A1613 | 10.58 | 4.5 | «в норме» |
| `good_ink` #9AD3B5 | `surface` #24201C | 9.52 | 4.5 | status words on cards |
| `good_ink` #9AD3B5 | `good_tint` #1D2C26 | 8.58 | 4.5 | «уверенно» chip |
| `warn_ink` #E6BC66 | `bg` #1A1613 | 10.06 | 4.5 | «маловато», «долг» |
| `warn_ink` #E6BC66 | `surface` #24201C | 9.05 | 4.5 | attention words on cards |
| `warn_ink` #E6BC66 | `warn_tint` #33291A | 7.98 | 4.5 | question panel label, bank chip |
| `ink` #F3EADF | `warn_tint` #33291A | 11.98 | 4.5 | question text |
| `ink2` #CDBFB1 | `warn_tint` #33291A | 7.93 | 4.5 | «Не ответишь — посчитаю как…» |
| `bad_ink` #EE97B2 | `bg` #1A1613 | 8.31 | 4.5 | «Удалить аккаунт» |
| `bad_ink` #EE97B2 | `surface` #24201C | 7.47 | 4.5 | errors, «перебор» on cards |
| `bad_ink` #EE97B2 | `bad_tint` #3A1E27 | 6.96 | 4.5 | error banner |
| `ink` #F3EADF | `bad_tint` #3A1E27 | 12.65 | 4.5 | text on the error banner |
| `water_ink` #90BCE3 | `bg` #1A1613 | 8.98 | 4.5 | water words |
| `water_ink` #90BCE3 | `surface` #24201C | 8.08 | 4.5 | water words on cards |
| `water_ink` #90BCE3 | `water_tint` #1F2D3A | 7.02 | 4.5 | «+250 мл» label |
| `ink` #F3EADF | `good_tint` #1D2C26 | 12.25 | 4.5 | text on herb tint |
| `photo_label` #FFFFFF | `photo_chip` #1A1613 | 17.98 | 4.5 | «+2» over a photo |
| `toast_fg` #1A1613 | `toast_bg` #F3EADF | 15.11 | 4.5 | toast text |
| `toast_act` #AE3519 | `toast_bg` #F3EADF | 5.31 | 4.5 | «Отменить» in a toast |
| `accent` #EE7651 | `bg` #1A1613 | 6.29 | 3 | primary button edge, «+» key on the table |
| `accent` #EE7651 | `surface` #24201C | 5.66 | 3 | primary button on cards, toggle on, tab-bar «+» |
| `focus` #F48B6A | `bg` #1A1613 | 7.49 | 3 | focus ring |
| `focus` #F48B6A | `surface` #24201C | 6.74 | 3 | focus ring on cards |
| `field` #85776A | `bg` #1A1613 | 4.15 | 3 | input border, toggle-off outline |
| `field` #85776A | `surface` #24201C | 3.73 | 3 | input border on cards |
| `ink2` #CDBFB1 | `surface` #24201C | 9.00 | 3 | icons |
| `ink3` #A89989 | `surface` #24201C | 5.84 | 3 | inactive tab icons |
| `good` #54A684 | `surface` #24201C | 5.52 | 3 | plate arc, herb meter |
| `good` #54A684 | `good_tint` #1D2C26 | 4.97 | 3 | plate arc against its track |
| `warn` #B99232 | `surface` #24201C | 5.56 | 3 | mustard meter, dashed draft frame |
| `warn` #B99232 | `warn_tint` #33291A | 4.90 | 3 | bank hatch stripes on their ground |
| `warn` #B99232 | `subtle` #2F2924 | 4.93 | 3 | mustard meter on a linen track |
| `bad` #AD5078 | `surface` #24201C | 3.23 | 3 | beet meter |
| `bad` #AD5078 | `bad_tint` #3A1E27 | 3.01 | 3 | beet meter on its track |
| `water` #6AA3D3 | `surface` #24201C | 6.00 | 3 | water meter |
| `water` #6AA3D3 | `water_tint` #1F2D3A | 5.21 | 3 | water meter against its track |
| `chart_bar` #7E7063 | `surface` #24201C | 3.38 | 3 | kcal bars |
| `chart_over` #EE97B2 | `surface` #24201C | 7.47 | 3 | overage segment |
| `chart_over` #EE97B2 | `chart_bar` #7E7063 | 2.21 | 1.4 | overage vs the bar under it (also separated by a 2 px gap) |
| `chart_target` #CDBFB1 | `surface` #24201C | 9.00 | 3 | target step line |
| `chart_maint` #A89989 | `surface` #24201C | 5.84 | 3 | maintenance dotted line |
| `chart_est` #CDBFB1 | `surface` #24201C | 9.00 | 3 | estimate line |
| `chart_scale` #F3EADF | `surface` #24201C | 13.59 | 3 | weigh-in dots |
| `line_strong` #4A4038 | `surface` #24201C | 1.60 | 1.2 | empty-day dash (decorative, the day is also listed) |

**Colour-vision check** (OKLab ΔE×100 after Machado 2009 simulation; ≥ 8 reads as different)

| pair | mode | normal | протан | дейтан | тритан | note |
|---|---|---:|---:|---:|---:|---|
| `accent` / `bad` | light | 10.5 | 10.8 | 10.8 | 8.3 | action (tomato) vs danger (beet): also differ by shape: fill vs outline/text + trash icon |
| `accent` / `bad` | dark | 17.6 | 16.6 | 18.2 | 14.6 | action (tomato) vs danger (beet): also differ by shape: fill vs outline/text + trash icon |
| `chart_bar` / `chart_over` | light | 22.1 | 23.9 | 16.5 | 22.6 | kcal bar vs its overage |
| `chart_bar` / `chart_over` | dark | 24.0 | 18.6 | 22.0 | 24.1 | kcal bar vs its overage |
| `good` / `warn` | light | 14.9 | 8.7 | 9.8 | 19.9 | within vs attention (plate arc, meters) |
| `good` / `warn` | dark | 13.9 | 9.4 | 10.5 | 18.2 | within vs attention (plate arc, meters) |
| `warn` / `bad` | light | 18.6 | 18.7 | 13.1 | 13.0 | attention vs over |
| `warn` / `bad` | dark | 21.4 | 21.6 | 17.3 | 13.7 | attention vs over |
| `good` / `bad` | light | 26.1 | 19.8 | 8.2 | 29.2 | within vs over |
| `good` / `bad` | dark | 24.8 | 19.8 | 10.0 | 26.1 | within vs over |
| `chart_est` / `chart_scale` | light | 16.3 | 16.2 | 16.4 | 16.3 | estimate line vs weigh-in dots (also line vs dot) |
| `chart_est` / `chart_scale` | dark | 12.9 | 13.2 | 12.8 | 12.9 | estimate line vs weigh-in dots (also line vs dot) |
