//! Tokens of «Кухонный стол» (docs/app/DESIGN.md §3, §5, §7): every colour is a role, light «Стол» and dark
//! «Тёплый уголь»; spacing on a grid of 4, radii, elevation and motion. Views read the active palette with
//! [`pal`] and never paint a raw hex value: the hex values live only in [`LIGHT`] and [`DARK`].
//!
//! The contrast of every pair DESIGN.md Appendix A lists is checked by the tests at the bottom (the port of
//! `tools/palette.py`): 4,5 : 1 for text, 3 : 1 for arcs, bars, icons and input borders, 0 failures.

use std::time::Duration;

use gpui::{App, BoxShadow, Global, Hsla, Rgba, point, px};

/// An opaque colour from `0xRRGGBB`.
pub fn color(hex: u32) -> Hsla {
    gpui::rgb(hex).into()
}

/// A colour with alpha from 8-bit channels and an opacity (`rgba(38,24,14,.46)`).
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
    /// Screen background: the tablecloth / warm charcoal.
    bg,
    /// Cards, groups, tab bar, dock, sheets.
    surface,
    /// Menus, the plate's highlight (gradient start).
    surface_raised,
    /// Chip fills, tracks, quiet panels, the AI bubble, the corrected row.
    subtle,
    /// Pressed quiet surfaces, calendar ring track.
    subtle_strong,
    /// The plate's well, the end of its gradient.
    well,
    /// Hairlines: borders, dividers.
    line,
    /// Secondary button and chip border, empty-day dash, dashed «no norm» rim.
    line_strong,
    /// Input border, toggle-off outline and knob (≥ 3 : 1).
    field,
    /// Primary text, big numbers.
    ink,
    /// Secondary text, icons.
    ink2,
    /// Captions, overlines, inactive tabs, axes.
    ink3,
    /// Disabled text (exempt from contrast).
    ink_disabled,
    /// Tomato: primary button, «+» key, toggle on, selected chip border, focus.
    accent,
    accent_pressed,
    /// Text and icons on `accent`.
    accent_on,
    /// Links, active tab, accent text.
    accent_ink,
    /// Selected chip, the person's bubble, tint buttons.
    accent_tint,
    accent_tint_strong,
    /// Herb: plate arc, meters within target, «уверенно».
    good,
    good_ink,
    good_tint,
    /// Mustard: hatch stripes, mustard meter, dashed draft frame, question rule.
    warn,
    warn_ink,
    warn_tint,
    /// Beet: arc over +10 %, meter over budget, error ring.
    bad,
    bad_ink,
    bad_tint,
    /// Enamel: water only.
    water,
    water_ink,
    water_tint,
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
    /// Focus ring 2 px (+ a 4 px `accent_tint` halo).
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

/// «Стол», the day.
pub const LIGHT: Hex = Hex {
    bg: 0xF4EBDD,
    surface: 0xFFFAF3,
    surface_raised: 0xFFFFFF,
    subtle: 0xEDE2D0,
    subtle_strong: 0xE3D5BE,
    well: 0xFBF4EA,
    line: 0xE2D4BE,
    line_strong: 0xD7C7AF,
    field: 0x8F7E68,
    ink: 0x2A2019,
    ink2: 0x57493D,
    ink3: 0x6F6153,
    ink_disabled: 0xB4A898,
    accent: 0xC13D1C,
    accent_pressed: 0xA5321A,
    accent_on: 0xFFFFFF,
    accent_ink: 0xAE3519,
    accent_tint: 0xF8DDD1,
    accent_tint_strong: 0xF1C5B2,
    good: 0x348965,
    good_ink: 0x286A4E,
    good_tint: 0xCDE4DB,
    warn: 0xA06F00,
    warn_ink: 0x7D5600,
    warn_tint: 0xF5E6C3,
    bad: 0x9E2C4C,
    bad_ink: 0x8E2643,
    bad_tint: 0xF5DBE2,
    water: 0x346D9C,
    water_ink: 0x2B5C85,
    water_tint: 0xDCE7F1,
    chart_bar: 0x9C8C7A,
    chart_over: 0x9E2C4C,
    chart_target: 0x57493D,
    chart_maint: 0x6F6153,
    chart_est: 0x57493D,
    chart_band: 0xE3D5BE,
    chart_scale: 0x2A2019,
    grid: 0xEEE4D4,
    toast_bg: 0x2A2019,
    toast_fg: 0xF4EBDD,
    toast_act: 0xF4A386,
    photo_chip: 0x3B2F27,
    photo_label: 0xFFFFFF,
    focus: 0xC13D1C,
    toggle_knob: 0xFFFCF8,
    tab: 0xFFFAF3,
};

