//! iOS shell: the C ABI of `app/mobile/BRIDGE.md`, the gpui launch path and the selftest.
//!
//! The Swift host (`app/mobile/ios`) calls in through the `hz_ios_*` functions below and answers native calls
//! with [`hz_native_result`]; Rust calls Swift through `hz_native_call` and a few private helpers
//! (`sys`). Order on a launch:
//!
//! 1. `AppDelegate.didFinishLaunching` → [`hz_ios_will_finish_launching`]: logger, panic hook, paths, the tokio
//!    runtime, the bridge channel and hz-core's `NativePlatform` (every platform trait as an op of BRIDGE.md).
//!    Runs on every launch, also on background launches (a BGTask, a notification action) where no scene ever
//!    connects and gpui never starts.
//! 2. The first `SceneDelegate.scene(_:willConnectTo:)` → [`hz_ios_register_app`]: gpui's `Application` in
//!    embedded mode with the app's assets and the main window (`hz_ui::build_root`). Swift then takes the window
//!    with `gpui_ios_get_window()` and drives its frames.
//! 3. A BGTask launch handler → [`hz_ios_bg_run`]: `hz_core::background::run`, then `hz_ios_bg_done`.
//! 4. «Записать все» tapped on a notification while no scene is in front → [`hz_ios_notification_action`]:
//!    `hz_core::background::handle_notification`, then `hz_ios_bg_done`, so iOS keeps the process alive until the
//!    drafts are confirmed.
//!
//! `-hz-selftest` on the command line (or `HZ_SELFTEST=1`) runs `selftest` right after step 1;
//! `-hz-selftest-full` (`HZ_SELFTEST=full`) also runs the ops that prompt or present system UI. Builds with the
//! `e2e` feature (`build-ios.sh --e2e`) add `e2e`: the test account's login without a browser and the screen's
//! e2e marks on request, for automated runs in the simulator.

mod background;
mod channel;
#[cfg(feature = "e2e")]
mod e2e;
mod launch;
mod logging;
mod selftest;
mod sys;

use std::ffi::c_char;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use hz_core::native::NativePlatform;
use hz_core::platform::{Platform, PlatformEvent};

pub use channel::IosChannel;

/// Directories of the app container (the same ones Swift reports in `app.info`).
#[derive(Debug, Clone)]
pub struct Paths {
    /// `<container>/Library/Application Support`: settings and sync state.
    pub data: PathBuf,
    /// `<container>/Library/Caches`: exported photos, recordings, anything re-creatable.
    pub cache: PathBuf,
}

struct Shell {
    paths: Paths,
    native: Arc<NativePlatform>,
    platform: Platform,
}

static SHELL: OnceLock<Shell> = OnceLock::new();

/// The scene is in the foreground (the last `lifecycle` event): system sheets can be presented.
static FOREGROUND: AtomicBool = AtomicBool::new(false);

pub fn in_foreground() -> bool {
    FOREGROUND.load(Ordering::Relaxed)
}

fn shell() -> &'static Shell {
    SHELL.get_or_init(|| {
        let paths = container_paths();
        let native = NativePlatform::new(IosChannel::global().clone());
        #[allow(unused_mut)]
        let mut platform = native.platform(hz_core::DEFAULT_SERVER);
        // e2e builds sign the test account in without the system sheet when the launch environment has it.
        #[cfg(feature = "e2e")]
        {
            platform.auth = e2e::E2eAuth::wrap(platform.auth.clone());
        }
        Shell {
            paths,
            native,
            platform,
        }
    })
}

/// The platform services over the native bridge (also used headless by background runs).
pub fn platform() -> Platform {
    shell().platform.clone()
}

pub fn paths() -> &'static Paths {
    &shell().paths
}

/// iOS sets `HOME` to the app container; Foundation's Application Support and Caches live under it.
fn container_paths() -> Paths {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let library = home.join("Library");
    let paths = Paths {
        data: library.join("Application Support"),
        cache: library.join("Caches"),
    };
    for dir in [&paths.data, &paths.cache] {
        if let Err(e) = std::fs::create_dir_all(dir) {
            log::error!("cannot create {}: {e}", dir.display());
        }
    }
    paths
}

/// Runs `f`, turning a panic into a log line: a panic must never unwind into Swift.
fn guarded(what: &str, f: impl FnOnce()) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err() {
        log::error!("{what}: panicked (see the panic line above)");
    }
}

