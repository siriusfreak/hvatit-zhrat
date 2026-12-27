//! Type roles (DESIGN.md §4): four static faces, sizes in pt (= gpui px on the phone), letter-spacing 0 everywhere
//! (gpui has no tracking). Every number a person compares is Rubik; Rubik Medium carries tabular digits by default
//! (and the roles that need them ask for `tnum` too). Overlines are real Cyrillic small caps (Vollkorn `smcp` +
//! `c2sc`, source text lower case) with a measured fallback to upper-cased Rubik Medium 12/16.
//!
//! Sizes follow the system text scale (§4.4): size and line height × scale, rounded to 0,5 pt.

use std::sync::Arc;

use gpui::{FontFeatures, FontStyle, FontWeight, Pixels, SharedString, Styled, px};

/// Text and every number.
pub const UI_FONT: &str = "Rubik";
/// Headings, dish names, overlines, the app's voice.
pub const BOOK_FONT: &str = "Vollkorn";

/// One of the four bundled faces; no synthetic bold or italic anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    /// Rubik Regular 400.
    Text,
    /// Rubik Medium 500 (tabular digits baked in).
    TextMedium,
    /// Vollkorn SemiBold 600.
    Book,
    /// Vollkorn Medium Italic 500: the app's voice.
    Voice,
}

impl Face {
    pub fn family(self) -> &'static str {
        match self {
            Face::Text | Face::TextMedium => UI_FONT,
            Face::Book | Face::Voice => BOOK_FONT,
        }
    }

    pub fn weight(self) -> FontWeight {
        match self {
            Face::Text => FontWeight::NORMAL,
            Face::TextMedium | Face::Voice => FontWeight::MEDIUM,
            Face::Book => FontWeight::SEMIBOLD,
        }
    }

    pub fn style(self) -> FontStyle {
        if self == Face::Voice {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        }
    }
}

/// A type role: face, size and line height at text scale 1,0, OpenType features.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Role {
    pub face: Face,
    pub size: f32,
    pub line: f32,
    /// Cyrillic small caps (`smcp` + `c2sc`): overlines.
    pub small_caps: bool,
    /// Tabular figures (`tnum`): numbers in columns.
    pub tabular: bool,
}

impl Role {
    pub const fn new(face: Face, size: f32, line: f32) -> Self {
        Self {
            face,
            size,
            line,
            small_caps: false,
            tabular: false,
        }
    }

    const fn tab(self) -> Self {
        Self {
            tabular: true,
            ..self
        }
    }

    const fn caps(self) -> Self {
        Self {
            small_caps: true,
            ..self
        }
    }

    /// The same role at another size (buttons and chart labels that the spec sizes by hand).
    pub const fn sized(self, size: f32, line: f32) -> Self {
        Self { size, line, ..self }
    }

    pub const fn medium(self) -> Self {
        Self {
            face: Face::TextMedium,
            ..self
        }
    }
}

/// «Хватит жрать» on login.
pub const DISPLAY: Role = Role::new(Face::Book, 40., 44.);
/// Screen titles.
pub const H1: Role = Role::new(Face::Book, 28., 34.);
/// Sheet titles, dish names on S16/S21, empty-state titles.
pub const H2: Role = Role::new(Face::Book, 22., 28.);
/// A dish name in a card, section titles.
pub const H3: Role = Role::new(Face::Book, 18., 24.);
/// Datelines and section labels; source text lower case, colour `ink3`.
pub const OVERLINE: Role = Role::new(Face::Book, 16., 20.).caps();
/// The fallback overline when the text system ignores the features: upper-cased.
pub const OVERLINE_FALLBACK: Role = Role::new(Face::TextMedium, 12., 16.);
/// The app's voice: AI replies, jokes, caveats.
pub const ASIDE: Role = Role::new(Face::Voice, 16., 22.);
pub const ASIDE_S: Role = Role::new(Face::Voice, 15., 20.);
pub const BODY: Role = Role::new(Face::Text, 15., 22.);
pub const BODY_M: Role = Role::new(Face::TextMedium, 15., 22.);
/// Chips, values, field labels.
pub const LABEL: Role = Role::new(Face::TextMedium, 14., 18.);
/// Secondary lines, meta, macro lines, axes.
pub const CAPTION: Role = Role::new(Face::Text, 13., 18.);
pub const CAPTION_M: Role = Role::new(Face::TextMedium, 13., 18.);
/// Tab labels and badges: the minimum size anywhere.
pub const TAB: Role = Role::new(Face::TextMedium, 12., 16.);
pub const BUTTON_L: Role = Role::new(Face::TextMedium, 17., 22.);
pub const BUTTON_M: Role = Role::new(Face::TextMedium, 16., 20.);
pub const BUTTON_S: Role = Role::new(Face::TextMedium, 15., 20.);
/// Plate centre, bank debt, wizard result, grams stepper.
pub const NUM_HERO: Role = Role::new(Face::TextMedium, 48., 52.).tab();
/// The plate centre when the number has four digits or more and the plate is ≤ 180.
pub const NUM_HERO_S: Role = Role::new(Face::TextMedium, 38., 42.).tab();
pub const NUM_L: Role = Role::new(Face::TextMedium, 28., 32.).tab();
pub const NUM_M: Role = Role::new(Face::TextMedium, 20., 24.).tab();
pub const NUM_S: Role = Role::new(Face::TextMedium, 18., 22.).tab();