/// «Тёплый уголь», the evening.
pub const DARK: Hex = Hex {
    bg: 0x1A1613,
    surface: 0x24201C,
    surface_raised: 0x2C2621,
    subtle: 0x2F2924,
    subtle_strong: 0x3A322C,
    well: 0x2A2420,
    line: 0x3B332D,
    line_strong: 0x4A4038,
    field: 0x85776A,
    ink: 0xF3EADF,
    ink2: 0xCDBFB1,
    ink3: 0xA89989,
    ink_disabled: 0x6B5F55,
    accent: 0xEE7651,
    accent_pressed: 0xF58C6B,
    accent_on: 0x1E120C,
    accent_ink: 0xF48B6A,
    accent_tint: 0x46251A,
    accent_tint_strong: 0x5A2F21,
    good: 0x54A684,
    good_ink: 0x9AD3B5,
    good_tint: 0x1D2C26,
    warn: 0xB99232,
    warn_ink: 0xE6BC66,
    warn_tint: 0x33291A,
    bad: 0xAD5078,
    bad_ink: 0xEE97B2,
    bad_tint: 0x3A1E27,
    water: 0x6AA3D3,
    water_ink: 0x90BCE3,
    water_tint: 0x1F2D3A,
    chart_bar: 0x7E7063,
    chart_over: 0xEE97B2,
    chart_target: 0xCDBFB1,
    chart_maint: 0xA89989,
    chart_est: 0xCDBFB1,
    chart_band: 0x3A322C,
    chart_scale: 0xF3EADF,
    grid: 0x332C26,
    toast_bg: 0xF3EADF,
    toast_fg: 0x1A1613,
    toast_act: 0xAE3519,
    photo_chip: 0x1A1613,
    photo_label: 0xFFFFFF,
    focus: 0xF48B6A,
    toggle_knob: 0xFFFCF8,
    tab: 0x24201C,
};

pub fn light() -> Palette {
    LIGHT.palette(
        false,
        Overlays {
            scrim: rgba(38, 24, 14, 0.46),
            photo_scrim: rgba(20, 12, 6, 0.55),
        },
    )
}

