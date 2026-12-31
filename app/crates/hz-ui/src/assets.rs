//! [`Assets`]: the window's `AssetSource` on every platform (pass it to `Application::with_assets`).
//!
//! - `icons/<name>.svg`: the app's Lucide set (DESIGN.md §6, ISC, `assets/icons/LICENSE-LUCIDE`) and the default
//!   icon bundle gpui-component draws itself (spinner, chevrons, close, check…; copied from gpui-kit-assets 0.8.1,
//!   also Lucide drawings), all embedded with `include_bytes!` by `build.rs`;
//! - `icons/<name>@<width>.svg`: the same drawing with another stroke width (`Ic::Check.stroke(2.4)`);
//! - `art/login-light.svg`, `art/login-dark.svg`: the tablecloth of S01 (rasterised by gpui at 2× its intrinsic
//!   size, which is 1,5× the layout size: crisp at 3×); `art/splash-mark.svg`: the plate mark of the splash
//!   (`app/icon/splash-mark.svg`); `art/status-glyphs.svg`: the status bar the desktop gallery simulates;
//! - `art/tour-<card>-light.svg` / `-dark.svg`: the tour's pictures (ADR-0006 §8.3), drawn by
//!   `app/icon/tour_art.py` from the dishes of S01 and the colours of the tokens.
//!
//! Unknown paths answer `Ok(None)`: for gpui that is "no such asset".

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

include!(concat!(env!("OUT_DIR"), "/icons.rs"));

pub struct Assets;

const ART: &[(&str, &[u8])] = &[
    (
        "art/login-dark.svg",
        include_bytes!("../assets/art/login-dark.svg"),
    ),
    (
        "art/login-light.svg",
        include_bytes!("../assets/art/login-light.svg"),
    ),
    (
        "art/splash-mark.svg",
        include_bytes!("../../../icon/splash-mark.svg"),
    ),
    (
        "art/status-glyphs.svg",
        include_bytes!("../assets/art/status-glyphs.svg"),
    ),
    (
        "art/tour-day-dark.svg",
        include_bytes!("../assets/art/tour-day-dark.svg"),
    ),
    (
        "art/tour-day-light.svg",
        include_bytes!("../assets/art/tour-day-light.svg"),
    ),
    (
        "art/tour-fixes-dark.svg",
        include_bytes!("../assets/art/tour-fixes-dark.svg"),
    ),
    (
        "art/tour-fixes-light.svg",
        include_bytes!("../assets/art/tour-fixes-light.svg"),
    ),
    (
        "art/tour-mail-dark.svg",
        include_bytes!("../assets/art/tour-mail-dark.svg"),
    ),
    (
        "art/tour-mail-light.svg",
        include_bytes!("../assets/art/tour-mail-light.svg"),
    ),
    (
        "art/tour-photos-dark.svg",
        include_bytes!("../assets/art/tour-photos-dark.svg"),
    ),
    (
        "art/tour-photos-light.svg",
        include_bytes!("../assets/art/tour-photos-light.svg"),
    ),
    (
        "art/tour-shake-dark.svg",
        include_bytes!("../assets/art/tour-shake-dark.svg"),
    ),
    (
        "art/tour-shake-light.svg",
        include_bytes!("../assets/art/tour-shake-light.svg"),
    ),
    (
        "art/tour-sheet-dark.svg",
        include_bytes!("../assets/art/tour-sheet-dark.svg"),
    ),
    (
        "art/tour-sheet-light.svg",
        include_bytes!("../assets/art/tour-sheet-light.svg"),
    ),
    (
        "art/tour-water-dark.svg",
        include_bytes!("../assets/art/tour-water-dark.svg"),
    ),
    (
        "art/tour-water-light.svg",
        include_bytes!("../assets/art/tour-water-light.svg"),
    ),
    (
        "art/tour-water-plain-dark.svg",
        include_bytes!("../assets/art/tour-water-plain-dark.svg"),
    ),
    (
        "art/tour-water-plain-light.svg",
        include_bytes!("../assets/art/tour-water-plain-light.svg"),
    ),
];

/// The app icon set is drawn at 1 024; gpui rasterises an SVG image at twice its intrinsic size, so the splash
/// mark (168 pt) is served at 252 (1,5×): 504 px, crisp at 3×, instead of a 2 048 px texture.
fn resized(path: &str, bytes: &'static [u8]) -> Cow<'static, [u8]> {
    if path == "art/splash-mark.svg"
        && let Ok(s) = std::str::from_utf8(bytes)
    {
        return Cow::Owned(
            s.replacen(
                "width=\"1024\" height=\"1024\"",
                "width=\"252\" height=\"252\"",
                1,
            )
            .into_bytes(),
        );
    }
    Cow::Borrowed(bytes)
}

fn icon(path: &str) -> Option<&'static [u8]> {
    ICONS
        .binary_search_by(|(p, _)| (*p).cmp(path))
        .ok()
        .map(|i| ICONS[i].1)
}

