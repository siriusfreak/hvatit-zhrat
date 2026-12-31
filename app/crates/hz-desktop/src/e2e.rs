//! End-to-end runs of the real app in a hidden window (as ll's e2e): real views, real gpui input — mouse
//! events hit-tested against the last frame, keystrokes through the focused input — and frames rendered with
//! `Window::render_to_image` (gpui test-support, the macOS Metal renderer; needs a GUI login session).
//!
//! [`Run`] is the driver the scenarios use: `draw`, `pause`, `shot`, `click(mark)`, `type_text`, `press_enter`,
//! `wait(what, secs, condition)`, `read`, `check`. Elements are found by their marks (`hz_ui::marks`). `hvatit
//! --e2e <dir>` runs [`scenario`] against the mock stores and writes `<dir>/NN-<step>.png` and
//! `<dir>/report.json` (written after every check and note, `"complete": true` once the run ended); it exits 0
//! when every check passed. `HZ_E2E=account`, `deck`, `food`, `server`, `today`, `water`, `feedback`, `keyboard` run other flows on the mock; `HZ_E2E=live` points
//! the same driver at a local backend ([`crate::e2e_live`]), `HZ_E2E=live-server` at a local backend to switch to
//! and sign in on with an invite ([`crate::e2e_server`]),
//! `HZ_E2E=live-prod` / `live-prod-full` at production with a test account (`crate::e2e_prod`, feature
//! `e2e-login`).

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::anyhow;
use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, InputEvent as _, KeyUpEvent,
    Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, WindowBounds,
    WindowOptions, px, size,
};
use hz_ui::{Env, Insets, design, marks, photo::Photos};

pub struct Run {
    pub handle: AnyWindowHandle,
    pub env: Env,
    pub dir: PathBuf,
    step: usize,
    checks: Vec<serde_json::Value>,
    /// What a run saw besides its checks (the AI's drafts, the server's numbers), for the report.
    notes: Vec<serde_json::Value>,
    shots: Vec<String>,
    pub failed: bool,
}

impl Run {
    pub fn new(handle: AnyWindowHandle, env: Env, dir: PathBuf) -> Self {
        Self {
            handle,
            env,
            dir,
            step: 0,
            checks: vec![],
            notes: vec![],
            shots: vec![],
            failed: false,
        }
    }

    /// A synchronous frame: marks are recorded anew.
    pub fn draw(&self, cx: &mut AsyncApp) {
        cx.update(|cx| {
            marks::clear();
            let _ = cx.update_window(self.handle, |_, window, cx| {
                window.refresh();
                let arena = window.draw(cx);
                arena.clear(cx);
            });
        });
    }

    pub async fn pause(&self, ms: u64, cx: &mut AsyncApp) {
        self.draw(cx);
        cx.background_executor()
            .timer(Duration::from_millis(ms))
            .await;
    }

    /// Draws until no photo is on its way (at most `secs`), then a few frames for gpui to decode them.
    pub async fn settle(&self, secs: u64, cx: &mut AsyncApp) {
        let start = Instant::now();
        loop {
            self.pause(50, cx).await;
            if cx.update(|cx| Photos::pending(cx)) == 0
                || start.elapsed() > Duration::from_secs(secs)
            {
                break;
            }
        }
        for _ in 0..6 {
            self.pause(60, cx).await;
        }
    }

    /// Renders the window to `<dir>/<name>.png`.
    pub fn save(&self, name: &str, cx: &mut AsyncApp) -> anyhow::Result<PathBuf> {
        self.draw(cx);
        let path = self.dir.join(format!("{name}.png"));
        cx.update(|cx| {
            cx.update_window(self.handle, |_, window, _| window.render_to_image())
                .map_err(|e| anyhow!("{e}"))
                .and_then(|r| r)
                .and_then(|img| img.save(&path).map_err(|e| anyhow!("{e}")))
        })?;
        Ok(path)
    }

    /// A numbered shot: `<dir>/NN-<name>.png`.
    pub fn shot(&mut self, name: &str, cx: &mut AsyncApp) {
        self.step += 1;
        match self.save(&format!("{:02}-{name}", self.step), cx) {
            Ok(p) => {
                println!("e2e: shot {}", p.display());
                if let Some(f) = p.file_name() {
                    self.shots.push(f.to_string_lossy().into_owned());
                }
            }
            Err(e) => println!("e2e: shot {name} failed: {e:#}"),
        }
    }