/// Every role, for the font coverage test and the gallery's type sheet.
pub const ALL_ROLES: &[(&str, Role)] = &[
    ("DISPLAY", DISPLAY),
    ("H1", H1),
    ("H2", H2),
    ("H3", H3),
    ("OVERLINE", OVERLINE),
    ("ASIDE", ASIDE),
    ("ASIDE_S", ASIDE_S),
    ("BODY", BODY),
    ("BODY_M", BODY_M),
    ("LABEL", LABEL),
    ("CAPTION", CAPTION),
    ("CAPTION_M", CAPTION_M),
    ("TAB", TAB),
    ("BUTTON_L", BUTTON_L),
    ("BUTTON_M", BUTTON_M),
    ("BUTTON_S", BUTTON_S),
    ("NUM_HERO", NUM_HERO),
    ("NUM_L", NUM_L),
    ("NUM_M", NUM_M),
    ("NUM_S", NUM_S),
];

/// Size × text scale, rounded to 0,5 pt (§4.4).
pub fn scaled(v: f32, scale: f32) -> f32 {
    (v * scale * 2.0).round() / 2.0
}

fn features(role: Role) -> FontFeatures {
    let mut f: Vec<(String, u32)> = Vec::new();
    if role.small_caps {
        f.push(("smcp".into(), 1));
        f.push(("c2sc".into(), 1));
    }
    if role.tabular {
        f.push(("tnum".into(), 1));
    }
    FontFeatures(Arc::new(f))
}

/// The role as it is drawn with the current text scale and small-caps support.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub family: &'static str,
    pub weight: FontWeight,
    pub style: FontStyle,
    pub size: Pixels,
    pub line: Pixels,
    /// Always set (empty when the role has none), so a child never inherits its parent's features.
    pub features: FontFeatures,
    /// The text must be upper-cased by the caller (the small-caps fallback).
    pub upper: bool,
}

pub fn resolve(role: Role, scale: f32, small_caps_ok: bool) -> Resolved {
    let fallback = role.small_caps && !small_caps_ok;
    let role = if fallback { OVERLINE_FALLBACK } else { role };
    Resolved {
        family: role.face.family(),
        weight: role.face.weight(),
        style: role.face.style(),
        size: px(scaled(role.size, scale)),
        line: px(scaled(role.line, scale)),
        features: features(role),
        upper: fallback,
    }
}