/// `icons/check@2.4.svg` → the bytes of `icons/check.svg` with `stroke-width="2.4"`.
fn stroked(path: &str) -> Option<Vec<u8>> {
    let rest = path.strip_prefix("icons/")?.strip_suffix(".svg")?;
    let (name, width) = rest.rsplit_once('@')?;
    let w: f32 = width.parse().ok()?;
    if !(0.5..=4.0).contains(&w) {
        return None;
    }
    let base = std::str::from_utf8(icon(&format!("icons/{name}.svg"))?).ok()?;
    Some(
        base.replace("stroke-width=\"2\"", &format!("stroke-width=\"{width}\""))
            .into_bytes(),
    )
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if let Some(b) = icon(path) {
            return Ok(Some(Cow::Borrowed(b)));
        }
        if let Some(b) = stroked(path) {
            return Ok(Some(Cow::Owned(b)));
        }
        Ok(ART
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(p, b)| resized(p, b)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .map(|(p, _)| *p)
            .chain(ART.iter().map(|(p, _)| *p))
            .filter(|p| p.starts_with(path))
            .map(SharedString::new_static)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What gpui-component 0.8.1 draws by itself (`gpui_component::IconName`, gpui-kit-assets default-icons.txt).
    const COMPONENT_DEFAULTS: &[&str] = &[
        "a-large-small",
        "arrow-down",
        "arrow-left",
        "arrow-right",
        "arrow-up",
        "asterisk",
        "ban",
        "battery",
        "battery-charging",
        "battery-full",
        "battery-low",
        "battery-medium",
        "battery-warning",
        "bell",
        "book-open",
        "bot",
        "building-2",
        "calendar",
        "case-sensitive",
        "chart-pie",
        "check",
        "chevron-down",
        "chevron-left",
        "chevron-right",
        "chevron-up",
        "chevrons-up-down",
        "circle-alert",
        "circle-check",
        "circle-user",
        "circle-x",
        "close",
        "copy",
        "cpu",
        "dash",
        "delete",
        "ellipsis",
        "ellipsis-vertical",
        "external-link",
        "eye",
        "eye-off",
        "file-text",
        "file",
        "folder-closed",
        "folder-open",
        "folder",
        "frame",
        "gallery-vertical-end",
        "github",
        "globe",
        "hard-drive",
        "heart-off",
        "heart",
        "inbox",
        "info",
        "inspector",
        "layout-dashboard",
        "loader-circle",
        "loader",
        "map",
        "maximize",
        "memory-stick",
        "menu",
        "mic",
        "minimize",
        "minus",
        "moon",
        "network",
        "palette",
        "panel-bottom-open",
        "panel-bottom",
        "panel-left-close",
        "panel-left-open",
        "panel-left",
        "panel-right-close",
        "panel-right-open",
        "panel-right",
        "pause",
        "play",
        "plus",
        "redo-2",
        "redo",
        "refresh-cw",
        "replace",
        "resize-corner",
        "rotate-cw",
        "search",
        "settings-2",
        "settings",
        "sort-ascending",
        "sort-descending",
        "square-terminal",
        "square",
        "star-fill",
        "star-off",
        "star",
        "sun",
        "thumbs-down",
        "thumbs-up",
        "triangle-alert",
        "undo-2",
        "undo",
    ];

    #[test]
    fn the_component_icons_are_embedded() {
        for name in COMPONENT_DEFAULTS {
            let path = format!("icons/{name}.svg");
            assert!(Assets.load(&path).unwrap().is_some(), "{path}");
        }
    }

    #[test]
    fn the_icon_table_is_sorted_and_unknown_paths_are_none() {
        assert!(
            ICONS.windows(2).all(|w| w[0].0 < w[1].0),
            "ICONS must be sorted for binary search"
        );
        assert!(Assets.load("icons/no-such-icon.svg").unwrap().is_none());
        assert!(Assets.load("").unwrap().is_none());
        assert!(Assets.load("icons/check@9.svg").unwrap().is_none());
        let listed = Assets.list("icons/").unwrap();
        assert!(listed.len() >= ICONS.len());
        assert_eq!(Assets.list("art/").unwrap().len(), ART.len());
        let mark = Assets.load("art/splash-mark.svg").unwrap().unwrap();
        assert!(
            std::str::from_utf8(&mark)
                .unwrap()
                .contains("width=\"252\" height=\"252\"")
        );
    }

    #[test]
    fn the_login_art_is_embedded_for_both_themes() {
        for p in ["art/login-light.svg", "art/login-dark.svg"] {
            let svg = Assets.load(p).unwrap().expect(p);
            let s = std::str::from_utf8(&svg).unwrap();
            assert!(
                s.starts_with("<svg") && s.contains("viewBox=\"0 0 390 400\""),
                "{p}"
            );
        }
    }
}