    /// Something the run saw, for the report (not a check).
    #[cfg_attr(
        not(feature = "e2e-login"),
        allow(
            dead_code,
            reason = "the production runs (feature `e2e-login`) note what the AI made"
        )
    )]
    pub fn note(&mut self, name: &str, detail: serde_json::Value) {
        println!("e2e: note {name}: {detail}");
        self.notes
            .push(serde_json::json!({ "note": name, "detail": detail }));
        self.save_report(false);
    }

    pub fn check(&mut self, name: &str, ok: bool, detail: String) {
        println!("e2e: {} {name}: {detail}", if ok { "ok  " } else { "FAIL" });
        self.failed |= !ok;
        self.checks
            .push(serde_json::json!({ "check": name, "ok": ok, "detail": detail }));
        // A run stopped half way still leaves what it saw.
        self.save_report(false);
    }

    /// Scrolls with the wheel until the mark is inside the window.
    pub async fn scroll_into_view(&mut self, mark: &str, cx: &mut AsyncApp) {
        let h = self.handle;
        for _ in 0..30 {
            self.draw(cx);
            let Some(b) = marks::bounds(mark) else { return };
            let vh = cx.update(|cx| {
                cx.update_window(h, |_, w, _| w.viewport_size().height)
                    .unwrap_or(px(844.))
            });
            let (top, bottom) = (b.origin.y, b.origin.y + b.size.height);
            let dy = if bottom > vh - px(160.) {
                -(bottom - vh + px(200.)).min(px(400.))
            } else if top < px(64.) {
                (px(120.) - top).min(px(400.))
            } else {
                return;
            };
            let at = gpui::point(b.origin.x + px(4.), (vh / 2.).max(px(100.)));
            let ev = gpui::ScrollEvent {
                position: at,
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), dy)),
                modifiers: Modifiers::default(),
                touch_phase: gpui::TouchPhase::Moved,
                source: gpui::ScrollSource::Pointer,
            };
            cx.update(|cx| {
                let _ = cx.update_window(h, |_, window, cx| {
                    window.dispatch_event(ev.to_platform_input(), cx)
                });
            });
            self.pause(30, cx).await;
        }
    }

    /// A press and release at the centre of `mark`, the way a tap arrives.
    pub async fn click(&mut self, mark: &str, cx: &mut AsyncApp) -> bool {
        self.click_at(mark, 0.5, 0.5, cx).await
    }

    /// A tap at a point of `mark`: `fx`, `fy` are fractions of its width and height (a field under its label).
    pub async fn click_at(&mut self, mark: &str, fx: f32, fy: f32, cx: &mut AsyncApp) -> bool {
        self.scroll_into_view(mark, cx).await;
        self.draw(cx);
        let Some(b) = marks::bounds(mark) else {
            let names = marks::names().join(", ");
            self.check(
                &format!("click {mark}"),
                false,
                format!("no such mark; there are: {names}"),
            );
            return false;
        };
        let at = gpui::point(
            b.origin.x + b.size.width * fx,
            b.origin.y + b.size.height * fy,
        );
        let h = self.handle;
        let dispatch = |ev: gpui::PlatformInput, cx: &mut AsyncApp| {
            cx.update(|cx| {
                let _ = cx.update_window(h, |_, window, cx| window.dispatch_event(ev, cx));
            })
        };
        dispatch(
            MouseMoveEvent {
                position: at,
                pressed_button: None,
                modifiers: Modifiers::default(),
            }
            .to_platform_input(),
            cx,
        );
        self.pause(16, cx).await;
        dispatch(
            MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        self.pause(16, cx).await;
        dispatch(
            MouseUpEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
        self.pause(30, cx).await;
        true
    }

    /// Types into the focused input, one keystroke per character.
    #[allow(
        dead_code,
        reason = "the wiring step's scenarios type the Telegram key (S04) and corrections (S16)"
    )]
    pub async fn type_text(&mut self, text: &str, cx: &mut AsyncApp) {
        for ch in text.chars() {
            let ks = Keystroke {
                modifiers: Modifiers {
                    shift: ch.is_uppercase(),
                    ..Modifiers::default()
                },
                key: if ch == ' ' {
                    "space".into()
                } else {
                    ch.to_lowercase().to_string()
                },
                key_char: Some(ch.to_string()),
            };
            let h = self.handle;
            cx.update(|cx| {
                let _ = cx.update_window(h, |_, window, cx| {
                    window.dispatch_keystroke(ks.clone(), cx);
                    window.dispatch_event(KeyUpEvent { keystroke: ks }.to_platform_input(), cx);
                });
            });
            self.pause(8, cx).await;
        }
    }

    #[allow(
        dead_code,
        reason = "the wiring step's scenarios send corrections with Enter (S16)"
    )]
    pub async fn press_enter(&mut self, cx: &mut AsyncApp) {
        let h = self.handle;
        cx.update(|cx| {
            let _ = cx.update_window(h, |_, window, cx| {
                window.dispatch_keystroke(Keystroke::parse("enter").expect("enter"), cx)
            });
        });
        self.pause(30, cx).await;
    }

    /// Waits until `done` holds, drawing frames meanwhile.
    pub async fn wait(
        &mut self,
        what: &str,
        secs: u64,
        cx: &mut AsyncApp,
        done: impl Fn(&Env, &App) -> bool,
    ) -> bool {
        let start = Instant::now();
        loop {
            let env = self.env.clone();
            if cx.update(|cx| done(&env, cx)) {
                return true;
            }
            if start.elapsed() > Duration::from_secs(secs) {
                self.check(
                    &format!("wait {what}"),
                    false,
                    format!("not within {secs} s"),
                );
                return false;
            }
            self.pause(100, cx).await;
        }
    }

    pub fn read<R>(&self, cx: &mut AsyncApp, f: impl FnOnce(&Env, &App) -> R) -> R {
        let env = self.env.clone();
        cx.update(|cx| f(&env, cx))
    }

    /// The run's report, `<dir>/report.json`: its end.
    pub fn report(&self) {
        self.save_report(true);
    }

    /// `complete` is false while the run goes on (the file is written after every check and note).
    fn save_report(&self, complete: bool) {
        let failed: Vec<&serde_json::Value> = self
            .checks
            .iter()
            .filter(|c| c["ok"] == serde_json::Value::Bool(false))
            .collect();
        let mut report = serde_json::json!({
            "ok": !self.failed && complete,
            "complete": complete,
            "passed": self.checks.len() - failed.len(),
            "failed": failed.len(),
            "checks": self.checks,
        });
        if !self.notes.is_empty() {
            report["notes"] = serde_json::Value::Array(self.notes.clone());
        }
        if !self.shots.is_empty() {
            report["shots"] = serde_json::json!(self.shots);
        }
        let _ = std::fs::write(
            self.dir.join("report.json"),
            serde_json::to_string_pretty(&report).unwrap_or_default(),
        );
    }
}