/// AppDelegate, before anything else: no gpui here, background launches stop at this point.
#[unsafe(no_mangle)]
pub extern "C" fn hz_ios_will_finish_launching() {
    guarded("hz_ios_will_finish_launching", || {
        logging::init();
        let shell = shell();
        // The runtime starts its worker threads now, so the first RPC does not pay for them.
        let _ = hz_core::rt::rt();
        log::info!(
            "hz-mobile {} on iOS: data {}, cache {}",
            env!("CARGO_PKG_VERSION"),
            shell.paths.data.display(),
            shell.paths.cache.display()
        );
        if let Some(mode) = selftest::requested() {
            hz_core::rt::rt().spawn(selftest::run(mode, IosChannel::global().clone()));
        }
    });
}

/// The first scene: starts gpui (embedded mode, the app's assets) and opens the main window. Main thread only.
/// Later scenes of the same process reuse the window, so a second call does nothing.
#[unsafe(no_mangle)]
pub extern "C" fn hz_ios_register_app() {
    guarded("hz_ios_register_app", || launch::start(platform()));
}

/// The result of an `hz_native_call`, from any thread, exactly once per token.
///
/// # Safety
/// `json` is null or a NUL-terminated UTF-8 string valid for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hz_native_result(token: u64, json: *const c_char) {
    // SAFETY: the caller passes a valid C string or null (BRIDGE.md transport).
    let json = unsafe { sys::string_from_c(json) };
    guarded("hz_native_result", || {
        let json = json.unwrap_or_else(|| {
            r#"{"error":{"code":"internal","message":"the native side returned no result"}}"#
                .to_string()
        });
        if !IosChannel::global().complete(token, json) {
            log::warn!("native result for unknown call #{token}");
        }
    });
}

/// An unsolicited event from Swift (BRIDGE.md "Events"), from any thread.
///
/// # Safety
/// `json` is null or a NUL-terminated UTF-8 string valid for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hz_native_event(json: *const c_char) {
    // SAFETY: as in `hz_native_result`.
    let Some(json) = (unsafe { sys::string_from_c(json) }) else {
        return;
    };
    guarded("hz_native_event", || match parse_event(&json) {
        Ok(ev) => {
            log::info!("event: {}", describe_event(&ev));
            if let PlatformEvent::Lifecycle { state } = &ev {
                FOREGROUND.store(state == "foreground", Ordering::Relaxed);
            }
            shell().native.events().publish(ev);
        }
        // Neither the JSON nor serde's message (it quotes values) goes to the log: links carry codes.
        Err(_) => log::warn!("ignored native event {}", event_shape(&json)),
    });
}

pub(crate) fn parse_event(json: &str) -> Result<PlatformEvent, hz_core::platform::PlatformError> {
    hz_core::native::parse_event(json)
}

/// What an event that did not parse looked like: its `type` and field names, never a value.
pub(crate) fn event_shape(json: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(json) {
        Ok(serde_json::Value::Object(map)) => {
            let kind = map
                .get("type")
                .and_then(serde_json::Value::as_str)
                .filter(|t| t.len() <= 32 && t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
                .unwrap_or("?");
            let mut fields: Vec<&str> = map
                .keys()
                .map(String::as_str)
                .filter(|k| *k != "type")
                .collect();
            fields.sort_unstable();
            format!("of type `{kind}` with fields [{}]", fields.join(", "))
        }
        Ok(_) => "that is not a JSON object".to_string(),
        Err(_) => format!("that is not JSON ({} bytes)", json.len()),
    }
}

/// One line per event for the log: what arrived, without the query strings and fragments of links (the Telegram
/// key of `…/link#code=…`, the invite code of `…/join?server=…&code=…` and `https://<server>/join#code=…`).
pub(crate) fn describe_event(ev: &PlatformEvent) -> String {
    fn link(url: &str) -> &str {
        url.split(['?', '#']).next().unwrap_or(url)
    }
    match ev {
        PlatformEvent::Deeplink { url } => {
            format!(
                "deeplink {}{}",
                link(url),
                if url.contains(['?', '#']) { "?…" } else { "" }
            )
        }
        PlatformEvent::Notification { id, action, .. } => format!("notification {id} ({action})"),
        PlatformEvent::AuthRedirect { url } => format!("auth_redirect {}", link(url)),
        PlatformEvent::PhotosChanged => "photos_changed".to_string(),
        PlatformEvent::Lifecycle { state } => format!("lifecycle {state}"),
        PlatformEvent::Share { paths } => format!("share of {} file(s)", paths.len()),
        PlatformEvent::Shake => "shake".to_string(),
    }
}

/// A BGTask launch handler: one headless pass of the core (`hz_core::background::run`), then Swift's
/// `hz_ios_bg_done(token, ok)`. `deadline_ms` is the wall-clock time (ms since the epoch) by which it has to stop.
///
/// # Safety
/// `task_id` is null or a NUL-terminated UTF-8 string valid for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hz_ios_bg_run(task_id: *const c_char, deadline_ms: i64, token: u64) {
    // SAFETY: as in `hz_native_result`.
    let task_id = unsafe { sys::string_from_c(task_id) }.unwrap_or_default();
    let mut started = false;
    guarded("hz_ios_bg_run", || {
        logging::init();
        let platform = platform();
        hz_core::rt::rt().spawn(async move {
            let ok = background::run(platform, &task_id, deadline_ms).await;
            sys::bg_done(token, ok);
        });
        started = true;
    });
    if !started {
        sys::bg_done(token, false);
    }
}