pub fn dark() -> Palette {
    DARK.palette(
        true,
        Overlays {
            scrim: rgba(0, 0, 0, 0.56),
            photo_scrim: rgba(0, 0, 0, 0.6),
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

pub const S1: f32 = 4.;
pub const S2: f32 = 8.;
pub const S3: f32 = 12.;
pub const S4: f32 = 16.;
pub const S5: f32 = 20.;
pub const S6: f32 = 24.;
pub const S8: f32 = 32.;
pub const S10: f32 = 40.;
pub const S12: f32 = 48.;

/// Screen margin for cards and lists.
pub const MARGIN: f32 = 16.;
/// Screen margin for running text and onboarding.
pub const MARGIN_TEXT: f32 = 20.;
/// Gap between cards.
pub const CARD_GAP: f32 = 10.;
/// Space above an overline section header.
pub const SECTION_ABOVE: f32 = 14.;
/// Space below an overline section header.
pub const SECTION_BELOW: f32 = 6.;
/// The smallest touch target.
pub const HIT: f32 = 44.;

/// Tab bar without the home area; the shell adds the bottom inset.
pub const TAB_BAR: f32 = 50.;
/// Dock above the tab bar: 10 + 52 + 10 (+ 1 px hairline).
pub const DOCK: f32 = 73.;
/// Top bar of pushed screens.
pub const TOP_BAR: f32 = 44.;
/// Below this width the phone layout (narrow) is used.
pub const NARROW: f32 = 600.;
/// Width of the content column in the wide layout.
pub const COLUMN_W: f32 = 520.;

// ---------------------------------------------------------------- radii (§5)

pub const R_XS: f32 = 6.;
pub const R_SM: f32 = 10.;
pub const R_MD: f32 = 12.;
pub const R_LG: f32 = 14.;
pub const R_XL: f32 = 16.;
pub const R_GROUP: f32 = 18.;
pub const R_CARD: f32 = 20.;
pub const R_SHEET: f32 = 28.;

// ---------------------------------------------------------------- elevation (§5)

fn shadow(color: Hsla, x: f32, y: f32, blur: f32) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(x), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.),
        inset: false,
    }
}

/// Cards and groups (the 1 px `line` border is drawn by the element).
pub fn sh1(p: &Palette) -> Vec<BoxShadow> {
    if p.dark {
        vec![shadow(rgba(0, 0, 0, 0.35), 0., 1., 2.)]
    } else {
        vec![
            shadow(rgba(74, 48, 24, 0.07), 0., 1., 2.),
            shadow(rgba(74, 48, 24, 0.05), 0., 2., 8.),
        ]
    }
}

/// The plate, toasts, menus, floating photo buttons.
pub fn sh2(p: &Palette) -> Vec<BoxShadow> {
    if p.dark {
        vec![
            shadow(rgba(0, 0, 0, 0.40), 0., 2., 6.),
            shadow(rgba(0, 0, 0, 0.38), 0., 12., 28.),
        ]
    } else {
        vec![
            shadow(rgba(74, 48, 24, 0.10), 0., 2., 6.),
            shadow(rgba(74, 48, 24, 0.13), 0., 12., 28.),
        ]
    }
}

/// Sheets and the dock: thrown upwards.
pub fn sh3(p: &Palette) -> Vec<BoxShadow> {
    if p.dark {
        vec![shadow(rgba(0, 0, 0, 0.55), 0., -8., 32.)]
    } else {
        vec![shadow(rgba(40, 24, 12, 0.20), 0., -8., 32.)]
    }
}

/// Primary buttons and the «+» key (none in the dark theme).
pub fn sh_btn(p: &Palette) -> Vec<BoxShadow> {
    if p.dark {
        vec![]
    } else {
        vec![shadow(rgba(150, 45, 20, 0.22), 0., 2., 6.)]
    }
}

/// The knob of a toggle that is on.
pub fn sh_knob() -> Vec<BoxShadow> {
    vec![shadow(rgba(60, 20, 5, 0.3), 0., 1., 3.)]
}

// ---------------------------------------------------------------- motion (§7)

/// Press state, chip select, the check stamp.
pub const FAST: Duration = Duration::from_millis(120);
/// Card collapse, scrim fade, an AI reply appearing.
pub const BASE: Duration = Duration::from_millis(200);
/// A sheet opening; closing takes [`SHEET_CLOSE`].
pub const SHEET_OPEN: Duration = Duration::from_millis(280);
pub const SHEET_CLOSE: Duration = Duration::from_millis(200);
/// The plate's arc growing to its value, the odometer.
pub const SCORE: Duration = Duration::from_millis(600);
/// Step between cards leaving after «Подтвердить все».
pub const STAGGER: Duration = Duration::from_millis(60);
/// One cycle of the skeleton's pulse.
pub const PULSE: Duration = Duration::from_millis(1200);
/// With reduce motion every transition is an opacity change of this length.
pub const REDUCED: Duration = Duration::from_millis(120);