/// Applies a resolved role to any styled element; text children inherit it.
pub fn apply<E: Styled>(el: E, r: &Resolved) -> E {
    let el = el
        .font_family(SharedString::new_static(r.family))
        .font_weight(r.weight)
        .text_size(r.size)
        .line_height(r.line)
        .font_features(r.features.clone());
    match r.style {
        FontStyle::Italic => el.italic(),
        _ => el.not_italic(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FONTS: [(&str, &[u8]); 4] = [
        (
            "Rubik-Regular",
            include_bytes!("../../assets/fonts/Rubik-Regular.ttf"),
        ),
        (
            "Rubik-Medium",
            include_bytes!("../../assets/fonts/Rubik-Medium.ttf"),
        ),
        (
            "Vollkorn-SemiBold",
            include_bytes!("../../assets/fonts/Vollkorn-SemiBold.ttf"),
        ),
        (
            "Vollkorn-MediumItalic",
            include_bytes!("../../assets/fonts/Vollkorn-MediumItalic.ttf"),
        ),
    ];

    fn file(face: Face) -> &'static [u8] {
        match face {
            Face::Text => FONTS[0].1,
            Face::TextMedium => FONTS[1].1,
            Face::Book => FONTS[2].1,
            Face::Voice => FONTS[3].1,
        }
    }

    /// DESIGN.md §4.1: every face carries the full Russian alphabet, Ukrainian/Belarusian letters, digits, the
    /// spaces and signs of the formatter and the typographic quotes and dashes.
    fn required() -> Vec<char> {
        let mut v: Vec<char> = ('а'..='я').chain('А'..='Я').chain('0'..='9').collect();
        v.extend(['ё', 'Ё', 'і', 'ї', 'є', 'ґ', 'ў']);
        v.extend([
            '\u{202F}', '\u{00A0}', '\u{2009}', '\u{2212}', '≈', '±', '×', '№', '₽', '€', '%',
        ]);
        v.extend(['«', '»', '„', '“', '—', '–', '·', '…']);
        v
    }

    #[test]
    fn every_role_face_covers_the_spec_characters() {
        for (name, role) in ALL_ROLES {
            let face = ttf_parser::Face::parse(file(role.face), 0).expect("font parses");
            let missing: Vec<char> = required()
                .into_iter()
                .filter(|c| face.glyph_index(*c).is_none())
                .collect();
            assert!(
                missing.is_empty(),
                "{name} ({:?}) misses {missing:?}",
                role.face
            );
        }
    }

    #[test]
    fn rubik_has_no_arrows_or_checks_so_no_text_uses_them() {
        // §4.1: → ← ✓ ✕ are icons, never Rubik text.
        for data in [FONTS[0].1, FONTS[1].1] {
            let face = ttf_parser::Face::parse(data, 0).unwrap();
            for c in ['→', '←', '✓', '✕'] {
                assert!(
                    face.glyph_index(c).is_none(),
                    "Rubik gained {c}: update §4.1"
                );
            }
        }
    }

    #[test]
    fn rubik_medium_digits_are_tabular_and_regular_are_not() {
        let advances = |data: &[u8]| -> Vec<u16> {
            let face = ttf_parser::Face::parse(data, 0).unwrap();
            ('0'..='9')
                .map(|c| {
                    face.glyph_hor_advance(face.glyph_index(c).unwrap())
                        .unwrap()
                })
                .collect()
        };
        let medium = advances(FONTS[1].1);
        assert!(
            medium.iter().all(|a| *a == medium[0]),
            "Rubik Medium digits differ: {medium:?}"
        );
        let regular = advances(FONTS[0].1);
        assert!(
            regular.iter().any(|a| *a != regular[0]),
            "Rubik Regular digits are proportional"
        );
    }

    #[test]
    fn the_narrow_no_break_space_is_a_fifth_of_an_em() {
        for data in [FONTS[0].1, FONTS[1].1] {
            let face = ttf_parser::Face::parse(data, 0).unwrap();
            let adv = face
                .glyph_hor_advance(face.glyph_index('\u{202F}').unwrap())
                .unwrap() as f32;
            let em = face.units_per_em() as f32;
            assert!(
                (adv / em - 0.20).abs() < 0.005,
                "U+202F is {:.3} em",
                adv / em
            );
        }
    }

    #[test]
    fn vollkorn_semibold_has_cyrillic_small_caps() {
        let face = ttf_parser::Face::parse(FONTS[2].1, 0).unwrap();
        let gsub = face.tables().gsub.expect("GSUB");
        let tags: Vec<String> = gsub
            .features
            .into_iter()
            .map(|f| f.tag.to_string())
            .collect();
        for t in ["smcp", "c2sc", "tnum", "locl"] {
            assert!(tags.iter().any(|x| x == t), "Vollkorn SemiBold lacks {t}");
        }
        let medium = ttf_parser::Face::parse(FONTS[1].1, 0).unwrap();
        let tags: Vec<String> = medium
            .tables()
            .gsub
            .unwrap()
            .features
            .into_iter()
            .map(|f| f.tag.to_string())
            .collect();
        assert!(tags.iter().any(|x| x == "tnum"), "Rubik Medium lacks tnum");
    }

    #[test]
    fn weights_match_the_faces() {
        for (face, want) in [
            (Face::Text, 400),
            (Face::TextMedium, 500),
            (Face::Book, 600),
            (Face::Voice, 500),
        ] {
            let f = ttf_parser::Face::parse(file(face), 0).unwrap();
            assert_eq!(f.weight().to_number(), want, "{face:?}");
            assert_eq!(face.weight().0 as u16, want);
            assert_eq!(f.is_italic(), face == Face::Voice);
        }
    }

    #[test]
    fn text_scale_rounds_to_half_points() {
        assert_eq!(scaled(15., 1.0), 15.);
        assert_eq!(scaled(15., 1.18), 17.5);
        assert_eq!(scaled(13., 1.3), 17.);
        let r = resolve(BODY, 1.3, true);
        assert_eq!(r.size, px(19.5));
        assert_eq!(r.line, px(28.5));
    }

    #[test]
    fn overline_falls_back_to_upper_case_rubik() {
        let ok = resolve(OVERLINE, 1.0, true);
        assert_eq!(ok.family, BOOK_FONT);
        assert!(!ok.upper);
        assert!(
            ok.features
                .tag_value_list()
                .iter()
                .any(|(t, _)| t == "smcp")
        );
        let fallback = resolve(OVERLINE, 1.0, false);
        assert_eq!(fallback.family, UI_FONT);
        assert_eq!(fallback.size, px(12.));
        assert!(fallback.upper);
        assert!(fallback.features.tag_value_list().is_empty());
        assert!(!resolve(BODY, 1.0, false).upper);
        assert!(
            resolve(NUM_M, 1.0, true)
                .features
                .tag_value_list()
                .iter()
                .any(|(t, _)| t == "tnum")
        );
    }
}
