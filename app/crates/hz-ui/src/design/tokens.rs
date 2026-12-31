//! Tokens of «Эмаль» (docs/app/DESIGN.md §3, §5, §7): every colour is a role, light white enamel and dark navy;
//! spacing on a grid of 4, radii, elevation and motion. Views read the active palette with
//! [`pal`] and never paint a raw hex value: the hex values live only in [`LIGHT`] and [`DARK`].
//!
//! The contrast of every pair DESIGN.md Appendix A lists is checked by the tests at the bottom (WCAG 2.x): 4,5 : 1 for text, 3 : 1 for arcs, bars, icons and input borders, 0 failures.

use std::time::Duration;

use gpui::{App, BoxShadow, Global, Hsla, Rgba, point, px};

/// An opaque colour from `0xRRGGBB`.
pub fn color(hex: u32) -> Hsla {
    gpui::rgb(hex).into()
}

/// A colour with alpha from 8-bit channels and an opacity (`rgba(18,27,51,.45)`).
pub fn rgba(r: u8, g: u8, b: u8, a: f32) -> Hsla {
    Rgba {
        r: r as f32 / 255.,
        g: g as f32 / 255.,
        b: b as f32 / 255.,
        a,
    }
    .into()
}

macro_rules! roles {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {
        /// Every colour role for one appearance (DESIGN.md §3.1).
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Palette {
            pub dark: bool,
            $($(#[$doc])* pub $name: Hsla,)*
            /// Overlays that are not contrast-checked (scrim, photo scrim).
            pub overlay: Overlays,
        }

        /// The same roles as `0xRRGGBB`: the one place hex values are written.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct Hex {
            $(pub $name: u32,)*
        }

        impl Hex {
            pub fn palette(&self, dark: bool, overlay: Overlays) -> Palette {
                Palette { dark, $($name: color(self.$name),)* overlay }
            }

            /// A role by its name in DESIGN.md (`"ink3"`), for the contrast tests.
            pub fn by_name(&self, name: &str) -> Option<u32> {
                match name {
                    $(stringify!($name) => Some(self.$name),)*
                    _ => None,
                }
            }
        }
    };
}

roles! {
    /// Screen background: cool grey-blue / night navy.
    bg,
    /// Enamel: cards, groups, tab bar, sheets, quiet buttons.
    surface,
    /// Dialogs, menus, anything over a scrim.
    surface_raised,
    /// Sunk fills: tracks, quiet panels, the composer's field.
    subtle,
    /// Pressed quiet surfaces, calendar ring track.
    subtle_strong,
    /// The plate's disc (= surface).
    well,
    /// Hairlines, and the 1,5 px edge of quiet buttons and chips.
    line,
    /// The sheet's grab, empty-day dash, dashed «no norm» rim.
    line_strong,
    /// Input border, toggle-off outline and knob (≥ 3 : 1).
    field,
    /// Cobalt: the thin rim of enamelware. The plate, round photos, the avatar, the top edge of the tab bar and of
    /// sheets, the person's own bubble. Never a status, never a fill of a button.
    rim,
    /// Text and icons on `rim`.
    rim_on,
    /// The halo of the focus ring.
    rim_tint,
    /// Primary text, big numbers.
    ink,
    /// Secondary text, icons.
    ink2,
    /// Captions, datelines, inactive tabs, axes.
    ink3,
    /// Disabled text (exempt from contrast).
    ink_disabled,
    /// Tomato: primary button, «+», toggle on, selected chip border.
    accent,
    accent_pressed,
    /// Text and icons on `accent`.
    accent_on,
    /// Links, active tab, accent text.
    accent_ink,
    /// Selected chip, tint buttons.
    accent_tint,
    accent_tint_strong,
    /// Herb: plate arc, meters within target, «уверенно».
    good,
    good_ink,
    good_tint,
    /// Mustard for thin marks that carry meaning: meters, a dashed frame, a rule (≥ 3 : 1).
    warn,
    warn_ink,
    /// The draft that waits, question panels, hatch ground.
    warn_tint,
    /// Bright mustard of the design for the wide hatch of a draft's share on the plate. Decorative (1,8 : 1 on its
    /// ground in the light theme, not in the contrast table): the share is always named in words too.
    warn_fill,
    /// Beet: arc over +10 %, meter over budget, error ring.
    bad,
    bad_ink,
    bad_tint,
    /// Water only: meter, waves.
    water,
    water_ink,
    water_tint,
    /// The filled part of the water card, text runs over it (`water` 30 % on `water_tint`).
    water_level,
    /// Kcal bar up to the target.
    chart_bar,
    /// The part of a bar above the bank-adjusted target.
    chart_over,
    /// Dashed step line: the target with the bank.
    chart_target,
    /// Dotted line: maintenance (расход).
    chart_maint,
    /// Weight estimate line.
    chart_est,
    /// ±10 % band of the estimate.
    chart_band,
    /// Weigh-in dots.
    chart_scale,
    /// Chart grid hairline.
    grid,
    /// Toast and chart tooltip (inverse).
    toast_bg,
    toast_fg,
    toast_act,
    /// Opaque chip on a photo («+2», «1 / 3», lock).
    photo_chip,
    photo_label,
    /// Focus ring 2 px (+ a 4 px `rim_tint` halo); = rim.
    focus,
    /// Knob of a toggle that is on (both themes).
    toggle_knob,
    /// The tab bar's fill (= surface).
    tab,
}

/// Overlays: under sheets and dialogs (never blurred), behind status-bar glyphs on a photo header.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Overlays {
    pub scrim: Hsla,
    /// Top stop of the 2-stop photo scrim; the bottom stop is transparent.
    pub photo_scrim: Hsla,
}

