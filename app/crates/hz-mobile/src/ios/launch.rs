//! gpui on iOS: our own launch path instead of `gpui_mobile::ios::ffi::run_app()`, which builds the
//! `Application` without `with_assets` (so every SVG icon would be empty): here it gets `hz_ui::Assets`. Only
//! public gpui-mobile items are used: `gpui_ios_set_embedded`, `gpui_ios_initialize` (its FFI state), `IosPlatform`,
//! `gpui_ios_did_finish_launching`.
//!
//! Embedded mode: gpui makes no `UIWindow` of its own (that path needs `UIWindow initWithFrame:` and no scene,
//! which an iOS 27 SDK app cannot launch with). The SceneDelegate puts gpui's view controller into its window and
//! drives frames with a `CADisplayLink`.
use std::cell::RefCell;
use std::rc::Rc;

use gpui::{AnyWindowHandle, App, AsyncApp, Rgba, WindowOptions};
use gpui_component::ActiveTheme;
use hz_core::platform::{KeyboardKind, Platform};

use crate::keyboard::{self, HIDE_GRACE};

use super::sys;

thread_local! {
    // UIKit owns the run loop: the handle keeps gpui (and the window pointers Swift holds) alive for the process.
    static APP: RefCell<Option<gpui::ApplicationHandle>> = const { RefCell::new(None) };
    // For what UIKit asks of the window outside gpui's own events: Return (`press_return`).
    static WINDOW: RefCell<Option<(AnyWindowHandle, AsyncApp)>> = const { RefCell::new(None) };
}

pub fn start(platform: Platform) {
    if APP.with(|app| app.borrow().is_some()) {
        log::info!("gpui is already running: the new scene reuses its window");
        return;
    }
    gpui_mobile::ios::ffi::gpui_ios_set_embedded();
    // Creates gpui-mobile's FFI state (the window list, the finish-launching slot). Null = it already existed.
    let _ = gpui_mobile::ios::ffi::gpui_ios_initialize();
    let app = gpui::Application::with_platform(Rc::new(gpui_mobile::IosPlatform::new()))
        .with_assets(hz_ui::Assets)
        .run_embedded(move |cx| open_main_window(platform, cx));
    APP.with(|slot| *slot.borrow_mut() = Some(app));
    // `run_embedded` only stored the callback (IosPlatform::run hands it to the FFI layer); this runs it.
    gpui_mobile::ios::ffi::gpui_ios_did_finish_launching(std::ptr::null_mut());
}

fn open_main_window(platform: Platform, cx: &mut App) {
    hz_ui::init(platform, cx);
    crate::capture::install(cx);
    // Phone windows are full screen: no bounds. The window's size comes from the host view's layout.
    let window = match cx.open_window(WindowOptions::default(), hz_ui::build_root) {
        Ok(window) => window,
        Err(e) => {
            log::error!("cannot open the main window: {e:#}");
            return;
        }
    };
    WINDOW.with(|w| *w.borrow_mut() = Some((window.into(), cx.to_async())));
    #[cfg(feature = "e2e")]
    super::e2e::watch_marks(window.into(), super::paths().cache.clone(), cx);
    crate::insets::follow(window.into(), cx);
    crate::system::follow(window.into(), cx);
    sync_chrome(cx);
    cx.observe_global::<gpui_component::Theme>(sync_chrome)
        .detach();
    log::info!("main window open");
}

/// UIKit paints what shows around and under the gpui view (the first moment of a launch, the edges of an iPad's
/// window, a keyboard on its way) in the theme's background.
fn sync_chrome(cx: &mut App) {
    sys::set_chrome(rgb(cx.theme().background.into()));
}

fn rgb(c: Rgba) -> u32 {
    let ch = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (ch(c.r) << 16) | (ch(c.g) << 8) | ch(c.b)
}

/// `System::keyboard`: gpui inputs do not raise the iOS keyboard by themselves. None hides it, after
/// [`HIDE_GRACE`]. Main thread only.
pub fn set_keyboard(kind: Option<KeyboardKind>) {
    let Some(kind) = kind else {
        let generation = keyboard::state().hide();
        sys::on_main_after(HIDE_GRACE, move || {
            if keyboard::state().still(generation) {
                gpui_mobile::hide_keyboard();
            }
        });
        return;
    };
    let another = keyboard::state().show(kind);
    let kind = match kind {
        KeyboardKind::Default => gpui_mobile::KeyboardType::Default,
        KeyboardKind::Number => gpui_mobile::KeyboardType::NumberPad,
        KeyboardKind::Decimal => gpui_mobile::KeyboardType::Decimal,
        KeyboardKind::Email => gpui_mobile::KeyboardType::EmailAddress,
    };
    gpui_mobile::show_keyboard_with_type(kind);
    if another {
        sys::reload_keyboard();
    }
}

/// Return of the software keyboard. gpui-mobile types it as a line break, which a field of one line drops; there it
/// is Enter (`hz_ui::keyboard::press_return`). True: done, UIKit types nothing. Main thread only, from UIKit's
/// `insertText:`, outside any gpui update (as gpui-mobile's own handling of it).
pub fn press_return() -> bool {
    let Some((window, mut cx)) = WINDOW.with(|w| w.borrow().clone()) else {
        return false;
    };
    window
        .update(&mut cx, |_, window, cx| {
            hz_ui::keyboard::press_return(window, cx)
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_pack_as_rrggbb() {
        assert_eq!(
            rgb(Rgba {
                r: 1.0,
                g: 0.0,
                b: 0.0,
                a: 1.0
            }),
            0xFF0000
        );
        assert_eq!(
            rgb(Rgba {
                r: 0.0,
                g: 0.5,
                b: 1.0,
                a: 0.3
            }),
            0x0080FF
        );
        assert_eq!(
            rgb(Rgba {
                r: -1.0,
                g: 2.0,
                b: 0.0,
                a: 1.0
            }),
            0x00FF00
        );
    }
}
