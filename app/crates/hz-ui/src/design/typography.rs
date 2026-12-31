//! Type roles (DESIGN.md §4): one family, Rubik, in four static faces; sizes in pt (= gpui px on the phone),
//! letter-spacing 0 everywhere (gpui has no tracking). The digits of Medium, SemiBold and Bold are tabular by
//! default (and the roles that need them ask for `tnum` too), so a number never changes its width while it rolls.
//!
//! Sizes follow the system text scale (§4.4): size and line height × scale, rounded to 0,5 pt.

use std::sync::Arc;

use gpui::{FontFeatures, FontStyle, FontWeight, Pixels, SharedString, Styled, px};

/// Text and every number.
pub const UI_FONT: &str = "Rubik";

/// One of the four bundled faces; no synthetic bold or italic anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    /// Rubik Regular 400 (proportional digits, running text).
    Text,
    /// Rubik Medium 500: dish names, chips, tab labels.
    Medium,
    /// Rubik SemiBold 600: numbers in rows, buttons, section headers, sheet titles.
    SemiBold,
    /// Rubik Bold 700: screen titles and the big numbers.
    Bold,
}

impl Face {
    pub fn weight(self) -> FontWeight {
        match self {
            Face::Text => FontWeight::NORMAL,
            Face::Medium => FontWeight::MEDIUM,
            Face::SemiBold => FontWeight::SEMIBOLD,
            Face::Bold => FontWeight::BOLD,
        }
    }
}

/// A type role: face, size and line height at text scale 1,0, OpenType features.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Role {
    pub face: Face,
    pub size: f32,
    pub line: f32,
    /// Tabular figures (`tnum`): numbers in columns.
    pub tabular: bool,
}

impl Role {
    pub const fn new(face: Face, size: f32, line: f32) -> Self {
        Self {
            face,
            size,
            line,
            tabular: false,
        }
    }

    const fn tab(self) -> Self {
        Self {
            tabular: true,
            ..self
        }
    }

    /// The same role at another size (buttons and chart labels that the spec sizes by hand).
    pub const fn sized(self, size: f32, line: f32) -> Self {
        Self { size, line, ..self }
    }

    /// The same size in another face.
    pub const fn face(self, face: Face) -> Self {
        Self { face, ..self }
    }

    pub const fn medium(self) -> Self {
        self.face(Face::Medium)
    }
}

/// «Хватит жрать» on login.
pub const DISPLAY: Role = Role::new(Face::Bold, 38., 44.);
/// Screen titles.
pub const H1: Role = Role::new(Face::Bold, 30., 36.);
/// The title of a card that fills the screen (the inbox stack), a full-screen sheet.
pub const H2_L: Role = Role::new(Face::Bold, 23., 28.);
/// Sheet titles, «Съедено», dish names on S16/S21, empty-state titles.
pub const H2: Role = Role::new(Face::SemiBold, 20., 26.);
/// Titles inside cards, dialogs.
pub const H3: Role = Role::new(Face::SemiBold, 17., 22.);
/// A dish name in a row or a card.
pub const DISH: Role = Role::new(Face::Medium, 16., 21.);
/// A section header inside a list («Вчера», «Напоминания»), sentence case, colour `ink2`.
pub const SECTION: Role = Role::new(Face::SemiBold, 15., 21.);
pub const BODY: Role = Role::new(Face::Text, 15., 21.);
pub const BODY_M: Role = Role::new(Face::Medium, 15., 21.);
/// Values, field labels.
pub const LABEL: Role = Role::new(Face::Medium, 14., 18.);
/// Chips.
pub const CHIP: Role = Role::new(Face::Medium, 15., 20.);
/// Secondary lines, datelines, meta, macro lines, axes.
pub const CAPTION: Role = Role::new(Face::Text, 13., 18.);
pub const CAPTION_M: Role = Role::new(Face::Medium, 13., 18.);
/// Tab labels and badges: the minimum size anywhere.
pub const TAB: Role = Role::new(Face::Medium, 12., 15.);
pub const BUTTON_L: Role = Role::new(Face::SemiBold, 17., 22.);
pub const BUTTON_M: Role = Role::new(Face::SemiBold, 16., 20.);
pub const BUTTON_S: Role = Role::new(Face::SemiBold, 15., 20.);
/// The total of the water screen.
pub const NUM_XL: Role = Role::new(Face::Bold, 76., 80.).tab();
/// The plate of «Сегодня» (278 pt), the grams sheet.
pub const NUM_PLATE: Role = Role::new(Face::Bold, 54., 58.).tab();
/// Plate centre, bank debt, wizard result, grams stepper.
pub const NUM_HERO: Role = Role::new(Face::Bold, 46., 50.).tab();
/// The plate centre when the number has four digits or more and the plate is ≤ 180.
pub const NUM_HERO_S: Role = Role::new(Face::Bold, 36., 40.).tab();
pub const NUM_L: Role = Role::new(Face::Bold, 28., 32.).tab();
pub const NUM_M: Role = Role::new(Face::SemiBold, 20., 24.).tab();
pub const NUM_S: Role = Role::new(Face::SemiBold, 17., 22.).tab();
/// A number in a line of text: macros, grams, kcal of an item.
pub const NUM: Role = Role::new(Face::SemiBold, 15., 21.).tab();

