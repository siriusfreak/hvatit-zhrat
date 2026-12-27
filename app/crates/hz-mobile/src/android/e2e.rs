//! e2e builds only (cargo feature `e2e`: `app/mobile/build-android.sh --e2e`, debug builds, never a release): what an
//! automated run on an emulator needs besides the self-test.
//!
//! - **The test login.** [`E2eAuth`] puts hz-core's `FormLoginBrowser` (Keycloak's login form submitted with the
//!   test account of `HZ_E2E_USER` / `HZ_E2E_PASS`, no browser) in front of the Custom Tab of `auth.start`.
//!   MainActivity of a debug build copies those two extras of its launch Intent into the process environment before
//!   the native side starts (`am start -S -n ru.siriusfrk.hvatit/.MainActivity --es HZ_E2E_USER … --es HZ_E2E_PASS
//!   …`); without them every login opens the Custom Tab, as in any other build.
//! - **Where to tap.** gpui draws the whole window, so uiautomator sees no elements in it. Every [`EVERY`], when
//!   anything moved, the bounds of hz-ui's e2e marks (`hz_ui::marks`, the names the desktop e2e clicks) go to
//!   logcat in device pixels, one block per frame:
//!
//!   ```text
//!   HZMARKS begin 42 scale=2.625 size=1080x2400 insets=63,63,0,0
//!   HZMARK login 52 2110 976 147
//!   HZMARKS end 42
//!   ```
//!
//!   (`<name> <x> <y> <width> <height>`; the window's size and the safe-area insets top, bottom, left, right in
//!   device pixels). A driver taps the centre of a mark of the last block with `adb shell input tap`.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use gpui::{AnyWindowHandle, App, Bounds, Pixels};
use hz_core::e2e_login::FormLoginBrowser;
use hz_core::platform::{AuthBrowser, PResult};

/// How often the marks are looked at.
const EVERY: Duration = Duration::from_millis(1000);
/// After the marks are cleared: long enough for gpui-mobile to draw the next frame, which records them again.
const FRAME: Duration = Duration::from_millis(150);

/// `auth.start`: the form login while the process environment holds the test account, the Custom Tab otherwise.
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

/// One mark in device pixels: x, y, width, height.
type Rect = [i32; 4];

fn device(b: Bounds<Pixels>, scale: f32) -> Rect {
    let px = |v: Pixels| (f32::from(v) * scale).round() as i32;
    [
        px(b.origin.x),
        px(b.origin.y),
        px(b.size.width),
        px(b.size.height),
    ]
}

/// A frame's dump: what the driver needs to tap and to check the edge-to-edge layout.
#[derive(Debug, PartialEq, Hash)]
struct Dump {
    scale_milli: u32,
    size: [i32; 2],
    insets: [i32; 4],
    marks: Vec<(String, Rect)>,
}

impl Dump {
    fn fingerprint(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.hash(&mut h);
        h.finish()
    }

    fn lines(&self, seq: u64) -> Vec<String> {
        let scale = self.scale_milli as f32 / 1000.0;
        let [t, b, l, r] = self.insets;
        let mut out = Vec::with_capacity(self.marks.len() + 2);
        out.push(format!(
            "HZMARKS begin {seq} scale={scale} size={}x{} insets={t},{b},{l},{r}",
            self.size[0], self.size[1]
        ));
        for (name, [x, y, w, h]) in &self.marks {
            out.push(format!("HZMARK {name} {x} {y} {w} {h}"));
        }
        out.push(format!("HZMARKS end {seq}"));
        out
    }
}

/// Logs the marks of `window` whenever they change, until the window is gone.
pub(crate) fn watch_marks(window: AnyWindowHandle, cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut last = None;
        let mut seq = 0u64;
        loop {
            cx.background_executor().timer(EVERY).await;
            // Only what the next frame draws: marks of screens that are gone must not be tapped.
            let open = cx.update(|cx| {
                hz_ui::marks::clear();
                window.update(cx, |_, w, _| w.refresh()).is_ok()
            });
            if !open {
                break;
            }
            cx.background_executor().timer(FRAME).await;
            // The insets hz-ui lays out with (`follow_insets` keeps them), not gpui-mobile's: its platform lock is
            // held while this task runs.
            let Ok((scale, size, ins)) = cx.update(|cx| {
                let ins = hz_ui::platform::insets(cx);
                window.update(cx, |_, w, _| (w.scale_factor(), w.viewport_size(), ins))
            }) else {
                break;
            };
            let dp = |v: f32| (v * scale).round() as i32;
            let dump = Dump {
                scale_milli: (scale * 1000.0).round() as u32,
                size: [dp(f32::from(size.width)), dp(f32::from(size.height))],
                insets: [dp(ins.top), dp(ins.bottom), dp(ins.left), dp(ins.right)],
                marks: hz_ui::marks::names()
                    .into_iter()
                    .filter_map(|n| hz_ui::marks::bounds(&n).map(|b| (n, device(b, scale))))
                    .collect(),
            };
            let print = dump.fingerprint();
            if last == Some(print) {
                continue;
            }
            last = Some(print);
            seq += 1;
            for line in dump.lines(seq) {
                log::info!("{line}");
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use gpui::{point, px, size};

    use super::*;

    #[test]
    fn marks_go_out_in_device_pixels() {
        let b = Bounds {
            origin: point(px(20.), px(800.)),
            size: size(px(350.), px(56.)),
        };
        assert_eq!(device(b, 2.625), [53, 2100, 919, 147]);
        let dump = Dump {
            scale_milli: 2625,
            size: [1080, 2400],
            insets: [63, 63, 0, 0],
            marks: vec![("login".into(), device(b, 2.625))],
        };
        assert_eq!(
            dump.lines(7),
            [
                "HZMARKS begin 7 scale=2.625 size=1080x2400 insets=63,63,0,0",
                "HZMARK login 53 2100 919 147",
                "HZMARKS end 7",
            ]
        );
        let moved = Dump {
            marks: vec![("login".into(), [53, 2101, 919, 147])],
            ..dump
        };
        assert_ne!(
            moved.fingerprint(),
            Dump {
                scale_milli: 2625,
                size: [1080, 2400],
                insets: [63, 63, 0, 0],
                marks: vec![("login".into(), [53, 2100, 919, 147])],
            }
            .fingerprint()
        );
    }
}
