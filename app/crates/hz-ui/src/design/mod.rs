//! Design system «Эмаль» (docs/app/DESIGN.md): white enamelware with a thin cobalt rim on a cool kitchen table.
//! One typeface, Rubik; flat white surfaces, the rim where something is a vessel (the plate, a photo, the tab
//! bar, a sheet). Each colour is an ingredient with one job; colour never speaks alone.
//!
//! - [`tokens`]: palette roles (light / dark), space, radii, elevation, motion, and the WCAG contrast test;
//! - [`typography`]: the type roles and the bundled fonts' checks;
//! - this module: font registration, the theme that follows the window appearance (or Settings → Тема),
//!   gpui-component's theme reconciled with the palette, text scale, reduce motion, and [`Look`]: what every
//!   component reads.

pub mod measure;
pub mod tokens;
pub mod typography;

use std::borrow::Cow;

use gpui::{App, Global, Pixels, Styled, WindowAppearance, px};
use gpui_component::{Theme, ThemeMode};

pub use tokens::*;
pub use typography::*;

/// Settings → Тема: «Авто · Светлая · Тёмная».
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    pub fn is_dark(self, appearance: WindowAppearance) -> bool {
        match self {
            ThemeChoice::System => matches!(
                appearance,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
            ThemeChoice::Light => false,
            ThemeChoice::Dark => true,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeChoice::System => t!("Авто", "Auto"),
            ThemeChoice::Light => t!("Светлая", "Light"),
            ThemeChoice::Dark => t!("Тёмная", "Dark"),
        }
    }
}

/// How the person sees text and motion: the system text scale (bridge `ui.text_scale`, 0,85…1,6), reduce
/// motion (`ui.reduce_motion`), the theme choice and the last window appearance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Appearance {
    pub theme: ThemeChoice,
    pub system: WindowAppearance,
    pub text_scale: f32,
    pub reduce_motion: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::System,
            system: WindowAppearance::Light,
            text_scale: 1.0,
            reduce_motion: false,
        }
    }
}

impl Global for Appearance {}

/// Everything a component needs to draw: the palette and the person's appearance settings. Copy it into
/// closures; read it once per render with [`look`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub p: Palette,
    pub text_scale: f32,
    pub reduce_motion: bool,
}

impl Look {
    pub fn resolve(&self, role: Role) -> Resolved {
        typography::resolve(role, self.text_scale)
    }

    /// Styles `el` (and the text it holds) in `role`.
    pub fn role<E: Styled>(&self, el: E, role: Role) -> E {
        typography::apply(el, &self.resolve(role))
    }

    /// The line height of `role` at this text scale: fixed heights of rows grow with their text.
    pub fn line(&self, role: Role) -> Pixels {
        px(scaled(role.line, self.text_scale))
    }

    /// From ×1,2 the reflow rules of §4.4 apply (macro grid, stacked cards, actions on two rows).
    pub fn large_text(&self) -> bool {
        self.text_scale >= 1.2
    }
}

pub fn appearance(cx: &App) -> Appearance {
    cx.try_global::<Appearance>().copied().unwrap_or_default()
}

pub fn look(cx: &App) -> Look {
    let a = appearance(cx);
    Look {
        p: pal(cx),
        text_scale: a.text_scale,
        // gpui follows the system's setting by itself (its animations jump to their end): the app's own pieces with it.
        reduce_motion: a.reduce_motion || cx.reduce_motion(),
    }
}

/// The four faces, embedded (no system fallback on Android, the iOS asset bug of gpui-mobile does not apply).
pub fn font_files() -> Vec<Cow<'static, [u8]>> {
    vec![
        Cow::Borrowed(include_bytes!("../../assets/fonts/Rubik-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../../assets/fonts/Rubik-Medium.ttf")),
        Cow::Borrowed(include_bytes!("../../assets/fonts/Rubik-SemiBold.ttf")),
        Cow::Borrowed(include_bytes!("../../assets/fonts/Rubik-Bold.ttf")),
    ]
}

/// Registers the fonts and applies the light palette; call once per process, after `gpui_component::init`.
pub fn init(cx: &mut App) {
    if let Err(e) = cx.text_system().add_fonts(font_files()) {
        log::warn!("fonts: {e:#}");
    }
    if !cx.has_global::<Appearance>() {
        cx.set_global(Appearance::default());
    }
    let a = appearance(cx);
    apply_palette(a.theme.is_dark(a.system), cx);
}

/// The window's appearance changed (or the first window opened): follow it unless the person chose a theme.
pub fn follow(system: WindowAppearance, cx: &mut App) {
    let mut a = appearance(cx);
    a.system = system;
    cx.set_global(a);
    apply_palette(a.theme.is_dark(system), cx);
}

/// Settings → Тема.
pub fn set_theme(theme: ThemeChoice, cx: &mut App) {
    let mut a = appearance(cx);
    a.theme = theme;
    cx.set_global(a);
    apply_palette(theme.is_dark(a.system), cx);
}