/// Every role, for the font coverage test and the gallery's type sheet.
pub const ALL_ROLES: &[(&str, Role)] = &[
    ("DISPLAY", DISPLAY),
    ("H1", H1),
    ("H2_L", H2_L),
    ("H2", H2),
    ("H3", H3),
    ("DISH", DISH),
    ("SECTION", SECTION),
    ("BODY", BODY),
    ("BODY_M", BODY_M),
    ("LABEL", LABEL),
    ("CHIP", CHIP),
    ("CAPTION", CAPTION),
    ("CAPTION_M", CAPTION_M),
    ("TAB", TAB),
    ("BUTTON_L", BUTTON_L),
    ("BUTTON_M", BUTTON_M),
    ("BUTTON_S", BUTTON_S),
    ("NUM_XL", NUM_XL),
    ("NUM_PLATE", NUM_PLATE),
    ("NUM_HERO", NUM_HERO),
    ("NUM_HERO_S", NUM_HERO_S),
    ("NUM_L", NUM_L),
    ("NUM_M", NUM_M),
    ("NUM_S", NUM_S),
    ("NUM", NUM),
];

/// Size × text scale, rounded to 0,5 pt (§4.4).
pub fn scaled(v: f32, scale: f32) -> f32 {
    (v * scale * 2.0).round() / 2.0
}

/// Sentence case: the first letter upper-cased, the rest as written. Section headers and datelines come lower
/// case from the models («обед · 13:05»).
pub fn sentence(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(first) => first.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// The role as it is drawn with the current text scale.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub family: &'static str,
    pub weight: FontWeight,
    pub size: Pixels,
    pub line: Pixels,
    /// Always set (empty when the role has none), so a child never inherits its parent's features.
    pub features: FontFeatures,
}

impl Resolved {
    /// The font for a direct measurement (`Window::text_system().layout_line`).
    pub fn font(&self) -> gpui::Font {
        let mut f = gpui::font(self.family);
        f.weight = self.weight;
        f.style = FontStyle::Normal;
        f.features = self.features.clone();
        f
    }
}

pub fn resolve(role: Role, scale: f32) -> Resolved {
    let features = if role.tabular {
        vec![("tnum".into(), 1)]
    } else {
        vec![]
    };
    Resolved {
        family: UI_FONT,
        weight: role.face.weight(),
        size: px(scaled(role.size, scale)),
        line: px(scaled(role.line, scale)),
        features: FontFeatures(Arc::new(features)),
    }
}