/// A notification action that arrived while no scene is in front (the person tapped «Записать все» on the lock
/// screen): `hz_core::background::handle_notification` confirms exactly the drafts the notification named, then
/// Swift's `hz_ios_bg_done(token, ok)` lets iOS suspend the process again. Other actions only answer `true`.
///
/// # Safety
/// `action` and `payload` are null or NUL-terminated UTF-8 strings valid for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hz_ios_notification_action(
    action: *const c_char,
    payload: *const c_char,
    token: u64,
) {
    // SAFETY: as in `hz_native_result`.
    let (action, payload) = unsafe {
        (
            sys::string_from_c(action).unwrap_or_default(),
            sys::string_from_c(payload).unwrap_or_default(),
        )
    };
    let mut started = false;
    guarded("hz_ios_notification_action", || {
        logging::init();
        let platform = platform();
        hz_core::rt::rt().spawn(async move {
            let ok = background::notification_action(platform, &action, &payload).await;
            sys::bg_done(token, ok);
        });
        started = true;
    });
    if !started {
        sys::bg_done(token, false);
    }
}

/// `app.keyboard` asked for off the main thread goes through Swift (from gpui's thread `IosChannel` does it by
/// itself, in the order asked); Swift calls this on the main thread so gpui-mobile's hidden text view becomes or
/// stops being the first responder.
///
/// # Safety
/// `kind` is null or a NUL-terminated UTF-8 string valid for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hz_ios_keyboard(show: bool, kind: *const c_char) {
    // SAFETY: as in `hz_native_result`.
    let kind = unsafe { sys::string_from_c(kind) }.unwrap_or_default();
    guarded("hz_ios_keyboard", || {
        launch::set_keyboard(crate::keyboard::request(
            &serde_json::json!({ "show": show, "kind": kind }),
        ));
    });
}

/// The free part of the gpui view, which covers the screen: device pixels from its top and bottom edge
/// (`HostViewController`: the safe area, the keyboard). Any time, also from UIKit in the middle of a gpui update.
#[unsafe(no_mangle)]
pub extern "C" fn hz_ios_insets(top: i32, bottom: i32) {
    crate::insets::publish(crate::insets::Px {
        top,
        bottom,
        left: 0,
        right: 0,
    });
}

/// The system's dark theme and «Reduce Motion», at start and on every change.
#[unsafe(no_mangle)]
pub extern "C" fn hz_ios_system(dark: bool, reduce_motion: bool) {
    crate::system::publish(crate::system::System {
        dark: Some(dark),
        reduce_motion,
    });
}