impl Palette {
    /// Macros have no hue of their own (§3.1): their labels use `ink2`, their meters the status colour.
    pub fn protein(&self) -> Hsla {
        self.ink2
    }
    pub fn fat(&self) -> Hsla {
        self.ink2
    }
    pub fn carbs(&self) -> Hsla {
        self.ink2
    }
    pub fn fiber(&self) -> Hsla {
        self.ink2
    }
}

/// White enamel, the day.
pub const LIGHT: Hex = Hex {
    bg: 0xE6ECF2,
    surface: 0xFFFFFF,
    surface_raised: 0xFFFFFF,
    subtle: 0xD9E2EB,
    subtle_strong: 0xC6D2DF,
    well: 0xFFFFFF,
    line: 0xC9D4E0,
    line_strong: 0xAEBCCC,
    field: 0x6F7E98,
    rim: 0x223E94,
    rim_on: 0xFFFFFF,
    rim_tint: 0xD3DCF3,
    ink: 0x121B33,
    ink2: 0x44506B,
    ink3: 0x586480,
    ink_disabled: 0x97A3B7,
    accent: 0xD9381E,
    accent_pressed: 0xB92B14,
    accent_on: 0xFFFFFF,
    accent_ink: 0xB72E17,
    accent_tint: 0xFADDD5,
    accent_tint_strong: 0xF3C3B6,
    good: 0x298C61,
    good_ink: 0x14663F,
    good_tint: 0xCBE7DA,
    warn: 0xA57100,
    warn_ink: 0x735000,
    warn_tint: 0xFCEBBD,
    warn_fill: 0xE3A400,
    bad: 0xA0264F,
    bad_ink: 0xA0264F,
    bad_tint: 0xF6D9E3,
    water: 0x2B87D3,
    water_ink: 0x14548C,
    water_tint: 0xD3E7F8,
    water_level: 0xA4CBEE,
    chart_bar: 0x8291AA,
    chart_over: 0xA0264F,
    chart_target: 0x44506B,
    chart_maint: 0x586480,
    chart_est: 0x223E94,
    chart_band: 0xD9E2EB,
    chart_scale: 0x121B33,
    grid: 0xDFE6EE,
    toast_bg: 0x121B33,
    toast_fg: 0xEDF1FA,
    toast_act: 0xFF8E72,
    photo_chip: 0x121B33,
    photo_label: 0xFFFFFF,
    focus: 0x223E94,
    toggle_knob: 0xFFFFFF,
    tab: 0xFFFFFF,
};

