# «Хватит жрать» — design system and screen specs (final)

Direction **«Эмаль»**: white enamelware with a thin cobalt rim on a cool grey-blue table; the evening is navy. It
replaced «Кухонный стол» (cream, porcelain, a serif) on 2026-12-30. This file is the contract for `app/crates/hz-ui`
(gpui-pre 0.3.10 + gpui-component 0.8.1 + gpui-mobile). UI copy is Russian (English: ADR-0003); everything else here is
English. §0–§9 describe «Эмаль»; a screen in §10 may still name an older layout until its turn comes, the code and
`hvatit --gallery` decide.

| File | What |
|---|---|
| `DESIGN.md` | this spec |
| `design/hvatit-refresh/` in the owner's infrastructure repository | the approved canvas of «Эмаль», interactive HTML: `ui.css` (tokens), `today-plate`, `inbox-stack`, `water`, `kb-*` (keyboard screens), `motion` |
| `design/board-*.jpg` (here) | the boards of «Кухонный стол»: flows and copy are still true, the look is not |
| `app/crates/hz-ui/assets/fonts` | four static Rubik faces, `OFL-Rubik.txt` |
| `app/icon/` | the app icon set and `splash-mark.svg` |

See it: `hvatit --gallery <dir> [--dark] [--locale en] [--width 320]` draws every screen and the component sheet
(C1–C5; C5 is the plate in the states a day can bring), `hvatit --motion <dir>` a film strip of the motion pieces (both need the feature `e2e`).

---

## 0. What changed against «Кухонный стол»

| Was | Is | Where |
|---|---|---|
| Cream, brown ink, porcelain gradients | Cool grey-blue table, white enamel, navy ink; dark theme navy, not charcoal | §3 |
| No line colour of its own | `rim`, cobalt: the edge of what is a vessel (plate, round photo, avatar) and of what lies over the screen (tab bar, sheet) | §3.1, §5 |
| Vollkorn headings, italic asides, small-caps overlines | Rubik only, four weights; section headers and datelines in sentence case; no tracking, no capitals | §4 |
| Cards with a border and a shadow | Flat white cards, no border, no shadow; a shadow only on what really floats | §5, §9.5 |
| Radii 12–16 on buttons | Pills | §9.1 |
| Flat 56 × 40 «+» key | A 58 × 46 pill in the bar | §9.2 |
| Selected chip: tomato text | Tomato edge 2 px and check, the text stays ink | §9.6 |
| The person's bubble in tomato tint, the AI with a chef's avatar | The person in cobalt, the AI in a plain grey bubble | §9.11 |
| Tint tracks under meters | One grey track (`subtle`), the status is the fill and the word | §9.16 |
| Focus ring in tomato | Cobalt ring and halo: tomato is for actions | §9.8 |

Kept from the review of the first design: no exceptions in the contrast table for anything that carries meaning,
status colours that differ for colour-blind people, danger never next to a tint button, text never on a photo, one number
formatter, 44 pt targets, reflow from text scale 1,2.

---

## 1. Concept

An enamel mug, not a gym. White dishes with a thin blue rim on a cool table; the food in the photos is the only thing
that is colourful by itself. The signature is **the plate**: the day's calories drawn around a white enamel plate — the
herb arc is what was eaten, the hatched share at its end is what the bank took for yesterday's surplus, the number in the
middle is what is left. Photos of food are round, with a white gap and the same rim: small plates of the same set. Each
colour has exactly one job:

| Colour | Job | Never |
|---|---|---|
| Cobalt `rim` | the edge of vessels and layers, the focus ring, the person's own words | a status, a button, a link |
| Tomato `accent` | primary action, «+», selection, toggle on, «my input» | status, danger |
| Herb `good` | within target, done, «уверенно» | decoration, charts of the past |
| Mustard `warn` | attention: the AI asks, a draft that waits (hatch), a bit over | errors |
| Beet `bad` | over target, overage in charts, errors, destructive, «наугад» | primary action |
| Water `water` | water only | links |

Colour never speaks alone: there is always a word or a sign next to it (dots + «уверенно», «перебор 160», «банк −128»).
The tone is «ты», short, jokes about situations, never about the person or their food; no emoji (Rubik has none).

The core loop must be effortless: the phone finds food photos itself, groups them into meals, the server's AI builds
drafts, the person confirms one, or all in one tap with the kcal sum on the button, or corrects by voice.

---

## 2. Navigation

**Bottom tab bar, 4 tabs + the «+» key in the middle slot.**

| Slot | Tab | Icon (Lucide) | Root screen |
|---|---|---|---|
| 1 | Сегодня | `house` | S17 Today (S18 in the morning when yesterday can be carried) |
| 2 | Нашлось | `images` + badge `open_count` | S13 Inbox |
| 3 | «+» (no label, a11y «Добавить») | `plus` on a 58 × 46 tomato pill | S19 add sheet (overlay) |
| 4 | Графики | `chart-column` | S25 Progress |
| 5 | Банк | `piggy-bank` | S27 Bank |

Why inside the bar: a raised circle collided with the sticky «Записать все» dock of the first design and covered the last list row; a key in
the bar keeps every bottom element in one band, needs no reserved inset, and is a plain rounded `div`.

Second-level screens are pushed **over** the tab bar (no tab bar, top bar with «‹ <parent>», iOS edge swipe /
Android back): S16 draft, S21 meal, S23 history, S24 day, S26 is a scroll position of S25 (same tab), S29/S30
receipts, S31 water, S41 «Что приготовить», S32 settings and its children S33/S34, admin S35/S36, onboarding S01–S12. Sheets (S19, S20,
S22, S28 and the text sheet) slide over a scrim and keep the screen under them.