/// Undo windows (§9.12, §9.18).
pub const UNDO_ONE: Duration = Duration::from_secs(6);
pub const UNDO_ALL: Duration = Duration::from_secs(8);
pub const TOAST_INFO: Duration = Duration::from_secs(4);

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: f64 = 4.5;
    const UI: f64 = 3.0;

    /// DESIGN.md Appendix A / tools/palette.py PAIRS: (foreground, background, needs, use).
    const PAIRS: &[(&str, &str, f64, &str)] = &[
        ("ink", "bg", TEXT, "body text on the table"),
        ("ink", "surface", TEXT, "body text on cards"),
        ("ink", "subtle", TEXT, "text in chips, AI bubble"),
        ("ink", "surface_raised", TEXT, "text on sheets"),
        ("ink2", "bg", TEXT, "secondary text"),
        ("ink2", "surface", TEXT, "secondary text on cards"),
        ("ink2", "subtle", TEXT, "secondary text on linen"),
        ("ink3", "bg", TEXT, "captions, overlines, tab labels"),
        ("ink3", "surface", TEXT, "captions on cards"),
        ("ink3", "subtle", TEXT, "captions on linen"),
        ("ink3", "surface_raised", TEXT, "captions on sheets"),
        ("ink", "well", TEXT, "«905» in the plate's well"),
        ("ink2", "well", TEXT, "«ккал осталось»"),
        ("ink3", "well", TEXT, "«1 067 из 1 972»"),
        ("accent_ink", "bg", TEXT, "links, active tab"),
        ("accent_ink", "surface", TEXT, "accent text on cards"),
        ("accent_ink", "subtle", TEXT, "accent text on linen"),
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
        ("ink", "accent_tint", TEXT, "the person's own bubble"),
        ("good_ink", "bg", TEXT, "«в норме»"),
        ("good_ink", "surface", TEXT, "status words on cards"),
        ("good_ink", "good_tint", TEXT, "«уверенно» chip"),
        ("warn_ink", "bg", TEXT, "«маловато», «долг»"),
        ("warn_ink", "surface", TEXT, "attention words on cards"),
        (
            "warn_ink",
            "warn_tint",
            TEXT,
            "question panel label, bank chip",
        ),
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
        (
            "accent",
            "bg",
            UI,
            "primary button edge, «+» key on the table",
        ),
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
            "bank hatch stripes on their ground",
        ),
        ("warn", "subtle", UI, "mustard meter on a linen track"),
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
        assert_eq!(PAIRS.len(), 65, "the 65 pairs of DESIGN.md Appendix A");
    }

    #[test]
    #[allow(
        clippy::approx_constant,
        reason = "3.14 is the spec's contrast ratio of chart_bar on surface, not π"
    )]
    fn the_pairs_people_asked_about_have_the_documented_ratios() {
        // DESIGN.md §3.2, rounded to two decimals as in the spec.
        let cases = [
            ("ink3", "subtle", 4.67, 5.18),
            ("accent_on", "accent", 5.31, 6.40),
            ("accent", "bg", 4.50, 6.29),
            ("warn", "warn_tint", 3.56, 4.90),
            ("warn", "subtle", 3.44, 4.93),
            ("good", "good_tint", 3.20, 4.97),
            ("chart_bar", "surface", 3.14, 3.38),
            ("field", "surface", 3.78, 3.73),
            ("toast_act", "toast_bg", 7.91, 5.31),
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
        assert_eq!(p.accent, color(0xC13D1C));
        assert_eq!(dark().accent_on, color(0x1E120C));
        assert_eq!(p.tab, p.surface);
        assert_eq!(dark().tab, dark().surface);
        assert_eq!(p.protein(), p.ink2);
    }
}