/// Opens the hidden 390 × 844 phone window around the mock stores.
pub fn open(cx: &mut App, dark: bool) -> (AnyWindowHandle, Env) {
    hz_ui::platform::set_insets(Insets::IPHONE, cx);
    design::set_theme(
        if dark {
            design::ThemeChoice::Dark
        } else {
            design::ThemeChoice::Light
        },
        cx,
    );
    let bounds = Bounds::centered(None, size(px(390.), px(844.)), cx);
    let opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        show: false,
        focus: false,
        ..Default::default()
    };
    let stores = hz_ui::mock::MockStores::build(hz_ui::mock::Moment::SignedOut, cx);
    let mut env = None;
    let handle = cx
        .open_window(opts, |window, cx| {
            let (root, e) = hz_ui::build_root_with(stores, window, cx);
            env = Some(e);
            root
        })
        .expect("open window");
    (handle.into(), env.expect("the window was built"))
}

pub fn run(dir: PathBuf, live: crate::LiveArgs) -> i32 {
    // `HZ_E2E=live`: the real app against a server (`--server`, `--data`, `--photos`).
    match std::env::var("HZ_E2E").as_deref() {
        Ok("live") => return crate::e2e_live::run(dir, live),
        // ADR-0002 against a local `foodbot api` (`--server`): the probe, the switch, the local login.
        Ok("live-server") => return crate::e2e_server::run_live(dir, live),
        // The production server, signed in through Keycloak's own form (feature `e2e-login`): a smoke that leaves
        // the account as it was, and the whole loop with the real AI that ends by deleting the account.
        Ok(mode @ ("live-prod" | "live-prod-full")) => {
            #[cfg(feature = "e2e-login")]
            return crate::e2e_prod::run(dir, live, mode == "live-prod-full");
            #[cfg(not(feature = "e2e-login"))]
            {
                eprintln!(
                    "HZ_E2E={mode}: the Keycloak login without a browser needs the `e2e-login` feature \
                     (cargo run -p hz-desktop --features e2e-login -- --e2e <dir>)"
                );
                return 2;
            }
        }
        _ => {}
    }
    let _ = std::fs::create_dir_all(&dir);
    let platform = hz_core::fake::platform(crate::data_dir().join("e2e"), hz_core::DEFAULT_SERVER);
    gpui::Application::with_platform(gpui_platform::current_platform(false))
        .with_assets(hz_ui::Assets)
        .run(move |cx: &mut App| {
            hz_ui::init(platform, cx);
            design::set_reduce_motion(true, cx);
            cx.set_global(hz_ui::platform::SimulatedChrome {
                time: "13:24".into(),
            });
            let (handle, env) = open(cx, false);
            let run = Run::new(handle, env, dir);
            cx.spawn(async move |cx| {
                // `HZ_E2E=account`: the entry, onboarding, settings and admin flows.
                let ok = match std::env::var("HZ_E2E").as_deref() {
                    Ok("account") => crate::e2e_account::scenario(run, cx).await,
                    // `HZ_E2E=food`: the inbox's swipes, the draft, the add sheets, the meal and the receipts.
                    Ok("food") => crate::e2e_food::scenario(run, cx).await,
                    // `HZ_E2E=deck`: the movements of «Нашлось» and S16, as film strips.
                    Ok("deck") => crate::e2e_food::film(run, cx).await,
                    // `HZ_E2E=server`: «Свой сервер», the invite entry, the admin's invites, «Сменить сервер».
                    Ok("server") => crate::e2e_server::scenario(run, cx).await,
                    // `HZ_E2E=today`: the plate's picks, a draft confirmed and undone, its photo in flight.
                    Ok("today") => crate::e2e_today::scenario(run, cx).await,
                    // `HZ_E2E=water`: the water containers (ADR-0005): pours, the editor, the list, S19.
                    Ok("water") => crate::e2e_water::scenario(run, cx).await,
                    // `HZ_E2E=feedback`: «Сообщить о проблеме», the shake's question, the tour, the reports (ADR-0006).
                    Ok("feedback") => crate::e2e_feedback::scenario(run, cx).await,
                    // `HZ_E2E=keyboard`: the focused field and the action over the keyboard, Return, a failed save.
                    Ok("keyboard") => crate::e2e_keyboard::scenario(run, cx).await,
                    _ => scenario(run, cx).await,
                };
                // `quit` ends the process with status 0 on macOS: exit ourselves.
                std::process::exit(if ok { 0 } else { 1 });
            })
            .detach();
        });
    1
}