**Back** (`shell::back`: Android's button and gesture, Escape on a computer) closes what is on top: a menu or a dialog of
the screen, the shake's question, the sheet, the pushed screen; from another tab it goes to «Сегодня», and on «Сегодня»
Android puts the app behind the Home screen (`app.move_to_back`). It is not Return, which is Enter for the field (§9.8).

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

Every colour is a role in `Palette` (`app/crates/hz-ui/src/design/tokens.rs`); views read the active palette with
`look(cx).p` and never paint a raw hex value. Light = white enamel, dark = navy enamel, following the system unless
Settings → Тема says otherwise.

| Role | Light | Dark | Use |
|---|---|---|---|
| `bg` | #E6ECF2 | #0E1422 | Screen background: cool grey-blue / night navy. |
| `surface` | #FFFFFF | #182034 | Enamel: cards, groups, tab bar, sheets, quiet buttons. |
| `surface_raised` | #FFFFFF | #1F2942 | Dialogs, menus, anything over a scrim. |
| `subtle` | #D9E2EB | #26304A | Sunk fills: tracks, quiet panels, the composer's field. |
| `subtle_strong` | #C6D2DF | #33405F | Pressed quiet surfaces, calendar ring track. |
| `well` | #FFFFFF | #182034 | The plate's disc (= surface). |
| `line` | #C9D4E0 | #2E3A56 | Hairlines, and the 1,5 px edge of quiet buttons and chips. |
| `line_strong` | #AEBCCC | #475779 | The sheet's grab, empty-day dash, dashed «no norm» rim. |
| `field` | #6F7E98 | #7888AB | Input border, toggle-off outline and knob (≥ 3 : 1). |
| `rim` | #223E94 | #7D9BFF | Cobalt: the thin rim of enamelware. The plate, round photos, the avatar, the top edge of the tab bar and of sheets, the person's own bubble. Never a status, never a fill of a button. |
| `rim_on` | #FFFFFF | #0E1422 | Text and icons on `rim`. |
| `rim_tint` | #D3DCF3 | #27356A | The halo of the focus ring. |
| `ink` | #121B33 | #EDF1FA | Primary text, big numbers. |
| `ink2` | #44506B | #B5BFD6 | Secondary text, icons. |
| `ink3` | #586480 | #95A1BC | Captions, datelines, inactive tabs, axes. |
| `ink_disabled` | #97A3B7 | #5C6885 | Disabled text (exempt from contrast). |
| `accent` | #D9381E | #E66147 | Tomato: primary button, «+», toggle on, selected chip border. |
| `accent_pressed` | #B92B14 | #F0775E |  |
| `accent_on` | #FFFFFF | #200B04 | Text and icons on `accent`. |
| `accent_ink` | #B72E17 | #FF8E72 | Links, active tab, accent text. |
| `accent_tint` | #FADDD5 | #45221B | Selected chip, tint buttons. |
| `accent_tint_strong` | #F3C3B6 | #5B2D23 |  |
| `good` | #298C61 | #50C08E | Herb: plate arc, meters within target, «уверенно». |
| `good_ink` | #14663F | #86DAB3 |  |
| `good_tint` | #CBE7DA | #173B30 |  |
| `warn` | #A57100 | #F0B93A | Mustard for thin marks that carry meaning: meters, a dashed frame, a rule (≥ 3 : 1). |
| `warn_ink` | #735000 | #F3CB6C |  |
| `warn_tint` | #FCEBBD | #3A3016 | The draft that waits, question panels, hatch ground. |
| `warn_fill` | #E3A400 | #F0B93A | Bright mustard of the design for the wide hatch of a draft's share on the plate. Decorative (1,8 : 1 on its ground in the light theme, not in the contrast table): the share is always named in words too. |
| `bad` | #A0264F | #C86B98 | Beet: arc over +10 %, meter over budget, error ring. |
| `bad_ink` | #A0264F | #F58FB1 |  |
| `bad_tint` | #F6D9E3 | #431C2F |  |
| `water` | #2B87D3 | #4E9FE0 | Water only: meter, waves. |
| `water_ink` | #14548C | #9CCFF7 |  |
| `water_tint` | #D3E7F8 | #17314A |  |
| `water_level` | #A4CBEE | #275074 | The filled part of the water card, text runs over it (`water` 30 % on `water_tint`). |
| `chart_bar` | #8291AA | #66759A | Kcal bar up to the target. |
| `chart_over` | #A0264F | #F58FB1 | The part of a bar above the bank-adjusted target. |
| `chart_target` | #44506B | #B5BFD6 | Dashed step line: the target with the bank. |
| `chart_maint` | #586480 | #95A1BC | Dotted line: maintenance (расход). |
| `chart_est` | #223E94 | #7D9BFF | Weight estimate line. |
| `chart_band` | #D9E2EB | #26304A | ±10 % band of the estimate. |
| `chart_scale` | #121B33 | #EDF1FA | Weigh-in dots. |
| `grid` | #DFE6EE | #26304A | Chart grid hairline. |
| `toast_bg` | #121B33 | #EDF1FA | Toast and chart tooltip (inverse). |
| `toast_fg` | #EDF1FA | #121B33 |  |
| `toast_act` | #FF8E72 | #B72E17 |  |
| `photo_chip` | #121B33 | #0E1422 | Opaque chip on a photo («+2», «1 / 3», lock). |
| `photo_label` | #FFFFFF | #FFFFFF |  |
| `focus` | #223E94 | #7D9BFF | Focus ring 2 px (+ a 4 px `rim_tint` halo); = rim. |
| `toggle_knob` | #FFFFFF | #FFFFFF | Knob of a toggle that is on (both themes). |
| `tab` | #FFFFFF | #182034 | The tab bar's fill (= surface). |

Overlays: `scrim` `rgba(18,27,51,.45)` / `rgba(4,7,14,.62)`, `photo_scrim` `rgba(18,27,51,.55)` / `rgba(4,7,14,.6)`.
Native copies of `bg` and friends: the iOS `LaunchBackground` colour set, Android `values(-night)/colors.xml`.

Some values differ from the canvas by a shade, because they did not pass §3.2 or §3.3 there: `good`, `warn`, `water_ink`
(light), `bad` (dark). The canvas's bright mustard stays as `warn_fill`, for the wide hatch only.

gpui-component's `Theme` is mapped in `design/mod.rs`: `background = bg`, `foreground = ink`, `border = line`,
`input = field`, `ring = focus`, `primary* = accent*`, `secondary = subtle`, `muted_foreground = ink3`,
`accent = accent_tint`, `success = good`, `warning = warn`, `danger = bad`, `popover = surface_raised`.

### 3.2 Contrast

WCAG 2.x; targets: text 4,5 : 1; large text, icons, arcs, bars, input borders 3 : 1. The unit test of `tokens.rs`
recomputes every pair of Appendix A in both themes. **0 failures; one fill is outside the table: `warn_fill`** (1,85 : 1 on
`warn_tint` in the light theme), which only decorates a share that a word names. The pairs people ask about:

| Pair | Light | Dark |
|---|---:|---:|
| `ink3` on `subtle` | 4,52 | 5,05 |
| `accent_on` on `accent` | 4,63 | 5,55 |
| `accent` on `bg` | 3,89 | 5,40 |
| `rim` on `bg` | 8,08 | 7,01 |
| `rim_on` on `rim` | 9,61 | 7,01 |
| `warn` on `warn_tint` | 3,58 | 7,25 |
| `warn` on `subtle` | 3,23 | 7,30 |
| `good` on `good_tint` | 3,18 | 5,44 |
| `water` on `water_tint` | 3,01 | 4,67 |
| `water_ink` on `water_level` | 4,62 | 5,10 |
| `chart_bar` on `surface` | 3,19 | 3,53 |
| `field` on `surface` | 4,11 | 4,56 |
| `toast_act` on `toast_bg` | 7,61 | 5,43 |

### 3.3 Colour vision

OKLab distance ×100 after the Machado 2009 simulation (severity 1); ≥ 8 reads as different, and the same unit tests check
it. Everything is still doubled by words, signs, position or pattern.

| Pair | Mode | Normal | Protan | Deutan | Tritan |
|---|---|---:|---:|---:|---:|
| `accent` / `bad` | light / dark | 14,2 / 11,5 | 13,2 / 11,8 | 14,7 / 11,6 | 13,5 / 8,6 |
| `chart_bar` / `chart_over` | light / dark | 24,9 / 24,8 | 26,4 / 14,5 | 17,9 / 22,5 | 28,1 / 27,4 |
| `good` / `warn` | light / dark | 15,8 / 19,4 | 8,0 / 10,1 | 9,5 / 15,3 | 20,5 / 24,1 |
| `warn` / `bad` | light / dark | 20,1 / 26,3 | 20,4 / 26,9 | 14,5 / 23,7 | 14,1 / 17,1 |
| `good` / `bad` | light / dark | 28,3 / 26,7 | 21,5 / 19,3 | 8,7 / 8,9 | 30,4 / 27,2 |

---

## 4. Typography

### 4.1 Files

Four static OFL TTFs of **Rubik**, 425 KB together, cut from the variable font of `google/fonts`
(`ofl/rubik/Rubik[wght].ttf`, no Reserved Font Name) with fontTools' instancer.

| File | Weight | Notes |
|---|---:|---|
| `Rubik-Regular.ttf` | 400 | proportional digits: running text |
| `Rubik-Medium.ttf` | 500 | **tabular figures are the default digits** (cmap 0–9 → `*.tf`), as in the next two: columns and the odometer stay tabular even if a text system ignores `FontFeatures` |
| `Rubik-SemiBold.ttf` | 600 | |
| `Rubik-Bold.ttf` | 700 | |

The canvas uses 550, 650 and 750 of the variable font; the static cuts are the nearest named weights, so that CoreText,
font-kit and cosmic-text all pick them by family «Rubik» and weight (each file's names 1/2 and 16/17 and `usWeightClass`
say so). U+202F (0,20 em) and U+2009 (0,16 em) are added as empty glyphs. Subset: Basic Latin, Latin-1, Latin Ext-A/B,
combining marks, the whole Cyrillic block, punctuation, currency, №, arrows of the block that Rubik has, math
(− ≈ ± ×); every OpenType feature kept, hinting dropped. The unit tests of `typography.rs` check the characters of every
role, the names, the weights and the tabular digits.

**Rubik has no arrows (→ ←) and no check marks (✓ ✕).** Never type them: use a Lucide icon or words. No synthetic bold
or italic, no serif, no capitals for emphasis.

### 4.2 Roles

Sizes in pt (= gpui px on the phone), letter-spacing 0 everywhere (gpui has none).

| Role | Weight | Size / line | Where |
|---|---:|---|---|
| `DISPLAY` | 700 | 38 / 44 | «Хватит жрать» on login |
| `H1` | 700 | 30 / 36 | screen titles |
| `H2_L` | 700 | 23 / 28 | the title of a card that fills the screen |
| `H2` | 600 | 20 / 26 | sheet titles, «Съедено», the dish on S16/S21, empty states |
| `H3` | 600 | 17 / 22 | titles inside cards, dialogs |
| `DISH` | 500 | 16 / 21 | a dish in a row or a card |
| `SECTION` | 600 | 15 / 21 | section headers («Вчера», «Напоминания»), `ink2`, sentence case (`section_title`) |
| `BODY` / `BODY_M` | 400 / 500 | 15 / 21 | text, list titles; the app's own words too |
| `LABEL` | 500 | 14 / 18 | values, field labels |
| `CHIP` | 500 | 15 / 20 | chips |
| `CAPTION` / `CAPTION_M` | 400 / 500 | 13 / 18 | secondary lines; datelines («Обед · 13:05–13:20 · 3 фото», `ink3`, `dateline`) |
| `TAB` | 500 | 12 / 15 | tab labels, badges, tags (the minimum size anywhere) |
| `BUTTON_L` / `_M` / `_S` | 600 | 17 / 22 · 16 / 20 · 15 / 20 | buttons |
| `NUM_XL` | 700 | 76 / 80 | the total of the water screen |
| `NUM_PLATE` | 700 | 54 / 58 | the large plate |
| `NUM_HERO` / `_S` | 700 | 46 / 50 · 36 / 40 | plate centre, bank debt, wizard result, stepper |
| `NUM_L` | 700 | 28 / 32 | meal total, week average |
| `NUM_M` / `NUM_S` / `NUM` | 600 | 20 / 24 · 17 / 22 · 15 / 21 | draft total, water, steps · kcal of a row · numbers in a line |

All `NUM_*` are tabular.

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
| Water strip, movement row | one line each | the button and the credit wrap under the words |
| Draft action row (deck) | Не еда · карандаш · Записать in one row | the same with less padding; wraps when it does not fit |
| S16 action row | Не еда · Записать in one row | Записать full width, Не еда under it |
| Settings row value / trailing text | right-aligned | second line under the title |
| Answer chips, refinement chips | wrap | wrap (`flex_wrap`) |
| Plate | 278 (§9.14) | × scale up to 1,25, never wider than the screen − 40 |
| Tab labels | 12, one line | 12 × scale, up to 1,15 |
| S01 and the steps of the onboarding | the words over the button | the words scroll, the button stays (below) |
| Deck card (S13) | photo, words, question | no photo, the words scroll, the question stays (§9.12) |

The same reflow serves a short screen (375 × 667, 320 × 568).

**The main button never leaves the screen** (`onboarding::kit::screen_with`; S01, the steps S03–S12, S02, S34, S36, a
report of S47): it stands at the bottom, over the keyboard when that is up, and the page scrolls behind it.

**A scrolling page ends in a fade**, not in a cut (`chrome::fade`, 24 pt of the page's own colour): over a pinned
button, a band or the deck's buttons while there is more under it (`fade_more`), under a header once the page moved
(`fade_under`).

The board shows Today at ×1,0 and ×1,3 (PNG 10).

---

## 5. Space, layout, radii, elevation

**Grid of 4.** `S1 4 · S2 8 · S3 12 · S4 16 · S5 20 · S6 24 · S8 32 · S10 40 · S12 48`.

- Frame 390 × 844 pt; status bar 54; home indicator 34. On both phones gpui draws the whole screen, edge to edge, and
  gets what the system covers (status bar, home indicator, keyboard) as insets; the clock's glyphs follow the page
  under them (`app.status_bar`: light over a photo and in the dark theme). The tabs have no fields: they are laid out
  with what the system covers at rest (`platform::resting_insets`), so a sheet's keyboard, or one still on its way out
  after S16, never squeezes them.
- Screen margins: 16 for cards and lists, 20 for running text and onboarding. Card padding 12–16; gap between cards
  8–10; a section header has 18 above and 8 below.
- Tab bar 92 = 58 + 34; dock 72 above it (10 + 52 + 10); sheet grab 8 from the top edge.
- Every touch target ≥ 44 × 44 (40-tall buttons and 36-tall chips get a 44 hit area by padding the hit box).

| Radius | pt | Where |
|---|---:|---|
| `R_XS` | 6 | skeleton lines, the corner of a bubble by its speaker |
| `R_SM` | 10 | small tiles |
| `R_MD` | 14 | photo tiles 56–72, icon tiles |
| `R_LG` | 18 | fields, banners, question panel, option chips, photo strip, toast |
| `R_XL`, `R_GROUP`, `R_CARD` | 20 | bubbles, list groups, cards |
| `R_SHEET` | 28 | sheets (top corners), a card of the inbox stack |
| pill | h / 2 | buttons, chips, tags, badges, toggles, segments, composer |
| round | — | photos of food in rows, the avatar |

**The rim.** `RIM` 2 px: the top edge of the tab bar and of sheets, the avatar, a card of the stack. A plate 2–3 px by its
size, with a second line of 1,5 px at 35 % inside. A round photo: 3 px of `surface` (`RIM_GAP`), then 1,5 px of `rim`
(`RIM_PIC`), both outside the photo's box.

| Elevation | Light | Dark | Where |
|---|---|---|---|
| none | — | — | cards, groups, buttons, the dock, sheets, the tab bar |
| `sh1` | `0 1 2 rgba(18,27,51,.10)` | `0 1 2 rgba(0,0,0,.35)` | the selected segment, a notification preview |
| `sh2` | `0 1 2 rgba(18,27,51,.08)` + `0 10 28 −12 rgba(18,27,51,.28)` | the same in black, .35 / .55 | the plate, toasts, dialogs, a card of the stack, buttons on a photo |
| `sh_focus` | 0 0 0 4 `rim_tint` | same | the halo of a focused field |

gpui keeps the box's radius for a shadow with a spread, so a ring around something round is an element of its own
(`PhotoTile::round`), not a shadow. No backdrop blur anywhere.

---

## 6. Icons

Lucide (ISC), stroke 2 (2,4–2,6 for checks and «+»), round caps and joins, one colour
(`text_color`). Sizes: 14 (in a tag), 16 (in a caption line, chip check), 18 (in a chip / small button), 20 (row icon,
button M), 22 (icon button), 24 (tab, back, «+»), 26–28 (tiles, empty states), 40 (plate illustration). Always inside a
44 × 44 hit area. Embedded with `include_bytes!`, `enum Ic` implementing `IconNamed`, a test that every file exists
(as in ll). Names as in current Lucide (2026): `trash` (not trash-2), `circle-question-mark`, `triangle-alert`,
`rotate-ccw-clock` (history).

Used: `activity`, `arrow-left`, `arrow-right`, `arrow-up`, `ban`, `bell`, `bike`, `calendar`, `camera`, `chart-column`,
`check`, `check-check`, `chef-hat`, `chevron-down`, `chevron-left`, `chevron-right`, `circle-check`,
`circle-question-mark`, `circle-x`, `clipboard-paste`, `clock`, `coffee`, `cup-soda`, `ellipsis`, `external-link`, `eye-off`, `file-text`,
`footprints`, `glass-water`, `grip-vertical`, `heart`, `heart-pulse`, `hourglass`, `house`, `images`, `info`, `key-round`, `keyboard`,
`loader-circle`, `lock`, `log-in`, `log-out`, `megaphone`, `message-circle`, `mic`, `milk`, `minus`, `moon`, `pencil`,
`person-standing`, `piggy-bank`, `plus`, `receipt`, `refresh-cw`, `rotate-ccw`, `scale`, `scan-eye`, `send`,
`send-horizontal`, `settings`, `share-2`, `sparkles`, `square-pen`, `sun-moon`, `target`, `trash`, `triangle-alert`,
`users`, `utensils`, `waves`, `wifi-off`, `x`.

Activity kinds (`ActivityKind.emoji` must not be rendered: no emoji font): walk `footprints`, walk_fast `footprints`,
run `person-standing`, bike `bike`, swim `waves`, stairs `activity`, elliptical `activity`, strength `activity`.

---

## 7. Motion

| Token | Duration | Curve | Used for |
|---|---|---|---|
| `FAST` | 140 ms | ease-out | chip select, check stamp |
| `BASE` | 240 ms | `ease_out` | card collapse, scrim fade, an AI reply, a sheet closing |
| `KEYBOARD`, `SHEET_OPEN` | 280 ms | `ease_out` | content moving with the keyboard, a sheet opening |
| `LEAVE` | 320 ms | `ease_out` | a row or a card leaving (a thrown card keeps its speed: 140–320 ms) |
| `FLY` | 520 ms | `ease_fly`, `spring` | a photo flying to its place, a pop |
| `SCORE` | 650 ms | `ease_out` | the plate's arc, the odometer |
| `POUR` | 900 ms | `spring` | the water level |
| `STAGGER` | 60 ms step | — | «Записать все»: the cards of the deck leave one after another |
| `PULSE` | 1,2 s, repeat | cosine | skeleton of «ИИ считает»: opacity 1 → 0,5 → 1 |
| `REDUCED` | 140 ms | linear | what is left of a sheet and a scrim with reduce motion: a fade |

`hz_ui::motion`: `ease_out` = `cubic-bezier(.22,1,.36,1)`, `ease_fly` = `cubic-bezier(.45,.05,.3,1)`, `spring` = a damped
spring (ζ 0,566, 11 % over the target at 0,27 of the time) equal to the canvas's `--spring` within 0,02.

| Piece | What |
|---|---|
| `Odometer::new(id, text, role, color)` | digits roll from the old value to the new one through the digits between, new places grow in; a change half-way goes on from there; at rest one plain text; `.a11y(…)`, `.on_mount()` |
| `spring_to(id, target, initial, duration, window, cx) -> f32` | a value on the spring; a new target keeps position and speed |
| `pop(id, version, on_mount, window, cx) -> f32` | the factor for sizes, 0,4 → 1,07 → 1, each time `version` changes |
| `pressed(style, h, pad_x)` | about 96 % within the same room; a finger's tap comes as down and up in one go, so the press of a button plays after it |
| `Water::new(id, fraction, fill)` | a level with two waves, poured on the spring; the surface drifts to rest in 2,5 s |
| `fly(Flight { photo, from, to, radius }, on_land, window, cx)` | a photo from one place of the window to another (`marks::bounds` of the start, `Landing::Mark` for the target), drawn by the shell over everything |

Rules:
- gpui has no transforms on elements and images: a scale is a new layout with multiplied sizes, nothing rotates.
- Nothing asks for frames when it is at rest (`hvatit --motion` checks it). An endless wave or glow is not allowed.
- **Reduce motion** (`Look::reduce_motion`: iOS «Reduce Motion», Android's animation scale 0, on a computer the setting gpui follows): every piece shows its last frame at once,
  nothing flies (`on_land` runs right away), sheets fade.
- **No shake, no haptic on going over target** — colour and the word «перебор» only.
- **Swipe past the threshold:** one light haptic tick; before it the card springs back.

---

## 8. gpui map

| Need | gpui-pre 0.3.10 API |
|---|---|
| Layout | `div().flex().flex_col().gap(px(..))`, `.flex_wrap()`, `.min_w_0()` on text in rows |
| Fills, borders, radii | `.bg(Hsla)`, `.border_1()` / `.border_2()`, `.border_color`, `.border_dashed()` (collecting card), `.rounded(px(..))` |
| Gradient (2 stops max) | `linear_gradient(180., …)`: the photo scrim only |
| Hatching | `plate::paint_hatch_rising`: stripes as clipped polygons over `warn_tint` (`pattern_slash` counts device pixels) |
| Shadows | `.shadow(vec![BoxShadow{..}])`; a spread keeps the radius (§5) |
| Rings and charts | `canvas(prepaint, paint)` + `PathBuilder::stroke(px(w))` with `arc_to`, `LineCap::Round`; dashed lines `PathBuilder::stroke(..).dash_array(&[px(5.), px(3.)])`; bars `window.paint_quad` |
| Text | `look.role(div(), ROLE)`: family, weight, size, line, `tnum`; `.text_ellipsis()`, `.line_clamp(2)`, strikethrough for «было» values |
| Images | `img(source).object_fit(ObjectFit::Cover).rounded(..)`; thumbnails from `GetPhoto(max_edge 320)`, full from 1280 |
| Icons | `gpui_component::Icon::new(Ic::Check).size(px(20.)).text_color(..)` |
| Animation | `hz_ui::motion` (§7); `.with_animation(id, Animation::new(..).with_easing(..), \|el, t\| ..)` for one-shots |
| Accessibility | `.role(accesskit::Role::..)`, `.aria_label`, `.aria_value`, `.aria_numeric_value`, `.aria_selected`, `.aria_toggled` |
| Keyboard | `hz_ui::keyboard`: `soft_field` on a field's chrome (§9.8); numeric for grams, km |

Nothing in the design needs backdrop blur, CSS filters, masks, transforms on divs, letter-spacing or text-transform.
(The icon's bite uses an SVG mask, but the icon is a prerendered asset, not drawn by gpui.)

---

## 9. Components

Sizes in pt. «Inner width» of a card in a 390 frame = 390 − 2 × 16 − 2 × 12 = 334. Every component below
is a plain function returning a `Div` (as `ll/design/components.rs`), taking `Palette` and data.

### 9.1 Buttons

Pills (radius h / 2), flat.

| Kind | Height / text | Fill / text / border | Use |
|---|---|---|---|
| Primary L | 56 / `BUTTON_L` | `accent` / `accent_on` | the screen's main action |
| Primary M | 48 / `BUTTON_M` | same | sheets, dialogs |
| Primary S | 40 / `BUTTON_S` (44 tall inside cards) | same | card actions |
| Dock primary | 52 / 17 | same, full width | the main action of a dock (§9.3) |
| Secondary | as size | `surface` / `ink`, 1,5 px `line` | «Поправить», «Повторить», «Открыть» |
| Tertiary | as size, padding 0 12 | transparent / `ink2` | «Не еда», «Не сейчас» |
| Tint | as size | `accent_tint` / `accent_ink` | «Вставить», «Ввести ключ» |
| Water | as size | `water_tint` / `water_ink` | «+250 мл» |
| Danger outline | as size | transparent / `bad_ink`, 1,5 px `bad_ink`, icon `trash` | the hold-to-delete button |
| Danger text | as size | transparent / `bad_ink`, icon `trash` | «Удалить», «Убрать из приёма» |
| Icon button | 44 × 44 | transparent or `subtle` / `ink2`, icon 22 | mic, «…», close (36 visual in sheets) |
| «+» key | 58 × 46 | `accent` / `accent_on`, `plus` 24 stroke 2,4 | tab bar slot 3 |

Padding: L 0 20, M 0 20, S 0 16; icon 20 (S: 18) + gap 8 (S: 6). States: **pressed** a shade darker (`accent_pressed`,
others `subtle`) and about 96 % (`motion::pressed`); **disabled** `subtle` + `ink_disabled`; **busy** the label is replaced
by `loader-circle` spinning (width locked). A destructive action never sits next to a tint button; it is the last item of
its group and always carries the trash icon.

### 9.2 Tab bar and «+» key

58 + the home area, `surface` fill (`tab`), the 2 px `rim` on top. Five equal slots; a tab = icon 24 (stroke 2) + gap 3 +
`TAB` label; inactive `ink3`, active `accent_ink`. Badge on «Нашлось»: 20 tall with a 2 px ring of the bar colour, `accent`
fill, `accent_on` text; shows `open_count` (READY + NEEDS_ANSWER + FAILED), hidden at 0, «99+» above 99. a11y: tab =
`Role::Tab` with label and «выбрано»; «+» = button «Добавить».

### 9.3 Dock

Sticky band directly above the tab bar (or the home indicator on pushed screens): `bg` fill, flat, padding 10 16; content:
one full-width primary 52. No screen has one since «Записать все» moved under the deck of «Нашлось» (S13). Lists under it get bottom padding = dock + tab bar + 16 so the last row can scroll clear.

### 9.4 Top bar and header

Top bar 44: back = `chevron-left` 24 + parent name `BUTTON_M` `accent_ink` (min width 88, hit 44); title 16/20 `ink`;
right slot min 88 (icon button «…» or step dots). Step dots (onboarding): 8 × 8 dots, gap 5, `line_strong`; done =
`accent` at 45 % opacity; current = 22 × 8 pill `accent`.
Header (root screens): `H1` + optional sub 14/20 `ink3`, padding 8 20 0; right element aligned to the top. The avatar:
white, 2 px `rim`, the letter 600 in `ink`.

### 9.5 Card, group, list row

Card: `surface`, radius 20, no border, no shadow, padding 12–16. Group: the same with overflow hidden, rows separated by
1 px `line`. Row: min height 52 (two lines: 56), padding 8 16, gap 12: leading icon 20 `ink2` (or avatar / photo), title
`BODY` `ink`, subtitle `CAPTION` `ink3`, trailing value `LABEL` `ink3` / toggle / `chevron-right` 18 `ink3`. Pressed:
`subtle`. Danger row: icon + title `bad_ink`, no chevron. At text scale ≥ 1,2 the trailing value moves under the title.

### 9.6 Chips, tags, badges, confidence

- **Answer chip**: 36 tall pill, padding 0 14, `CHIP` `ink`; `surface` + 1,5 px `line`; **selected** `accent_tint` + 2 px
  `accent` + `check` 16 in `accent_ink`, the text stays `ink`; voice chip with `mic` 18. Rows wrap (gap 6). a11y radio group.
- **Refinement chip** (`Draft.refinements`): 32 tall, 13/18 Medium, `plus` 14 + text + the change of the total in `ink3`
  («Порция 300 г +90»); `sparkles` instead of `plus` when it asks the AI.
- **Option chip**: 50–52 tall, two lines («3 дня / −176»), radius 18, selected as above.
- **Choice chip** (`choice_chip`): 44 tall pill, `CHIP` `ink`, no check: one of a few short values (the usual grams, the
  kind of a report). Off `surface` + 1,5 px `line`, on `accent_tint` + 2 px `accent`. Equal widths in a full row; three and
  two on a narrow phone or with large text.
- **Tag**: 24 tall pill, padding 0 9, `TAB`, optional icon 14; kinds: `good` («в норме»), `warn` («маловато», «нужен
  ответ», «банк −128», «долг»), `bad` («перебор 160», «закрыт»), `water` («1,25 л»), `accent` («ИИ пересчитал»), `plain`
  («в калории не идёт», «админ»).
- **Confidence**: tag with three 5 px dots (gap 2; filled = opacity 1, empty 0,28) + word: 3 dots `good` «уверенно»,
  2 `warn` «примерно», 1 `bad` «наугад» (`Confidence` HIGH / MEDIUM / LOW). a11y reads only the word.
- **Badge**: see tab bar; in rows a static 20 × 20 badge before the chevron.

### 9.7 Toggle, segmented control, stepper, radio row

- Toggle 50 × 30, radius 15. On: `accent` fill, knob 24 `toggle_knob` with `sh_knob`, at x 23.
  Off: `surface` fill, 1,5 px inset `field`, knob 18 `field` at x 6 (state readable without colour: position and knob
  size). Disabled: 40 % opacity. a11y `Role::Switch` + `aria_toggled`.
- Segmented: `subtle` track, a pill, padding 3 gap 2; segments 36 tall pills, 14/18 Medium `ink2`; selected
  `surface` + `sh1` + `ink`. Periods (Неделя · Месяц · 3 мес · Полгода · Год), Неделя/Месяц (history), Пол, Километры/Минуты, Тема.
- Stepper (grams, km): two 56 × 56 round `subtle` buttons (`minus` / `plus` 26 stroke 2,4) around the amount (`amount_row`): `NUM_PLATE` with
  a short unit on the digits' baseline beside it («152 г», «375 мл») or words under it («5» / «км · ≈ 33 мин»); the number
  gets smaller where a narrow phone or large text leaves no room (`fitted`), it never breaks. Long-press repeats (every
  120 ms, step ×5 after 1 s); usual amounts as choice chips under it.
- Radio row (PAL): row 50 with a 22 radio (off: 2 px inset `field`; on: a 6 px `accent` ring around `surface`), selected row tinted `accent_tint`.

### 9.8 Fields

Text/number field 56 (52 in the wizard), radius 18 (`R_LG`; the ghosts of fields on their way and a photo block among fields have the same), `surface`, 1,5 px inset `field`, padding 0 8 0 16, value
`NUM_M` for codes and numbers, unit `LABEL` `ink3` at the right. Focus: 2 px `focus` (cobalt) + 4 px `rim_tint` halo (`sh_focus`; text areas too), caret
2 × 22 `accent`. Error: 2 px `bad`, trailing `circle-x` 20 `bad_ink`, message `LABEL` `bad_ink` under the field.
Success: `circle-check` 18 + `LABEL` `good_ink` under the field. Placeholder `ink3`.

Key field (S04): placeholder «XXXX-XXXX»; input upper-cased, dash inserted after 4, spaces/dashes ignored, Crockford
aliases folded (O→0, I/L→1) before `LinkTelegram`; «Вставить» tint button inside (clipboard; on paste the call fires).

The soft keyboard (`hz_ui::keyboard`) follows the focused field that is drawn, not Focus and Blur events:

- every field's chrome is `.soft_field(&input, kind)`: a tap anywhere on it focuses it and raises the keyboard, also
  when the field has the focus already and the keyboard is away (a keyboard that is up is not started anew); a field
  focused as its sheet is built has the keyboard from the start;
- a scroll container with fields is `fields_in_view(id, div)`: the focused field stands 10 pt over the keyboard, with the
  message under it; a field taller than the room shows the line of the caret. It comes back when the page around it
  pushed it out (a card inserted above a composer) and with every letter; one the person scrolled away stays away until
  then;
- a sheet with fields is `pinned_sheet`: header and action stay (the action right over the keyboard), the middle
  scrolls; under 360 pt of room or with large text the header scrolls too, the action never does;
  two sheets have it another way: S46's «Отправить» is in the header, so the text has all the room over the keyboard; S22's
  amount is itself the field (`NUM_PLATE`, no box, the caret beside the digits), selected as the sheet opens, and all of
  the sheet with «Сохранить» stands over the number keyboard;
- a save that fails there marks its fields, focuses the first wrong one and brings it into view (`TextField::show`;
  a choice that is no field: `keyboard::spot` and `show_spot`);
  what is wrong with several fields together (a sum, the manual targets) is written right over the button;
- Return ends a field of one line and sends a composer (iOS: `keyboard::press_return`); in a text area it is a new line.
  On Android it comes as the key of Back: each is announced and counted (`return_coming`), so it is told from Back
  however late it comes;
- a tap on nothing in particular, a drag of the content down by 36 pt, another screen or sheet put the keyboard away;
  buttons, chips, toggles and steppers do not (`.keeps_keyboard()`).

### 9.9 Composer (correction by text or voice)

One look everywhere: a pill, min 48, radius 24, `subtle`, no edge at rest (2 px `focus` with the focus), placeholder
«Поправить словами…» `ink3` (S16: «Напиши, что не так»); the round button (48) stands at its right: the mic on `subtle`,
`arrow-up` on `accent` once there is something to send. Recording: 2 px inset
`accent`, red 9 px dot `bad` + timer `LABEL` + live level bars (3 px, `accent`), trailing send; release or tap send →
`Transcribe` (inline correction) or `SubmitVoice` (new draft). Max 15 min (server limit), auto-stop after 2 min
silence-free.

**On a band** (S16, S21): `surface` with a 2 px `rim` line on top, right over the keyboard or the home area; the page
scrolls behind it. Over the band of S16, on `bg`: the quick corrections (`Draft.refinements`), one row that scrolls sideways.

### 9.10 Sheet, scrim, dialog

Sheet: `surface`, top radius 28, the 2 px `rim` along its top edge, padding 0 16 40, grab 40 × 5 radius 3 `line_strong` 8 from the top; title
`H2` + close icon button (36 visual, `subtle`). Opens with `SHEET_OPEN` over a `scrim` (no blur); drag down or
scrim tap closes. Dialog (logout, discard): centred card radius 20, `surface_raised`, title `H3`, body `BODY`, buttons
stacked (primary or danger first, «Отмена» tertiary).

### 9.11 Correction thread

- The person's bubble: right-aligned, max 290, `rim` / `rim_on`, radius 20 20 6 20, padding 10 14; voice marker: `mic` 13 +
  «голосом · 0:03» `CAPTION_M`, then the transcript `BODY`.
- The AI on S16 (`ai_said`): a `surface` bubble on `bg` at the left, radius 20 20 20 6, `BODY` `ink`, max 300; no avatar;
  a change in it («+18 ккал») in `good_ink` SemiBold. On `surface` (the recipe) the bubble is `subtle` (`ai_bubble`).
- The AI at work (`ai_typing`): three 8 px dots `ink3` in the same bubble that hop one after another (900 ms a round);
  with reduce motion «Пересчитываю…» in `ink2`. A new turn comes up 14 px (`BASE`), the page follows it down. A page
  that shows the newest turn keeps it when the keyboard comes up or goes; one scrolled up stays where it was.
- Changed item row in the list above: `subtle` fill + 3 px left rule `accent` (an edit made by the person), subtitle
  «было: <s>сельдь слабосолёная</s>», old kcal struck in `ink3` before the new one. Stays until the draft is confirmed.
- Receipt footnote: a superscript «¹» after the item name and a `CAPTION` `ink3` line under the list: «¹ по чеку
  «Mix Markt», 22 дек — «Бородинский», 400 г» (from the agent's use of the purchase log).

### 9.12 Draft card (`Draft`, the core component)

**On the deck** (S13, `screens/inbox/card.rs`): `surface`, radius 28, 2 px `rim`, `sh2`, at most 660 tall. Top to bottom:

1. **Photo**, as tall as the text leaves it (72 at least, 48 on a short screen, none with large text: it gives way first;
   on the shortest, 320 × 568, a card with a question has none, its name is 16/20 (three lines fit) and the question `LABEL`, so that the answers are whole), `ObjectFit::Cover`; a tap opens S16. More
   photos: up to two 48 tiles at its bottom right («+N» on the last), a tap shows that one large. No photo: the plate.
   At its bottom left the tags: confidence («уверенно» · «примерно» · «наугад»), «нужен ответ», «вода», «ИИ пересчитал»,
   «+1 фото».
2. **Name** `H2_L` (20/25 on a phone under 332 pt or with large text) and **kcal** `NUM_L` at the right, rolling
   (`Odometer`), «≈» when confidence < HIGH; the old total struck through over it (STALE, EDIT). Split over days: «на 3
   дня», «по 117» under it (`CAPTION_M` `accent_ink`). The spread ± and all the lines are on S16.
3. `CAPTION` `ink3`: «Обед · сегодня, 13:05–13:20. Борщ 350 г, сметана 30 г, …» (3 lines at most), the macros «Б 30 · Ж 24 ·
   У 52 · Кл 9» under it. A number and its unit are never parted («сметана 15 % 30 г»: `fmt::tie`, in every name of a dish).
4. **Question** `SECTION` with its answers: the default preselected (`DraftQuestion.default_option`, §14), another one with
   what it changes («В духовке −109»). A chip with its correction prepared applies at once without the AI (ADR-0004), one
   without it = `AnswerDraftQuestion(option_index)` → PROCESSING; the mic = `AnswerDraftQuestion(-1, text)`.
5. Refinement chips (≤ 3), the request of an EDIT in quotes, `bad_ink` line of a failed save, «Запишется само в 19:05 ·
   уверенный черновик» (only when the setting is on and `confident`).

The words (2, 3, 5) that do not fit scroll inside the card; the question with its answers stands under them and is always
in view. The **buttons are under the deck**, 48 tall, the same three for every card
(`card::acts`): the left one = the swipe to the left, a pencil in the middle (S16 with the composer focused), the main one
= the swipe to the right.

**As a row** (`components::draft::draft_card`: the list of what is on its way, S16 without a proposal, S21's edit):
`surface`, radius 20, padding 12, a 48–84 photo at the left, the lines of the table below, buttons 44 inside.

States (Draft.status → card):

| Status | Card | Не еда ← · middle · → main | In «Записать все» |
|---|---|---|---|
| local **collecting** (group not settled: < 20 min of silence) | on its way: «Собираю ужин» / «2 фото · отправлю через 14 мин» | «Отправить сейчас» | no |
| local **waiting for network** (upload queue, `REASON_STORAGE_UNAVAILABLE` too) | on its way: «3 фото ждут сети» / «Уйдут сами, как появится связь. На телефоне целы.» | «Повторить» | no |
| `QUEUED` | on its way: «В очереди, начну через минуту…» | — (long press: Удалить) | no |
| `PROCESSING` | on its way: `status_line` («Смотрю фото 2 из 2…») «≈ 40 с»; as a card the photo at 60 % with steam rising | — | no |
| `READY`, confident | full card | Не еда · карандаш · Записать | yes |
| `READY` with question | the question with the default chip selected | same | yes, **with the default answer** |
| `READY`, LOW confidence («наугад») | tag `bad` | same | **no** (must be saved one by one) |
| `NEEDS_ANSWER` | «Что в кружке?», tag «нужен ответ», no default; «Не входит в «Записать все»»; **no kcal** | Не еда · «Ответить словами» (S16); no swipe to the right | no |
| `RECEIPT` | «Чек записан», «REWE · 23 позиции · 41,80 € · вчера, 18:12», tag «в калории не идёт» | «Удалить» (`RejectDraft(delete_receipt=true)`, the button only: no swipe to the left) · «Открыть» (S30) · «Понятно» (`RejectDraft(OTHER)`, hides the card) | no |
| `NOT_FOOD` (proposed by the AI) | «Похоже, не еда» + `agent_text` in quotes | «Скрыть» (`RejectDraft(NOT_FOOD)`) · «Это еда» (S16: `AmendDraft`) | no |
| `FAILED` (server, after 3 attempts) | «Сервер не ответил», `circle-x` «Три попытки не вышли. Фото целы.» | Не еда · карандаш · «Повторить» (`RetryDraft`) | no |
| STALE (`REASON_STALE_VERSION` on confirm) | comes back on top with a `warn_tint` line «Черновик обновился — проверь», the old total struck | as before, with the new version | yes, once it was on top for 1,2 s |
| EDIT (`EditMealWithText`, kind of a saved meal) | «Правка приёма · обед 13:05», the request in quotes, old total struck → new | «Не надо» · карандаш · «Сохранить» | no |
| `READY`, water only (`Draft.water.water_only`, ADR-0005 §6.5) | «Зелёная бутылка · 750 мл» («Вода · 750 мл» without a container), tag «вода», **no kcal**; `set_water` chips («Половина · 375 мл») | «Не пил» (`RejectDraft(OTHER)`) · карандаш · Записать | yes (by its confidence) |
| `CONFIRMED` / `REJECTED` | the card flies off to the right / left; the header says «Записал обед · 553 ккал» («Записал обед на 3 дня · по 184 ккал») / «Не еда — убрал» with «Вернуть» | — | — |

**The deck** (`screens/inbox/deck.rs`): one card on top, two more peek out from under it (each 14 pt narrower on both
sides, 11 pt lower). Order: what can be saved, per day and meal time (earliest first); then NEEDS_ANSWER and FAILED; then
RECEIPT and NOT_FOOD. What cannot be decided yet (collecting, waiting for network, QUEUED, PROCESSING) never stands in the
way: it is one slim line over the deck («Смотрю фото 2 из 2… ≈ 40 с», «Ещё 2 в пути»), a tap unfolds it as rows; only when
there is nothing else it is the card itself. The top card stays on top while it is there, whatever arrives. A tap on the
edge of the next card, or «Потом» in the menu, puts the top one at the end. On top comes: the draft whose S16 was just open
(from «Сегодня» too), the one «Вернуть» brought back, one that failed to save or changed, the named draft of a
notification that could not be saved as it was.

**«Записать все»** (secondary, 44, under the buttons, only from two on; its row opens and closes smoothly): READY drafts,
including those with a question (with the default answer) and excluding LOW confidence; never NEEDS_ANSWER, QUEUED,
PROCESSING, FAILED, RECEIPT, NOT_FOOD or local items. Label «Записать все · N · X ккал» (X = Σ proposal kcal, «≈» if any
is approximate; with large text only N). One `ConfirmDrafts` with the versions shown; the cards leave with STAGGER; the
header says «Записал 2 приёма · 983 ккал» (8 s). On a short screen it is in the header instead, «Записать все · 2». Partial failure: toast «Записал 2 · 1 не вышло — Повторить»; the failed
card is on top with a `bad_ink` line (the server's `ConfirmDraftResult.error`).

**Undo window:** the client holds `ConfirmDraft(s)` / `RejectDraft` locally for 6 s (one) or 8 s (all) and sends them
when that window ends, when the app goes to the background, or on navigation away; «Вернуть» in the header
of «Нашлось» («Отменить» of the toast elsewhere) simply restores the card, the last decision first; each keeps its own window,
counted from its own tap, whatever is decided after it. A draft held here is on «Сегодня» as if decided there: a saved one
counts and its row says «Записано» with «Отменить», a rejected one is gone. If the process dies in the window the drafts are still open on the server — nothing is lost.
Actions from a notification (`confirm_all`) are sent at once; the next open shows the toast.

**Swipe:** the main action to the right, the left one to the left, where the table has them. The card follows the finger
(1:1, moved only: gpui does not rotate), the stamp «Записать» / «Не еда» fades in over the photo until 90 pt, the next card
comes half-way up. It goes when it is released past 96 pt or 40 % of the width, or thrown at ≥ 600 pt/s after ≥ 40 pt;
thrown back it stays; otherwise it springs back. Horizontal capture only if |dx| > 2·|dy| and |dx| > 24 pt; disabled while
the text of the card still scrolls; the momentum after the release belongs to nobody. One light haptic tick at the threshold
(or at the release of a fling). The card pulled down 56 pt refreshes the list. The buttons always remain.

**«…» menu** (top-right on S16, long-press on a card): «Разбить на дни» (S16 sheet: stepper 2–14 days, «Кастрюля
борща на 4 дня — по 612 ккал в день», `SetDraftSplit`), «Изменить время» (time picker → `ConfirmDraft.eaten_at`),
«Потом» (on the deck, while there are more cards), «Не моё» (`RejectDraft(NOT_MINE)`), «Уже записано» (`DUPLICATE`), «Удалить черновик» (`OTHER`).

### 9.13 Today draft row (`DayDraftRow`)

In S17 under the formula line, one row per open draft captured today, at most **two**, then «ещё N в «Нашлось» ›»:
`warn_tint`, radius `R_CARD`, min 72, no border; round photo 44 with the rim; `CAPTION` `warn_ink` «13:25, черновик
ждёт» / «16:40, нужен ответ»; title `DISH` ellipsis; at the right a primary button «✓ ≈ 290» (44 tall) or a secondary
«Ответить» (opens S16). A tap elsewhere opens the draft. The button wraps under the words on a narrow phone. Spread over
days: «13:25, черновик на 3 дня», the button has today's share.

**Confirm.** The store counts the draft with the tap. The photo flies (`FLY`) from the row to the draft's segment
(`plate-seat-<id>`); when it lands the segment turns herb, the bead pops, the number rolls. The row turns to
`good_tint` and says «Записано, 290 ккал» with «Отменить» for the undo window (`UNDO_ONE` 6 s): **no toast** (one saved
on its S16 has a toast too: it can be far from the row). The row keeps its height, a title of one line stays on it. Then
`ConfirmDraft` goes out and the row closes (`LEAVE`). «Отменить» at any moment, in the flight too, puts the old numbers
back: the plate draws the store's day less what is in the air, so a landing without its draft changes nothing. The
answer's meals are put on the day before the next `GetDay`; whichever comes first, the meal is counted once. An error,
takes the draft off the plate and it waits again in «Нашлось». Leaving the app sends what waits.
Drafts count on the plate only as their hatched shares, never in the number.

### 9.14 The plate (`components::plate`, layout in `components::ring`)

| Size | Where |
|---|---|
| 278 of a 390 pt screen, less in proportion on a narrower phone; × text scale up to 1,25 | S17 Today |
| 216, at least 204 | S18 morning |
| 150 | component sheet |
| 128 (× text scale from ×1,2) | S24 day |
| 30, ring 3 | S23 calendar «mini ring» (rim and arc only) |

Geometry, as shares of the size: ring width 0,08, the ring's middle at 0,373, the inner line (`rim` 1,5 px at 35 %) at
0,293, a photo bead 0,151. A white disc (`well`, `sh2`, `rim` 2–3 px); the track `good_tint`; every share stands between
gaps of 4 pt in the plate's white.

**The ring is the day in time order**, from 12 o'clock clockwise:

- **A meal** is a `good` segment as long as its kcal. With a photo and a segment longer than the bead + 12 it carries
  the photo, round, with a 3 px white gap. Meals too small to be seen that follow each other make one short segment; a
  lone one gets a minimum length, taken from the long ones, so that the end of the food stays true.
- **A draft** comes after the food: `warn_fill` stripes rising to the right over `warn_tint`.
- **The bank's bite** at the end of the ring: `ink3` stripes over `subtle`, grey-blue, so that it is not taken for a
  draft. When the bank *adds*, its share after the base norm is `good` stripes over `good_tint`, with a tick at the base.
- **The full turn** is the base norm (`DayTargets.base_kcal`) or the effective target when that is larger. When the food
  and the drafts are more than that, the turn is what they come to and a 2 px `ink` tick marks the target; the part of
  the food past it is `warn` up to +10 %, `bad` above. No shake.
- **No targets**: a dashed circle; with meals logged the ring is `line_strong`, shared out among them.

Changes slide over `SCORE`; the first time the ring sweeps in; a new photo pops.

Centre (stacked, centred): `NUM_PLATE` value (46, 36 or 28 when it is wider than the well), an `Odometer`; `BODY_M` word;
`CAPTION` `ink3` line. States:

| State | Value | Word | Line |
|---|---|---|---|
| within | `remaining_kcal` «905» | «ккал осталось» | «съедено 1 067» |
| over ≤ 10 % / > 10 % | «+58» / «+368» | «перебор» | «2 030 из 1 972» |
| nothing eaten | «2 100» | «ккал впереди» | «съедено 0» |
| no targets | — | «нормы нет» | tint S «Задать» → S10 |
| no targets, meals logged | «1 067» | «ккал съедено» | «нормы нет», «Задать» |
| a meal or draft is picked | «517», «≈ 290» | its name, two lines | «13:05, обед ›» |
| the bank is picked | «−128» / «+140» | «забрал банк» / «добавил банк» | «за перебор ›» / «за недобор ›» |

**Tap** a segment or its photo: it grows by 29 % and the middle shows it; the same again, the middle or an empty place
of the ring goes back. A tap on the shown words opens the meal, the draft, or Bank. A run of tiny meals shows them one
after another («2 из 3, 10:40, перекус»). The whole white band catches the finger, and a short segment wins over its long
neighbour within 12 pt. On S24 and the sheet the plate is a picture only.

**Formula line** under the plate (tap → Bank): 14/20, centred, «2 100 − 200 банк + 72 прогулка = 1 972 ›» — base and
result `ink2`, «− 200 банк» `ink` Medium (as the bite: not a warning), «+ 72 прогулка» `good_ink` Medium (each Health
credit of the day named by its title). It wraps between its parts. Without bank: «норма 2 100 · банк пуст».

a11y: `Role::Group` (a picture where nothing can be tapped), label «Тарелка дня», value «Осталось 905 ккал из 1 972.
Съедено 1 067. Банк минус 128, прогулка вернула 72»; a `Button` for each segment («Борщ, 517 ккал, 13:05, обед») and for
the bank («Банк забрал 128 ккал»), a `Link` for the shown words.

### 9.15 Bank day bar

Row in S27: date `BODY_M` + right `CAPTION` «−200 +72 прогулка = 1 972»; under it a 10 tall radius 5 bar: track
`good_tint` = the base norm, the cut as a hatched end (`ink3` stripes over `subtle`) with a 2 pt
`surface` separator. Same picture as the plate's bite, unrolled.

### 9.16 Macro meters

On Today a row of four without a card: name `CAPTION` `ink2`, «66» `NUM` + « / 151» `ink3`, bar 6 tall. Round ends, track `subtle`,
fill = status colour; word only when there is something to say («маловато», «чуть больше», «перебор») in `CAPTION`
status ink, with `triangle-alert` 14 in the dense layout. Rules (server `DayLights`, the bot's logic): **protein, fiber**
are goals against the pace of the day 07:00–22:00 (`day_progress`): ≥ 90 % of expected → `good` («по графику»),
≥ 60 % → `warn` «маловато», less → `bad`; **fat, carbs** are budgets: ≤ 100 % → `good`, ≤ 115 % → `warn` «чуть
больше», above → `bad` «перебор». Today: 4 columns at ×1,0, 2 × 2 from ×1,2.

### 9.17 Water strip and movement row

**Water** on Today is one strip that is the vessel itself: min 56, `R_CARD`, `water_tint`, filled from the left to the
day's share with `water_level`, which springs (`POUR`) after a pour. `glass-water` 20, «1 250» `NUM_S` + « из 2 700 мл»
`CAPTION`, all `water_ink`; at the right an enamel button «+ 250» (`AddWater(250)`, toast «+250 мл · Убрать»); with a
default container (ADR-0005) that container's «+ 750» (`AddWater(750, container_id, fraction 1)`, toast «+750 мл ·
Зелёная бутылка · Убрать»). A tap on the strip opens S31.

**Movement** is a row without a card: `footprints` 20 `ink2`, «6 480 шагов» over «из Здоровья, 10:05»; at the right
«+72 ккал» `good_ink` over «Прогулка 25 мин» when an activity gave something back.

S31 has no meter: the screen is the level. The pace line «К 14:00 по плану 1 260 — ты в графике.» / «… отстаёшь на
300 мл» stands over it (en «Plan for 14:00 is 1,260 — on track.»). A **vessel** (S31, S43, S45, the «+» sheet) is a
circle: its photo (or the kind's icon in `water_ink` on `water_tint`) with the 2 px `rim`; pills of water are
`water_tint` with `LABEL` `water_ink`.

### 9.18 Toast

Min 52, radius 18, `toast_bg` / `toast_fg`, `sh2`, padding 0 6 0 14; icon 20 (stroke 2,4); text 14/18 Medium (2
lines max); action 15/18 Medium `toast_act` in a 44 hit area. Position: 12 above the tab bar / dock / home area,
16 side margins; on S16, S21 and S41 12 above the composer's band; under the header on «Нашлось», whose buttons are
at the bottom, and on «Сегодня», whose water row it would cover. What the header of «Нашлось»
says itself with «Вернуть» (saved, rejected, an instant correction) is not drawn as a toast there. Along its lower edge, inside, a 3 px progress bar (`toast_fg` at 14 % and 45 %) showing the time left of an undo window.
Durations: info 4 s, undo 6 s, «Записать все» 8 s; error toasts stay until tapped. One on screen at a time; every
undo toast has its own window from the moment it is shown: a newer one lies over it and neither stops nor delays it, and
when the newer one goes the older is back with the time it has left. An error comes on top at once, an info toast waits
until no undo window is open.

### 9.19 Banners and empty states

Banner: radius 18, padding 10–12, icon 18–20 + text `CAPTION`/`BODY_M` + optional action `LABEL` `accent_ink`;
kinds: `subtle` (offline «Нет связи — показываю сохранённое в 13:40. Фото уйдут сами.»), `bad_tint` (server error
«Повар задумался: сервер не ответил. Фото целы. · Повторить»), `warn_tint` (consent missing, photo access missing),
`water_tint` (Health Connect missing). Empty state: plate illustration (white disc with the rim and a 40 icon),
`H2` title, `BODY` `ink2`, optional `BODY` joke. Skeleton: `subtle` blocks radius 6 pulsing (PULSE).

### 9.20 Charts

**Calories by day** (S25), canvas 326 × 176 inside a card: plot width 286 + right gutter 40 for values; bars =
plot / days − 2,4 wide, radius 1,5; up to `min(eaten, target)` `chart_bar`, the part above the target `chart_over` with
a 2 pt gap; **today** = dashed 1,5 `ink3` outline (not finished); **partial** day (< 50 % of the norm,
`BAR_STATE_PARTIAL`) = 1,5 `ink3` outline; **empty** = 2 pt dash `line_strong` on the baseline; grid at 1 000 and
2 000 `grid`; **target with the bank** = dashed step line 1,5 (5 3) `chart_target`; **maintenance** = dotted 1,5
(1,5 3,5) `chart_maint`; gutter labels `CAPTION` 12 `ink3` (2 471, 2 100, 1 000; one label when the norm equals the maintenance); x labels «27 ноя · 4 дек · 11
дек · 18 дек · сегодня». Long-press and drag scrubs: the column gets an `ink` 6 % background and a tooltip (`toast_bg`,
radius 7, 22 tall, 12 Medium `toast_fg`) «пт, 25 дек · 2 700 · +600». Weekly bars from 3 months on (`Report.weekly`).
Legend under the chart with words for every mark. «Не в счёте: 2 дня без записей и 1 неполный» line.

**Weight** (S26): canvas 326 × 150; ±10 % band polygon `chart_band`; estimate line 2 `chart_est` (cumulative
`(eaten − maintenance − burn)/7700` from the first weigh-in, the server's `Bar.cum_kg`); weigh-ins = 4,5 radius dots
`chart_scale` with a 2 pt `surface` ring; y labels 84 / 85 / 86 кг; a line under it «Сегодня по расчёту 84,2 кг · на
весах 84,1 кг» and the caveat in `BODY`.

**Table twin:** «Таблица» in the header switches every chart to rows («пт, 25 дек · перебор 600 · 2 700»); screen
readers get the rows.

### 9.21 Photos

Raster only (`img`), never text on a photo. Any label over a photo sits on an opaque `photo_chip` («1 / 3», «+2»,
lock). Floating buttons on a photo header are 44 `surface` circles with `sh2`. On the dark theme a 1 px `line`
border around tiles keeps dark photos from melting into the navy. Thumbnails: `GetPhoto(max_edge 320)` cached;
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
Full-bleed tablecloth illustration (raster, 390 × 400; light: white with cobalt checks with borscht, сырники, coffee, bread,
salad; dark: navy checks, same dishes), status bar dark glyphs on light. A `bg` sheet overlaps from y 356 with
top radius 28 and the 2 px `rim`, padding 28 20 (the tablecloth runs on under its corners): `DISPLAY` «Хватит жрать»; `BODY` «Фотографируй еду как обычно — дневник
заполнится сам.»; two promise rows (40 round `subtle` icon + `BODY`): `images` «Сам находит еду в галерее»,
`check-check` «Ты только проверяешь черновики»; bottom: primary L full width «Войти» (`log-in`); `CAPTION` `ink3`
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
Blocked (`ACCESS_BLOCKED`, `REASON_BLOCKED`): the same plate with `lock`, `H1` «Доступ закрыт», «Администратор закрыл
доступ. Если это ошибка — напиши ему; дневник никуда не делся.», secondary «Выйти». No retry button.

### S03 · Согласие на ИИ — `/onboarding/consent` (step 1 of 6)
App Store 5.1.2(i), ADR A16; required before any upload (`REASON_CONSENT_REQUIRED`). A round 56 `accent_tint` mark with the rim, `scan-eye` 28; `H1` «Еду распознаёт ИИ»; `BODY` `ink2` «Чтобы посчитать калории, на сервер «Хватит жрать» и в Claude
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
продолжит работать.»; a `subtle` panel imitating the chat, without avatars: my cobalt bubble «/app» (§9.11), the bot's `surface` bubble «Ключ для приложения:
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
телефоне, без интернета»; `check-check` «Записываешь ты: каждый приём ждёт твоего «Записать»»; `calendar` «Начинаю
с сегодняшних снимков, старые не трогаю» (`AutoImport.since_ms`). iOS hint (`subtle` banner, `info`): «В окне iOS
выбери «Разрешить полный доступ»: с «выбранными фото» новые снимки не найдутся.» Android: only food tiles are checked, «фото еды — на сервер», and the
banner is the disclosure Google Play asks for: «Ищу новые снимки и когда приложение закрыто. Фото еды отправляю на
сервер, там их разбирает ИИ. Для этого нужен доступ ко всем фото.» Bottom: primary L «Разрешить доступ
к фото» (`photos.request`), tertiary «Добавлять фото вручную» (auto-import off). Result `limited` / `denied` → S06.

### S06 · Фото: только выбранные — `/onboarding/photos/limited` (also a banner in S13)
Grid: 3 accessible tiles and 5 `subtle` placeholders with `eye-off`; `H1` «Видно только выбранные фото»; `BODY` «Ты
открыл 12 снимков. Новые фото еды туда не попадут — искать их будет негде.»; group: `settings` «Открыть настройки» /
«Фото, затем «Полный доступ»»; `images` «Выбрать ещё фото» / «поможет только с теми, что уже сняты»
(`photos.manage_limited`); `CAPTION` «Совсем без доступа тоже можно: камера, «Из галереи» и «Поделиться» работают и
так, просто без автопоиска.» Bottom: primary «Открыть настройки», tertiary «Продолжить вручную». Denied: same screen,
title «Доступа к фото нет», no «Выбрать ещё». Android subtitle of «Открыть настройки»: «Разрешения, «Фото и видео»,
доступ ко всем». Back from the system's settings with full access: the search turns on and the step is done by itself.

### S07 · Фото через «Поделиться» — `/onboarding/photos` (Android `play` flavor, ADR A13)
A share-sheet mock (1 photo · Галерея, targets: «Хватит жрать», Telegram, WhatsApp, Ещё). `H1` «Фото — через
«Поделиться»»; `BODY` «В версии из Google Play я не читаю галерею сам — так требуют правила магазина.»; rows: `camera`
«Сфотографируй в приложении — кнопка «+»»; `share-2` «Или поделись снимком из Галереи или Google Фото»; `images`
«Несколько фото сразу соберу в один приём». Primary «Понятно»; `CAPTION` «Автопоиск в галерее есть в версии с сайта
hvatit.siriusfrk.me.» No permission is requested (Photo Picker needs none).

### S08 · Здоровье — `/onboarding/health` (step 4)
App icon ↔ Health icon (64 tiles, arrows). `H1` «Подружимся со Здоровьем»; card with two columns, `SECTION` «запишу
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
**S12 «Твоя норма»:** `dateline` «твоя норма»; `NUM_HERO` «2 100» + `H3` «ккал в день»; the formula under it on the page, `CAPTION`, no card: «Обмен
1 765 × 1,4 (лёгкий) = расход 2 471» / «Расход 2 471 − 15 % (похудеть) = **2 100 ккал**»; one group of two rows of figures: Б 151 г («1,8 г на кг»)
· Ж 63 г («27 % ккал») · У 232 г («остальное»), then Клетчатка 29 г («14 г на 1 000 ккал») · Вода 2,7 л («33 мл на
кг»); group: `square-pen` «Задать вручную» / «ккал и Б/Ж/У своими числами» (→ sheet with four numeric fields,
`SetManualTargets`; note «Мастер потом заменит ручные цифры»), `clock` «Часовой пояс» / «Берлин, UTC+1 · как на
телефоне» (`UpdateMe.timezone`; list of the bot's zones + «как на телефоне»); `BODY` «Пересчитать можно в любой
момент — в профиле.» For «Похудеть быстро» add `CAPTION` `warn_ink` «Не дольше 8 недель подряд.» Primary «Сохранить и
начать» (`UpdateProfile`). Skipped automatically when the Telegram import brought a profile (`Me.targets_set`).

### S13 · Нашлось — `/inbox` (tab 2)
Header `H1` «Нашлось», one line 14/20 under it: «2 приёма ждут решения» («2 без калорий», «2 в пути», «галерею проверил в
21:38», «пока пусто»); for as long as the last decision can be taken back the line says it in `good_ink` («Записал обед ·
553 ккал») and «Вернуть» (`rotate-ccw`, tertiary M) stands at the right.
Under it, each a slim line of 44 and only when there is something to say: banners (no consent · photo access · offline · «Сервер
не ответил, показываю сохранённое» «Повторить»), then what is on its way. Then the deck of §9.12, its buttons «Не еда» ·
pencil · «Записать», «Записать все · 2 · ≈ 983 ккал». Nothing of it scrolls away: on a small phone the photo gets smaller,
then the text scrolls inside the card.
Mock at 13:24: the line «Смотрю фото 2 из 2… ≈ 40 с»; on top «Сырники со сметаной и малиной» (08:40, «примерно», ≈ 430,
question «Сырники жарили на масле или пекли в духовке? От этого ±90 ккал.», «На масле» selected, «В духовке −109»); under it
«Борщ, бутерброд с сельдью, салат» (13:05–13:20, 3 photos, «уверенно», 553).
Loading: the deck as a skeleton. Empty: S15.
Data: `WatchDrafts` stream (snapshot then changes; heartbeat 30 s; on `UNAUTHENTICATED` refresh and resubscribe),
`ListDrafts` when the card is pulled down; local queue for collecting / uploading items (`hz-core` storage). ETA = median of
the last 10 processing durations on this device, default 40 s.

### S14 · Нашлось: другие состояния (same route)
S14 at 20:10: NEEDS_ANSWER «Что в кружке?» on top (16:40, «Кофе с молоком», «Какао», mic; «Не еда» · «Ответить словами»),
FAILED under it, the line «Ещё 2 в пути» with `wifi-off`. No «Записать все». S14c at 21:40: the receipt on top («Удалить» ·
«Открыть» · «Понятно»), «Похоже, не еда» under it. S14d: everything is still on its way, the group being collected is the
card («Отправить сейчас»).

### S14b · Нашлось: черновик воды (same route, 13:46)
A water-only draft on top (ADR-0005 §6.5), the eclair under it: the gallery found a photo of the green bottle at 13:10;
«Зелёная бутылка · 750 мл» with the chips «Половина · 375 мл» and «Это «Синий стакан» · 250 мл», «Не пил» · pencil ·
«Записать»; «Записать все» counts it.

### S15 · Всё разобрано (same route)
A ring of 132 (`surface`, 3 px `rim`, `sh2`) with `check-check` 56 `good` that pops in, `H2` «Всё разобрано», `BODY`
«Записано 640 ккал» (what was saved since the person came here), «Новые фото еды появятся здесь сами. Если что-то не
нашлось — «+» внизу.», `ink3` «Из 11 новых снимков еда на 6. Котики и скриншоты остались на телефоне.» Receipts and
NOT_FOOD are cards of the deck, so they come before this. The mock has just saved the last one: the header says «Записал ужин
· 640 ккал» with «Вернуть».

### S16 · Черновик и поправка — `/inbox/draft/:id`
Header (62): back 44, the round photo 44 with its rim (not over a strip of the photos, on a phone under 350 pt or with large text), the name `DISH`
SemiBold, whole (up to 4 lines; the photo goes when it does not fit in 2 beside it), over «черновик, 13:20» («на 3 дня,
13:20» when split) `CAPTION`, the total 24/28 Bold rolling, «…» (§9.12 menu).
The page scrolls and opens at the newest turn of the thread: the strip 76 of the photos when there are two or more (or some were added by hand); `dateline` «обед ·
сегодня, 13:05–13:20» (tap → time) + tag (confidence, «ИИ пересчитал»); «±90 · Б 33 · Ж 19 · У 52 · Кл 10»; STALE and split
lines; the question panel; the group of items (rows 42, tap → grams sheet S22 variant for drafts): Борщ с говядиной 350 г
245 · Сметана 15 % 30 г 48 · Хлеб бородинский¹ 60 г 125 · **Индейка запечённая 50 г <s>108</s> 72** (changed row §9.11,
«было: сельдь слабосолёная») · Огурцы и помидоры 140 г 27 · «+ Добавить продукт»; footnote «¹ по чеку «Mix Markt», 22 дек —
«Бородинский», 400 г»; the thread §9.11: my voice bubble «Это была индейка, а не сельдь» (голосом · 0:03), the AI «Понял,
индейка. Бутерброд теперь 72 вместо 108, весь обед — 517 вместо 553, белка на 4 г больше.»
Docked: the quick corrections, then the band §9.9 with the composer and «Не еда» (secondary L) · «Записать · 517 ккал»
(primary L, grows; without «ккал» under 350 pt). While the soft keyboard is up the two buttons leave their room to the text: a
tap on the page puts the keyboard away. «Учёл: сметаны 50 г · 585 ккал — Отменить» stands above the band, never over it.
While the AI re-runs: the items fade to 55 %, the dots in its bubble, the buttons and chips wait.
API: `AmendDraft(version, text)` / `Transcribe` → `WatchDrafts` update; confirm `ConfirmDraft(id, version)`.

### S17 · Сегодня — `/today` (tab 1)
Header `H1` «Сегодня», sub «сб, 26 декабря» (tap → S23), avatar 40 «С» (→ S32). Unread announcement: a `subtle` banner
on top «Новости: …» with close (`ListAnnouncements(after_id)`). Plate 278 (§9.14) on the table itself; formula line
«2 100 − 200 банк + 72 прогулка = 1 972 ›»; draft rows (§9.13) «13:25, черновик ждёт / Эклер и чай с лимоном / ✓ ≈ 290»;
the four macros (Белки 66 / 151, Жиры 46 / 63, Углеводы 93 / 232, Клетчатка 12 / 29) and the movement row without
cards, the water strip between them («1 250 из 2 700 мл», «+ 750») (§9.16, §9.17; steps and active energy are display
only); `H2` «Съедено» + «3 приёма» + link «История»; meal rows (round photo 46 with its rim, name, «08:40, завтрак», kcal), oldest
first as on the ring: Сырники со сметаной 430 · Капучино 120 · Борщ, бутерброд с индейкой, салат 517. **«Съедено» starts
on the first screen** of a 390 × 844 phone with one draft waiting (e2e `HZ_E2E=today` checks it). Under today the feed
of the days before, rows on the table under an `H2` date. At the end of today when a norm is set, ≥ 300 kcal are left and the AI consent is given:
card row (`chef-hat` 20 `accent_ink`, `BODY_M`, chevron) «Что приготовить на 905 ккал? ›» → S41 (gallery S17e).
Pull to refresh.
States: morning before the carry decision → S18; no targets → plate «нормы нет · Задать»; nothing eaten → morning
plate + card «Завтрак ещё впереди / Сфотографируй тарелку — остальное посчитаю сам. Фото из галереи найдутся и без
тебя.»; offline → banner + cached day (`hz-core` keeps the last `Day`). A Health credit appearing while open → toast
«Прогулка 25 мин погасила 72 ккал долга — Отменить» (undo = `DeleteActivity` + local exclusion of its `external_id`).
API: `GetDay` (targets, totals, lights, `carry_offer`, `open_drafts`, steps), `ListDrafts` for the rows.

### S18 · Утро: перенос вчерашнего (Today with `GetDay.carry_offer`)
A card on top: `dateline` «вчера, пт 25 декабря» + tag «перебор 600»; `H3` «Ужин у друзей
удался — бывает»; `CAPTION` «2 700 из 2 100 ккал. Разложить 600 на следующие дни? Норма станет ниже, пока не вернёшь —
тренировки вернут часть сами.»; three option chips «2 дня / −300 в день», «3 дня / −200 в день» (default
`CarryDefaultDays`), «5 дней / −120 в день»; primary S «Разложить на 3 дня» (`ApplyCarry(spread_days)`), tertiary
«Не переносить» (hides the card for today; nothing is carried). Below: plate 216 «2 100 ккал впереди», `CAPTION` «норма
2 100 · банк пока пуст», breakfast prompt card.
Variants (PNG 02): **deficit** «Недобор 640 ккал / Добавлю не больше 525 — это 25 % нормы: пропущенный обед не повод
для пира.» → «Добавить на 3 дня · +175» / «Не надо» (`capped_from_kcal`); **incomplete day** (`CARRY_SKIP_INCOMPLETE_DAY`)
— no card, a line in Bank «Вчера одна запись — похоже, день записан не полностью: недобор не переношу.»; within
tolerance / already carried / no entries — no card. After applying: toast «Разложил 600 на 3 дня — по −200 · Изменить»
(→ S27 spread).

### S19 · Что добавим? — sheet over the current tab
`H2` «Что добавим?» + close. Four ways, no tiles: a 60 round button with the rim (the camera filled `accent` with an
`on_accent` glyph, the others `accent_tint` with `accent_ink`), its name in `LABEL` and a `CAPTION` line. Two by two, the words
under the circle; one under another with the words beside it below 385 pt or with large text. `camera` «Сфотографировать» /
«до первой ложки» (system camera → `UploadPhoto` + `SubmitPhotoGroup(origin CAMERA)`), `images` «Из галереи» / «если
что-то не нашлось» (`photos.pick` → GALLERY), `keyboard` «Написать» / «два яйца и 50 г хлеба» (text sheet), `mic`
«Наговорить» / «голосом, как в Telegram» (S20). Two open rows (min 60, a hairline between them, no card): `rotate-ccw`
«Повторить: как вчера утром» / «Овсянка с черникой и кофе · 376 ккал» (the most recent meal of the same meal type;
`SubmitText` with its description and items → a READY draft) · `receipt` «Чек из магазина» / «в покупки, не в калории»
(camera or PDF → receipt draft / `AddReceipt`). Water row: «Вода» + water pills «+250», «+330», «+500 мл»; with
containers (ADR-0005) up to three of them instead (the default one first): 40 tall `water_tint` pills with the round
thumbnail 30 + `LABEL` `water_ink` «+750 мл» (the name in a11y and the toast; a long press opens S45), and «Другое» (the
amount sheet of S31) after them. Footer `CAPTION` `sparkles` «Фото еды
из галереи и так найдутся сами.» (play flavor: «Поделиться фото из любого приложения тоже можно.»). After any action the
sheet closes with a toast «Отправил — черновик появится в «Нашлось»».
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
Удалить приём). Content sheet `bg` from y 232, top radius 24, padding 18 16: `dateline` «обед · сб, 26 декабря,
13:05»; `H2` title + `NUM_L` «517» / «ккал»; macro line + confidence tag; items group (rows min 48 with chevrons → S22, a long name takes two lines);
footnote; `CAPTION` `heart` «Записано в Здоровье · вода с борщом +250 мл»; composer «Поправить словами…» →
`EditMealWithText` → an EDIT draft shown inline (old total struck, new one, «Сохранить правку»). The composer is on a
band at the bottom (§9.9), the page scrolls behind it; sending puts the keyboard away and scrolls to what was counted.
A meal without photos has no photo header, only the row of the buttons. Delete: danger text in
the menu → toast «Удалил обед · 517 ккал — Вернуть» (re-create is not in the API: undo = delayed `DeleteMeal`, 6 s).
States: loading → skeleton; photo failed → `subtle` block with `image` icon.

### S22 · Граммы — sheet over S21 / S16
One sheet for a meal's item (S22), a draft's item (S22b) and a new one (S42b). Header: the name `H2` with a small
`pencil` (a tap edits it), close, and under them `CAPTION` «144 ккал на 100 г · Б 26 · Ж 4 · оценка ИИ» (source: model /
Open Food Facts / поправлено тобой). Then the amount between the round − and + (§9.7): «100 г» in `NUM_PLATE`, which is
the field itself — the sheet opens with it selected and the number keyboard up, a digit typed replaces it. The result is
right under it and follows every digit, the kcal rolling (`Odometer`; still with reduce motion): «**144** ккал, весь обед
**589**», `CAPTION` «Б 26 · Ж 4 · было 50 г, 72 ккал». Four usual weights as choice chips (30 / 50 / 75 / 100 г,
from the item's own portion), the quiet text button «Ввести цифры вручную» (back: «Считать по массе»), the danger
text «Убрать из приёма» and primary «Сохранить» («Добавить») — all of it over the keyboard.
By hand takes the place of the presets with five fields, three and two: Ккал, Белки, Жиры / Углеводы, Клетчатка; the
weight no longer scales them. Where the room runs out (a small phone, large text) the middle scrolls and «Сохранить» stays.
A meal: `UpdateMeal(items)`; a draft: an instant edit with «Отменить» (ADR-0004), a new item `add`.
Gallery: S22, S22b (by hand), S42b (new).

### S23 · История — `/history`
Top bar «‹ Сегодня» · «История»; segmented «Неделя / Месяц». The week on the page itself, no card: `dateline` «неделя · 19–25 декабря»;
`NUM_L` «2 090» + «ккал в день в среднем»; `CAPTION` «В норме 5 из 6 дней · 1 день без записей · вода 2,3 л в день ·
движение 3 раза». The month has the same summary over its card. Month card: `H3` «Декабрь 2026» + chevrons; weekday row «пн … вс»; 7-column grid of 42-tall cells:
the day number in a 30 mini ring (§9.14 30/3): `good` ≤ target, `warn` ≤ +10 %, `bad` above, dashed `ink3` partial,
plain track empty, today in `accent_ink`; legend «в норме · до +10 % · перебор · не всё записано». Week mode: 7 rows
«пт, 25 дек · 2 700 · перебор 600». Tap a day → S24. API: `ListDays(from, to)`.

### S24 · День — `/day/:date`
Top bar «‹ История» · «пт, 25 декабря». On the page itself, no card: plate 128 with the day's meals on the ring (state by the day: «+600 перебор»), `NUM_L` «2 700» «из 2 100
ккал», macro line, tag «перебор 600»; bank card `piggy-bank` «Перебор разложен на 3 дня по −200 — сегодня, завтра и в
пн.» + link «Банк»; meal rows, open with hairlines, the same row as on Today: the round 46 photo in the rim, the title in up to two lines, «08:20 · завтрак» and the kcal (Овсянка с черникой и кофе 376, Гречка с курицей и огурцом 612, Эклер и чай 290, Ужин у
друзей: утка, салаты, торт 1 422); water and steps line; secondary «Добавить в этот день» (`plus`; text sheet with
`eaten_at` on that date). API: `GetDay(date)`.

### S25 · Графики: калории — `/charts` (tab 4)
Header `H1` «Графики» + link «Таблица»; segmented periods «Неделя · Месяц · 3 мес · Полгода · Год» (`Period` WEEK,
MONTH, QUARTER, HALF_YEAR, YEAR; 2–3 weeks and 2 months reachable from «…» if wanted). The summary on the page itself, no card (the scales go under the estimate where they do not fit beside it): `dateline` «27
ноября — 26 декабря · по расчёту»; `NUM_HERO` 40 «−1,4 кг» + `LABEL` «±0,8»; right «на весах −1,5 кг»; `CAPTION` «В
среднем 2 061 ккал в день при расходе 2 471: дефицит 10 666 ккал за 26 дней.» Chart card «Калории по дням» + hint «удержи
и веди» (§9.20), legend, «Не в счёте: 2 дня без записей и 1 неполный (меньше половины нормы).» Empty: «Пока нет ни одного
законченного дня — первый столбец появится завтра утром.» No profile: card «Чтобы оценить вес, заполни профиль ·
Заполнить профиль». API: `GetReport(period)` (+ `weights`); asked again
when meals, weight or workouts changed, the app came back or a sync read a new day, the drawn report stays until the new one comes.

### S26 · Графики: вес и таблица (S25 scrolled)
Card «Вес» with legend «расчёт ±10 %» / «весы»; chart (§9.20); line «Сегодня по расчёту 84,2 кг · на весах 84,1 кг»;
`BODY` «Это расчёт, а не весы: расход живого человека бывает на 10 % выше или ниже — итог сдвинется на 0,8 кг.»
Section «По дням» + «то же, что на графике»: rows «пт, 25 дек · перебор 600 · 2 700», «чт, 24 дек · в норме · 1 960»…
Weight entry: «…» → «Записать вес» (sheet with a stepper, `AddWeight(update_profile)`).

### S27 · Банк — `/bank` (tab 5)
Header `H1` «Банк» + help (`circle-question-mark` → explainer sheet: «Перебор снижает норму следующих дней, недобор —
поднимает (не больше 25 % нормы). Тренировки из Здоровья гасят долг сами. Норму движение не поднимает.»). On the page itself, no card: `dateline` «в банке» + tag «долг»; `NUM_HERO` «−528» + `H3` «ккал»; `BODY` «Вчера перебор 600 — бывает. Разложили на
3 дня по −200, прогулка из Здоровья уже вернула 72.» Group of day rows (§9.15): «сегодня · −200 +72 прогулка = 1 972»,
«вс, 27 дек · −200 = 1 900», «пн, 28 дек · −200 = 1 900», «вт, 29 дек · обычная норма · 2 100». «Разложить заново» +
«поровну с сегодня»: option chips «3 дня / −176», «5 дней / −106», «7 дней / −75», «14 дней / −38» (`PreviewSpread`; two by two with large text); secondary full «Разложить на 5 дней · −106 в день» (`SpreadBank`). «Или погасить движением» +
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
пишешь «кусок хлеба».»; section by month; rows 72: receipt thumbnail 44 × 56 (a receipt is tall, not a dish: a rounded rectangle, no rim), «REWE · 41,80 €», «чт, 24 дек · 23 позиции ·
фото», `good_ink` «КБЖУ нашёл: 18 из 21 съедобной»; currency as printed («2 318,40 ₽»). Row «Добавить PDF или список
покупок» (`AddReceipt`). Composer for fixes across all receipts: «Что не так? «сельдь — это индейка»»
(`FixReceiptsByText`). Empty: «Чеков за последний месяц нет. Сфотографируй чек или пришли PDF — я разберу его на
позиции и буду понимать, какой продукт ты имеешь в виду.» API: `ListReceipts(days 30)`.

### S30 · Чек — `/receipts/:id`
Top bar «‹ Чеки» · store · «…»; header: thumbnail 56 × 72, `NUM_L` «41,80 €», «чт, 24 декабря, 18:12 · 23 позиции,
съедобных 21»; under it on the page, no card, `sparkles` «КБЖУ по реальным товарам — 18 из 21: база продуктов 11, сайты 4,
поправлено тобой 1, оценка 2.»; line rows 64: readable name, raw name in quotes + quantity and price, right «208
ккал/100 г» + source tag (Open Food Facts · сайт товара · поправлено тобой (`acc`, row marked like §9.11, old name
struck) · оценка — проверь (`warn`)); not-food lines in `ink3` «не еда»; «Все 23 позиции ⌄»; composer «огурцы — это
корнишоны»; danger text «Удалить чек» (dialog → `DeleteReceipt`, toast «Чек удалён — 23 позиции из журнала покупок»).
Tap a line → sheet with name, per-100 g fields and «не еда» toggle (`EditReceiptItem`).

### S31 · Вода — `/water`
The upper part of the screen is the day's water, edge to edge (`water_tint`, under the status bar and the top bar
«‹ Сегодня» · «Вода» · `ellipsis` → S43): `NUM_XL` «1 250» (rolls when water is added), `LABEL` «мл, осталось 1 450»,
`CAPTION` `water_ink` «46 % от цели 2 700 мл», the pace `circle-check` «К 14:00 по плану 1 260 — ты в графике.» / «… отстаёшь
на 300 мл»; under the words the level, `water` with two waves, which rises with the total. Water poured here sends a
stream down and a wave across (the first answer of the server, a meal's soup and water from Health only raise it); then the waves stand still and ask for no frames. With reduce motion the level only fades to
its new height. Goal reached: «мл, норма выполнена (и ещё 300)».
A `surface` sheet lies over it (radius 28, the rim along its top), and scrolls over the water:
- **«Из чего пьёшь?»** `H2`: the containers (ADR-0005) as round photos of 74 with the rim, three in a row (82 and two in a row
  with large text), the name (`LABEL`, up to two lines) and `CAPTION` «750 мл». Tap = a full one (`AddWater(ml = volume,
  container_id, fraction 1)`, toast «+750 мл · Зелёная бутылка» with «Убрать»); long press (right click on the desktop) =
  S45. a11y «Добавить Зелёная бутылка, 750 мл» («Половину: 375 мл» with «Половина» on).
- a row «Половина» with a switch, for the next pour only: the volumes under the photos show the halves, after the pour it
  is off again.
- «Другой объём» (the amount sheet, 10–5 000 мл) and `camera` «Новая ёмкость» (→ S44).
- Without containers, or on a server without `water_containers`: «Стакан 250», «Банка 330», «Бутылка 500» in the same
  circles with the kind's icon, «Другой объём» and, where the server knows containers, `camera` «Своя ёмкость» with `CAPTION`
  «Сфотографируй свою бутылку или стакан: запомню объём и буду узнавать на фото.»
- **«Сегодня»** `H2`: open rows with hairlines: the icon or the container's round thumbnail, the title, «13:05 · из обеда» /
  «11:15 · половина», the amount. «Отменить» stands in the row of the newest entry that did not come with a meal
  (`UndoLastWater`); a meal's water goes with its meal. `CAPTION` «Норма — 33 мл на кг веса. Чай и суп считаются; вода из
  Здоровья приходит сама.»
Gallery: S31 (three containers), S31b (none).

### S32 · Настройки — `/settings`
Top bar «‹ Сегодня»; `H1` «Настройки»; profile row (avatar, «Саша · норма 2 100 ккал», «180 см · 84 кг · 41 год ·
похудеть −15 %» → S10–S12); `SECTION` «напоминания»: row → S33; «фото и черновики»: toggle «Искать еду в галерее» /
«на телефоне; наружу — только еда, чеки и весы» (Android: «на телефоне, и в фоне; наружу — только фото еды»; turning it on without the access opens S05 first; off → auto-import stops; play flavor: row hidden), `trash` toggle
«Удалять фото записанных приёмов из галереи» (default off; play flavor: hidden with the row above) with the line
«спросит раз на пачку · 30 дней в «Недавно удалённых»» (Android: «… в корзине»), then « · удалено 37 фото» once any
went; disabled, not dimmed (its line says why): «работает вместе с поиском еды в галерее» while that is off, «нужен
Android 11 или новее» where `photos.status.delete_supported` is false (gallery S32d on with the counter, S32e Android 10,
S32f search off; rules of what may go: `hz_core::photos::cleanup`). Switching the search off switches this off too
(the toggle shows the core's state, nothing works behind an «off» row). Only photos of meals confirmed after it was
switched on; never a favourite, an edited photo or one in an album (`kept`), never one whose capture time changed;
iOS cannot tell who added a photo to an iCloud Shared Library, so a food photo shared there would leave it for
everyone. Toggle
«Записывать уверенные сами» / «через 6 часов, если не трогал» (`UpdateMe(auto_confirm_set, hours)`; on → sheet with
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
«12:00 и 18:00, если есть незаписанные»; «тишина»: «Ночью не беспокоить» 22:30–7:30. Every change re-plans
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
Three counters on the page itself, no card, «14 людей · 9 активны за неделю · 2 ждут» (`ListUsers`, counters only, never meals or photos); section
«ждут доступа»: rows 62 (avatar, name, «@lena_k · из Telegram · вчера, 21:14») with two 44 icon buttons: `check` on
`good_tint` (`SetAccess(APPROVED)`) and `x` outline (`SetAccess(BLOCKED)`), each with undo toast; section «все» +
«только счётчики, не еда»: rows with «приложение + Telegram · 26 приёмов за неделю» and an access tag («админ»,
«доступ», «закрыт»); tap → sheet «Открыть доступ / Закрыть доступ». A line without a card, `activity` «Сервер в порядке · ИИ:
Claude · очередь: 1 черновик · фото: хранилище доступно» (`GetSystemStatus`; failures in `bad_ink`).

### S36 · Админ: объявление — `/admin/announce`
Text field (multi-line, focus); section «так увидят» with the in-app banner preview (`megaphone`, «Новости · сегодня»);
toggle «И в Telegram» / «8 человек ещё в боте»; primary L «Отправить 14 людям» (`PublishAnnouncement(text, telegram)`;
result toast «Отправил: 14 в приложении, 8 в Telegram» or «… 1 не дошло»), tertiary «Отмена».

### S37–S39 · Уведомления (system UI, §11)
S37 iOS lock screen: system banners (app icon, title, time, body, thumbnail on the right) — «Итоги дня», «Нашлось на
фото» with a dish thumbnail and the hint «Удержи, чтобы записать», «Черновики ждут», «Вода» with «Удержи, чтобы
добавить 250 мл». S38 iOS long-press: big thumbnail, full text, the category's action list «Записать все»
(`check-check`), «Открыть». S39 Android shade: BigPicture style with inline action chips «Записать все»,
«Открыть»; water «+250 мл»; weigh-in «Уже взвесился»; small monochrome icon in the app colour.

### S40 · Заставка
§15.

### S41 · Что приготовить — `/recipe` (from S17; the bot's 🍳 Рецепт)
Top bar «‹ Сегодня» · «Что приготовить». `dateline` «осталось 905 ккал» over `CAPTION` `ink3` «Б 85 · Ж 17 · У 139 г»
(`GetRecipeContext`, asked whenever the screen opens). Before the first ask: `BODY` `ink2` «Напиши, что есть дома, —
предложу блюда на этот остаток и скажу, что докупить.»; a 36 chip `receipt` «Из купленного» (`SuggestRecipe
use_purchases`), shown when the week's receipts have edible lines, with `CAPTION` `ink3` «по чекам за неделю: Творог
5%, Яйца, … и ещё 3». Thread (§9.11): the person's bubble (typed, or «голосом · 0:03»); the AI without an avatar: `LABEL` `ink2` «Вот что можно приготовить» over a card with the answer: lines bold as a whole in `H3` (a meal:
«Обед ~14:30 — Оладьи из кабачка с творогом»), list items with their marker in `ink3` and a hanging indent, other
lines `BODY` `ink2` with `**bold**` in Medium `ink` (the server's plain text, `views.PlainText`; emoji dropped).
While the AI thinks (up to 2 min, the app waits 150 s): the AI bubble «Думаю, что приготовить на остаток…» pulsing, no
composer. Refused (norm used up, nothing edible in the receipts, no connection): an `Error` banner with the server's
words under the thread. After an answer: «↺ Другой запрос» (clears the thread). Bottom band (`bg`, top hairline):
composer «Есть дома: творог, яйца…» + mic, then «Уточнить: без духовки…» (`SuggestRecipe` with the opening
ask repeated, `follow_up` and `previous` = the last answer: the service keeps no thread). States: no norm → empty state
`target` «Сначала норма» + primary L «Задать норму» (→ S10); norm used up and no thread → empty state «Норма на сегодня
съедена / На сегодня лучше остановиться — завтра подберу что-нибудь вкусное.»; loading → skeleton; context failed →
§9.19 with «Повторить». Gallery: S41 (before the first ask), S41b (an answer).

The water containers of ADR-0005 are S43–S45 here (the ADR calls them S42–S44, written before ADR-0004's S42
«Добавить продукт» took that number).

### S43 · Ёмкости — `/settings/containers` (from S32 «Ёмкости для воды» and S31's «…»)
Top bar «‹ Настройки» · «Ёмкости»; a group of rows (min 68): the round thumbnail 44 with the rim, `BODY` name, `CAPTION` `ink3` «750 мл · по
умолчанию» (or «750 мл»), `chevron-right` 20 (→ S44 of that one) and a 44 `grip-vertical` 20 `ink3` target. The grip
picks the row up (it gets `accent_tint` with a 2 px `accent` edge and radius 20, the chevron gives way to two 44
targets `chevron-up` «Выше» / `chevron-down` «Ниже», the grip becomes `check` «Готово»); each move is a
`ReorderContainers` with the whole new order (queued like every write, a newer order replaces a queued one). A tap
instead of a drag: the same on a phone, with a mouse and with VoiceOver. Under the group Secondary M `plus` «Добавить
ёмкость» (off at 30, with `CAPTION` «Не больше 30») and `CAPTION` `ink3` «По умолчанию — та, что я беру, когда пишешь
«выпил бутылку». Порядок — как на экране «Вода».». Empty: the empty state (§9.19) with the plate and `milk`: «Ёмкостей
пока нет» / «Сфотографируй бутылку, стакан или кружку — запомню объём» and the button. Before the first list (and
nothing cached): three skeleton lines. S32's row (`milk` «Ёмкости для воды» / «3 · по умолчанию Зелёная бутылка»,
empty «сфотографируй свою бутылку») sits after «Записывать уверенные сами». Gallery: S43, S43b (one picked up),
S43c (none).

### S44 · Ёмкость — sheet (new, or one of the list)
Header (`H2` «Новая ёмкость» / the container's name + close). Photo 180 tall, radius 18, cover: without one a `subtle`
block with `camera` 28 `ink3` and Secondary M `camera` «Сфотографировать» (system camera) and `images` «Из галереи»
(picker, one photo); with one two floating 44 `surface` buttons `camera` «Переснять» and `trash` «Убрать фото». The
photo is kept in the data directory at once (shown from there), uploaded (`UploadPhoto(hint CONTAINER)`) and, with
the AI consent, given to `AnalyzeContainerPhoto`. Meanwhile `loader-circle` 16 + `CAPTION` «Загружаю фото…» /
«Смотрю на ёмкость…» and, for a new container whose name and volume nobody typed, three skeletons instead of the
fields. The answer fills the fields the person did not touch. Banners (§9.19): `Attention` `triangle-alert` «Не вижу
тут бутылку или стакан: <note>» + «Переснять»; `Error` «ИИ не ответил — заполни сам или попробуй ещё раз» +
«Повторить»; `Quiet` `wifi-off` «Нет связи — заполни сам, фото уйдёт, как появится сеть»; `Water` «Похоже, это
«Зелёная бутылка»» + «Открыть её» (its editor with the new photo); no consent: `Attention` `scan-eye` «ИИ не видит фото
— заполни поля сам» + «Согласиться» (→ S03). Fields (§9.8), `LABEL` `ink2` titles: «Название» (40 characters);
«Объём» (number, unit «мл») with answer chips 250 / 330 / 500 / 750 / 1 000 and, when the volume is the AI's, a tag
`scan-eye` «по этикетке» (good) / «известная модель» (warn) / «на глаз» (bad) + `CAPTION` `ink3` its basis («на дне
выбито 750 ml»); «Приметы» (3–5 lines) + `CAPTION` «По ним я узнаю её на фото: цвет, крышка, рисунок». Toggle row
`BODY_M` «По умолчанию» / `CAPTION` «для «выпил бутылку»». Primary L «Сохранить» (checks: «Назови ёмкость», «Не
длиннее 40 знаков», «Объём — от 30 до 5000 мл»; then `CreateContainer` / `UpdateContainer(expected_seq)` through the
queue: the sheet closes at once, offline too). For one of the list, last: Danger text `trash` «Удалить ёмкость» → the
dialog card «Удалить «Зелёная бутылка»?» / «Записи воды останутся.» with «Удалить» (danger outline) and «Отмена»;
deleting hides it at once with the undo toast «Удалил «Зелёная бутылка»» + «Вернуть» (6 s), `DeleteContainer` is
queued only after it. Changed on another device (`STALE_VERSION`): the info toast «Ёмкость поменяли на другом
устройстве — показываю новую». Gallery: S44 (new), S44b (looking), S44c (filled), S44d (one of the list), S44e (no
consent).

### S45 · Сколько выпил — sheet over S31 / S19
The round thumbnail 40 with the rim + `H2` the container's name + close; answer chips «¼» «⅓» «½» «¾» «целая» «две» (½ chosen at first);
the stepper of S31's amount sheet (steps of 10, 10–5 000 мл; a typed amount drops the chip, its share is ml / volume);
`CAPTION` `ink3` «из 750 мл»; Primary L «Добавить · 375 мл» (`AddWater(ml, container_id, fraction)`); Tertiary
«Изменить ёмкость» (→ S44). Gallery: S45.

### S46 · Сообщить о проблеме — sheet (from S32 and after S46b)
ADR-0006 §9 has the rules, this is the layout. As tall as a sheet gets. The first row is «Закрыть» (tertiary) and
«Отправить» (primary, 44 tall, off while there is no text), so nothing the keyboard does
can cover it. `H2` «Что случилось?»; choice chips «Ошибка · Идея · Другое»; the text without a box, `BODY`, with all the room
there is, focused at once, a counter from 3 500. At the bottom, over the keyboard, what goes with it as pills on `bg`: the
screenshot (thumbnail, «Снимок экрана», a cross takes it out: «Снимок убран») and `check` «Версия и журнал» with a chevron that unfolds exactly what goes (label over value); then `CAPTION` who
sees it. Gallery: S46, S46c (unfolded), S46d (no screenshot). **S46b** (the shake's question) is the dialog of §9.10.

### S47 · Админ: отзывы — `/admin/feedback`; S47b · one report
Segments «Новые 2 · Все · Готово»; rows in one group: the kind's icon, the author, «№123 · сегодня, 14:05 · iOS 1.0
(42)» in up to two lines, two lines of the text, the screenshot 36 × 56 (radius 10), an 8 px `accent` dot for a new one.
S47b: avatar and author on the page itself, tags of the kind and the status, the text in a card, the screenshot,
«Сведения», the actions.

### S48 · Тур — `/tour`
Five cards of the whole screen: a picture, `H1`, `BODY`, the step dots, primary L «Дальше» / «Понятно, к дневнику»;
«Назад» and «Пропустить» on top. The pictures (`assets/art/tour-<name>-{light,dark}.svg`) are made of the app's own
things — the dishes of S01, the plate, water with its waves, chips, a phone — with the rim and no tablecloth, 1,2 : 1, at
most 42 % of the height (smaller, 72 pt at least, where the words need the room); `app/icon/tour_art.py` draws both themes from the tokens. A toast stands above the dots here, so it
never takes the taps meant for «Дальше».

### Dark theme
Same layouts, only the palette changes (PNG 09: inbox, today, draft, meal, charts, settings, login, photo primer).
Photos and the meal header scrim do not change with the theme. The login tablecloth becomes navy checks.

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
| Drafts waiting (12:00 and 18:00 while `open_count` > 0) | `drafts` / `drafts` / drafts | «Черновики ждут» | «2 черновика ждут подтверждения. Проверь — это быстрее, чем кажется.» · «Я разобрал фото: 2 черновика ждут твоего «да».» · «2 черновика висят во входящих. Одно касание — и всё в дневнике.» + iOS hint «Удержи, чтобы записать все.» | `confirm_all` «Записать все», `open` «Открыть» | `hvatit://inbox` |
| **Found on photos** (shown at once by the background run when new drafts become READY; ADR A11 text fixed to «ты») | `drafts` / `drafts` / drafts | «Нашлось на фото» | one: «Ужин: гречка с курицей и огурец, ≈ 612 ккал. Записать?»; several: «Обед и завтрак — 2 приёма, ≈ 983 ккал. Сырники посчитал «на масле».» (the defaults that «Записать все» will use are named); + iOS hint «Удержи, чтобы записать оба / все.»; thumbnail: the first photo (320 px JPEG attachment) | `confirm_all`, `open` | `hvatit://inbox` |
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
| Plate | `Group` (`Image` on S24) | «Тарелка дня» · «Осталось 905 ккал из 1 972. Съедено 1 067. Банк минус 128, прогулка вернула 72» | a `Button` per segment and for the bank, a `Link` for the picked meal |
| Formula line | `Link` | «Норма на сегодня 1 972: 2 100 минус 200 банк плюс 72 прогулка. Открыть банк» | |
| Draft card | `Group` | «Обед, 13:05–13:20, 3 фото. Борщ, бутерброд с сельдью, салат. 553 ккал. Уверенно» | then the buttons under the deck: Не еда, Поправить, Записать (the swipe equivalents) |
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

- «Ты», short sentences, verbs on buttons («Записать», «Разложить на 3 дня»). The app speaks in the first person
  («посчитаю», «найду сам»), the AI's replies.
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
| 1 | The default answer of a question (preselected chip, «Сейчас посчитано «на масле»») | `DraftQuestion.default_option` (int32, index into `options`, −1 = none), filled from the agent's assumption | no chip preselected; caption «Сейчас посчитано по фото, без ответа.»; the draft is still in «Записать все» |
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

(The icon itself is still the one of «Кухонный стол»; `splash-mark.svg` and the Android foreground layer are redrawn in
enamel.)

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

**Splash:** background = `bg` of the current theme (#E6ECF2 light, #0E1422 dark), the plate mark 168 pt centred, no
text, no animation. iOS: `LaunchScreen.storyboard` with a named colour (light/dark variants) and the plate image.
Android 12+: `windowSplashScreenBackground` = bg, `windowSplashScreenAnimatedIcon` = the plate inside the 160 dp
circle (icon 240 dp), `postSplashScreenTheme` → the app theme; older Android: the same as a layer-list window
background. It stays only until gpui's first frame; the first frame is Today from the local cache (no spinner screen).

---

## 16. QA checklist

- [ ] `palette.py` contrast check ported as a test of `tokens.rs`: 65 pairs × 2 themes, 0 failures.
- [ ] Font test: every role's face covers §4.1's characters; Medium, SemiBold and Bold digits are tabular.
- [ ] No raw hex outside `tokens.rs`; no letter-spacing, no `to_uppercase()`.
- [ ] Every number in UI and notifications goes through `hz-core::format` (grep for `format!("{}` with numbers).
- [ ] Every `DraftStatus` and the two local states render as in §9.12; «Записать все» includes exactly the rule set.
- [ ] Undo windows: confirm 6 s / all 8 s, reject 6 s, deletion of a meal 6 s; background flush works.
- [ ] Text scale 0,85 / 1,0 / 1,3 / 1,6 on S13, S16, S17, S25, S32: no clipping, reflow rules applied.
- [ ] Reduce motion: no movement, only opacity.
- [ ] Dark theme on every screen; photos have a 1 px border in dark.
- [ ] AccessKit labels per §12 on Android with TalkBack; iOS gap tracked.
- [ ] Notifications per §11: ids stable, quiet hours, iOS hint only where actions exist.
- [ ] Play flavor: no photo permission request, S07 instead of S05, no auto-import row in Settings.

---

## Appendix A. Contrast, full table

The pairs and the ratios of the unit test in `design/tokens.rs` (WCAG 2.x; «needs» 4,5 for text, 3 for non-text; the
overage-vs-bar row needs 1,4 because the two are also separated by a 2 pt gap and position; `warn_fill` and the empty-day
dash are decorative).

**light**

| foreground | on | ratio | needs | use |
|---|---|---:|---:|---|
| `ink` #121B33 | `bg` #E6ECF2 | 14.34 | 4.5 | body text on the screen |
| `ink` #121B33 | `surface` #FFFFFF | 17.07 | 4.5 | body text on cards |
| `ink` #121B33 | `subtle` #D9E2EB | 13.03 | 4.5 | text on a sunk fill |
| `ink` #121B33 | `surface_raised` #FFFFFF | 17.07 | 4.5 | text on sheets |
| `ink2` #44506B | `bg` #E6ECF2 | 6.77 | 4.5 | secondary text |
| `ink2` #44506B | `surface` #FFFFFF | 8.06 | 4.5 | secondary text on cards |
| `ink2` #44506B | `subtle` #D9E2EB | 6.15 | 4.5 | secondary text on a sunk fill |
| `ink3` #586480 | `bg` #E6ECF2 | 4.97 | 4.5 | captions, datelines |
| `ink3` #586480 | `surface` #FFFFFF | 5.92 | 4.5 | captions on cards |
| `ink3` #586480 | `subtle` #D9E2EB | 4.52 | 4.5 | captions on a sunk fill |
| `ink3` #586480 | `surface_raised` #FFFFFF | 5.92 | 4.5 | captions on sheets |
| `ink` #121B33 | `well` #FFFFFF | 17.07 | 4.5 | «905» in the plate |
| `ink2` #44506B | `well` #FFFFFF | 8.06 | 4.5 | «ккал осталось» |
| `ink3` #586480 | `well` #FFFFFF | 5.92 | 4.5 | «съедено 1 067» |
| `accent_ink` #B72E17 | `bg` #E6ECF2 | 5.16 | 4.5 | links, active tab |
| `accent_ink` #B72E17 | `surface` #FFFFFF | 6.15 | 4.5 | accent text on cards |
| `accent_ink` #B72E17 | `subtle` #D9E2EB | 4.69 | 4.5 | accent text on a sunk fill |
| `accent_ink` #B72E17 | `accent_tint` #FADDD5 | 4.79 | 4.5 | selected chip label, tint button |
| `accent_on` #FFFFFF | `accent` #D9381E | 4.63 | 4.5 | primary button label |
| `accent_on` #FFFFFF | `accent_pressed` #B92B14 | 6.14 | 4.5 | primary button, pressed |
| `ink` #121B33 | `accent_tint` #FADDD5 | 13.30 | 4.5 | text on a selected chip |
| `good_ink` #14663F | `bg` #E6ECF2 | 5.88 | 4.5 | «в норме» |
| `good_ink` #14663F | `surface` #FFFFFF | 7.00 | 4.5 | status words on cards |
| `good_ink` #14663F | `good_tint` #CBE7DA | 5.32 | 4.5 | «уверенно» chip |
| `warn_ink` #735000 | `bg` #E6ECF2 | 6.13 | 4.5 | «маловато», «долг» |
| `warn_ink` #735000 | `surface` #FFFFFF | 7.30 | 4.5 | attention words on cards |
| `warn_ink` #735000 | `warn_tint` #FCEBBD | 6.17 | 4.5 | question label, a draft row |
| `ink` #121B33 | `warn_tint` #FCEBBD | 14.43 | 4.5 | question text |
| `ink2` #44506B | `warn_tint` #FCEBBD | 6.82 | 4.5 | «Не ответишь — посчитаю как…» |
| `bad_ink` #A0264F | `bg` #E6ECF2 | 6.12 | 4.5 | «Удалить аккаунт» |
| `bad_ink` #A0264F | `surface` #FFFFFF | 7.28 | 4.5 | errors, «перебор» on cards |
| `bad_ink` #A0264F | `bad_tint` #F6D9E3 | 5.53 | 4.5 | error banner |
| `ink` #121B33 | `bad_tint` #F6D9E3 | 12.97 | 4.5 | text on the error banner |
| `water_ink` #14548C | `bg` #E6ECF2 | 6.59 | 4.5 | water words |
| `water_ink` #14548C | `surface` #FFFFFF | 7.85 | 4.5 | water words on cards |
| `water_ink` #14548C | `water_tint` #D3E7F8 | 6.19 | 4.5 | «+250 мл» label |
| `ink` #121B33 | `good_tint` #CBE7DA | 12.99 | 4.5 | text on herb tint |
| `photo_label` #FFFFFF | `photo_chip` #121B33 | 17.07 | 4.5 | «+2» over a photo |
| `toast_fg` #EDF1FA | `toast_bg` #121B33 | 15.09 | 4.5 | toast text |
| `toast_act` #FF8E72 | `toast_bg` #121B33 | 7.61 | 4.5 | «Отменить» in a toast |
| `accent` #D9381E | `bg` #E6ECF2 | 3.89 | 3 | primary button edge on the screen |
| `accent` #D9381E | `surface` #FFFFFF | 4.63 | 3 | primary button on cards, toggle on, tab-bar «+» |
| `focus` #223E94 | `bg` #E6ECF2 | 8.08 | 3 | focus ring |
| `focus` #223E94 | `surface` #FFFFFF | 9.61 | 3 | focus ring on cards |
| `field` #6F7E98 | `bg` #E6ECF2 | 3.45 | 3 | input border, toggle-off outline |
| `field` #6F7E98 | `surface` #FFFFFF | 4.11 | 3 | input border on cards |
| `ink2` #44506B | `surface` #FFFFFF | 8.06 | 3 | icons |
| `ink3` #586480 | `surface` #FFFFFF | 5.92 | 3 | inactive tab icons |
| `good` #298C61 | `surface` #FFFFFF | 4.18 | 3 | plate arc, herb meter |
| `good` #298C61 | `good_tint` #CBE7DA | 3.18 | 3 | plate arc against its track |
| `warn` #A57100 | `surface` #FFFFFF | 4.23 | 3 | mustard meter, dashed draft frame |
| `warn` #A57100 | `warn_tint` #FCEBBD | 3.58 | 3 | hatch stripes, mustard meter on their ground |
| `warn` #A57100 | `subtle` #D9E2EB | 3.23 | 3 | mustard meter on a sunk track |
| `bad` #A0264F | `surface` #FFFFFF | 7.28 | 3 | beet meter |
| `bad` #A0264F | `bad_tint` #F6D9E3 | 5.53 | 3 | beet meter on its track |
| `water` #2B87D3 | `surface` #FFFFFF | 3.81 | 3 | water meter |
| `water` #2B87D3 | `water_tint` #D3E7F8 | 3.01 | 3 | water meter against its track |
| `chart_bar` #8291AA | `surface` #FFFFFF | 3.19 | 3 | kcal bars |
| `chart_over` #A0264F | `surface` #FFFFFF | 7.28 | 3 | overage segment |
| `chart_over` #A0264F | `chart_bar` #8291AA | 2.28 | 1.4 | overage vs the bar under it (also separated by a 2 px gap) |
| `chart_target` #44506B | `surface` #FFFFFF | 8.06 | 3 | target step line |
| `chart_maint` #586480 | `surface` #FFFFFF | 5.92 | 3 | maintenance dotted line |
| `chart_est` #223E94 | `surface` #FFFFFF | 9.61 | 3 | estimate line |
| `chart_scale` #121B33 | `surface` #FFFFFF | 17.07 | 3 | weigh-in dots |
| `line_strong` #AEBCCC | `surface` #FFFFFF | 1.93 | 1.2 | empty-day dash (decorative, the day is also listed) |
| `rim_on` #FFFFFF | `rim` #223E94 | 9.61 | 4.5 | the person's own bubble |
| `rim` #223E94 | `bg` #E6ECF2 | 8.08 | 3 | rim on the screen: avatar, tab bar line |
| `rim` #223E94 | `surface` #FFFFFF | 9.61 | 3 | rim on enamel: plate, photos, sheets |
| `rim` #223E94 | `surface_raised` #FFFFFF | 9.61 | 3 | rim of a dialog |
| `ink2` #44506B | `good_tint` #CBE7DA | 6.13 | 4.5 | secondary text on the «записано» row |
| `water_ink` #14548C | `water_level` #A4CBEE | 4.62 | 4.5 | «1 250 из 2 700» over the water level |
| `ink3` #586480 | `water_tint` #D3E7F8 | 4.66 | 4.5 | captions on the water screen |
| `ink` #121B33 | `water_tint` #D3E7F8 | 13.46 | 4.5 | the total on the water screen |
| `ink2` #44506B | `accent_tint` #FADDD5 | 6.28 | 4.5 | the change of a selected chip |
| `accent_ink` #B72E17 | `water_tint` #D3E7F8 | 4.85 | 4.5 | «‹ Сегодня» on the water screen |
| `ink2` #44506B | `water_tint` #D3E7F8 | 6.35 | 4.5 | «…» and what is left on the water screen |

**dark**

| foreground | on | ratio | needs | use |
|---|---|---:|---:|---|
| `ink` #EDF1FA | `bg` #0E1422 | 16.26 | 4.5 | body text on the screen |
| `ink` #EDF1FA | `surface` #182034 | 14.33 | 4.5 | body text on cards |
| `ink` #EDF1FA | `subtle` #26304A | 11.57 | 4.5 | text on a sunk fill |
| `ink` #EDF1FA | `surface_raised` #1F2942 | 12.77 | 4.5 | text on sheets |
| `ink2` #B5BFD6 | `bg` #0E1422 | 9.97 | 4.5 | secondary text |
| `ink2` #B5BFD6 | `surface` #182034 | 8.79 | 4.5 | secondary text on cards |
| `ink2` #B5BFD6 | `subtle` #26304A | 7.10 | 4.5 | secondary text on a sunk fill |
| `ink3` #95A1BC | `bg` #0E1422 | 7.10 | 4.5 | captions, datelines |
| `ink3` #95A1BC | `surface` #182034 | 6.26 | 4.5 | captions on cards |
| `ink3` #95A1BC | `subtle` #26304A | 5.05 | 4.5 | captions on a sunk fill |
| `ink3` #95A1BC | `surface_raised` #1F2942 | 5.57 | 4.5 | captions on sheets |
| `ink` #EDF1FA | `well` #182034 | 14.33 | 4.5 | «905» in the plate |
| `ink2` #B5BFD6 | `well` #182034 | 8.79 | 4.5 | «ккал осталось» |
| `ink3` #95A1BC | `well` #182034 | 6.26 | 4.5 | «съедено 1 067» |
| `accent_ink` #FF8E72 | `bg` #0E1422 | 8.20 | 4.5 | links, active tab |
| `accent_ink` #FF8E72 | `surface` #182034 | 7.23 | 4.5 | accent text on cards |
| `accent_ink` #FF8E72 | `subtle` #26304A | 5.84 | 4.5 | accent text on a sunk fill |
| `accent_ink` #FF8E72 | `accent_tint` #45221B | 6.25 | 4.5 | selected chip label, tint button |
| `accent_on` #200B04 | `accent` #E66147 | 5.55 | 4.5 | primary button label |
| `accent_on` #200B04 | `accent_pressed` #F0775E | 6.76 | 4.5 | primary button, pressed |
| `ink` #EDF1FA | `accent_tint` #45221B | 12.39 | 4.5 | text on a selected chip |
| `good_ink` #86DAB3 | `bg` #0E1422 | 11.12 | 4.5 | «в норме» |
| `good_ink` #86DAB3 | `surface` #182034 | 9.80 | 4.5 | status words on cards |
| `good_ink` #86DAB3 | `good_tint` #173B30 | 7.45 | 4.5 | «уверенно» chip |
| `warn_ink` #F3CB6C | `bg` #0E1422 | 11.88 | 4.5 | «маловато», «долг» |
| `warn_ink` #F3CB6C | `surface` #182034 | 10.48 | 4.5 | attention words on cards |
| `warn_ink` #F3CB6C | `warn_tint` #3A3016 | 8.41 | 4.5 | question label, a draft row |
| `ink` #EDF1FA | `warn_tint` #3A3016 | 11.50 | 4.5 | question text |
| `ink2` #B5BFD6 | `warn_tint` #3A3016 | 7.05 | 4.5 | «Не ответишь — посчитаю как…» |
| `bad_ink` #F58FB1 | `bg` #0E1422 | 8.27 | 4.5 | «Удалить аккаунт» |
| `bad_ink` #F58FB1 | `surface` #182034 | 7.29 | 4.5 | errors, «перебор» on cards |
| `bad_ink` #F58FB1 | `bad_tint` #431C2F | 6.53 | 4.5 | error banner |
| `ink` #EDF1FA | `bad_tint` #431C2F | 12.84 | 4.5 | text on the error banner |
| `water_ink` #9CCFF7 | `bg` #0E1422 | 11.11 | 4.5 | water words |
| `water_ink` #9CCFF7 | `surface` #182034 | 9.79 | 4.5 | water words on cards |
| `water_ink` #9CCFF7 | `water_tint` #17314A | 8.05 | 4.5 | «+250 мл» label |
| `ink` #EDF1FA | `good_tint` #173B30 | 10.89 | 4.5 | text on herb tint |
| `photo_label` #FFFFFF | `photo_chip` #0E1422 | 18.39 | 4.5 | «+2» over a photo |
| `toast_fg` #121B33 | `toast_bg` #EDF1FA | 15.09 | 4.5 | toast text |
| `toast_act` #B72E17 | `toast_bg` #EDF1FA | 5.43 | 4.5 | «Отменить» in a toast |
| `accent` #E66147 | `bg` #0E1422 | 5.40 | 3 | primary button edge on the screen |
| `accent` #E66147 | `surface` #182034 | 4.76 | 3 | primary button on cards, toggle on, tab-bar «+» |
| `focus` #7D9BFF | `bg` #0E1422 | 7.01 | 3 | focus ring |
| `focus` #7D9BFF | `surface` #182034 | 6.18 | 3 | focus ring on cards |
| `field` #7888AB | `bg` #0E1422 | 5.17 | 3 | input border, toggle-off outline |
| `field` #7888AB | `surface` #182034 | 4.56 | 3 | input border on cards |
| `ink2` #B5BFD6 | `surface` #182034 | 8.79 | 3 | icons |
| `ink3` #95A1BC | `surface` #182034 | 6.26 | 3 | inactive tab icons |
| `good` #50C08E | `surface` #182034 | 7.16 | 3 | plate arc, herb meter |
| `good` #50C08E | `good_tint` #173B30 | 5.44 | 3 | plate arc against its track |
| `warn` #F0B93A | `surface` #182034 | 9.04 | 3 | mustard meter, dashed draft frame |
| `warn` #F0B93A | `warn_tint` #3A3016 | 7.25 | 3 | hatch stripes, mustard meter on their ground |
| `warn` #F0B93A | `subtle` #26304A | 7.30 | 3 | mustard meter on a sunk track |
| `bad` #C86B98 | `surface` #182034 | 4.64 | 3 | beet meter |
| `bad` #C86B98 | `bad_tint` #431C2F | 4.16 | 3 | beet meter on its track |
| `water` #4E9FE0 | `surface` #182034 | 5.68 | 3 | water meter |
| `water` #4E9FE0 | `water_tint` #17314A | 4.67 | 3 | water meter against its track |
| `chart_bar` #66759A | `surface` #182034 | 3.53 | 3 | kcal bars |
| `chart_over` #F58FB1 | `surface` #182034 | 7.29 | 3 | overage segment |
| `chart_over` #F58FB1 | `chart_bar` #66759A | 2.06 | 1.4 | overage vs the bar under it (also separated by a 2 px gap) |
| `chart_target` #B5BFD6 | `surface` #182034 | 8.79 | 3 | target step line |
| `chart_maint` #95A1BC | `surface` #182034 | 6.26 | 3 | maintenance dotted line |
| `chart_est` #7D9BFF | `surface` #182034 | 6.18 | 3 | estimate line |
| `chart_scale` #EDF1FA | `surface` #182034 | 14.33 | 3 | weigh-in dots |
| `line_strong` #475779 | `surface` #182034 | 2.24 | 1.2 | empty-day dash (decorative, the day is also listed) |
| `rim_on` #0E1422 | `rim` #7D9BFF | 7.01 | 4.5 | the person's own bubble |
| `rim` #7D9BFF | `bg` #0E1422 | 7.01 | 3 | rim on the screen: avatar, tab bar line |
| `rim` #7D9BFF | `surface` #182034 | 6.18 | 3 | rim on enamel: plate, photos, sheets |
| `rim` #7D9BFF | `surface_raised` #1F2942 | 5.50 | 3 | rim of a dialog |
| `ink2` #B5BFD6 | `good_tint` #173B30 | 6.68 | 4.5 | secondary text on the «записано» row |
| `water_ink` #9CCFF7 | `water_level` #275074 | 5.10 | 4.5 | «1 250 из 2 700» over the water level |
| `ink3` #95A1BC | `water_tint` #17314A | 5.15 | 4.5 | captions on the water screen |
| `ink` #EDF1FA | `water_tint` #17314A | 11.79 | 4.5 | the total on the water screen |
| `ink2` #B5BFD6 | `accent_tint` #45221B | 7.60 | 4.5 | the change of a selected chip |
| `accent_ink` #FF8E72 | `water_tint` #17314A | 5.95 | 4.5 | «‹ Сегодня» on the water screen |
| `ink2` #B5BFD6 | `water_tint` #17314A | 7.23 | 4.5 | «…» and what is left on the water screen |

**Colour-vision check** (OKLab ΔE×100 after Machado 2009 simulation; ≥ 8 reads as different)

| pair | mode | normal | протан | дейтан | тритан | note |
|---|---|---:|---:|---:|---:|---|
| `accent` / `bad` | light | 14.2 | 13.2 | 14.7 | 13.5 | action (tomato) vs danger (beet): also differ by shape: fill vs outline/text + trash icon |
| `accent` / `bad` | dark | 11.5 | 11.8 | 11.6 | 8.6 | action (tomato) vs danger (beet): also differ by shape: fill vs outline/text + trash icon |
| `chart_bar` / `chart_over` | light | 24.9 | 26.4 | 17.9 | 28.1 | kcal bar vs its overage |
| `chart_bar` / `chart_over` | dark | 24.8 | 14.5 | 22.5 | 27.4 | kcal bar vs its overage |
| `good` / `warn` | light | 15.8 | 8.0 | 9.5 | 20.5 | within vs attention (plate arc, meters) |
| `good` / `warn` | dark | 19.4 | 10.1 | 15.3 | 24.1 | within vs attention (plate arc, meters) |
| `warn` / `bad` | light | 20.1 | 20.4 | 14.5 | 14.1 | attention vs over |
| `warn` / `bad` | dark | 26.3 | 26.9 | 23.7 | 17.1 | attention vs over |
| `good` / `bad` | light | 28.3 | 21.5 | 8.7 | 30.4 | within vs over |
| `good` / `bad` | dark | 26.7 | 19.3 | 8.9 | 27.2 | within vs over |
| `chart_est` / `chart_scale` | light | 19.6 | 20.7 | 19.5 | 18.7 | estimate line vs weigh-in dots (also line vs dot) |
| `chart_est` / `chart_scale` | dark | 28.3 | 26.6 | 29.8 | 27.1 | estimate line vs weigh-in dots (also line vs dot) |