/// Navy enamel, the evening.
pub const DARK: Hex = Hex {
    bg: 0x0E1422,
    surface: 0x182034,
    surface_raised: 0x1F2942,
    subtle: 0x26304A,
    subtle_strong: 0x33405F,
    well: 0x182034,
    line: 0x2E3A56,
    line_strong: 0x475779,
    field: 0x7888AB,
    rim: 0x7D9BFF,
    rim_on: 0x0E1422,
    rim_tint: 0x27356A,
    ink: 0xEDF1FA,
    ink2: 0xB5BFD6,
    ink3: 0x95A1BC,
    ink_disabled: 0x5C6885,
    accent: 0xE66147,
    accent_pressed: 0xF0775E,
    accent_on: 0x200B04,
    accent_ink: 0xFF8E72,
    accent_tint: 0x45221B,
    accent_tint_strong: 0x5B2D23,
    good: 0x50C08E,
    good_ink: 0x86DAB3,
    good_tint: 0x173B30,
    warn: 0xF0B93A,
    warn_ink: 0xF3CB6C,
    warn_tint: 0x3A3016,
    warn_fill: 0xF0B93A,
    bad: 0xC86B98,
    bad_ink: 0xF58FB1,
    bad_tint: 0x431C2F,
    water: 0x4E9FE0,
    water_ink: 0x9CCFF7,
    water_tint: 0x17314A,
    water_level: 0x275074,
    chart_bar: 0x66759A,
    chart_over: 0xF58FB1,
    chart_target: 0xB5BFD6,
    chart_maint: 0x95A1BC,
    chart_est: 0x7D9BFF,
    chart_band: 0x26304A,
    chart_scale: 0xEDF1FA,
    grid: 0x26304A,
    toast_bg: 0xEDF1FA,
    toast_fg: 0x121B33,
    toast_act: 0xB72E17,
    photo_chip: 0x0E1422,
    photo_label: 0xFFFFFF,
    focus: 0x7D9BFF,
    toggle_knob: 0xFFFFFF,
    tab: 0x182034,
};

pub fn light() -> Palette {
    LIGHT.palette(
        false,
        Overlays {
            scrim: rgba(18, 27, 51, 0.45),
            photo_scrim: rgba(18, 27, 51, 0.55),
        },
    )
}

pub fn dark() -> Palette {
    DARK.palette(
        true,
        Overlays {
            scrim: rgba(4, 7, 14, 0.62),
            photo_scrim: rgba(4, 7, 14, 0.6),
        },
    )
}

/// The palette in use (a gpui global, set by `design::follow`).
pub struct ActivePalette(pub Palette);
impl Global for ActivePalette {}

/// The active palette; light before the first `follow`.
pub fn pal(cx: &App) -> Palette {
    cx.try_global::<ActivePalette>()
        .map(|p| p.0)
        .unwrap_or_else(light)
}

// ---------------------------------------------------------------- space (grid of 4, §5)

/// Screen margin for cards and lists.
pub const MARGIN: f32 = 16.;
/// Space above a section header.
pub const SECTION_ABOVE: f32 = 18.;
/// Space below a section header.
pub const SECTION_BELOW: f32 = 8.;
/// The smallest touch target.
pub const HIT: f32 = 44.;

/// Tab bar without the home area (its 2 px rim included); the shell adds the bottom inset.
pub const TAB_BAR: f32 = 58.;
/// Dock above the tab bar: 10 + 52 + 10.
pub const DOCK: f32 = 72.;
/// Below this width the phone layout (narrow) is used.
pub const NARROW: f32 = 600.;
/// Width of the content column in the wide layout.
pub const COLUMN_W: f32 = 520.;

