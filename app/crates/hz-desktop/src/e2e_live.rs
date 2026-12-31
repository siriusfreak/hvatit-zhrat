//! The real app against a real server (`HZ_E2E=live hvatit --e2e <dir> --server <url> --data <dir> --photos
//! <dir>`): the live stores, the core with the desktop fakes, real taps. Made for a local `foodbot api` with
//! `HZ_AUTH=off HZ_FAKE_AGENT=1` (one approved development user, deterministic drafts) whose consent was
//! withdrawn before the run, a fresh `--data`, and a `--photos` folder of food photos taken earlier today (their
//! sidecars name the capture times: groups older than 20 minutes are settled, a fresh one is still collecting):
//!
//! start (S40) → S03 «Согласен» → S04 «Начать с чистого листа» → S05 «Разрешить доступ к фото» (the fake grants
//! it) → S08 → S09 «Разрешить уведомления» → S10–S12 the targets → «Сегодня»; the loop scans, groups, uploads and
//! submits the photos; their drafts arrive on `WatchDrafts` in «Нашлось»; «Записать все» (the navigation away
//! sends it) → «Сегодня» shows the meals and the plate's numbers → «Графики» → «Банк» → water +250 → Settings →
//! the account deleted with the 2-second hold → signed in again, the bot's key moves its diary over. Also on the
//! way: a wrong key and the key's preview on S04 (`mint-key.sh` makes «HZ7K-3MQ9» in the local database), «Отправить»
//! on the collecting group, a correction on S16, a meal in words moved to yesterday 19:00 with «Изменить время»
//! (it must land there through «Записать все»), the reminders re-planned without the drafts once they are
//! confirmed, S21 without «Разбить на дни», and limited mode: the consent withdrawn, a new photo waits on the phone
//! («Ждут согласия»), «Удалить черновик» drops it from the queue for good, and with the consent back it never goes
//! out. The app reaches the server through a relay the scenario cuts for a while: S23 and S25 then say «Нет связи»
//! with «Повторить» instead of skeletons for good or a made-up empty report, and read again once it is back. A PNG
//! of every step and `<dir>/report.json`.

use std::{
    io,
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use gpui::{AnyWindowHandle, App, AsyncApp, Bounds, WindowBounds, WindowOptions, px, size};
use hz_core::{
    pb,
    platform::{NotifyAccess, PhotoAccess},
};
use hz_ui::{
    Env, Insets, design,
    fmt::Clock,
    marks,
    model::draft::Status,
    screens::{
        charts::model::Period,
        settings::account::{LinkError, LinkPhase},
    },
    shell::routes::{Route, TargetsStep},
    stores::{Gate, InboxBanner},
};
use jiff::civil::Date;

use crate::{LiveArgs, e2e::Run};

pub(crate) fn route(env: &Env, cx: &App) -> Route {
    let gate = env.stores.session.read(cx).gate;
    env.nav.read(cx).current(gate)
}

pub(crate) fn toast(env: &Env, cx: &App) -> Option<String> {
    env.stores
        .toasts
        .read(cx)
        .current()
        .map(|t| t.text.to_string())
}

/// The fakes the scenario looks into.
struct Fakes {
    /// Platform events go in here as the phones' bridge would deliver them.
    events: hz_core::events::EventBus,
    photos: std::sync::Arc<hz_core::fake::FolderPhotoLibrary>,
    notifier: std::sync::Arc<hz_core::fake::MemoryNotifier>,
    health: std::sync::Arc<hz_core::fake::MemoryHealthStore>,
    /// The app's data directory (the photo queue is read from it) and the library folder.
    data: PathBuf,
    library: Option<PathBuf>,
    /// The app's way to the server: cut, it is a phone without a network.
    relay: Arc<Relay>,
}

/// A TCP relay between the app and the server that the scenario cuts (open connections reset, new ones refused)
/// and restores: the network going away and coming back, for real sockets and real gRPC errors.
struct Relay {
    port: u16,
    up: Arc<AtomicBool>,
    open: Arc<Mutex<Vec<TcpStream>>>,
}

impl Relay {
    /// Listens on a free local port and relays to the host:port of `server` (`http://127.0.0.1:59090`).
    fn start(server: &str) -> io::Result<Arc<Relay>> {
        let upstream: SocketAddr = server
            .trim_start_matches("http://")
            .trim_end_matches('/')
            .parse()
            .map_err(|e| io::Error::other(format!("relay upstream {server}: {e}")))?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let relay = Arc::new(Relay {
            port: listener.local_addr()?.port(),
            up: Arc::new(AtomicBool::new(true)),
            open: Arc::new(Mutex::new(vec![])),
        });
        let (up, open) = (relay.up.clone(), relay.open.clone());
        std::thread::spawn(move || {
            for client in listener.incoming() {
                let Ok(client) = client else { continue };
                if !up.load(Ordering::SeqCst) {
                    let _ = client.shutdown(Shutdown::Both);
                    continue;
                }
                let Ok(server) = TcpStream::connect(upstream) else {
                    let _ = client.shutdown(Shutdown::Both);
                    continue;
                };
                let (Ok(c2), Ok(s2)) = (client.try_clone(), server.try_clone()) else {
                    continue;
                };
                if let (Ok(c3), Ok(s3)) = (client.try_clone(), server.try_clone()) {
                    open.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .extend([c3, s3]);
                }
                pipe(client, s2);
                pipe(server, c2);
            }
        });
        Ok(relay)
    }

    fn cut(&self) {
        self.up.store(false, Ordering::SeqCst);
        for c in self
            .open
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            let _ = c.shutdown(Shutdown::Both);
        }
    }

    fn restore(&self) {
        self.up.store(true, Ordering::SeqCst);
    }
}

/// Copies `from` into `to` until either side closes.
fn pipe(mut from: TcpStream, mut to: TcpStream) {
    std::thread::spawn(move || {
        let _ = io::copy(&mut from, &mut to);
        let _ = to.shutdown(Shutdown::Both);
    });
}

/// The pencil of draft `id`, its card brought on top first.
async fn correct(r: &mut Run, id: i64, cx: &mut AsyncApp) -> bool {
    crate::e2e_food::on_top(r, id, cx).await;
    r.click(&format!("draft-{id}-correct"), cx).await
}

/// The reminders handed to `notify.schedule` name drafts («Черновики ждут»).
fn drafts_reminded(fakes: &Fakes) -> bool {
    fakes
        .notifier
        .snapshot()
        .scheduled
        .iter()
        .any(|n| n.payload.contains("drafts="))
}