/// Return of the software keyboard (`ReturnKey` in App/GPUIRuntime.swift, main thread): true when it was Enter for a field of one
/// line, so no line break is typed.
#[unsafe(no_mangle)]
pub extern "C" fn hz_ios_return() -> bool {
    let mut done = false;
    guarded("hz_ios_return", || done = launch::press_return());
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every event shape the Swift host sends (BRIDGE.md "Events") parses into hz-core's type.
    #[test]
    fn swift_events_parse() {
        let cases = [
            (
                r#"{"type":"deeplink","url":"ru.siriusfrk.hvatit:/link?code=ABCD-EFGH"}"#,
                "deeplink ru.siriusfrk.hvatit:/link?…",
            ),
            (
                r#"{"type":"notification","id":"meal-1","payload":"hvatit://inbox","action":"confirm_all"}"#,
                "notification meal-1 (confirm_all)",
            ),
            (
                r#"{"type":"auth_redirect","url":"ru.siriusfrk.hvatit:/oauth2/callback?code=secret"}"#,
                "auth_redirect ru.siriusfrk.hvatit:/oauth2/callback",
            ),
            (r#"{"type":"photos_changed"}"#, "photos_changed"),
            (
                r#"{"type":"lifecycle","state":"foreground"}"#,
                "lifecycle foreground",
            ),
            (
                r#"{"type":"share","paths":["/tmp/a.jpg","/tmp/b.jpg"]}"#,
                "share of 2 file(s)",
            ),
        ];
        for (json, described) in cases {
            let ev = parse_event(json).unwrap_or_else(|e| panic!("{json}: {e}"));
            assert_eq!(describe_event(&ev), described);
        }
    }

    #[test]
    fn link_secrets_stay_out_of_the_log() {
        let ev = parse_event(
            r#"{"type":"deeplink","url":"https://hvatit.siriusfrk.me/link?code=ABCD-EFGH"}"#,
        )
        .unwrap();
        assert!(!describe_event(&ev).contains("ABCD"));
        let ev =
            parse_event(r#"{"type":"auth_redirect","url":"ru.siriusfrk.hvatit:/oauth2/callback?code=xyz&state=1"}"#)
                .unwrap();
        assert!(!describe_event(&ev).contains("xyz"));
        // The key in the fragment (the bot's link since the key left the query) and the invites of ADR-0002.
        for (url, described) in [
            (
                "https://hvatit.siriusfrk.me/link#code=ABCD-EFGH",
                "deeplink https://hvatit.siriusfrk.me/link?…",
            ),
            (
                "ru.siriusfrk.hvatit:/join?server=https%3A%2F%2Fhvatit.example.org&code=K7QM-3XPV-9DNA",
                "deeplink ru.siriusfrk.hvatit:/join?…",
            ),
            (
                "https://hvatit.siriusfrk.me/join#code=K7QM-3XPV-9DNA",
                "deeplink https://hvatit.siriusfrk.me/join?…",
            ),
        ] {
            let ev = PlatformEvent::Deeplink { url: url.into() };
            assert_eq!(describe_event(&ev), described);
        }
    }

    /// Both forms of an invite reach the core as the same `deeplink` event, which routes it to the login.
    #[test]
    fn join_links_route_to_the_login() {
        for json in [
            r#"{"type":"deeplink","url":"ru.siriusfrk.hvatit:/join?server=https%3A%2F%2Fhvatit.example.org&code=K7QM-3XPV-9DNA"}"#,
            r#"{"type":"deeplink","url":"https://hvatit.example.org/join#code=K7QM-3XPV-9DNA"}"#,
        ] {
            let PlatformEvent::Deeplink { url } = parse_event(json).unwrap() else {
                panic!("{json}")
            };
            assert_eq!(
                hz_core::app::parse_link(&url),
                hz_core::Link::Join(hz_core::server::JoinLink {
                    server: "https://hvatit.example.org".into(),
                    code: "K7QM-3XPV-9DNA".into(),
                })
            );
        }
    }

    #[test]
    fn unknown_events_are_errors() {
        assert!(parse_event(r#"{"type":"teleport"}"#).is_err());
        assert!(parse_event("not json").is_err());
    }

    /// The log line of an event that did not parse names its shape only: the values may be codes.
    #[test]
    fn bad_events_are_logged_without_their_values() {
        let cases = [
            (
                r#"{"type":"deeplink","url":["ru.siriusfrk.hvatit:/link?code=SECRET-1"]}"#,
                "of type `deeplink` with fields [url]",
            ),
            (
                r#"{"type":"auth_redirect","url":42,"code":"SECRET-2"}"#,
                "of type `auth_redirect` with fields [code, url]",
            ),
            (
                r#"{"type":"SECRET-3?code=x"}"#,
                "of type `?` with fields []",
            ),
            (r#"["SECRET-4"]"#, "that is not a JSON object"),
            ("SECRET-5", "that is not JSON (8 bytes)"),
        ];
        for (json, shape) in cases {
            assert!(parse_event(json).is_err(), "{json} must not parse");
            assert_eq!(event_shape(json), shape);
            assert!(!event_shape(json).contains("SECRET"));
        }
    }
}
