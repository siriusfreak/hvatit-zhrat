//! The app's icons (DESIGN.md §6): Lucide (ISC), stroke 2, round caps and joins, one colour. [`Ic`] names every
//! icon the screens use; `Ic::Check.stroke(2.4)` asks [`crate::Assets`] for the same drawing with another stroke
//! width (1,9 in the tab bar, 2,4–2,6 for checks and «+»). Always drawn inside a 44 × 44 hit area.

use gpui::{Hsla, SharedString, Styled as _, px};
use gpui_component::{Icon, IconNamed};

macro_rules! icons {
    ($($variant:ident => $file:literal,)*) => {
        /// Every icon the screens use, by its Lucide name.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Ic {
            $($variant,)*
        }

        impl Ic {
            pub const ALL: &'static [Ic] = &[$(Ic::$variant,)*];

            /// The Lucide file name, without `.svg`.
            pub fn name(self) -> &'static str {
                match self {
                    $(Ic::$variant => $file,)*
                }
            }
        }
    };
}

icons! {
    Activity => "activity",
    ArrowLeft => "arrow-left",
    ArrowRight => "arrow-right",
    ArrowUp => "arrow-up",
    Ban => "ban",
    Bell => "bell",
    Bike => "bike",
    Calendar => "calendar",
    Camera => "camera",
    ChartColumn => "chart-column",
    Check => "check",
    CheckCheck => "check-check",
    ChefHat => "chef-hat",
    ChevronDown => "chevron-down",
    ChevronLeft => "chevron-left",
    ChevronRight => "chevron-right",
    ChevronUp => "chevron-up",
    CircleCheck => "circle-check",
    CircleQuestionMark => "circle-question-mark",
    CircleX => "circle-x",
    ClipboardPaste => "clipboard-paste",
    Clock => "clock",
    Coffee => "coffee",
    Copy => "copy",
    CupSoda => "cup-soda",
    Ellipsis => "ellipsis",
    ExternalLink => "external-link",
    EyeOff => "eye-off",
    FileText => "file-text",
    Footprints => "footprints",
    GlassWater => "glass-water",
    Globe => "globe",
    GripVertical => "grip-vertical",
    Heart => "heart",
    HeartPulse => "heart-pulse",
    History => "history",
    Hourglass => "hourglass",
    House => "house",
    Image => "image",
    Images => "images",
    Info => "info",
    KeyRound => "key-round",
    Keyboard => "keyboard",
    LoaderCircle => "loader-circle",
    Lock => "lock",
    Mail => "mail",
    LogIn => "log-in",
    LogOut => "log-out",
    Megaphone => "megaphone",
    MessageCircle => "message-circle",
    Mic => "mic",
    Milk => "milk",
    Minus => "minus",
    Moon => "moon",
    Pencil => "pencil",
    PersonStanding => "person-standing",
    PiggyBank => "piggy-bank",
    Plus => "plus",
    Receipt => "receipt",
    RefreshCw => "refresh-cw",
    RotateCcw => "rotate-ccw",
    Scale => "scale",
    ScanEye => "scan-eye",
    Search => "search",
    Send => "send",
    SendHorizontal => "send-horizontal",
    Settings => "settings",
    Share2 => "share-2",
    Sparkles => "sparkles",
    SquarePen => "square-pen",
    SunMoon => "sun-moon",
    Target => "target",
    Trash => "trash",
    TriangleAlert => "triangle-alert",
    Users => "users",
    Utensils => "utensils",
    Vibrate => "vibrate",
    // Lucide renamed `waves` to `waves-horizontal`; `waves` is a deprecated alias there.
    Waves => "waves-horizontal",
    WifiOff => "wifi-off",
    X => "x",
}

impl IconNamed for Ic {
    fn path(self) -> SharedString {
        format!("icons/{}.svg", self.name()).into()
    }
}

/// An icon drawn with another stroke width: served by [`crate::Assets`] as `icons/<name>@<width>.svg`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroked(pub Ic, pub f32);

impl IconNamed for Stroked {
    fn path(self) -> SharedString {
        if (self.1 - 2.0).abs() < 0.01 {
            return self.0.path();
        }
        format!("icons/{}@{}.svg", self.0.name(), stroke_label(self.1)).into()
    }
}

impl Ic {
    pub fn stroke(self, width: f32) -> Stroked {
        Stroked(self, width)
    }
}

/// «2.4» for 2.4, «1.9» for 1.9: one decimal is all the spec uses.
pub(crate) fn stroke_label(w: f32) -> String {
    let v = (w * 10.0).round() / 10.0;
    if v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

/// An icon of `size` in `color` (stroke 2).
pub fn icon(ic: Ic, size: f32, color: Hsla) -> Icon {
    Icon::new(ic).size(px(size)).text_color(color)
}

/// An icon of `size` in `color` with its own stroke width.
pub fn icon_w(ic: Ic, size: f32, stroke: f32, color: Hsla) -> Icon {
    Icon::new(ic.stroke(stroke))
        .size(px(size))
        .text_color(color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AssetSource as _;

    #[test]
    fn every_icon_resolves_in_the_assets() {
        for ic in Ic::ALL {
            let svg = crate::Assets
                .load(&ic.path())
                .unwrap()
                .unwrap_or_else(|| panic!("{ic:?} is not embedded"));
            assert!(
                std::str::from_utf8(&svg).unwrap().contains("<svg"),
                "{ic:?}"
            );
        }
        // Every icon of DESIGN.md §6 by name (the spec says `waves`, Lucide's file is `waves-horizontal`).
        let spec = "activity arrow-left arrow-right arrow-up ban bell bike calendar camera chart-column check \
            check-check chef-hat chevron-down chevron-left chevron-right circle-check circle-question-mark circle-x \
            clipboard-paste clock ellipsis external-link eye-off file-text footprints glass-water heart heart-pulse \
            hourglass house images info key-round keyboard loader-circle lock log-in log-out megaphone message-circle \
            mic minus moon pencil person-standing piggy-bank plus receipt refresh-cw rotate-ccw scale scan-eye send \
            send-horizontal settings share-2 sparkles square-pen sun-moon target trash triangle-alert users utensils \
            waves wifi-off x";
        for name in spec.split_whitespace() {
            let file = if name == "waves" {
                "waves-horizontal"
            } else {
                name
            };
            assert!(
                Ic::ALL.iter().any(|ic| ic.name() == file),
                "§6 icon {name} has no Ic"
            );
        }
    }

    #[test]
    fn stroke_variants_are_served() {
        let p = Ic::Check.stroke(2.4).path();
        assert_eq!(p.as_ref(), "icons/check@2.4.svg");
        let svg = crate::Assets.load(&p).unwrap().expect("variant");
        let s = std::str::from_utf8(&svg).unwrap();
        assert!(
            s.contains("stroke-width=\"2.4\"") && !s.contains("stroke-width=\"2\""),
            "{s}"
        );
        assert_eq!(Ic::Plus.stroke(2.0).path(), Ic::Plus.path());
        assert_eq!(Ic::House.stroke(1.9).path().as_ref(), "icons/house@1.9.svg");
        assert!(crate::Assets.load("icons/house@1.9.svg").unwrap().is_some());
        assert!(
            crate::Assets
                .load("icons/no-such@2.4.svg")
                .unwrap()
                .is_none()
        );
        assert_eq!(stroke_label(2.0), "2");
        assert_eq!(stroke_label(2.6), "2.6");
    }
}