// ---------------------------------------------------------------- radii (§5)

pub const R_XS: f32 = 6.;
pub const R_SM: f32 = 10.;
pub const R_MD: f32 = 14.;
pub const R_LG: f32 = 18.;
pub const R_XL: f32 = 20.;
pub const R_GROUP: f32 = 20.;
pub const R_CARD: f32 = 20.;
/// Sheets (top corners), the cards of the inbox stack.
pub const R_SHEET: f32 = 28.;

/// The width of the cobalt rim: the tab bar's and a sheet's top edge, the avatar, a card of the stack.
pub const RIM: f32 = 2.;
/// The rim of a round photo, outside its white gap.
pub const RIM_PIC: f32 = 1.5;
/// The white gap between a photo and its rim.
pub const RIM_GAP: f32 = 3.;

// ---------------------------------------------------------------- elevation (§5)

fn shadow(color: Hsla, y: f32, blur: f32, spread: f32) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    }
}

/// The selected segment, a small raised chip. Cards and groups are flat: enamel on the table, no shadow.
pub fn sh1(p: &Palette) -> Vec<BoxShadow> {
    let a = if p.dark { 0.35 } else { 0.10 };
    vec![shadow(rgba(18, 27, 51, a), 1., 2., 0.)]
}

/// What really lies above the screen: the plate, toasts, dialogs, a card of the stack, buttons on a photo.
pub fn sh2(p: &Palette) -> Vec<BoxShadow> {
    if p.dark {
        vec![
            shadow(rgba(0, 0, 0, 0.35), 1., 2., 0.),
            shadow(rgba(0, 0, 0, 0.55), 10., 28., -12.),
        ]
    } else {
        vec![
            shadow(rgba(18, 27, 51, 0.08), 1., 2., 0.),
            shadow(rgba(18, 27, 51, 0.28), 10., 28., -12.),
        ]
    }
}

/// The knob of a toggle that is on.
pub fn sh_knob() -> Vec<BoxShadow> {
    vec![shadow(rgba(18, 27, 51, 0.3), 1., 3., 0.)]
}

/// The halo of the focus ring.
pub fn sh_focus(p: &Palette) -> Vec<BoxShadow> {
    vec![shadow(p.rim_tint, 0., 0., 4.)]
}

// ---------------------------------------------------------------- motion (§7)

/// Press state, chip select, the check stamp.
pub const FAST: Duration = Duration::from_millis(140);
/// Card collapse, scrim fade, an AI reply appearing.
pub const BASE: Duration = Duration::from_millis(240);
/// The content moving with the soft keyboard.
pub const KEYBOARD: Duration = Duration::from_millis(280);
/// A sheet opening; closing takes [`BASE`].
pub const SHEET_OPEN: Duration = KEYBOARD;
/// A row or a card leaving (the inbox).
pub const LEAVE: Duration = Duration::from_millis(320);
/// A photo flying to its place, a pop.
pub const FLY: Duration = Duration::from_millis(520);
/// The plate's arc growing to its value, the odometer.
pub const SCORE: Duration = Duration::from_millis(650);
/// The water level finding its place (with [`spring`](crate::motion::spring)).
pub const POUR: Duration = Duration::from_millis(900);
/// Step between rows leaving after «Записать все».
pub const STAGGER: Duration = Duration::from_millis(60);
/// One cycle of the skeleton's pulse.
pub const PULSE: Duration = Duration::from_millis(1200);
/// With reduce motion every transition is an opacity change of this length.
pub const REDUCED: Duration = FAST;

/// How long a tapped button stays pressed (a finger's tap has no frame between down and up).
pub const PRESS: Duration = Duration::from_millis(120);

