//! e2e builds only (cargo feature `e2e`: `app/mobile/build-ios.sh --e2e`, debug builds, never a release): what an
//! automated run in the simulator needs besides the selftest (app/mobile/ios/README.md, "End-to-end").
//!
//! - **The test login.** [`E2eAuth`] puts hz-core's `FormLoginBrowser` (Keycloak's login form submitted with the
//!   test account of `HZ_E2E_USER` / `HZ_E2E_PASS`, no browser) in front of `ASWebAuthenticationSession` while the
//!   launch environment has both (`SIMCTL_CHILD_HZ_E2E_USER=… SIMCTL_CHILD_HZ_E2E_PASS=… xcrun simctl launch …`);
//!   without them every login is the normal one.
//! - **Where to tap.** gpui draws the whole window, so XCUITest sees no elements in it. On request — the Darwin
//!   notification `ru.siriusfrk.hvatit.e2e.marks`, which `Bridge/E2E.swift` forwards with the gpui view's frame to
//!   [`hz_ios_e2e_marks`] — the marks are cleared, the window drawn again and the bounds of every mark of that frame
//!   written to `<Caches>/hz-e2e/marks.json` in the window's points, for the driver's taps
//!   (`UITests/E2EDriverUITests.swift`, `e2e/drive.py`). Nothing runs between requests: the app idles as usual, so
//!   XCUITest's wait for an idle app before typing stays short.
//!
//!   ```json
//!   {"seq": 7, "at_ms": 1798278912345, "view": [0, 62, 402, 778], "scale": 3,
//!    "marks": {"login": [20, 760, 362, 56], "tab-inbox": [80, 790, 80, 48]}}
//!   ```
//!
//!   (`view`: the gpui view in the window, x, y, width, height; a mark is x, y, width, height in the window, the
//!   view's origin already added.)

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc;
use futures::future::BoxFuture;
use gpui::{AnyWindowHandle, App};
use hz_core::e2e_login::FormLoginBrowser;
use hz_core::platform::{AuthBrowser, PResult};
use serde_json::{Map, Value, json};

#[cfg(not(debug_assertions))]
compile_error!(
    "hz-mobile's `e2e` feature is for the simulator runs of debug builds, never a release"
);

/// After the marks are cleared: long enough for the display link to draw the next frame, which records them again.
const FRAME: Duration = Duration::from_millis(150);

/// `auth.start`: the form login while the process environment holds the test account, the system sheet otherwise.
pub(crate) struct E2eAuth {
    native: Arc<dyn AuthBrowser>,
    form: FormLoginBrowser,
}

impl E2eAuth {
    pub(crate) fn wrap(native: Arc<dyn AuthBrowser>) -> Arc<dyn AuthBrowser> {
        let form = FormLoginBrowser::new(native.redirect_uri());
        Arc::new(Self { native, form })
    }
}

impl AuthBrowser for E2eAuth {
    fn redirect_uri(&self) -> String {
        self.native.redirect_uri()
    }

    fn start(&self, url: String) -> BoxFuture<'static, PResult<String>> {
        if FormLoginBrowser::credentials_present() {
            log::info!("e2e: Keycloak login of the test account, no browser");
            self.form.start(url)
        } else {
            self.native.start(url)
        }
    }
}

/// A request from Swift: the gpui view's frame in the window's points.
type ViewFrame = [f64; 4];

static REQUESTS: OnceLock<mpsc::UnboundedSender<(ViewFrame, f64)>> = OnceLock::new();

/// `void hz_ios_e2e_marks(double x, double y, double width, double height, double scale)`: Swift, when the host
/// asked for the marks (main thread). Before the window exists the request is dropped: the host asks again.
#[unsafe(no_mangle)]
pub extern "C" fn hz_ios_e2e_marks(x: f64, y: f64, width: f64, height: f64, scale: f64) {
    match REQUESTS.get() {
        Some(tx) => {
            let _ = tx.unbounded_send(([x, y, width, height], scale));
        }
        None => log::info!("e2e: marks asked for before the window opened"),
    }
}

/// Answers the marks requests of [`hz_ios_e2e_marks`] for `window` while it is open.
pub(crate) fn watch_marks(window: AnyWindowHandle, cache: PathBuf, cx: &mut App) {
    let (tx, mut rx) = mpsc::unbounded();
    if REQUESTS.set(tx).is_err() {
        return;
    }
    let dir = cache.join("hz-e2e");
    log::info!("e2e: marks on request into {}", dir.display());
    cx.spawn(async move |cx| {
        let mut seq = 0u64;
        while let Some(mut request) = rx.next().await {
            // Requests that piled up while a frame was drawn get one answer.
            while let Ok(newer) = rx.try_recv() {
                request = newer;
            }
            // Only what the next frame draws: marks of screens that are gone must not be tapped.
            let open = cx.update(|cx| {
                hz_ui::marks::clear();
                window.update(cx, |_, w, _| w.refresh()).is_ok()
            });
            if !open {
                break;
            }
            cx.background_executor().timer(FRAME).await;
            seq += 1;
            let (view, scale) = request;
            let marks = snapshot(view);
            let doc = json!({
                "seq": seq,
                "at_ms": hz_core::time::now_ms(),
                "view": view,
                "scale": scale,
                "marks": marks,
            });
            if let Err(e) = write(&dir, "marks.json", &doc) {
                log::warn!("e2e: marks not written: {e}");
            }
        }
    })
    .detach();
}

/// Every mark of the last frame in the window's points: the view's origin plus its bounds in the view.
fn snapshot(view: ViewFrame) -> Map<String, Value> {
    let round = |v: f64| (v * 10.0).round() / 10.0;
    hz_ui::marks::names()
        .into_iter()
        .filter_map(|name| {
            let b = hz_ui::marks::bounds(&name)?;
            let rect = [
                round(view[0] + f64::from(f32::from(b.origin.x))),
                round(view[1] + f64::from(f32::from(b.origin.y))),
                round(f64::from(f32::from(b.size.width))),
                round(f64::from(f32::from(b.size.height))),
            ];
            Some((name, json!(rect)))
        })
        .collect()
}

/// Written whole or not at all: the host may read while a request is answered.
fn write(dir: &std::path::Path, name: &str, doc: &Value) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{name}.tmp"));
    std::fs::write(&tmp, serde_json::to_vec(doc).unwrap_or_default())?;
    std::fs::rename(tmp, dir.join(name))
}