/// The hidden 390 × 844 phone window around the live app.
pub(crate) fn open(cx: &mut App) -> (AnyWindowHandle, Env) {
    hz_ui::platform::set_insets(Insets::IPHONE, cx);
    design::set_theme(design::ThemeChoice::Light, cx);
    let bounds = Bounds::centered(None, size(px(390.), px(844.)), cx);
    let opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        show: false,
        focus: false,
        ..Default::default()
    };
    let mut env = None;
    let handle = cx
        .open_window(opts, |window, cx| {
            let (root, e) = hz_ui::live::build_root(window, cx);
            env = Some(e);
            root
        })
        .expect("open window");
    (handle.into(), env.expect("the window was built"))
}

pub fn run(dir: PathBuf, mut live: LiveArgs) -> i32 {
    let _ = std::fs::create_dir_all(&dir);
    // The app goes to the server through the relay (the scenario takes the network away for a while).
    let relay = match Relay::start(&live.server) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("e2e live: no relay: {e}");
            return 1;
        }
    };
    let upstream = std::mem::replace(&mut live.server, format!("http://127.0.0.1:{}", relay.port));
    // The board's light theme for the screenshots (the setting the app applies once its core is up).
    if let Ok(store) = hz_core::storage::Store::open(&live.data) {
        let _ = store
            .update::<hz_core::storage::Settings, _>(|s| s.theme = hz_core::storage::Theme::Light);
    }
    let parts = live.parts();
    // A phone that has not been asked yet: the onboarding's prompts are answered by the fakes.
    parts.photos.set_access(PhotoAccess::NotDetermined);
    parts.notifier.set_access(NotifyAccess::NotDetermined);
    let fakes = Fakes {
        events: parts.platform.events.clone(),
        photos: parts.photos.clone(),
        notifier: parts.notifier.clone(),
        health: parts.health.clone(),
        data: live.data.clone(),
        library: live.photos.clone(),
        relay,
    };
    let platform = parts.platform.clone();
    println!(
        "e2e live: server {upstream} (through {}), data {}, photos {:?}",
        live.server,
        live.data.display(),
        live.photos
    );
    gpui::Application::with_platform(gpui_platform::current_platform(false))
        .with_assets(hz_ui::Assets)
        .run(move |cx: &mut App| {
            hz_ui::init(platform, cx);
            design::set_reduce_motion(true, cx);
            let z = jiff::ZonedDateTime::now();
            cx.set_global(hz_ui::platform::SimulatedChrome {
                time: format!("{}:{:02}", z.hour(), z.minute()),
            });
            let (handle, env) = open(cx);
            let run = Run::new(handle, env, dir);
            cx.spawn(async move |cx| {
                let ok = scenario(run, fakes, cx).await;
                std::process::exit(if ok { 0 } else { 1 });
            })
            .detach();
        });
    1
}

/// What the server holds now (GetDay of today), for the report: (meals, kcal eaten, effective target, water).
pub(crate) async fn server_day(cx: &mut AsyncApp) -> Option<(usize, i64, i64, i64)> {
    server_day_of(None, cx)
        .await
        .map(|(n, k, t, w, _)| (n, k, t, w))
}

/// GetDay of `date` (None: today): (meals, kcal eaten, effective target, water, the meals' times in ms).
pub(crate) async fn server_day_of(
    date: Option<Date>,
    cx: &mut AsyncApp,
) -> Option<(usize, i64, i64, i64, Vec<i64>)> {
    let core = cx.update(|cx| hz_ui::live::core(cx).cloned())?;
    let req = pb::GetDayRequest {
        date: date.map(hz_core::time::date_to_proto),
    };
    let r = core
        .api
        .unary(req, |c, r| async move { c.diary().get_day(r).await })
        .await
        .ok()?;
    let d = r.day?;
    Some((
        d.meals.len(),
        d.totals.map(|t| t.kcal.round() as i64).unwrap_or(0),
        d.targets.map(|t| t.effective_kcal as i64).unwrap_or(0),
        d.water_ml as i64,
        d.meals
            .iter()
            .filter_map(|m| hz_core::time::opt_ms(&m.eaten_at))
            .collect(),
    ))
}

/// The local date and clock of `ms` in the core's zone.
pub(crate) fn local_of(ms: i64, cx: &mut AsyncApp) -> Option<(Date, Clock)> {
    let tz = cx.update(|cx| hz_ui::live::core(cx).map(|c| c.tz()))?;
    Some(hz_ui::live::map::local(ms, &tz))
}

/// The photo queue in the app's data directory: (asset ids queued, asset ids handled for good).
fn queue(fakes: &Fakes) -> (Vec<String>, Vec<String>) {
    let Ok(store) = hz_core::storage::Store::open(&fakes.data) else {
        return (vec![], vec![]);
    };
    let q = store.load::<hz_core::storage::PhotoQueue>();
    (
        q.photos.iter().map(|p| p.asset_id.clone()).collect(),
        q.done.keys().cloned().collect(),
    )
}

