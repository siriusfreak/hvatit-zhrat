//! The shell's services as gpui globals: [`PlatformGlobal`] wraps `hz_core::platform::Platform` (the OS bridge
//! of the phones or the desktop fakes), [`Insets`] are the safe-area margins the shells set, [`ZoneGlobal`] is
//! the device zone the screens' «now» is read in.

use gpui::{App, Global};
use hz_core::{
    platform::{Haptic, KeyboardKind, Platform},
    time::DeviceZone,
};

/// `hz_core::platform::Platform` as a gpui global (set by `hz_ui::init`).
pub struct PlatformGlobal(pub Platform);
impl Global for PlatformGlobal {}

pub fn platform(cx: &App) -> Option<&Platform> {
    cx.try_global::<PlatformGlobal>().map(|g| &g.0)
}

/// Asks the platform to show or hide the soft keyboard: gpui inputs do not raise it by themselves on iOS, and
/// Android opens only the default layout. Fields do not call this: [`crate::keyboard`] does, from what is drawn.
pub fn keyboard(cx: &App, show: bool, kind: KeyboardKind) {
    if let Some(p) = platform(cx) {
        p.system.keyboard(show, kind);
    }
}

/// One haptic tick (swipe threshold, confirm).
pub fn haptic(cx: &App, kind: Haptic) {
    if let Some(p) = platform(cx) {
        p.system.haptic(kind);
    }
}

/// Safe-area insets in gpui px: status bar / notch on top, home indicator at the bottom. Zero by default;
/// the phone shells set them, the desktop gallery uses the iPhone 390 × 844 ones ([`Insets::IPHONE`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

impl Global for Insets {}

impl Insets {
    /// iPhone 390 × 844: status bar 54, home indicator 34.
    pub const IPHONE: Insets = Insets {
        top: 54.,
        bottom: 34.,
        left: 0.,
        right: 0.,
    };
}

/// A bottom inset from this up is a keyboard (the phones draw behind it), not a navigation bar.
pub(crate) const KEYBOARD_INSET: f32 = 100.;

/// The bottom inset without a keyboard, as last reported.
#[derive(Clone, Copy, Default)]
struct RestBottom(f32);

impl Global for RestBottom {}

/// What the system covers now, the keyboard included.
pub fn insets(cx: &App) -> Insets {
    cx.try_global::<Insets>().copied().unwrap_or_default()
}

/// The insets of a page without a text field: a keyboard over it belongs to a sheet, or is on its way out after the
/// screen before.
pub fn resting_insets(cx: &App) -> Insets {
    let ins = insets(cx);
    if ins.bottom < KEYBOARD_INSET {
        return ins;
    }
    let rest = cx.try_global::<RestBottom>().copied().unwrap_or_default();
    Insets {
        bottom: rest.0,
        ..ins
    }
}

/// Sets the insets and redraws: shells call it at start and whenever the system reports new ones.
pub fn set_insets(insets: Insets, cx: &mut App) {
    if cx.try_global::<Insets>() != Some(&insets) {
        if insets.bottom < KEYBOARD_INSET {
            cx.set_global(RestBottom(insets.bottom));
        }
        cx.set_global(insets);
        cx.refresh_windows();
    }
}

/// A simulated status bar for the desktop gallery and dev shell (the phones draw their own): the time it shows.
/// Unset on phones.
#[derive(Clone, Debug, PartialEq)]
pub struct SimulatedChrome {
    pub time: String,
}

impl Global for SimulatedChrome {}

/// The device zone (`app.info.timezone`): the wiring step installs the core's own [`DeviceZone`] here
/// (`hz_core::Core::zone`), so the screens read «now» in the zone the core re-reads on every foreground, not in
/// the process's system zone (which a phone may report as UTC and which does not follow the person travelling).
pub struct ZoneGlobal(pub DeviceZone);
impl Global for ZoneGlobal {}

pub fn set_zone(zone: DeviceZone, cx: &mut App) {
    cx.set_global(ZoneGlobal(zone));
}

/// Now in the device zone; before the wiring installs one, in the system zone (UTC as the last resort).
pub fn now(cx: &App) -> jiff::ZonedDateTime {
    let tz = cx
        .try_global::<ZoneGlobal>()
        .map(|z| z.0.get())
        .unwrap_or_else(|| hz_core::time::zone(""));
    jiff::Timestamp::now().to_zoned_datetime(tz)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_page_without_a_field_keeps_its_height(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let up = Insets {
                bottom: 336.,
                ..Insets::IPHONE
            };
            // The keyboard is all that was ever reported.
            set_insets(up, cx);
            assert_eq!(resting_insets(cx).bottom, 0.);
            set_insets(Insets::IPHONE, cx);
            assert_eq!(resting_insets(cx), Insets::IPHONE);
            set_insets(up, cx);
            assert_eq!(insets(cx).bottom, 336.);
            assert_eq!(resting_insets(cx), Insets::IPHONE);
        });
    }
}