/// The system text scale (bridge `ui.text_scale`): clamped to the accessibility range 0,85…1,6.
pub fn set_text_scale(scale: f32, cx: &mut App) {
    let mut a = appearance(cx);
    a.text_scale = if scale.is_finite() {
        scale.clamp(0.85, 1.6)
    } else {
        1.0
    };
    cx.set_global(a);
    cx.refresh_windows();
}

/// Reduce motion (bridge `ui.reduce_motion`): every transition becomes an opacity change, values appear at once.
pub fn set_reduce_motion(on: bool, cx: &mut App) {
    let mut a = appearance(cx);
    a.reduce_motion = on;
    cx.set_global(a);
    cx.refresh_windows();
}

fn apply_palette(dark: bool, cx: &mut App) {
    let p = if dark {
        tokens::dark()
    } else {
        tokens::light()
    };
    if cx.try_global::<ActivePalette>().is_some_and(|a| a.0 == p)
        && cx.has_global::<Theme>()
        && Theme::global(cx).mode.is_dark() == dark
    {
        return;
    }
    cx.set_global(ActivePalette(p));
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    // Theme::update reconciles gpui-component's token layer with these colours (a direct write to `colors`
    // reaches only part of it), then refreshes every window.
    Theme::update(cx, |t| reconcile(t, &p));
}

/// gpui-component's theme from the palette (DESIGN.md §3.1).
fn reconcile(t: &mut Theme, p: &Palette) {
    t.font_family = UI_FONT.into();
    // No system fallback on Android or the web: the mono family is Rubik too.
    t.mono_font_family = UI_FONT.into();
    t.font_size = px(15.);
    t.radius = px(R_LG);
    t.radius_lg = px(R_CARD);
    t.shadow = true;
    let c = &mut t.colors;
    c.background = p.bg;
    c.foreground = p.ink;
    c.border = p.line;
    c.input = p.field;
    c.ring = p.focus;
    c.primary = p.accent;
    c.primary_hover = p.accent;
    c.primary_active = p.accent_pressed;
    c.primary_foreground = p.accent_on;
    c.secondary = p.subtle;
    c.secondary_hover = p.subtle_strong;
    c.secondary_active = p.subtle_strong;
    c.secondary_foreground = p.ink;
    c.muted = p.subtle;
    c.muted_foreground = p.ink3;
    c.accent = p.accent_tint;
    c.accent_foreground = p.accent_ink;
    c.success = p.good;
    c.success_hover = p.good;
    c.success_active = p.good;
    c.success_foreground = p.surface;
    c.warning = p.warn;
    c.warning_hover = p.warn;
    c.warning_active = p.warn;
    c.warning_foreground = p.surface;
    c.danger = p.bad;
    c.danger_hover = p.bad;
    c.danger_active = p.bad;
    c.danger_foreground = p.surface;
    c.info = p.water;
    c.info_hover = p.water;
    c.info_active = p.water;
    c.info_foreground = p.surface;
    c.popover = p.surface_raised;
    c.popover_foreground = p.ink;
    c.list = p.surface;
    c.list_hover = p.subtle;
    c.list_active = p.accent_tint;
    c.list_active_border = p.accent;
    c.selection = p.accent_tint_strong;
    c.caret = p.accent;
    c.link = p.accent_ink;
    c.link_hover = p.accent_ink;
    c.link_active = p.accent_pressed;
    c.skeleton = p.subtle;
    c.switch = p.field;
    c.switch_thumb = p.toggle_knob;
    c.progress_bar = p.good;
    c.slider_bar = p.accent;
    c.slider_thumb = p.toggle_knob;
    c.overlay = p.overlay.scrim;
    c.chart_grid = p.grid;
    c.chart_1 = p.chart_bar;
    c.chart_2 = p.chart_over;
    c.chart_3 = p.chart_target;
    c.chart_4 = p.chart_maint;
    c.chart_5 = p.chart_est;
    c.button_primary = p.accent;
    c.button_primary_hover = p.accent;
    c.button_primary_active = p.accent_pressed;
    c.button_primary_foreground = p.accent_on;
    c.tab_bar = p.tab;
    c.tab_active_foreground = p.accent_ink;
    c.tab_foreground = p.ink3;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_choice_overrides_the_system() {
        assert!(ThemeChoice::System.is_dark(WindowAppearance::Dark));
        assert!(ThemeChoice::System.is_dark(WindowAppearance::VibrantDark));
        assert!(!ThemeChoice::System.is_dark(WindowAppearance::Light));
        assert!(ThemeChoice::Dark.is_dark(WindowAppearance::Light));
        assert!(!ThemeChoice::Light.is_dark(WindowAppearance::Dark));
        assert_eq!(ThemeChoice::System.label(), "Авто");
    }

    #[test]
    fn large_text_starts_at_one_fifth_more() {
        let mut l = Look {
            p: tokens::light(),
            text_scale: 1.0,
            reduce_motion: false,
        };
        assert!(!l.large_text());
        l.text_scale = 1.3;
        assert!(l.large_text());
        assert_eq!(l.line(BODY), px(27.5));
    }
}