async fn scenario(mut r: Run, fakes: Fakes, cx: &mut AsyncApp) -> bool {
    // ---- S40 while the core starts and the session is restored.
    r.pause(120, cx).await;
    let first = r.read(cx, route);
    r.shot("start", cx);
    println!("e2e live: the first frame is {first:?}");

    // ---- S03: the development account withdrew its consent before the run.
    let restored = r
        .wait("the session restored", 30, cx, |env, cx| {
            env.stores.session.read(cx).gate != Gate::Restoring
        })
        .await;
    if !restored {
        r.report();
        return false;
    }
    r.settle(5, cx).await;
    let gate = r.read(cx, |env, cx| env.stores.session.read(cx).gate);
    r.check(
        "the guard asks for the AI consent",
        gate == Gate::Consent,
        format!("{gate:?} {:?}", r.read(cx, route)),
    );
    r.shot("consent", cx);
    if r.click("consent-agree", cx).await {
        r.wait("S04 after the consent", 15, cx, |env, cx| {
            matches!(route(env, cx), Route::Telegram { .. })
        })
        .await;
    }
    let consent = r.read(cx, |env, cx| env.stores.account.read(cx).me.ai_consent);
    r.check("SetConsent(true) answered", consent, format!("{consent}"));
    r.settle(3, cx).await;
    r.shot("telegram", cx);

    // ---- S04: a wrong key, then the bot's key: its preview (NEEDS_CONFIRM with the LinkPreview detail); this
    // time the person starts afresh (the transfer comes at the end).
    r.click("telegram-field", cx).await;
    r.type_text("00000000", cx).await;
    let invalid = r
        .wait("LINK_CODE_INVALID for a wrong key", 10, cx, |env, cx| {
            matches!(
                env.stores.account.read(cx).link.phase,
                LinkPhase::Failed(LinkError::Invalid)
            )
        })
        .await;
    r.check("a wrong key says it is wrong", invalid, String::new());
    r.settle(2, cx).await;
    r.shot("telegram-invalid", cx);
    r.click("telegram-clear", cx).await;
    r.click("telegram-field", cx).await;
    r.type_text("hz7k3mq9", cx).await;
    let preview = r
        .wait("the key's preview", 10, cx, |env, cx| {
            matches!(env.stores.account.read(cx).link.phase, LinkPhase::Ready(_))
        })
        .await;
    let found = r.read(cx, |env, cx| {
        match &env.stores.account.read(cx).link.phase {
            LinkPhase::Ready(p) => Some((p.telegram_name.clone(), p.telegram_meals)),
            _ => None,
        }
    });
    r.check(
        "NEEDS_CONFIRM: the preview of the bot's diary, nothing linked yet",
        preview && found.as_ref().is_some_and(|(_, n)| *n == 3),
        format!("{found:?}"),
    );
    r.settle(2, cx).await;
    r.shot("telegram-preview", cx);
    if r.click("telegram-fresh", cx).await {
        r.wait("S05 after S04", 10, cx, |env, cx| {
            route(env, cx) == Route::PhotosAuto
        })
        .await;
    }
    r.settle(3, cx).await;
    r.shot("photos-primer", cx);

    // ---- S05: the system prompt (the fake grants it), auto-import from today.
    if r.click("photos-allow", cx).await {
        r.wait("S08 after the photo access", 10, cx, |env, cx| {
            route(env, cx) == Route::Health
        })
        .await;
    }
    let granted = {
        use hz_core::platform::PhotoLibrary as _;
        fakes
            .photos
            .status()
            .await
            .map(|s| s.status)
            .unwrap_or(PhotoAccess::Denied)
    };
    let auto = r.read(cx, |env, cx| {
        env.stores.account.read(cx).settings.auto_import
    });
    r.check(
        "photo access granted, auto-import on",
        granted == PhotoAccess::Authorized && auto,
        format!("{granted:?} auto={auto}"),
    );
    r.settle(3, cx).await;
    r.shot("health", cx);

    // ---- S08: Health (the memory store grants every scope).
    if r.click("health-connect", cx).await {
        r.wait("S09 after Health", 10, cx, |env, cx| {
            route(env, cx) == Route::NotificationsPrimer
        })
        .await;
    }
    let asked = fakes.health.snapshot().requests.len();
    r.check(
        "health.request asked",
        asked >= 1,
        format!("{asked} requests"),
    );
    r.settle(3, cx).await;
    r.shot("notifications-primer", cx);

    // ---- S09: notifications (the fake allows them), then the reminders are planned.
    if r.click("notifications-allow", cx).await {
        r.wait("S10 after the notifications", 10, cx, |env, cx| {
            route(env, cx) == Route::Targets(TargetsStep::About)
        })
        .await;
    }
    let access = fakes.notifier.snapshot().access;
    r.check(
        "notify.request answered",
        access == NotifyAccess::Authorized,
        format!("{access:?}"),
    );
    r.settle(3, cx).await;

    // ---- S10–S12: the targets wizard, typed as a person would.
    r.click("targets-sex-0", cx).await;
    for (mark, value) in [
        ("targets-age", "41"),
        ("targets-height", "180"),
        ("targets-weight", "84"),
    ] {
        r.click_at(mark, 0.5, 0.78, cx).await;
        r.type_text(value, cx).await;
    }
    r.settle(2, cx).await;
    r.shot("targets-about", cx);
    if r.click("targets-next", cx).await {
        r.wait("S11", 5, cx, |env, cx| {
            route(env, cx) == Route::Targets(TargetsStep::Activity)
        })
        .await;
    }
    r.click("targets-goal-1", cx).await;
    r.settle(2, cx).await;
    r.shot("targets-activity", cx);
    if r.click("targets-count", cx).await {
        r.wait("S12 with the server's preview", 10, cx, |env, cx| {
            route(env, cx) == Route::Targets(TargetsStep::Result)
                && env.stores.account.read(cx).wizard.preview.is_some()
        })
        .await;
    }
    let kcal = r.read(cx, |env, cx| {
        env.stores
            .account
            .read(cx)
            .wizard
            .preview
            .map(|d| d.kcal)
            .unwrap_or(0)
    });
    r.check(
        "PreviewTargets: 2 100 ккал for 41 · 180 · 84, «лёгкий», −15 %",
        kcal == 2100,
        format!("{kcal}"),
    );
    r.settle(2, cx).await;
    r.shot("targets-result", cx);
    if r.click("targets-save", cx).await {
        r.wait(
            "«Сегодня» after the onboarding",
            15,
            cx,
            |env, cx| route(env, cx) == Route::Today,
        )
        .await;
    }
    let onboarding = r.read(cx, |env, cx| env.stores.account.read(cx).onboarding.active);
    r.check(
        "the onboarding is behind",
        !onboarding,
        format!("active={onboarding}"),
    );

    // ---- The automatic loop: the photos were scanned, grouped, uploaded and submitted; drafts come on the stream.
    if r.click("tab-inbox", cx).await {
        r.settle(3, cx).await;
        r.shot("inbox-loop", cx);
    }
    let ready = r
        .wait("two READY drafts from the photos", 90, cx, |env, cx| {
            env.stores
                .inbox
                .read(cx)
                .visible()
                .iter()
                .filter(|d| d.id > 0 && d.status == Status::Ready)
                .count()
                >= 2
        })
        .await;
    r.settle(8, cx).await;
    let (cards, collecting, sub) = r.read(cx, |env, cx| {
        let s = env.stores.inbox.read(cx);
        let v = s.visible();
        (
            v.iter()
                .map(|d| format!("{}:{:?}", d.id, d.status))
                .collect::<Vec<_>>(),
            v.iter()
                .filter(|d| matches!(d.status, Status::Collecting { .. }))
                .count(),
            hz_ui::model::draft::inbox_sub(&v, s.checked_at),
        )
    });
    r.check(
        "the inbox shows the drafts and the group still collecting",
        ready && collecting == 1,
        format!("{cards:?} · «{sub}»"),
    );
    r.check(
        "«Записать все»",
        marks::bounds("confirm-all").is_some(),
        marks::names().join(","),
    );
    r.shot("inbox-ready", cx);

    // ---- The plate of 4 minutes ago is still collecting: «Отправить» submits its group now.
    let collecting = r.read(cx, |env, cx| {
        env.stores
            .inbox
            .read(cx)
            .visible()
            .iter()
            .find(|d| matches!(d.status, Status::Collecting { .. }))
            .map(|d| d.id)
    });
    if let Some(id) = collecting {
        let card = format!("S13-card-{id}");
        crate::e2e_food::on_top(&mut r, id, cx).await;
        r.check(
            "the collecting group comes on top when asked for",
            marks::bounds(&card).is_some(),
            marks::names().join(","),
        );
        r.shot("inbox-collecting", cx);
        // «Отправить сейчас» is its main button.
        r.click(&format!("draft-{id}-confirm"), cx).await;
        let three = r
            .wait(
                "the collecting group submitted and READY",
                60,
                cx,
                |env, cx| {
                    env.stores
                        .inbox
                        .read(cx)
                        .visible()
                        .iter()
                        .filter(|d| d.id > 0 && d.status == Status::Ready)
                        .count()
                        >= 3
                },
            )
            .await;
        r.check("«Отправить»: SubmitGroup now", three, String::new());
    }

    // ---- S16: a correction in words; the AI re-runs and the draft comes back with it.
    let target = r.read(cx, |env, cx| {
        env.stores
            .inbox
            .read(cx)
            .visible()
            .iter()
            .filter(|d| d.id > 0 && d.status == Status::Ready)
            .min_by_key(|d| d.id)
            .map(|d| (d.id, d.version))
    });
    if let Some((id, version)) = target
        && correct(&mut r, id, cx).await
    {
        r.wait("S16", 5, cx, |env, cx| {
            route(env, cx) == Route::Draft { id }
        })
        .await;
        r.settle(3, cx).await;
        r.click("S16-composer", cx).await;
        r.type_text("Сметаны было две ложки", cx).await;
        r.press_enter(cx).await;
        let amended = r
            .wait("AmendDraft answered on the stream", 30, cx, |env, cx| {
                env.stores.inbox.read(cx).drafts.iter().any(|d| {
                    d.id == id
                        && d.version > version
                        && d.status == Status::Ready
                        && d.proposal
                            .as_ref()
                            .is_some_and(|p| p.items.iter().any(|i| i.name.starts_with("Поправка")))
                })
            })
            .await;
        let thread = r.read(cx, |env, cx| {
            env.stores
                .capture
                .read(cx)
                .detail(id)
                .map(|d| (d.thread.len(), d.recounting))
        });
        r.check(
            "S16: the correction in the thread, the AI's new version",
            amended && thread.is_some_and(|(n, busy)| n >= 1 && !busy),
            format!("{thread:?}"),
        );
        r.settle(4, cx).await;
        r.shot("draft-amended", cx);
        r.click("top-back", cx).await;
    }

    // ---- S19: a meal in words.
    if r.click("tab-add", cx).await {
        r.settle(2, cx).await;
        r.click("S19-text", cx).await;
        r.settle(2, cx).await;
        r.click("S19-text-field", cx).await;
        r.type_text("два яйца и тост", cx).await;
        r.shot("add-text", cx);
        r.click("S19-text-send", cx).await;
        let four = r
            .wait("the text draft READY", 30, cx, |env, cx| {
                env.stores
                    .inbox
                    .read(cx)
                    .visible()
                    .iter()
                    .filter(|d| d.id > 0 && d.status == Status::Ready)
                    .count()
                    >= 4
            })
            .await;
        r.check("SubmitText → a READY draft", four, String::new());
    }
    r.click("tab-inbox", cx).await;
    r.settle(5, cx).await;

    // ---- S16 «Изменить время»: the words-only draft (no photo) moves to yesterday 19:00. Its card dates it there,
    // and «Записать все» must save it there (a DraftRef carries no time: it goes as its own ConfirmDraft).
    let today = r.read(cx, |env, cx| env.stores.history.read(cx).today);
    let yesterday = today.yesterday().unwrap_or(today);
    let words = r.read(cx, |env, cx| {
        env.stores
            .inbox
            .read(cx)
            .visible()
            .iter()
            .filter(|d| d.id > 0 && d.status == Status::Ready && d.photo_count == 0)
            .max_by_key(|d| d.id)
            .map(|d| (d.id, d.proposal.as_ref().map(|p| p.kcal).unwrap_or(0)))
    });
    let mut moved = None;
    if let Some((id, kcal)) = words
        && correct(&mut r, id, cx).await
    {
        r.wait("S16 of the words", 5, cx, |env, cx| {
            route(env, cx) == Route::Draft { id }
        })
        .await;
        r.settle(2, cx).await;
        r.click("S16-menu", cx).await;
        r.pause(150, cx).await;
        r.click("S16-menu-time", cx).await;
        r.settle(2, cx).await;
        r.click("S16-when-day-0", cx).await;
        r.pause(100, cx).await;
        r.click("chip-19:00", cx).await;
        r.pause(100, cx).await;
        r.click("S16-when-save", cx).await;
        r.settle(3, cx).await;
        let (detail, card) = r.read(cx, |env, cx| {
            (
                env.stores
                    .capture
                    .read(cx)
                    .detail(id)
                    .and_then(|d| d.eaten_at),
                env.stores
                    .inbox
                    .read(cx)
                    .drafts
                    .iter()
                    .find(|d| d.id == id)
                    .map(|d| (d.day, d.from)),
            )
        });
        let at = (yesterday, Clock::hm(19, 0));
        r.check(
            "«Изменить время»: S16 and the card date the draft yesterday 19:00",
            detail == Some(at) && card == Some(at),
            format!("detail {detail:?}, card {card:?}"),
        );
        r.shot("draft-time", cx);
        r.click("top-back", cx).await;
        r.settle(3, cx).await;
        moved = Some((id, kcal));
    }
    r.shot("inbox-four", cx);
    let reminded = drafts_reminded(&fakes);
    r.check(
        "the reminders name the drafts that wait («Черновики ждут»)",
        reminded,
        format!("{} scheduled", fakes.notifier.snapshot().scheduled.len()),
    );

    // ---- «Записать все»: held 8 s with its toast; leaving the screen sends it now.
    if r.click("confirm-all", cx).await {
        let t = r.read(cx, toast);
        r.check(
            "toast «Записал 4 приёма · 1 800 ккал»",
            t.as_deref() == Some("Записал 4\u{00A0}приёма · 1\u{202F}800\u{00A0}ккал"),
            format!("{t:?}"),
        );
        r.shot("inbox-confirmed", cx);
    }
    r.click("tab-today", cx).await;
    let meals = r
        .wait(
            "the confirmed meals on «Сегодня»",
            20,
            cx,
            |env, cx| env.stores.today.read(cx).day.meals.len() >= 2,
        )
        .await;
    r.settle(6, cx).await;
    let (plate, formula) = r.read(cx, |env, cx| {
        let d = &env.stores.today.read(cx).day;
        (d.plate, d.formula.clone())
    });
    let server = server_day(cx).await;
    // The words moved to yesterday are yesterday's: today has the three photo meals.
    let moved_kcal = moved.map(|m| m.1).unwrap_or(0);
    let today_n = if moved.is_some() { 3 } else { 4 };
    r.check(
        "«Сегодня»: the meals and the plate as the server has them",
        meals
            && server.is_some_and(|(n, eaten, target, _)| {
                n == today_n
                    && eaten == plate.eaten
                    && eaten == 1800 - moved_kcal
                    && target == plate.effective
            })
            && plate.base == 2100,
        format!("plate {plate:?}, formula {formula:?}, server {server:?}, moved {moved:?}"),
    );
    if moved.is_some() {
        let before = server_day_of(Some(yesterday), cx).await;
        let times: Vec<Option<(Date, Clock)>> = before
            .as_ref()
            .map(|d| d.4.clone())
            .unwrap_or_default()
            .into_iter()
            .map(|ms| local_of(ms, cx))
            .collect();
        r.check(
            "«Записать все» saved the moved draft at its time: yesterday 19:00",
            before
                .as_ref()
                .is_some_and(|d| d.0 == 1 && d.1 == moved_kcal)
                && times == vec![Some((yesterday, Clock::hm(19, 0)))],
            format!("yesterday {before:?}, times {times:?}"),
        );
    }
    // Planned again from the inbox as it is now: no «Черновики ждут» for drafts that are meals already.
    let mut quiet = false;
    for _ in 0..40 {
        if !drafts_reminded(&fakes) {
            quiet = true;
            break;
        }
        r.pause(250, cx).await;
    }
    r.check(
        "the reminders re-planned without the confirmed drafts",
        quiet,
        format!(
            "{:?}",
            fakes
                .notifier
                .snapshot()
                .scheduled
                .iter()
                .map(|n| n.id.clone())
                .collect::<Vec<_>>()
        ),
    );
    r.shot("today", cx);

    // ---- «Графики»: the month's report.
    if r.click("tab-charts", cx).await {
        r.wait("the report of the month", 20, cx, |env, cx| {
            env.stores.charts.read(cx).report().is_some()
        })
        .await;
        r.settle(5, cx).await;
        let rep = r.read(cx, |env, cx| {
            env.stores
                .charts
                .read(cx)
                .report()
                .map(|r| (r.calories.days.len(), r.norm, r.maintenance))
        });
        r.check(
            "GetReport: bars, norm and maintenance",
            rep.is_some_and(|(n, norm, m)| n > 0 && norm == 2100 && m > 0),
            format!("{rep:?}"),
        );
        r.shot("charts", cx);
    }

    // ---- «Банк».
    if r.click("tab-bank", cx).await {
        r.wait("the bank", 20, cx, |env, cx| {
            env.stores.bank.read(cx).bank.is_some()
        })
        .await;
        r.settle(4, cx).await;
        let bank = r.read(cx, |env, cx| {
            let b = env.stores.bank.read(cx);
            b.bank
                .as_ref()
                .map(|x| (x.norm, x.days.len(), b.kinds.len(), b.weight_kg))
        });
        r.check(
            "GetBank: today's norm, the kinds, the profile's weight",
            bank.is_some_and(|(norm, days, kinds, kg)| {
                norm == 2100 && days >= 1 && kinds > 0 && kg > 80.
            }),
            format!("{bank:?}"),
        );
        r.shot("bank", cx);
    }

    // ---- No network for a while: reads that fail say why, with «Повторить».
    offline(&mut r, &fakes, cx).await;

    // ---- Water: S31 «+250 мл», then the server's list.
    r.click("tab-today", cx).await;
    r.settle(2, cx).await;
    if r.click("today-water", cx).await {
        r.wait("S31", 5, cx, |env, cx| route(env, cx) == Route::Water)
            .await;
        r.settle(3, cx).await;
        r.click("water-add-250", cx).await;
        let added = r
            .wait("AddWater answered", 15, cx, |env, cx| {
                let w = env.stores.water.read(cx);
                !w.is_loading() && w.entries().iter().any(|e| e.id > 0 && e.ml == 250)
            })
            .await;
        let server = server_day(cx).await;
        r.check(
            "water +250 on the server",
            added && server.is_some_and(|s| s.3 == 250),
            format!("{server:?}"),
        );
        r.settle(3, cx).await;
        r.shot("water", cx);
        r.click("top-back", cx).await;
    }

    // ---- Platform events: the bot's link (the key in the fragment) opens S04 with it filled in and its preview,
    // nothing linked; a notification tap opens «Нашлось»; the water action of a reminder adds 250 мл.
    fakes
        .events
        .publish(hz_core::platform::PlatformEvent::Deeplink {
            url: "https://hvatit.siriusfrk.me/link#code=HZ7K-3MQ9".into(),
        });
    let opened = r
        .wait("the link opens S04 with the key", 10, cx, |env, cx| {
            matches!(route(env, cx), Route::Telegram { code: Some(ref c) } if c == "HZ7K-3MQ9")
                && matches!(env.stores.account.read(cx).link.phase, LinkPhase::Ready(_))
        })
        .await;
    let linked = r.read(cx, |env, cx| {
        env.stores.account.read(cx).me.telegram.is_some()
    });
    r.check(
        "deep link …/link#code=: S04 filled in, the preview, no link",
        opened && !linked,
        format!("{:?}", r.read(cx, route)),
    );
    r.settle(2, cx).await;
    r.shot("deeplink-key", cx);
    r.click("top-back", cx).await;
    fakes
        .events
        .publish(hz_core::platform::PlatformEvent::Notification {
            id: "drafts-1200".into(),
            payload: "hvatit://inbox".into(),
            action: "open".into(),
        });
    let inbox = r
        .wait(
            "a notification tap opens «Нашлось»",
            10,
            cx,
            |env, cx| route(env, cx) == Route::Inbox,
        )
        .await;
    r.check("notification tap → «Нашлось»", inbox, String::new());
    fakes
        .events
        .publish(hz_core::platform::PlatformEvent::Notification {
            id: "water-1400".into(),
            payload: "hvatit://today".into(),
            action: "add_water_250".into(),
        });
    let mut water = None;
    for _ in 0..50 {
        r.pause(200, cx).await;
        water = server_day(cx).await.map(|d| d.3);
        if water == Some(500) {
            break;
        }
    }
    r.check(
        "the reminder's «+250 мл» action reaches the server",
        water == Some(500),
        format!("{water:?}"),
    );
    r.click("tab-today", cx).await;
    r.settle(2, cx).await;

    // ---- S21: a meal deleted from its screen; once its 8 s undo window ends the server has one meal less.
    let before = server_day(cx).await.map(|d| d.0);
    let first = r.read(cx, |env, cx| {
        env.stores.today.read(cx).day.meals.first().map(|m| m.id)
    });
    if let (Some(id), Some(n)) = (first, before) {
        let nav = r.env.nav.clone();
        cx.update(|cx| nav.update(cx, |n, cx| n.push(Route::Meal { id }, cx)));
        r.wait("S21 with its meal", 10, cx, |env, cx| {
            env.stores.meals.read(cx).meal(id).is_some()
        })
        .await;
        r.settle(3, cx).await;
        r.shot("meal", cx);
        r.click("S21-menu", cx).await;
        r.pause(100, cx).await;
        // The server splits drafts only: a saved meal's menu has no «Разбить на дни».
        let (time, split) = (
            marks::bounds("S21-menu-time").is_some(),
            marks::bounds("S21-menu-split").is_some(),
        );
        r.check(
            "S21 «…»: «Изменить время» and «Удалить», no «Разбить на дни»",
            time && !split,
            marks::names().join(","),
        );
        r.shot("meal-menu", cx);
        r.click("S21-menu-delete", cx).await;
        r.settle(1, cx).await;
        let t = r.read(cx, toast);
        let mut after = None;
        for _ in 0..60 {
            r.pause(250, cx).await;
            after = server_day(cx).await.map(|d| d.0);
            if after == Some(n - 1) {
                break;
            }
        }
        r.check(
            "S21 «Удалить приём»: the undo toast, then DeleteMeal once its window ended",
            t.as_deref().is_some_and(|t| t.starts_with("Удалил")) && after == Some(n - 1),
            format!("{t:?}, meals on the server {n} → {after:?}"),
        );
        r.shot("meal-deleted", cx);
    }

    // ---- Limited mode: the consent withdrawn in Settings, a new plate photo waits on the phone with
    // «Ждут согласия»; «Удалить черновик» drops it from the queue for good; with the consent back it never goes out.
    limited_mode(&mut r, &fakes, cx).await;

    // ---- Settings (the development user is an administrator: S35 lists the server's people), then the account
    // deleted with the hold.
    r.settle(2, cx).await;
    r.click("tab-today", cx).await;
    r.settle(2, cx).await;
    if r.click("today-avatar", cx).await {
        r.wait("S32", 5, cx, |env, cx| route(env, cx) == Route::Settings)
            .await;
        r.settle(4, cx).await;
        r.shot("settings", cx);
        if r.click("settings-admin", cx).await {
            let listed = r
                .wait("ListUsers", 15, cx, |env, cx| {
                    env.stores.account.read(cx).admin_view().is_some()
                })
                .await;
            r.settle(3, cx).await;
            let users = r.read(cx, |env, cx| {
                env.stores
                    .account
                    .read(cx)
                    .admin_view()
                    .map(|a| a.users.len())
            });
            r.check(
                "S35 «Админ»: the server's people (ListUsers)",
                listed && users.is_some_and(|n| n > 0),
                format!("{users:?} people"),
            );
            r.shot("admin-users", cx);
            r.click("top-back", cx).await;
            r.wait("back on S32", 5, cx, |env, cx| {
                route(env, cx) == Route::Settings
            })
            .await;
            r.settle(3, cx).await;
        }
        if r.click("settings-delete", cx).await {
            r.wait("S34", 5, cx, |env, cx| {
                route(env, cx) == Route::DeleteAccount
            })
            .await;
            // No number before the count is in (skeletons), then the server's.
            let counted = r
                .wait("S34's count", 20, cx, |env, cx| {
                    env.stores.account.read(cx).summary.is_some()
                })
                .await;
            r.settle(3, cx).await;
            let summary = r.read(cx, |env, cx| env.stores.account.read(cx).summary.clone());
            r.check(
                "S34 counts what will go",
                counted && summary.as_ref().is_some_and(|s| s.meals >= 3),
                format!("{summary:?}"),
            );
            r.shot("delete", cx);
            if crate::e2e_account::hold(&mut r, "delete-hold", 2300, cx).await {
                let out = r
                    .wait("signed out after the deletion", 20, cx, |env, cx| {
                        env.stores.session.read(cx).gate == Gate::SignedOut
                    })
                    .await;
                let t = r.read(cx, toast);
                r.check(
                    "DeleteAccount → S01 with «Аккаунт удалён»",
                    out && t.as_deref() == Some("Аккаунт удалён"),
                    format!("{t:?}"),
                );
                r.settle(3, cx).await;
                r.shot("deleted", cx);
            }
        }
    }

    // ---- Signed in again (a new account on the development server), S04 «Перенести данные»: the bot's diary
    // comes over.
    if r.click("login", cx).await {
        r.wait("signed in again", 20, cx, |env, cx| {
            matches!(route(env, cx), Route::Telegram { .. })
        })
        .await;
        r.settle(3, cx).await;
        r.click("telegram-field", cx).await;
        r.type_text("hz7k3mq9", cx).await;
        r.wait("the preview again", 10, cx, |env, cx| {
            matches!(env.stores.account.read(cx).link.phase, LinkPhase::Ready(_))
        })
        .await;
        if r.click("telegram-transfer", cx).await {
            // The toast «Готово: 3 приёма здесь» is made from this link (`AccountStore::linked`). A development
            // server without login cannot resolve its dev account once it was merged into the Telegram user
            // (`dev account: account not found` on the calls after it), so its error toast may follow at once.
            let linked = r
                .wait("LinkTelegram(confirm = true)", 20, cx, |env, cx| {
                    env.stores.account.read(cx).me.telegram.is_some()
                })
                .await;
            let (link, t) = r.read(cx, |env, cx| {
                (
                    env.stores.account.read(cx).me.telegram.clone(),
                    toast(env, cx),
                )
            });
            r.check(
                "the transfer: the bot's diary linked, its 3 meals moved",
                linked
                    && link
                        .as_ref()
                        .is_some_and(|l| l.username == "sasha_tg" && l.meals_moved == 3),
                format!("{link:?}, toast {t:?}"),
            );
            r.settle(3, cx).await;
            r.shot("telegram-linked", cx);
        }
    }
    cx.background_executor()
        .timer(Duration::from_millis(200))
        .await;
    r.report();
    println!("e2e live: {}", if r.failed { "FAILED" } else { "PASSED" });
    !r.failed
}