/// Undo windows (§9.12, §9.18).
pub const UNDO_ONE: Duration = Duration::from_secs(6);
pub const UNDO_ALL: Duration = Duration::from_secs(8);
pub const TOAST_INFO: Duration = Duration::from_secs(4);

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: f64 = 4.5;
    const UI: f64 = 3.0;

    /// DESIGN.md Appendix A: (foreground, background, needs, use).
    const PAIRS: &[(&str, &str, f64, &str)] = &[
        ("ink", "bg", TEXT, "body text on the screen"),
        ("ink", "surface", TEXT, "body text on cards"),
        ("ink", "subtle", TEXT, "text on a sunk fill"),
        ("ink", "surface_raised", TEXT, "text on sheets"),
        ("ink2", "bg", TEXT, "secondary text"),
        ("ink2", "surface", TEXT, "secondary text on cards"),
        ("ink2", "subtle", TEXT, "secondary text on a sunk fill"),
        ("ink3", "bg", TEXT, "captions, datelines"),
        ("ink3", "surface", TEXT, "captions on cards"),
        ("ink3", "subtle", TEXT, "captions on a sunk fill"),
        ("ink3", "surface_raised", TEXT, "captions on sheets"),
        ("ink", "well", TEXT, "«905» in the plate"),
        ("ink2", "well", TEXT, "«ккал осталось»"),
        ("ink3", "well", TEXT, "«съедено 1 067»"),
        ("accent_ink", "bg", TEXT, "links, active tab"),
        ("accent_ink", "surface", TEXT, "accent text on cards"),
        ("accent_ink", "subtle", TEXT, "accent text on a sunk fill"),
        (
            "accent_ink",
            "accent_tint",
            TEXT,
            "selected chip label, tint button",
        ),
        ("accent_on", "accent", TEXT, "primary button label"),
        (
            "accent_on",
            "accent_pressed",
            TEXT,
            "primary button, pressed",
        ),
        ("ink", "accent_tint", TEXT, "text on a selected chip"),
        ("good_ink", "bg", TEXT, "«в норме»"),
        ("good_ink", "surface", TEXT, "status words on cards"),
        ("good_ink", "good_tint", TEXT, "«уверенно» chip"),
        ("warn_ink", "bg", TEXT, "«маловато», «долг»"),
        ("warn_ink", "surface", TEXT, "attention words on cards"),
        ("warn_ink", "warn_tint", TEXT, "question label, a draft row"),
        ("ink", "warn_tint", TEXT, "question text"),
        ("ink2", "warn_tint", TEXT, "«Не ответишь — посчитаю как…»"),
        ("bad_ink", "bg", TEXT, "«Удалить аккаунт»"),
        ("bad_ink", "surface", TEXT, "errors, «перебор» on cards"),
        ("bad_ink", "bad_tint", TEXT, "error banner"),
        ("ink", "bad_tint", TEXT, "text on the error banner"),
        ("water_ink", "bg", TEXT, "water words"),
        ("water_ink", "surface", TEXT, "water words on cards"),
        ("water_ink", "water_tint", TEXT, "«+250 мл» label"),
        ("ink", "good_tint", TEXT, "text on herb tint"),
        ("photo_label", "photo_chip", TEXT, "«+2» over a photo"),
        ("toast_fg", "toast_bg", TEXT, "toast text"),
        ("toast_act", "toast_bg", TEXT, "«Отменить» in a toast"),
        ("accent", "bg", UI, "primary button edge on the screen"),
        (
            "accent",
            "surface",
            UI,
            "primary button on cards, toggle on, tab-bar «+»",
        ),
        ("focus", "bg", UI, "focus ring"),
        ("focus", "surface", UI, "focus ring on cards"),
        ("field", "bg", UI, "input border, toggle-off outline"),
        ("field", "surface", UI, "input border on cards"),
        ("ink2", "surface", UI, "icons"),
        ("ink3", "surface", UI, "inactive tab icons"),
        ("good", "surface", UI, "plate arc, herb meter"),
        ("good", "good_tint", UI, "plate arc against its track"),
        ("warn", "surface", UI, "mustard meter, dashed draft frame"),
        (
            "warn",
            "warn_tint",
            UI,
            "hatch stripes, mustard meter on their ground",
        ),
        ("warn", "subtle", UI, "mustard meter on a sunk track"),
        ("bad", "surface", UI, "beet meter"),
        ("bad", "bad_tint", UI, "beet meter on its track"),
        ("water", "surface", UI, "water meter"),
        ("water", "water_tint", UI, "water meter against its track"),
        ("chart_bar", "surface", UI, "kcal bars"),
        ("chart_over", "surface", UI, "overage segment"),
        (
            "chart_over",
            "chart_bar",
            UI - 1.6,
            "overage vs the bar under it (also separated by a 2 px gap)",
        ),
        ("chart_target", "surface", UI, "target step line"),
        ("chart_maint", "surface", UI, "maintenance dotted line"),
        ("chart_est", "surface", UI, "estimate line"),
        ("chart_scale", "surface", UI, "weigh-in dots"),
        (
            "line_strong",
            "surface",
            1.2,
            "empty-day dash (decorative, the day is also listed)",
        ),
        ("rim_on", "rim", TEXT, "the person's own bubble"),
        ("rim", "bg", UI, "rim on the screen: avatar, tab bar line"),
        ("rim", "surface", UI, "rim on enamel: plate, photos, sheets"),
        ("rim", "surface_raised", UI, "rim of a dialog"),
        (
            "ink2",
            "good_tint",
            TEXT,
            "secondary text on the «записано» row",
        ),
        (
            "water_ink",
            "water_level",
            TEXT,
            "«1 250 из 2 700» over the water level",
        ),
        ("ink3", "water_tint", TEXT, "captions on the water screen"),
        ("ink", "water_tint", TEXT, "the total on the water screen"),
        ("ink2", "accent_tint", TEXT, "the change of a selected chip"),
        (
            "accent_ink",
            "water_tint",
            TEXT,
            "«‹ Сегодня» on the water screen",
        ),
        (
            "ink2",
            "water_tint",
            TEXT,
            "«…» and what is left on the water screen",
        ),
    ];

    fn lin(c: u32) -> f64 {
        let c = c as f64 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    fn luminance(hex: u32) -> f64 {
        0.2126 * lin((hex >> 16) & 0xFF)
            + 0.7152 * lin((hex >> 8) & 0xFF)
            + 0.0722 * lin(hex & 0xFF)
    }

    /// WCAG 2.x contrast ratio `(L1 + 0.05) / (L2 + 0.05)`.
    fn ratio(a: u32, b: u32) -> f64 {
        let (la, lb) = (luminance(a), luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    fn failures(name: &str, hex: &Hex) -> Vec<String> {
        PAIRS
            .iter()
            .filter_map(|&(fg, bg, need, what)| {
                let f = hex.by_name(fg).unwrap_or_else(|| panic!("no role {fg}"));
                let b = hex.by_name(bg).unwrap_or_else(|| panic!("no role {bg}"));
                let r = ratio(f, b);
                (r + 1e-9 < need)
                    .then(|| format!("{name}: {fg} on {bg} = {r:.2} < {need} ({what})"))
            })
            .collect()
    }

    #[test]
    fn every_listed_pair_meets_its_contrast_target() {
        let mut bad = failures("light", &LIGHT);
        bad.extend(failures("dark", &DARK));
        assert!(bad.is_empty(), "contrast failures:\n{}", bad.join("\n"));
        assert_eq!(PAIRS.len(), 76, "the 76 pairs of DESIGN.md Appendix A");
    }

    #[test]
    fn the_pairs_people_asked_about_have_the_documented_ratios() {
        // DESIGN.md §3.2, rounded to two decimals as in the spec.
        let cases = [
            ("ink3", "subtle", 4.52, 5.05),
            ("accent_on", "accent", 4.63, 5.55),
            ("accent", "bg", 3.89, 5.40),
            ("rim", "bg", 8.08, 7.01),
            ("rim_on", "rim", 9.61, 7.01),
            ("warn", "warn_tint", 3.58, 7.25),
            ("warn", "subtle", 3.23, 7.30),
            ("good", "good_tint", 3.18, 5.44),
            ("water", "water_tint", 3.01, 4.67),
            ("water_ink", "water_level", 4.62, 5.10),
            ("chart_bar", "surface", 3.19, 3.53),
            ("field", "surface", 4.11, 4.56),
            ("toast_act", "toast_bg", 7.61, 5.43),
        ];
        for (fg, bg, l, d) in cases {
            let rl = ratio(LIGHT.by_name(fg).unwrap(), LIGHT.by_name(bg).unwrap());
            let rd = ratio(DARK.by_name(fg).unwrap(), DARK.by_name(bg).unwrap());
            assert!(
                (rl - l).abs() < 0.006,
                "light {fg} on {bg}: {rl:.3}, spec {l}"
            );
            assert!(
                (rd - d).abs() < 0.006,
                "dark {fg} on {bg}: {rd:.3}, spec {d}"
            );
        }
    }

    #[test]
    fn palettes_are_built_from_the_hex_tables() {
        let p = light();
        assert!(!p.dark && dark().dark);
        assert_eq!(p.accent, color(0xD9381E));
        assert_eq!(dark().accent_on, color(0x200B04));
        assert_eq!(p.tab, p.surface);
        assert_eq!((p.focus, dark().focus), (p.rim, dark().rim));
        assert_eq!(dark().tab, dark().surface);
        assert_eq!(p.protein(), p.ink2);
    }

    /// OKLab distance × 100 of two colours, as seen through `m` (a Machado 2009 matrix at severity 1).
    fn distance(a: u32, b: u32, m: Option<&[[f64; 3]; 3]>) -> f64 {
        let lab = |hex: u32| {
            let v = [
                lin((hex >> 16) & 0xFF),
                lin((hex >> 8) & 0xFF),
                lin(hex & 0xFF),
            ];
            let v = match m {
                Some(m) => m.map(|r| (r[0] * v[0] + r[1] * v[1] + r[2] * v[2]).clamp(0., 1.)),
                None => v,
            };
            let mix = |k: [f64; 3]| (k[0] * v[0] + k[1] * v[1] + k[2] * v[2]).cbrt();
            let l = mix([0.4122214708, 0.5363325363, 0.0514459929]);
            let m = mix([0.2119034982, 0.6806995451, 0.1073969566]);
            let s = mix([0.0883024619, 0.2817188376, 0.6299787005]);
            [
                0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
                1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
                0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
            ]
        };
        let (a, b) = (lab(a), lab(b));
        100. * (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
    }

    /// §3.3: the action and status colours stay apart for every kind of colour vision.
    #[test]
    fn status_colours_differ_for_colour_blind_people() {
        const PROTAN: [[f64; 3]; 3] = [
            [0.152286, 1.052583, -0.204868],
            [0.114503, 0.786281, 0.099216],
            [-0.003882, -0.048116, 1.051998],
        ];
        const DEUTAN: [[f64; 3]; 3] = [
            [0.367322, 0.860646, -0.227968],
            [0.280085, 0.672501, 0.047413],
            [-0.011820, 0.042940, 0.968881],
        ];
        const TRITAN: [[f64; 3]; 3] = [
            [1.255528, -0.076749, -0.178779],
            [-0.078411, 0.930809, 0.147602],
            [0.004733, 0.691367, 0.303900],
        ];
        for (name, hex) in [("light", &LIGHT), ("dark", &DARK)] {
            for (a, b) in [
                ("accent", "bad"),
                ("good", "warn"),
                ("good", "bad"),
                ("warn", "bad"),
                ("chart_bar", "chart_over"),
            ] {
                for m in [None, Some(&PROTAN), Some(&DEUTAN), Some(&TRITAN)] {
                    let d = distance(hex.by_name(a).unwrap(), hex.by_name(b).unwrap(), m);
                    assert!(d >= 8., "{name}: {a} / {b} = {d:.1}");
                }
            }
        }
    }
}
