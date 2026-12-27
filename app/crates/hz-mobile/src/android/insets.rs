//! The window's safe area for hz-ui. gpui-mobile draws edge to edge and its Android window reports no
//! `Window::insets()`, so the screens lay out with `hz_ui::platform::insets` instead: MainActivity's insets listener
//! (the system bars, the display cutout, the keyboard: what it turns into padding of the content view) sends them in
//! pixels through `NativeBridge.nativeInsets` ([`publish`], any thread), and [`follow`] hands each new value to hz-ui
//! on the gpui thread, in the window's logical pixels. Nothing polls: the gpui thread wakes only when they change.

use std::sync::{Mutex, PoisonError};

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{AnyWindowHandle, App};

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

struct Shared {
    /// The last value MainActivity sent (it may come before the window exists).
    latest: Option<Px>,
    /// Wakes [`follow`]'s task.
    wake: Option<UnboundedSender<()>>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    latest: None,
    wake: None,
});

fn shared() -> std::sync::MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `nativeInsets`: keeps the value and wakes the gpui task, if there is one yet.
pub(crate) fn publish(px: Px) {
    let mut s = shared();
    if s.latest == Some(px) {
        return;
    }
    s.latest = Some(px);
    if let Some(tx) = &s.wake {
        let _ = tx.unbounded_send(());
    }
}

fn latest() -> Option<Px> {
    shared().latest
}

/// Hands the insets to hz-ui now (if MainActivity sent them already) and after every change, for the life of
/// `window`. `set_insets` redraws only when they differ from what hz-ui has.
pub(crate) fn follow(window: AnyWindowHandle, cx: &mut App) {
    let (tx, mut rx) = unbounded();
    shared().wake = Some(tx);
    cx.spawn(async move |cx| {
        loop {
            if let Some(px) = latest() {
                let open = cx.update(|cx| {
                    window
                        .update(cx, |_, w, cx| {
                            hz_ui::platform::set_insets(px.logical(w.scale_factor()), cx)
                        })
                        .is_ok()
                });
                if !open {
                    break;
                }
            }
            if rx.next().await.is_none() {
                break;
            }
        }
    })
    .detach();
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

    #[test]
    fn the_latest_value_wins_and_wakes_once_per_change() {
        let (tx, mut rx) = unbounded();
        shared().wake = Some(tx);
        let a = Px {
            top: 10,
            bottom: 20,
            left: 0,
            right: 0,
        };
        publish(a);
        publish(a);
        let b = Px { bottom: 700, ..a };
        publish(b);
        assert_eq!(latest(), Some(b));
        let mut wakes = 0;
        while let Ok(()) = rx.try_recv() {
            wakes += 1;
        }
        assert_eq!(wakes, 2, "the same value again wakes nobody");
        shared().wake = None;
    }
}
