//! Android shell: the Rust half of `app/mobile/BRIDGE.md` over JNI, and the gpui-mobile entry point.
//!
//! - `jvm`: the JavaVM, the `NativeBridge` class and the application `Context`, kept from `nativeInit`
//!   (`App.onCreate`), so native threads never need `FindClass`;
//! - `channel`: [`AndroidChannel`], `hz_core::native::NativeChannel` over `NativeBridge.call` / `nativeResult`;
//! - `exports`: the `Java_ru_siriusfrk_hvatit_NativeBridge_*` functions;
//! - `events`: native events → the shell's `hz_core::events::EventBus`;
//! - `platform`: `hz_core::platform::Platform` built on the channel;
//! - `background`: `nativeBackgroundRun` (workers, the media job, notification actions);
//! - `selftest`: the debug self-test (`am start … --ez hz_selftest true`, logcat lines `HZSELFTEST`);
//! - `crate::insets`: the window's safe area (system bars, cutout, keyboard) from MainActivity to hz-ui: gpui draws
//!   edge to edge and the screens keep their content inside it; `crate::system`: «Remove animations»;
//! - `active`: tells gpui its window is active again when gpui-mobile missed it (a surface re-created while another
//!   screen was on top);
//! - `e2e` (feature `e2e`, `build-android.sh --e2e`): the test account's login without a browser and the e2e marks
//!   in logcat (`HZMARK`), for automated runs on an emulator.
//!
//! Never ask gpui-mobile's platform for its window (`gm::platform().primary_window()`) from a gpui task: gpui-mobile
//! runs the tasks while it holds that platform's lock, and the call waits for itself forever (a black screen).
//!
//! The window's `AssetSource` is hz-ui's (`hz_ui::Assets`: the app's icons, gpui-component's own, the login art),
//! as on iOS.
//!
//! `android_main` is called by android-activity (NativeActivity → `MainActivity`) on its own thread, which becomes
//! the GPUI main thread. The library is also loaded without any Activity (WorkManager, alarms, boot): then only
//! `nativeInit` and `nativeBackgroundRun` run, and gpui is never touched.

mod active;
mod background;
mod channel;
#[cfg(feature = "e2e")]
mod e2e;
mod events;
mod exports;
mod jvm;
mod logging;
mod platform;
mod selftest;

pub use channel::AndroidChannel;

use gpui::WindowOptions;
use gpui_mobile::android::jni as gm;

/// Entry point of the UI process, called by android-activity once `MainActivity` is created. Blocks in the native
/// event loop until the Activity is destroyed.
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    logging::init();
    log::info!("android_main: «Хватит жрать» starting");
    if jvm::get().is_none() {
        // App.onCreate always runs nativeInit first; without it no bridge operation can work.
        log::error!("android_main: NativeBridge.nativeInit was not called (App.onCreate failed?)");
    }

    gm::init_platform(&app);
    let Some(shared) = gm::shared_platform() else {
        log::error!("android_main: gpui-mobile platform is missing");
        return;
    };
    let platform = platform::shared();

    gpui::Application::with_platform(shared.into_rc())
        .with_assets(hz_ui::Assets)
        .run(move |cx| {
            hz_ui::init(platform, cx);
            crate::capture::install(cx);
            // Phone windows are full screen: no bounds.
            match cx.open_window(WindowOptions::default(), |window, cx| {
                hz_ui::build_root(window, cx)
            }) {
                Ok(window) => {
                    crate::insets::follow(window.into(), cx);
                    crate::system::follow(window.into(), cx);
                    // Here and not in a task: outside gpui-mobile's platform lock.
                    match gm::platform().and_then(|p| p.primary_window()) {
                        Some(native) => active::follow(native, window.into(), cx),
                        None => log::error!("android_main: no native window to watch"),
                    }
                    #[cfg(feature = "e2e")]
                    e2e::watch_marks(window.into(), cx);
                }
                Err(err) => log::error!("android_main: cannot open the main window: {err:#}"),
            }
        });

    // The Activity is gone. gpui-mobile keeps the platform and the looper of this thread in process-wide statics,
    // so a new Activity in this process would get a black screen: end the process, Android starts a fresh one.
    log::info!("android_main: event loop finished, exiting the process");
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use gpui::AssetSource;

    /// The window's assets are compiled into the library: a debug build on the phone cannot read them from the
    /// Mac's disk (rust-embed's default in debug builds).
    #[test]
    fn the_window_assets_are_embedded() {
        for path in [
            "icons/check.svg",
            "icons/chevron-down.svg",
            "art/login-light.svg",
        ] {
            let bytes = hz_ui::Assets.load(path).unwrap().expect(path);
            assert!(
                std::str::from_utf8(&bytes).unwrap().contains("<svg"),
                "{path}"
            );
        }
        assert!(
            hz_ui::Assets
                .load("icons/no-such-icon.svg")
                .unwrap()
                .is_none()
        );
    }
}