/// The network away and back: S23's month and S25's week fail with «Нет связи» and «Повторить» (no skeleton for
/// ever, no empty report made up), the inbox says it is offline; back online, «Повторить» (or the stream coming
/// back) reads them.
async fn offline(r: &mut Run, fakes: &Fakes, cx: &mut AsyncApp) {
    fakes.relay.cut();
    r.click("tab-today", cx).await;
    r.settle(1, cx).await;
    if r.click("today-history", cx).await {
        let failed = r
            .wait("S23 says why", 30, cx, |env, cx| {
                env.stores.history.read(cx).failure().is_some()
            })
            .await;
        r.settle(2, cx).await;
        let e = r.read(cx, |env, cx| env.stores.history.read(cx).failure().cloned());
        r.check(
            "offline: S23 says «Нет связи» with «Повторить», not skeletons for good",
            failed
                && e.as_ref().is_some_and(|e| e.offline)
                && marks::bounds("history-error-retry").is_some(),
            format!("{e:?}"),
        );
        r.shot("offline-history", cx);
        r.click("top-back", cx).await;
        r.settle(1, cx).await;
    }
    if r.click("tab-charts", cx).await {
        r.settle(1, cx).await;
        // «Неделя»: a period not read yet.
        r.click("charts-period-0", cx).await;
        let failed = r
            .wait("S25 says why", 30, cx, |env, cx| {
                env.stores.charts.read(cx).failure().is_some()
            })
            .await;
        r.settle(2, cx).await;
        let report = r.read(cx, |env, cx| env.stores.charts.read(cx).report().is_some());
        let banner = r.read(cx, |env, cx| {
            env.stores
                .inbox
                .read(cx)
                .banners
                .iter()
                .any(|b| matches!(b, InboxBanner::Offline(_)))
        });
        r.check(
            "offline: S25 says why, no empty report made up; the inbox knows it is offline",
            failed && !report && marks::bounds("charts-error-retry").is_some() && banner,
            format!("report {report}, inbox offline banner {banner}"),
        );
        r.shot("offline-charts", cx);
    }
    // S21 of a meal not read yet (the last of today's): its GetMeal fails, the screen says why.
    r.click("tab-today", cx).await;
    r.settle(1, cx).await;
    let last = r.read(cx, |env, cx| {
        let meals = env.stores.meals.read(cx);
        env.stores
            .today
            .read(cx)
            .day
            .meals
            .iter()
            .rev()
            .map(|m| m.id)
            .find(|id| meals.meal(*id).is_none())
    });
    if let Some(id) = last {
        let nav = r.env.nav.clone();
        cx.update(|cx| nav.update(cx, |n, cx| n.push(Route::Meal { id }, cx)));
        let failed = r
            .wait("S21 says why", 30, cx, |env, cx| {
                env.stores.meals.read(cx).failure(id).is_some()
            })
            .await;
        r.settle(2, cx).await;
        r.check(
            "offline: S21 says why with «Повторить», not a skeleton for good",
            failed && marks::bounds("S21-error-retry").is_some(),
            marks::names().join(","),
        );
        r.shot("offline-meal", cx);
        // Back online: its «Повторить» reads it.
        fakes.relay.restore();
        r.pause(300, cx).await;
        r.click("S21-error-retry", cx).await;
        let read = r
            .wait("the meal read again", 30, cx, |env, cx| {
                env.stores.meals.read(cx).meal(id).is_some()
            })
            .await;
        r.settle(2, cx).await;
        r.check(
            "back online: S21 «Повторить» reads the meal",
            read,
            String::new(),
        );
        r.shot("online-meal", cx);
        r.click("S21-back", cx).await;
        r.settle(1, cx).await;
        r.click("tab-charts", cx).await;
        r.settle(1, cx).await;
    }
    // Back online: «Повторить» reads the week (unless the stream, back first, has had it read already).
    fakes.relay.restore();
    r.pause(300, cx).await;
    if r.read(cx, |env, cx| env.stores.charts.read(cx).failure().is_some()) {
        r.click("charts-error-retry", cx).await;
    }
    let week = r
        .wait("the week's report", 30, cx, |env, cx| {
            env.stores
                .charts
                .read(cx)
                .report()
                .is_some_and(|r| r.period == Period::Week)
        })
        .await;
    r.settle(3, cx).await;
    r.check(
        "back online: S25's week is read («Повторить», or the stream coming back)",
        week,
        String::new(),
    );
    r.shot("online-charts", cx);
    r.click("charts-period-1", cx).await;
    r.settle(1, cx).await;
    // S23 again: read by its «Повторить», or already by itself when the stream came back.
    r.click("tab-today", cx).await;
    r.settle(1, cx).await;
    if r.click("today-history", cx).await {
        r.settle(1, cx).await;
        if r.read(cx, |env, cx| {
            env.stores.history.read(cx).failure().is_some()
        }) {
            r.click("history-error-retry", cx).await;
        }
        let known = r
            .wait("S23's days", 30, cx, |env, cx| {
                let h = env.stores.history.read(cx);
                h.failure().is_none() && h.range_known(h.week_start(), h.week_end)
            })
            .await;
        r.settle(2, cx).await;
        r.check("back online: S23 reads its days", known, String::new());
        r.shot("online-history", cx);
        r.click("top-back", cx).await;
        r.settle(1, cx).await;
    }
}

