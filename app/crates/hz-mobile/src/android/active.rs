//! gpui-mobile 7548ebc loses the window's active status for good when the Activity's surface was destroyed while
//! something else was on screen (Health Connect's permission screens, the Photo Picker, the camera, the Home
//! screen): `AndroidWindow::init_window` marks the new surface active without telling gpui, so the
//! `set_active(true)` of the Resume that follows sees no change and fires no callback. gpui then keeps the window
//! inactive until the next pause: it dispatches no focus events (hz-ui's fields never hear «Focus»: no focus ring,
//! the default keyboard instead of the numeric one), draws no caret, and the screens that watch the window's
//! activation (the sync on return, held confirmations flushed when the app leaves) never hear about the return.
//!
//! MainActivity reports when it has the window focus again (`NativeBridge.nativeWindowFocused`,
//! [`window_focused`], any thread); [`follow`]'s task on the gpui thread compares gpui's view with the native
//! window's and, when gpui missed the activation, toggles the native status so gpui-mobile fires its callback.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{AnyWindowHandle, App};
use gpui_mobile::android::AndroidWindow;

/// gpui-mobile handles the Activity's events on the gpui thread in its own order: the new surface may come a few
/// frames after the focus.
const STEP: Duration = Duration::from_millis(100);
const TRIES: u32 = 20;

static WAKE: Mutex<Option<UnboundedSender<()>>> = Mutex::new(None);

/// `nativeWindowFocused`: wakes [`follow`]'s task (if the window is open yet).
pub(crate) fn window_focused() {
    if let Some(tx) = WAKE.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        let _ = tx.unbounded_send(());
    }
}

/// What one look at both windows calls for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// gpui knows the window is active: nothing to do.
    Fine,
    /// The native surface is not back yet: look again in a moment.
    Wait,
    /// The surface is active and gpui missed it: tell gpui.
    Tell,
}

pub(crate) fn verdict(gpui_active: bool, native_active: bool) -> Verdict {
    match (gpui_active, native_active) {
        (true, _) => Verdict::Fine,
        (false, false) => Verdict::Wait,
        (false, true) => Verdict::Tell,
    }
}

/// Fixes gpui's view of `window` after every return of the window focus, for the life of the window. `native` is
/// taken outside gpui's tasks: gpui-mobile runs them while it holds its platform lock (see `android.rs`).
pub(crate) fn follow(native: Arc<AndroidWindow>, window: AnyWindowHandle, cx: &mut App) {
    let (tx, mut rx) = unbounded();
    *WAKE.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
    cx.spawn(async move |cx| {
        while rx.next().await.is_some() {
            for _ in 0..TRIES {
                cx.background_executor().timer(STEP).await;
                let Ok(gpui_active) =
                    cx.update(|cx| window.update(cx, |_, w, _| w.is_window_active()))
                else {
                    return;
                };
                match verdict(gpui_active, native.is_active()) {
                    Verdict::Fine => break,
                    Verdict::Wait => continue,
                    Verdict::Tell => {
                        log::info!(
                            "window: gpui missed that the window is active again, telling it"
                        );
                        // Outside `cx.update`: the callbacks update gpui themselves. gpui already treats the window as
                        // inactive, so the first call changes nothing there; the second one is the activation.
                        native.set_active(false);
                        native.set_active(true);
                        break;
                    }
                }
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpui_is_told_only_what_it_missed() {
        assert_eq!(verdict(true, true), Verdict::Fine);
        // gpui-mobile has not reported the pause yet, or the surface is coming: never toggle gpui's view then.
        assert_eq!(verdict(true, false), Verdict::Fine);
        assert_eq!(verdict(false, false), Verdict::Wait);
        assert_eq!(verdict(false, true), Verdict::Tell);
    }
}