/// Applies a resolved role to any styled element; text children inherit it.
pub fn apply<E: Styled>(el: E, r: &Resolved) -> E {
    el.font_family(SharedString::new_static(r.family))
        .font_weight(r.weight)
        .text_size(r.size)
        .line_height(r.line)
        .font_features(r.features.clone())
        .not_italic()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FONTS: [(Face, &[u8]); 4] = [
        (
            Face::Text,
            include_bytes!("../../assets/fonts/Rubik-Regular.ttf"),
        ),
        (
            Face::Medium,
            include_bytes!("../../assets/fonts/Rubik-Medium.ttf"),
        ),
        (
            Face::SemiBold,
            include_bytes!("../../assets/fonts/Rubik-SemiBold.ttf"),
        ),
        (
            Face::Bold,
            include_bytes!("../../assets/fonts/Rubik-Bold.ttf"),
        ),
    ];

    fn parsed(face: Face) -> ttf_parser::Face<'static> {
        let data = FONTS
            .iter()
            .find(|f| f.0 == face)
            .expect("a bundled face")
            .1;
        ttf_parser::Face::parse(data, 0).expect("font parses")
    }

    /// DESIGN.md §4.1: every face carries the full Russian alphabet, Ukrainian/Belarusian letters, digits, the
    /// spaces and signs of the formatter and the typographic quotes and dashes.
    fn required() -> Vec<char> {
        let mut v: Vec<char> = ('а'..='я').chain('А'..='Я').chain('0'..='9').collect();
        v.extend(('a'..='z').chain('A'..='Z'));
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
            let face = parsed(role.face);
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
        for (f, _) in FONTS {
            let face = parsed(f);
            for c in ['→', '←', '✓', '✕'] {
                assert!(
                    face.glyph_index(c).is_none(),
                    "Rubik gained {c}: update §4.1"
                );
            }
        }
    }

    #[test]
    fn the_digits_are_tabular_from_medium_up() {
        for (f, _) in FONTS {
            let face = parsed(f);
            let adv: Vec<u16> = ('0'..='9')
                .map(|c| {
                    face.glyph_hor_advance(face.glyph_index(c).unwrap())
                        .unwrap()
                })
                .collect();
            assert_eq!(
                adv.iter().all(|a| *a == adv[0]),
                f != Face::Text,
                "{f:?}: {adv:?}"
            );
        }
        for (name, role) in ALL_ROLES {
            assert!(
                !role.tabular || role.face != Face::Text,
                "{name}: numbers in columns are Medium or heavier"
            );
        }
    }

    #[test]
    fn the_narrow_no_break_space_is_a_fifth_of_an_em() {
        for (f, _) in FONTS {
            let face = parsed(f);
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

    /// gpui picks a face by the family name and the weight class: a wrong name table would draw every weight in
    /// Regular (or fall back to the system font on Android).
    #[test]
    fn names_and_weights_match_the_faces() {
        for (f, _) in FONTS {
            let face = parsed(f);
            assert_eq!(face.weight().to_number(), f.weight().0 as u16, "{f:?}");
            assert!(!face.is_italic());
            let name = |id: u16| {
                face.names()
                    .into_iter()
                    .filter(|n| n.name_id == id)
                    .find_map(|n| n.to_string())
            };
            let family = name(ttf_parser::name_id::TYPOGRAPHIC_FAMILY)
                .or_else(|| name(ttf_parser::name_id::FAMILY));
            assert_eq!(family.as_deref(), Some(UI_FONT), "{f:?}");
        }
    }

    #[test]
    fn text_scale_rounds_to_half_points() {
        assert_eq!(scaled(15., 1.0), 15.);
        assert_eq!(scaled(15., 1.18), 17.5);
        assert_eq!(scaled(13., 1.3), 17.);
        let r = resolve(BODY, 1.3);
        assert_eq!(r.size, px(19.5));
        assert_eq!(r.line, px(27.5));
        assert!(r.features.tag_value_list().is_empty());
        assert!(
            resolve(NUM_M, 1.0)
                .features
                .tag_value_list()
                .iter()
                .any(|(t, _)| t == "tnum")
        );
    }

    #[test]
    fn headers_are_in_sentence_case() {
        assert_eq!(sentence("обед · 13:05"), "Обед · 13:05");
        assert_eq!(sentence("lunch · Mix Markt"), "Lunch · Mix Markt");
        assert_eq!(sentence("13:05"), "13:05");
        assert_eq!(sentence(""), "");
    }
}