/// The consent withdrawn, a photo that cannot go, its card removed: the photo stays on the phone for good.
async fn limited_mode(r: &mut Run, fakes: &Fakes, cx: &mut AsyncApp) {
    let Some(library) = fakes.library.clone() else {
        r.check("limited mode needs a photo folder", false, String::new());
        return;
    };
    r.click("tab-today", cx).await;
    r.settle(2, cx).await;
    if !r.click("today-avatar", cx).await {
        return;
    }
    r.wait("S32", 5, cx, |env, cx| route(env, cx) == Route::Settings)
        .await;
    r.settle(2, cx).await;
    r.click("settings-consent", cx).await;
    r.settle(2, cx).await;
    r.click("consent-revoke", cx).await;
    let off = r
        .wait("SetConsent(false)", 15, cx, |env, cx| {
            !env.stores.account.read(cx).me.ai_consent
        })
        .await;
    r.check("the consent withdrawn", off, String::new());
    back_to_tabs(r, cx).await;
    // A plate photographed half an hour ago arrives in the library: the loop finds it, keeps it on the phone.
    let name = "food_d1";
    let src = library.join("food_b1.jpg");
    let now = hz_core::time::now_ms();
    let taken = now - 30 * 60_000;
    // It arrives now (a copy keeps its source's mtime, which the library would take for its arrival).
    let copied = std::fs::copy(&src, library.join(format!("{name}.jpg"))).is_ok()
        && std::fs::write(
            library.join(format!("{name}.json")),
            format!(r#"{{"kind":"food","taken_ms":{taken},"added_ms":{now}}}"#),
        )
        .is_ok();
    r.check(
        "a new photo in the library",
        copied,
        src.display().to_string(),
    );
    fakes
        .events
        .publish(hz_core::platform::PlatformEvent::PhotosChanged);
    r.click("tab-inbox", cx).await;
    let waits = |env: &Env, cx: &App| {
        env.stores
            .inbox
            .read(cx)
            .visible()
            .iter()
            .find(|d| {
                d.id < 0
                    && d.status == Status::Queued
                    && d.headline
                        .as_deref()
                        .is_some_and(|h| h.starts_with("Ждут согласия"))
            })
            .map(|d| d.id)
    };
    let shown = r
        .wait(
            "the photo's card «Ждут согласия»",
            30,
            cx,
            |env, cx| waits(env, cx).is_some(),
        )
        .await;
    let (queued, _) = queue(fakes);
    let file = format!("{name}.jpg");
    r.check(
        "limited mode: the photo waits on the phone, its card says why",
        shown && queued.contains(&file),
        format!("queue {queued:?}"),
    );
    r.settle(2, cx).await;
    r.shot("limited-waiting", cx);
    let Some(id) = r.read(cx, waits) else { return };
    // Long press → «Удалить черновик»; its undo window (6 s) ends, then the photo leaves the queue.
    // A queued card has no swipe: its long-press area is the card itself.
    crate::e2e_food::on_top(r, id, cx).await;
    crate::e2e_food::long_press(r, &format!("S13-card-{id}"), 50, cx).await;
    r.pause(150, cx).await;
    r.shot("limited-menu", cx);
    r.click("S13-menu-delete", cx).await;
    let t = r.read(cx, toast);
    let mut gone = false;
    for _ in 0..60 {
        r.pause(250, cx).await;
        let (queued, done) = queue(fakes);
        if !queued.contains(&file) && done.contains(&file) {
            gone = true;
            break;
        }
    }
    r.settle(2, cx).await;
    let card = r.read(cx, |env, cx| {
        env.stores.inbox.read(cx).drafts.iter().any(|d| d.id == id)
    });
    r.check(
        "«Удалить черновик» of a local card: the photo leaves the queue for good, the card is gone",
        t.as_deref() == Some("Убрал черновик") && gone && !card,
        format!("toast {t:?}, queue {:?}", queue(fakes)),
    );
    r.shot("limited-removed", cx);
    // The consent back (Settings → «Согласие на ИИ» → «Согласен»): the next pass sends nothing of it.
    let before = r.read(cx, |env, cx| env.stores.inbox.read(cx).open_count);
    r.click("tab-today", cx).await;
    r.settle(2, cx).await;
    if r.click("today-avatar", cx).await {
        r.wait("S32", 5, cx, |env, cx| route(env, cx) == Route::Settings)
            .await;
        r.settle(2, cx).await;
        r.click("settings-consent", cx).await;
        r.settle(2, cx).await;
        r.click("consent-agree", cx).await;
        r.wait("SetConsent(true)", 15, cx, |env, cx| {
            env.stores.account.read(cx).me.ai_consent
        })
        .await;
        back_to_tabs(r, cx).await;
    }
    fakes
        .events
        .publish(hz_core::platform::PlatformEvent::PhotosChanged);
    r.settle(8, cx).await;
    let (queued, done) = queue(fakes);
    let after = r.read(cx, |env, cx| {
        let s = env.stores.inbox.read(cx);
        (s.open_count, s.drafts.iter().filter(|d| d.id < 0).count())
    });
    let consent = r.read(cx, |env, cx| env.stores.account.read(cx).me.ai_consent);
    r.check(
        "with the consent back, the removed photo never goes out",
        consent && !queued.contains(&file) && done.contains(&file) && after == (before, 0),
        format!("consent {consent}, open {before} → {after:?}, queue {queued:?}"),
    );
    r.click("tab-inbox", cx).await;
    r.settle(2, cx).await;
    r.shot("limited-consent-back", cx);
}

/// Back from pushed screens to the tabs («‹» until there is none).
pub(crate) async fn back_to_tabs(r: &mut Run, cx: &mut AsyncApp) {
    for _ in 0..5 {
        if !route_is_pushed(r, cx) {
            return;
        }
        r.click("top-back", cx).await;
        r.settle(1, cx).await;
    }
}

/// A screen is pushed over the tabs (its «‹» goes back).
pub(crate) fn route_is_pushed(r: &Run, cx: &mut AsyncApp) -> bool {
    r.read(cx, |env, cx| {
        let gate = env.stores.session.read(cx).gate;
        !matches!(
            env.nav.read(cx).current(gate),
            Route::Today | Route::Inbox | Route::History | Route::Charts | Route::Bank
        )
    }) && marks::bounds("top-back").is_some()
}