/// The core loop on the mock: sign in, open «Нашлось», confirm everything, take it back, confirm one card.
async fn scenario(mut r: Run, cx: &mut AsyncApp) -> bool {
    r.settle(5, cx).await;
    let has_login = marks::bounds("login").is_some() && marks::bounds("tab-today").is_none();
    r.check(
        "login gate: «Войти», no tabs",
        has_login,
        marks::names().join(","),
    );
    r.shot("login", cx);

    if r.click("login", cx).await {
        r.wait("signed in", 10, cx, |env, cx| {
            env.stores.session.read(cx).gate == hz_ui::stores::Gate::Ready
        })
        .await;
    }
    r.settle(5, cx).await;
    r.check(
        "today after login",
        marks::bounds("today-plate").is_some() || marks::bounds("formula").is_some(),
        marks::names().join(","),
    );
    r.shot("today", cx);

    // The noon inbox of the mock: two ready drafts and one in progress.
    cx.update(|cx| {
        let env = r.env.clone();
        hz_ui::mock::MockStores::apply(hz_ui::mock::Moment::Noon, &env.stores, cx);
    });
    if r.click("tab-inbox", cx).await {
        r.settle(5, cx).await;
        let dock = marks::bounds("confirm-all").is_some();
        r.check("inbox: «Записать все»", dock, marks::names().join(","));
        r.shot("inbox", cx);
        if dock && r.click("confirm-all", cx).await {
            let held = r.read(cx, |env, cx| env.stores.inbox.read(cx).visible().len());
            r.check(
                "confirm all holds two drafts",
                held == 1,
                format!("{held} visible"),
            );
            let toast = r.read(cx, |env, cx| {
                env.stores
                    .toasts
                    .read(cx)
                    .current()
                    .map(|t| t.text.to_string())
            });
            r.check(
                "toast «Записал 2 приёма · 983 ккал»",
                toast.as_deref()
                    == Some(hz_core::t!(
                        "Записал 2\u{00A0}приёма · 983\u{00A0}ккал",
                        "Logged 2\u{00A0}meals · 983\u{00A0}kcal"
                    )),
                format!("{toast:?}"),
            );
            r.shot("confirmed-all", cx);
            if r.click("S13-undo", cx).await {
                let back = r.read(cx, |env, cx| env.stores.inbox.read(cx).visible().len());
                r.check(
                    "«Вернуть» puts the cards back",
                    back == 3,
                    format!("{back} visible"),
                );
            }
        }
    }
    r.report();
    println!("e2e: {}", if r.failed { "FAILED" } else { "PASSED" });
    !r.failed
}
