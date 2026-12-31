//! The window's safe area for hz-ui. gpui-mobile's windows report no `Window::insets()`, so the screens lay out with
//! `hz_ui::platform::insets` instead: the shell sends them in pixels ([`publish`], any thread) and [`follow`] hands
//! each new value to hz-ui on the gpui thread, in the window's logical pixels.
//!
//! - Android: MainActivity's insets listener (the system bars, the display cutout, the keyboard: what it turns into
//!   padding of the content view), through `NativeBridge.nativeInsets`;
//! - iOS: `HostViewController`, whose gpui view covers the screen from edge to edge: the safe area on top, the
//!   keyboard layout guide (the home indicator while the keyboard is away) at the bottom, through `hz_ios_insets`.

use gpui::{AnyWindowHandle, App};

use crate::latest::Latest;

/// Insets in device pixels, from each edge of the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Px {
    pub top: i32,
    pub bottom: i32,
    pub left: i32,
    pub right: i32,
}

impl Px {
    /// In the window's logical pixels (what hz-ui lays out with).
    pub(crate) fn logical(self, scale: f32) -> hz_ui::Insets {
        let s = if scale > 0.0 { scale } else { 1.0 };
        let dp = |v: i32| v.max(0) as f32 / s;
        hz_ui::Insets {
            top: dp(self.top),
            bottom: dp(self.bottom),
            left: dp(self.left),
            right: dp(self.right),
        }
    }
}

static INSETS: Latest<Px> = Latest::new();

/// `nativeInsets` / `hz_ios_insets`: any thread.
pub(crate) fn publish(px: Px) {
    INSETS.publish(px);
}

/// Hands the insets to hz-ui now (if the shell sent them already) and after every change, for the life of
/// `window`. `set_insets` redraws only when they differ from what hz-ui has.
pub(crate) fn follow(window: AnyWindowHandle, cx: &mut App) {
    INSETS.follow(window, cx, |px, w, cx| {
        hz_ui::platform::set_insets(px.logical(w.scale_factor()), cx)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insets_become_logical_pixels() {
        let px = Px {
            top: 132,
            bottom: 63,
            left: 0,
            right: 0,
        };
        let l = px.logical(2.625);
        assert!((l.top - 50.285_7).abs() < 1e-3, "{l:?}");
        assert_eq!(l.bottom, 24.0);
        assert_eq!((l.left, l.right), (0.0, 0.0));
        // A keyboard of 900 px: the bottom inset is the keyboard's.
        let ime = Px { bottom: 900, ..px };
        assert!((ime.logical(2.625).bottom - 342.857).abs() < 1e-3);
        // Nonsense never makes the layout negative or infinite.
        let odd = Px { top: -5, ..px };
        assert_eq!(odd.logical(0.0).top, 0.0);
        assert_eq!(odd.logical(0.0).bottom, 63.0);
    }
}
