//! The app for real: the stores of [`crate::stores`] filled from `hz_core` and every [`Intent`] answered by the
//! server, the phone's photo library, Health, notifications and the system.
//!
//! [`build_root`] (behind `hz_ui::build_root`) makes the stores around a [`LiveBackend`], the navigation, and a
//! [`LiveApp`] entity that owns everything of the wiring:
//!
//! - the core: `hz_core::Core::new(platform)` on the core runtime while S40 is on screen, then a gpui global
//!   ([`CoreGlobal`]) and the device zone for the screens' «now»;
//! - the session: `core.session.restore()` and every `SessionView` after it move the route guard (S01, S02/S02b,
//!   S03, the onboarding steps, the tabs; [`session`]);
//! - the inbox: `WatchDrafts` into the inbox store, the photo loop's own groups as local cards, the badge
//!   ([`inbox`]);
//! - the automatic loop: `core.sync(AppOpen)` on foreground, after library changes and every few minutes while the
//!   app is open; a pass asked for while one runs follows it;
//! - platform events (deep links, notification taps and actions, lifecycle, shared photos);
//! - the answers to the intents of every screen ([`day`], [`capture`], [`session`], [`recipe`]);
//! - the reminders, re-planned from what the app holds whenever the drafts or the day change.
//!
//! The undo windows stay where they are (the stores hold confirms, rejects and deletions for 6 s / 8 s and only
//! then send the intent); a call that fails puts the card back with the server's Russian message, and its error
//! goes through `Session::handle_error`, so a lost login or a closed account moves the gate. A read that fails
//! leaves its screen with the reason and «Повторить», never with a skeleton for good or made-up zeros. No file is
//! written on the UI thread ([`persist`]); logs name intents and reasons, never keys or the person's words.

mod capture;
mod containers;
mod day;
#[cfg(test)]
pub(crate) use day::empty_report;
mod edits;
mod feedback;
mod inbox;
pub mod map;
mod persist;
pub mod photos;
mod recipe;
mod server;
mod session;
pub mod state;

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    future::Future,
    rc::Rc,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use futures::StreamExt as _;
use gpui::{App, AppContext as _, Context, Entity, Global, SharedString, Task, WeakEntity, Window};
use hz_core::{
    Core,
    api::ApiError,
    pb,
    platform::Platform,
    storage::{HealthSyncState, Store},
    time::now_ms,
};
use jiff::{civil::Date, tz::TimeZone};

use crate::{
    design::TOAST_INFO,
    fmt::Clock,
    icons::Ic,
    photo::Photos,
    shell::{Env, nav::Nav},
    stores::{self, Backend, Gate, Intent, Stores, ToastAction},
};

use persist::{Disk, Snapshot};
pub use photos::LivePhotos;
use state::UiState;

/// How often the automatic loop runs while the app is open (DESIGN.md: «every few minutes»).
const SYNC_EVERY: Duration = Duration::from_secs(5 * 60);
/// A window activation more often than this does not start a new pass (desktop windows activate a lot).
const FOREGROUND_DEBOUNCE: Duration = Duration::from_secs(90);
/// Library changes closer together than this make one pass.
const PHOTOS_CHANGED_DEBOUNCE: Duration = Duration::from_secs(3);

/// The core of this process, once it is built.
pub struct CoreGlobal(pub Core);
impl Global for CoreGlobal {}

/// The core, when the live app runs and it is ready.
pub fn core(cx: &App) -> Option<&Core> {
    cx.try_global::<CoreGlobal>().map(|g| &g.0)
}

/// The live app of this process: one per process; a second window shares its stores.
struct LiveGlobal {
    stores: Stores,
    nav: Entity<Nav>,
    _app: Entity<LiveApp>,
}
impl Global for LiveGlobal {}

/// The stores' [`Backend`]: every intent goes to the [`LiveApp`] after the update that sent it (a store sends
/// from inside its own update, and the answer may read or change that store).
#[derive(Default)]
pub struct LiveBackend {
    app: RefCell<Option<WeakEntity<LiveApp>>>,
}

impl Backend for LiveBackend {
    fn send(&self, intent: Intent, cx: &mut App) {
        let Some(app) = self.app.borrow().clone() else {
            log::warn!("live: {} before the app exists", intent.name());
            return;
        };
        cx.defer(move |cx| {
            let _ = app.update(cx, |a, cx| a.handle(intent, cx));
        });
    }
}

/// The window root of the live app, and its environment (the e2e driver reads the stores and the navigation).
pub fn build_root(window: &mut Window, cx: &mut App) -> (Entity<gpui_component::Root>, Env) {
    let (stores, nav) = match cx.try_global::<LiveGlobal>() {
        Some(g) => (g.stores.clone(), g.nav.clone()),
        None => start(window, cx),
    };
    let (view, env) = crate::shell::root(stores, nav, window, cx);
    (
        cx.new(|cx| gpui_component::Root::new(view, window, cx)),
        env,
    )
}

fn start(window: &mut Window, cx: &mut App) -> (Stores, Entity<Nav>) {
    let platform = crate::platform::platform(cx).cloned();
    let today = crate::platform::now(cx).date();
    let backend = Rc::new(LiveBackend::default());
    let stores = stores::build(
        backend.clone(),
        Gate::Restoring,
        today,
        map::empty_today(today, ""),
        cx,
    );
    // Nothing is known yet: S13 shows its skeleton until the first list arrives.
    stores.inbox.update(cx, |s, _| s.loading = true);
    // The server splits drafts, not saved meals: S21 does not offer «Разбить на дни».
    stores.meals.update(cx, |m, _| m.can_split = false);
    let nav = cx.new(|_| Nav::default());
    let cell = Arc::new(OnceLock::new());
    Photos::install(Arc::new(LivePhotos::new(cell.clone())), cx);
    let app = cx.new(|cx| LiveApp::new(stores.clone(), nav.clone(), cell, today, window, cx));
    *backend.app.borrow_mut() = Some(app.downgrade());
    cx.set_global(LiveGlobal {
        stores: stores.clone(),
        nav: nav.clone(),
        _app: app.clone(),
    });
    app.update(cx, |a, cx| a.boot(platform, cx));
    (stores, nav)
}

/// The drafts as the server last told them (`WatchDrafts`, answers of calls), and what of them is on its way.
#[derive(Default)]
pub(crate) struct DraftCache {
    pub drafts: std::collections::BTreeMap<i64, pb::Draft>,
    /// `open_count` as the server last said it.
    pub open_count: i32,
    /// Confirmed or rejected on this device, the server has not closed them yet: not shown again.
    pub sent: HashSet<i64>,
    /// The ids of the snapshot that is coming in (between `Connected` and `Synced`).
    pub snapshot: Option<HashSet<i64>>,
    /// The first snapshot arrived.
    pub synced: bool,
    /// A whole list arrived some other way (`ListDrafts`, the cache of the last pass).
    pub listed: bool,
    /// The stream is down since then (the inbox's offline banner).
    pub offline_since: Option<Clock>,
    /// When a draft started its AI run on this device's watch (for the median «≈ 40 с»).
    pub processing_since: HashMap<i64, Instant>,
    /// When each draft was last told about: a whole list asked for before that does not drop it.
    pub touched: HashMap<i64, Instant>,
}

/// What a local card of the inbox stands for («Удалить черновик», «Отправить»).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LocalRef {
    /// A group of the automatic loop: its client_group_id ("" until a pass grouped it) and its photos.
    Group { id: String, assets: Vec<String> },
    /// Photos picked, captured or shared by hand (a manual job, by its client_group_id).
    Manual(String),
}

/// The photo loop's queue as last read (off the UI thread): the inbox's local cards come from it.
#[derive(Clone, Debug, Default)]
pub(crate) struct LocalQueue {
    pub groups: Vec<hz_core::photos::LocalGroup>,
    pub manual: Vec<hz_core::storage::ManualJob>,
}

/// The wiring of one window's stores to the core.
pub struct LiveApp {
    stores: Stores,
    nav: Entity<Nav>,
    core: Option<Core>,
    cell: Arc<OnceLock<Core>>,
    /// Every file write of the app, off the UI thread and in order.
    disk: Disk,
    /// Intents sent before the core was ready.
    pending: Vec<Intent>,
    /// The route guard as last set.
    gate: Gate,
    /// The account as last seen (`Me`).
    me: Option<pb::Me>,
    /// The account's data was loaded into the account store for this owner.
    loaded_owner: Option<String>,
    ui: UiState,
    today: Date,
    pub(crate) inbox: DraftCache,
    /// `ConfirmDraft.eaten_at` of drafts whose time the person changed («Изменить время»), ms.
    eaten_at: HashMap<i64, i64>,
    /// Drafts whose correction is with the AI (S16's «Пересчитываю…»).
    amending: HashSet<i64>,
    /// Instant edits on their way, one draft's after another (ADR-0004).
    edits: edits::EditQueues,
    /// The server answered UNIMPLEMENTED to an instant edit / to `SearchFoods` (older than ADR-0004).
    no_instant: bool,
    no_search: bool,
    /// Texts the person said aloud (the bubble's «голосом · 0:03»).
    voice_texts: HashMap<String, u32>,
    /// The recording kept after `PauseVoice` or a failed upload, and the client_group_id its draft goes with.
    recording: Option<(hz_core::platform::Recording, String)>,
    voice_started: Option<Instant>,
    /// Texts that did not go out → their client_group_id: sent again, they make no second draft.
    text_ids: HashMap<String, String>,
    /// «Повторить» of a meal that did not go out → its client_group_id.
    repeat_ids: HashMap<i64, String>,
    /// The photo loop's queue as last read, and the reads asked for / landed (see [`LiveApp::refresh_local`]).
    local: LocalQueue,
    local_busy: bool,
    local_want: u64,
    local_read: u64,
    /// Local card id → what it stands for.
    local_refs: HashMap<i64, LocalRef>,
    /// Local cards being removed: hidden until a read of the queue after their removal (Some = the read
    /// generation that follows it).
    dropping: HashMap<i64, Option<u64>>,
    /// The meals of today by id: the water list names the meal its water came with.
    meal_names: HashMap<i64, (String, crate::model::MealType)>,
    /// The bank as last read (the formula line splits today's correction with it; S24's carry note).
    bank_raw: Option<pb::Bank>,
    bank_view: Option<crate::screens::bank::model::Bank>,
    /// Today's `GetDay` as on screen (the reminders plan from it; water answers move its water).
    day_raw: Option<pb::GetDayResponse>,
    /// The reports of «Графики» as the server sent them, per period (today's bar is drawn again from them).
    reports_raw: HashMap<crate::screens::charts::model::Period, day::RawReport>,
    /// Reads of today asked (`load_today`, a pass) and the newest one shown: an older answer never replaces a
    /// newer one.
    day_gen: u64,
    day_shown: u64,
    /// Meals this device wrote into Health (S21's «Записано в Здоровье»), read after each Health sync.
    health_written: HashSet<i64>,
    window_active: bool,
    syncing: bool,
    /// A pass was asked for while one ran: it runs once that one ends.
    sync_again: bool,
    last_sync: Option<Instant>,
    /// When the running pass started (its list of drafts does not drop drafts told about after that).
    sync_started: Option<Instant>,
    /// Library changes wait a moment, so a burst makes one pass.
    photos_changed: Option<Task<()>>,
    /// A deep link that came before the person could see it (signed out): opened after the sign-in.
    pending_link: Option<hz_core::Link>,
    /// The last error banner of the inbox (a failed list).
    list_failed: bool,
    /// Drafts that changed under the person's eyes (STALE_VERSION): the total they confirmed.
    stale: HashMap<i64, i64>,
    /// Drafts a confirm failed for: the server's words under the card.
    confirm_errors: HashMap<i64, String>,
    /// Meals confirmed elsewhere arrived: «Сегодня» is read again.
    day_dirty: bool,
    /// What the photo loop is doing.
    progress: hz_core::photos::PhotoProgress,
    /// The app icon's badge as last set.
    badge: Option<u32>,
    /// The open count and the confirmable drafts the reminders were last planned for.
    planned_for: Option<(u32, Vec<(i64, i32)>)>,
    /// The newest announcement not read yet (the news banner of «Сегодня»).
    announcement: Option<crate::model::day::Announcement>,
    /// Workouts known to have repaid debt (a new one from Health gets its toast), once they were read.
    known_credits: Option<HashSet<i64>>,
    /// Why the last photo pass stopped (its toast is shown once).
    last_stop: Option<hz_core::photos::StopReason>,
    /// The screen and the sheet the data of [`Self::route_changed`] was last read for.
    last_route: Option<(
        crate::shell::routes::Route,
        Option<crate::shell::routes::Sheet>,
    )>,
    watch: Option<Task<()>>,
    /// The worker of the water containers (ADR-0005), once started.
    container_jobs: Option<containers::Jobs>,
    /// The server's support contact as a link (`mailto:` or its page; "" = none): «Сообщить о проблеме» on a
    /// server without reports.
    contact: String,
    /// `app.shake` was told the state once.
    shake_asked: bool,
    _tasks: Vec<Task<()>>,
    _subs: Vec<gpui::Subscription>,
}

/// One unary RPC of the core's API: `rpc!(core, diary.get_day(req))`.
macro_rules! rpc {
    ($core:expr, $svc:ident . $method:ident ( $req:expr )) => {{
        let api = $core.api.clone();
        let req = $req;
        async move {
            api.unary(req, |c, r| async move { c.$svc().$method(r).await })
                .await
        }
    }};
}
pub(crate) use rpc;

impl LiveApp {
    fn new(
        stores: Stores,
        nav: Entity<Nav>,
        cell: Arc<OnceLock<Core>>,
        today: Date,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subs = vec![
            // Back in the foreground (the phones report it as the window's activation too).
            cx.observe_window_activation(window, |this: &mut Self, window, cx| {
                let active = window.is_window_active();
                let was = this.window_active;
                this.window_active = active;
                if active && !was {
                    this.foreground(false, cx);
                } else if !active && was {
                    this.background(cx);
                }
            }),
            // Screens that need something the stores do not ask for themselves.
            cx.observe(&nav, |this: &mut Self, _, cx| this.route_changed(cx)),
        ];
        Self {
            stores,
            nav,
            core: None,
            cell,
            disk: Disk::default(),
            pending: vec![],
            gate: Gate::Restoring,
            me: None,
            loaded_owner: None,
            ui: UiState::default(),
            today,
            inbox: DraftCache::default(),
            eaten_at: HashMap::new(),
            amending: HashSet::new(),
            edits: Default::default(),
            no_instant: false,
            no_search: false,
            voice_texts: HashMap::new(),
            recording: None,
            voice_started: None,
            text_ids: HashMap::new(),
            repeat_ids: HashMap::new(),
            local: LocalQueue::default(),
            local_busy: false,
            local_want: 0,
            local_read: 0,
            local_refs: HashMap::new(),
            dropping: HashMap::new(),
            meal_names: HashMap::new(),
            bank_raw: None,
            bank_view: None,
            day_raw: None,
            reports_raw: HashMap::new(),
            day_gen: 0,
            day_shown: 0,
            health_written: HashSet::new(),
            window_active: window.is_window_active(),
            syncing: false,
            sync_again: false,
            last_sync: None,
            sync_started: None,
            photos_changed: None,
            pending_link: None,
            list_failed: false,
            stale: HashMap::new(),
            confirm_errors: HashMap::new(),
            day_dirty: false,
            progress: Default::default(),
            badge: None,
            planned_for: None,
            announcement: None,
            known_credits: None,
            last_stop: None,
            last_route: None,
            watch: None,
            container_jobs: None,
            contact: String::new(),
            shake_asked: false,
            _tasks: vec![],
            _subs: subs,
        }
    }

    /// Builds the core on its runtime (S40 meanwhile).
    fn boot(&mut self, platform: Option<Platform>, cx: &mut Context<Self>) {
        let Some(platform) = platform else {
            log::error!("live: hz_ui::init was not called: no platform");
            self.fail(
                t!(
                    "Приложение не запустилось: нет доступа к системе телефона.",
                    "The app didn't start: no access to the phone's system."
                ),
                cx,
            );
            return;
        };
        cx.spawn(async move |this, cx| {
            let res = hz_core::rt::on_rt(async move { Core::new(platform).await }).await;
            let _ = this.update(cx, |a, cx| match res {
                Ok(core) => a.ready(core, cx),
                Err(e) => {
                    log::error!("live: the core did not start: {e}");
                    a.fail(
                        &tf!(
                            "Приложение не запустилось: {e}",
                            "The app didn't start: {e}"
                        ),
                        cx,
                    )
                }
            });
        })
        .detach();
    }

    /// The device's languages again (start, foreground): «Как в системе» follows a change made in the phone's
    /// settings while the app was away.
    pub(crate) fn follow_system_language(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let platform = core.platform.clone();
        cx.spawn(async move |this, cx| {
            let system =
                hz_core::rt::on_rt(async move { Core::system_locale(&platform).await }).await;
            let _ = this.update(cx, |a, cx| {
                let before = crate::i18n::locale(cx);
                crate::i18n::follow_system(system, cx);
                let now = crate::i18n::locale(cx);
                if now != before {
                    if let Some(core) = a.core() {
                        let session = core.session.clone();
                        cx.spawn(async move |_, _| {
                            hz_core::rt::on_rt(async move { session.sync_locale().await }).await;
                        })
                        .detach();
                    }
                    a.relocalize(now, cx);
                }
            });
        })
        .detach();
    }

    /// The language changed: the view-models are built again from what the app holds, and today, the inbox and
    /// the bank are asked for again (the server's status lines and messages come in the new language), as is
    /// every read that failed (its error is the server's text in the old language).
    pub(crate) fn relocalize(&mut self, locale: hz_core::i18n::Locale, cx: &mut Context<Self>) {
        log::info!("live: language {}", locale.code());
        self.publish(cx);
        let today = self.today;
        self.load_day(today, cx);
        self.refresh_inbox(cx);
        if self.bank_raw.is_some() {
            self.load_bank(cx);
        }
        self.retry_loads(cx);
        cx.refresh_windows();
    }

    fn fail(&mut self, message: &str, cx: &mut Context<Self>) {
        let message = message.to_string();
        self.stores.session.update(cx, |s, cx| {
            s.error = Some(message);
            s.busy = false;
            s.set_gate(Gate::SignedOut, cx);
            cx.notify();
        });
        self.gate = Gate::SignedOut;
    }

    /// The core is there: the zone, the theme, what the device remembers, then the session.
    fn ready(&mut self, core: Core, cx: &mut Context<Self>) {
        log::info!(
            "live: core ready (server {}, zone {})",
            core.api.server(),
            core.zone().name()
        );
        let _ = self.cell.set(core.clone());
        cx.set_global(CoreGlobal(core.clone()));
        crate::platform::set_zone(core.zone().clone(), cx);
        let default = core.default_server().trim().to_string();
        self.stores.server.update(cx, |s, cx| {
            s.default_url = default;
            cx.notify();
        });
        self.core = Some(core.clone());
        self.disk.set_core(core.clone());
        let theme = match core.settings().theme {
            hz_core::storage::Theme::System => crate::design::ThemeChoice::System,
            hz_core::storage::Theme::Light => crate::design::ThemeChoice::Light,
            hz_core::storage::Theme::Dark => crate::design::ThemeChoice::Dark,
        };
        crate::design::set_theme(theme, cx);
        // The language: the core resolved it already (Core::new); the UI's global learns the choice and the
        // device's languages, and follows the device when it comes back to the foreground.
        let choice = core.settings().language;
        crate::i18n::init_language(choice, hz_core::i18n::current(), cx);
        // The shake setting and the tour this device has seen (ADR-0006).
        self.feedback_ready(cx);
        self.follow_system_language(cx);
        self.new_day_if_needed(cx);
        // What the last session left: the person and their day, shown at once while the server is asked.
        self.optimistic_start(&core, cx);
        self.subscribe_core(&core, cx);
        let session = core.session.clone();
        cx.spawn(async move |_, _| {
            session.restore().await;
        })
        .detach();
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
                if this.update(cx, |a, cx| a.tick(cx)).is_err() {
                    break;
                }
            }
        });
        self._tasks.push(ticker);
        for intent in std::mem::take(&mut self.pending) {
            self.handle(intent, cx);
        }
    }

    /// The session, the platform's events and the photo loop's progress, for the life of the app.
    fn subscribe_core(&mut self, core: &Core, cx: &mut Context<Self>) {
        let mut views = core.session.subscribe();
        self._tasks.push(cx.spawn(async move |this, cx| {
            while let Some(v) = views.next().await {
                if this.update(cx, |a, cx| a.on_session(v, cx)).is_err() {
                    break;
                }
            }
        }));
        let mut events = core.platform.events.subscribe();
        self._tasks.push(cx.spawn(async move |this, cx| {
            while let Some(ev) = events.next().await {
                if this.update(cx, |a, cx| a.on_event(ev, cx)).is_err() {
                    break;
                }
            }
        }));
        let mut progress = core.photos.subscribe();
        self._tasks.push(cx.spawn(async move |this, cx| {
            while let Some(p) = progress.next().await {
                if this.update(cx, |a, cx| a.on_progress(p, cx)).is_err() {
                    break;
                }
            }
        }));
        // Settings «Удалено N фото»: the gallery cleanup's counter after every batch.
        let mut cleanup = core.photos.subscribe_cleanup();
        self._tasks.push(cx.spawn(async move |this, cx| {
            while let Some(v) = cleanup.next().await {
                let done = this.update(cx, |a, cx| {
                    a.stores.account.update(cx, |s, cx| {
                        s.gallery_cleanup_changed(v.enabled, v.deleted_total, cx)
                    })
                });
                if done.is_err() {
                    break;
                }
            }
        }));
    }

    pub(crate) fn core(&self) -> Option<Core> {
        self.core.clone()
    }

    pub(crate) fn tz(&self) -> TimeZone {
        self.core
            .as_ref()
            .map(|c| c.tz())
            .unwrap_or_else(|| hz_core::time::zone(""))
    }

    pub(crate) fn store(&self) -> Option<Store> {
        self.core.as_ref().map(|c| c.store.clone())
    }

    /// The local date now in the device zone.
    pub(crate) fn date_now(&self) -> Date {
        map::local(now_ms(), &self.tz()).0
    }

    pub(crate) fn clock_now(&self) -> Clock {
        map::local(now_ms(), &self.tz()).1
    }

    /// The person is in the app (approved), so their data can be read.
    pub(crate) fn signed_in(&self) -> bool {
        matches!(self.gate, Gate::Ready | Gate::Consent)
    }

    /// The day moved (midnight, a new zone): every screen's «today» follows, the day's data is read again.
    fn new_day_if_needed(&mut self, cx: &mut Context<Self>) -> bool {
        let today = self.date_now();
        if today == self.today && self.stores.history.read(cx).today == today {
            return false;
        }
        self.today = today;
        self.day_raw = None;
        self.stores.inbox.update(cx, |s, cx| {
            s.today = today;
            cx.notify();
        });
        self.stores.history.update(cx, |h, cx| h.reset(today, cx));
        self.stores.bank.update(cx, |b, cx| b.reset(today, cx));
        self.stores.account.update(cx, |a, cx| {
            a.today = today;
            cx.notify();
        });
        self.stores.charts.update(cx, |c, cx| c.clear(cx));
        true
    }

    /// Once a minute: the countdowns of collecting groups, a new day, the loop every few minutes.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.new_day_if_needed(cx) && self.signed_in() {
            self.load_today(cx);
        }
        if self.signed_in() {
            // Groups settle by the clock: the queue is read again for the cards.
            self.refresh_local(cx);
            self.publish(cx);
            let due = self.last_sync.is_none_or(|t| t.elapsed() >= SYNC_EVERY);
            if due && self.window_active {
                self.sync_now(cx);
            }
        }
    }

    /// One pass of the automatic loop (photos → uploads → drafts, Health, reminders, the next background run).
    /// Asked for while one runs, it runs once that one ends.
    pub(crate) fn sync_now(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        if !self.signed_in() {
            return;
        }
        if self.syncing {
            self.sync_again = true;
            return;
        }
        self.syncing = true;
        self.sync_again = false;
        let now = Instant::now();
        self.last_sync = Some(now);
        self.sync_started = Some(now);
        // The pass reads today's day too: it counts as a read of «Сегодня» asked now.
        self.day_gen += 1;
        let seq = self.day_gen;
        cx.spawn(async move |this, cx| {
            let rep = core.sync(hz_core::SyncReason::AppOpen).await;
            let _ = this.update(cx, |a, cx| a.synced(rep, Some(seq), cx));
        })
        .detach();
    }

    /// A pass ended: its toasts, its drafts, the cards of what is still on the phone, today's day. `day_gen`: the
    /// read generation of a pass this app started (None: a pass of a platform event).
    fn synced(
        &mut self,
        rep: hz_core::background::Report,
        day_gen: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let started = if day_gen.is_some() {
            self.syncing = false;
            self.sync_started.take()
        } else {
            None
        };
        if self.signed_in() {
            self.pass_reported(rep, started, day_gen, cx);
        }
        if std::mem::take(&mut self.sync_again) {
            self.sync_now(cx);
        }
    }

    fn pass_reported(
        &mut self,
        rep: hz_core::background::Report,
        started: Option<Instant>,
        day_gen: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        log::info!(
            "live: sync: photos {:?}, open {}, errors {}",
            rep.photos
                .as_ref()
                .map(|p| (p.scanned, p.kept, p.uploaded, p.submitted, p.stop)),
            rep.open_drafts,
            rep.errors.len()
        );
        let at = self.clock_now();
        if let Some(p) = &rep.photos {
            // A limit or the storage: said once (consent and access have their banners).
            use hz_core::photos::StopReason as Stop;
            if let Some(stop @ (Stop::Limit | Stop::StorageDown)) = p.stop
                && self.last_stop != Some(stop)
            {
                self.info(Ic::Hourglass, stop.message(), cx);
            }
            if p.stop == Some(Stop::AccountClosed) {
                self.check_account(cx);
            }
            self.last_stop = p.stop;
        }
        if rep.health.as_ref().is_some_and(|h| h.workouts_sent > 0) {
            self.check_credits(cx);
        }
        if rep.health.is_some() {
            self.read_health_written(cx);
        }
        if let Some(p) = &rep.photos {
            let scan = (p.scanned > 0).then_some((p.scanned as u32, p.kept as u32));
            self.stores.inbox.update(cx, |s, cx| {
                if scan.is_some() {
                    s.scan = scan;
                }
                s.checked_at = Some(at);
                cx.notify();
            });
            // Drafts made by the pass are on the watch soon; until then they come from its answers.
            for d in &p.drafts {
                self.upsert(d.clone());
            }
        }
        let core = self.core();
        // Without a live stream the pass's list is the newest one.
        if !self.inbox.synced
            && let Some(list) = core.as_ref().and_then(|c| c.cached_drafts())
        {
            self.replace_drafts(list.drafts, list.open_count, started);
        }
        self.refresh_local(cx);
        self.publish(cx);
        if let (Some(seq), Some(day)) = (day_gen, core.as_ref().and_then(|c| c.cached_day()))
            && seq > self.day_shown
        {
            self.day_shown = seq;
            self.day_raw = Some(day.clone());
            self.show_day(day, cx);
            // The pass may have brought more than today: workouts, weights, a day changed elsewhere.
            self.reports_moved(cx);
        }
    }

    /// A pass or a call said the account is closed (pending, blocked): `GetMe` moves the gate.
    pub(crate) fn check_account(&self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        cx.spawn(async move |_, _| {
            core.session.refresh().await;
        })
        .detach();
    }

    /// The app came to the foreground: a new connection, a pass, the account again (quietly), and every read
    /// that failed before.
    fn foreground(&mut self, from_platform: bool, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        // The gallery cleanup may show its system dialog now (a moment later), never from the background.
        core.photos.set_foreground(true);
        let recent = self
            .last_sync
            .is_some_and(|t| t.elapsed() < FOREGROUND_DEBOUNCE);
        if recent && !from_platform {
            return;
        }
        core.api.rebuild();
        Photos::retry_failed(cx);
        self.follow_system_language(cx);
        if self.gate == Gate::Pending {
            self.stores.account.update(cx, |a, cx| a.poll_access(cx));
            return;
        }
        if !self.signed_in() {
            return;
        }
        let session = core.session.clone();
        cx.spawn(async move |_, _| {
            session.refresh().await;
        })
        .detach();
        self.retry_loads(cx);
        // Access to photos, notifications or Health may have changed in the system's settings meanwhile.
        self.load_device(cx);
        if self.new_day_if_needed(cx) {
            self.load_today(cx);
        }
        // Meals of any day may have changed on another device: the pass reads only today's.
        self.reports_moved(cx);
        self.sync_now(cx);
        // Reports written offline go now.
        self.flush_feedback(cx);
    }

    /// The reads that failed (S21, S23–S27, S34) are asked again: the network is back, or the app is.
    pub(crate) fn retry_loads(&mut self, cx: &mut Context<Self>) {
        self.stores.history.update(cx, |h, cx| h.retry_all(cx));
        self.stores.meals.update(cx, |m, cx| m.retry_all(cx));
        if self.stores.charts.read(cx).failure().is_some() {
            self.stores.charts.update(cx, |c, cx| c.retry(cx));
        }
        if self.stores.bank.read(cx).failed.is_some() {
            self.stores.bank.update(cx, |b, cx| b.retry(cx));
        }
        if self.stores.account.read(cx).summary_error.is_some() {
            self.stores.account.update(cx, |a, cx| a.retry_summary(cx));
        }
        // Writes of the containers queued offline go now (ADR-0005).
        self.refresh_containers(cx);
    }

    /// The app goes to the background: what waits in an undo window is sent now.
    fn background(&mut self, cx: &mut Context<Self>) {
        if let Some(core) = self.core() {
            core.photos.set_foreground(false);
        }
        self.stores.inbox.update(cx, |i, cx| i.flush(cx));
        self.stores.meals.update(cx, |m, cx| m.flush(cx));
        self.stores.today.update(cx, |t, cx| t.flush(cx));
        self.stores.account.update(cx, |a, cx| a.flush_held(cx));
        self.stores.containers.update(cx, |c, cx| c.flush_held(cx));
    }

    /// Runs `fut` (an RPC on the core's runtime) and hands its result to `done` on the app; a failure goes
    /// through `Session::handle_error` first.
    pub(crate) fn call<T: 'static>(
        &self,
        cx: &mut Context<Self>,
        fut: impl Future<Output = Result<T, ApiError>> + 'static,
        done: impl FnOnce(&mut LiveApp, Result<T, ApiError>, &mut Context<LiveApp>) + 'static,
    ) {
        let session = self.core.as_ref().map(|c| c.session.clone());
        cx.spawn(async move |this, cx| {
            let res = fut.await;
            if let (Err(e), Some(s)) = (&res, &session) {
                log_failure(e);
                s.handle_error(e).await;
            }
            let _ = this.update(cx, |a, cx| done(a, res, cx));
        })
        .detach();
    }

    /// An error of a call that did not go through [`LiveApp::call`]: logged, and the gate moves when it says so.
    pub(crate) fn report(&self, e: &ApiError, cx: &mut Context<Self>) {
        log_failure(e);
        let Some(core) = self.core() else { return };
        let e = e.clone();
        cx.spawn(async move |_, _| core.session.handle_error(&e).await)
            .detach();
    }

    /// A toast for 4 s.
    pub(crate) fn info(&self, ic: Ic, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        self.stores.toasts.update(cx, |t, cx| {
            t.show(ic, text, None, Some(TOAST_INFO), false, cx);
        });
    }

    /// An error toast: it stays until the person taps «Понятно» (§9.18). Not on the login screen: a call that
    /// was on its way when the session ended has nothing to tell there (S01 shows its own errors).
    pub(crate) fn error(&self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        if self.gate == Gate::SignedOut {
            log::info!("live: an error toast not shown on the login screen");
            return;
        }
        let toasts = self.stores.toasts.downgrade();
        let id = self.stores.toasts.update(cx, |t, _| t.reserve());
        let ok = ToastAction {
            label: t!("Понятно", "Got it").into(),
            run: Rc::new(move |_, cx| {
                let _ = toasts.update(cx, |t, cx| t.dismiss(id, cx));
            }),
        };
        self.stores.toasts.update(cx, |t, cx| {
            t.show_as(id, Ic::CircleX, text, Some(ok), None, false, cx)
        });
    }

    /// The person's device state changed: kept in memory and written to `ui.json` off the UI thread.
    pub(crate) fn save_ui(&mut self, f: impl FnOnce(&mut UiState)) {
        f(&mut self.ui);
        if let Some(store) = self.store() {
            self.disk.save(&store, self.ui.clone());
        }
    }

    /// Every intent of the stores.
    fn handle(&mut self, intent: Intent, cx: &mut Context<Self>) {
        if self.core.is_none() {
            self.pending.push(intent);
            return;
        }
        // Nobody is in: only the login, the access check and the account screens talk to the server (a store that
        // resets on a sign-out asks for its data again; on a development server without login that call would
        // even make the account anew).
        let open = matches!(
            intent,
            Intent::SignIn
                | Intent::SignOut
                | Intent::Server(_)
                | Intent::CheckAccess
                | Intent::Account(_)
                | Intent::StopVoice { .. }
                | Intent::DismissAnnouncement { .. }
                | Intent::SkipCarry { .. }
        );
        if !open && !self.signed_in() {
            log::debug!("live: {} while {:?}: dropped", intent.name(), self.gate);
            return;
        }
        log::debug!("live: {}", intent.name());
        if self.edit_intent(&intent, cx) {
            return;
        }
        match intent {
            Intent::SignIn => self.sign_in(cx),
            Intent::SignOut => self.sign_out(cx),
            Intent::Server(s) => self.server_intent(s, cx),
            Intent::CheckAccess => self.check_access(cx),
            Intent::Account(a) => self.account_intent(a, cx),
            Intent::ConfirmDraft {
                id,
                version,
                answer: _,
            } => self.confirm_draft(id, version, cx),
            Intent::ConfirmDrafts { items } => self.confirm_drafts(items, cx),
            Intent::RejectDraft {
                id,
                reason,
                delete_receipt,
            } => self.reject_draft(id, reason, delete_receipt, cx),
            Intent::AnswerQuestion {
                id,
                version,
                option,
            } => self.answer_question(id, version, option, cx),
            Intent::ApplyRefinement { id, version, index } => {
                self.apply_refinement(id, version, index, cx)
            }
            Intent::RetryDraft { id } => self.retry_draft(id, cx),
            Intent::SubmitGroup { id } => self.submit_group(id, cx),
            Intent::RetryUploads => self.retry_uploads(cx),
            Intent::Refresh => self.refresh_inbox(cx),
            Intent::AmendDraft { id, version, text } => self.amend_draft(id, version, text, cx),
            Intent::SetDraftSplit { id, version, days } => {
                self.set_draft_split(id, version, days, cx)
            }
            Intent::SetDraftTime { id, day, at, .. } => {
                if let Some(ms) = map::instant(day, at, &self.tz()) {
                    self.eaten_at.insert(id, ms);
                    // The card dates the draft there too (S13, «Сегодня»).
                    self.publish(cx);
                }
            }
            Intent::CapturePhoto => self.capture_photo(false, cx),
            Intent::CaptureReceipt => self.capture_photo(true, cx),
            Intent::PickPhotos => self.pick_photos(false, cx),
            Intent::AddReceipt => self.pick_photos(true, cx),
            Intent::SubmitText { text, eaten_at } => self.submit_text(text, eaten_at, cx),
            Intent::RepeatMeal { meal_id } => self.repeat_meal(meal_id, cx),
            Intent::StartVoice { purpose } => self.start_voice(purpose, cx),
            Intent::PauseVoice { purpose } => self.pause_voice(purpose, cx),
            Intent::StopVoice {
                purpose,
                send,
                text,
            } => self.stop_voice(purpose, send, text, cx),
            Intent::LoadMeal { id } => self.load_meal(id, cx),
            // Answered by `edit_intent` above.
            Intent::EditDraft { .. } | Intent::DetachPhotos { .. } | Intent::SearchFoods { .. } => {}
            Intent::UpdateMealItems { id, .. } | Intent::AddMealItem { id } => {
                self.update_meal_items(id, cx)
            }
            Intent::UpdateMealTime { id, day, at } => self.update_meal_time(id, day, at, cx),
            Intent::EditMealWithText { id, text } => self.edit_meal(id, text, cx),
            // Not offered for a saved meal (the server splits drafts only); said if it arrives anyway.
            Intent::SplitMeal { .. } => self.error(
                t!(
                    "Сохранённый приём на дни не разбивается — разбить можно черновик, пока он в «Нашлось».",
                    "A saved meal can't be split across days — only a draft can, while it's in Found."
                ),
                cx,
            ),
            Intent::DeleteMeal { id, day } => self.delete_meal(id, day, cx),
            Intent::LoadReceipts => self.load_receipts(cx),
            Intent::LoadReceipt { id } => self.load_receipt(id, cx),
            Intent::FixReceiptsByText { ids, text } => self.fix_receipts(ids, text, cx),
            Intent::EditReceiptItem {
                id,
                line,
                name,
                not_food,
                per_100g,
            } => self.edit_receipt_item(id, line, name, not_food, per_100g, cx),
            Intent::DeleteReceipt { id } => self.delete_receipt(id, cx),
            Intent::AddWater { ml } => self.add_water(ml, cx),
            Intent::UndoWater { .. } | Intent::UndoLastWater => self.undo_water(cx),
            Intent::LoadWater => self.load_water(cx),
            Intent::Water(w) => self.water_intent(w, cx),
            // S17 pulled down: photos that failed are asked for again too.
            Intent::LoadToday => {
                Photos::retry_failed(cx);
                self.load_today(cx)
            }
            Intent::DismissAnnouncement { id } => {
                self.save_ui(|u| u.announcement_read = u.announcement_read.max(id));
                self.announcement = None;
            }
            Intent::ApplyCarry { days } => self.apply_carry(days, cx),
            Intent::SkipCarry { date } => self.save_ui(|u| {
                u.carry_skipped =
                    format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day())
            }),
            Intent::LoadDays { from, to } => self.load_days(from, to, cx),
            Intent::LoadDay { date } => self.load_day(date, cx),
            Intent::LoadReport { period } => self.load_report(period, cx),
            Intent::LoadBank => self.load_bank(cx),
            Intent::SpreadBank { days } => self.spread_bank(days, cx),
            Intent::LogActivity {
                kind,
                minutes,
                km,
                floors,
                ended,
            } => self.log_activity(kind, minutes, km, floors, ended, cx),
            Intent::DeleteActivity { id, external_id } => self.delete_activity(id, external_id, cx),
            Intent::AddWeight { kg, update_profile } => self.add_weight(kg, update_profile, cx),
            Intent::LoadRecipeContext => self.load_recipe_context(cx),
            Intent::Feedback(f) => self.feedback_intent(f, cx),
            Intent::SuggestRecipe {
                pantry,
                use_purchases,
                follow_up,
                previous,
            } => self.suggest_recipe(pantry, use_purchases, follow_up, previous, cx),
        }
    }

    /// A platform event: deep links, notification taps and actions, lifecycle, shared photos, OAuth redirects.
    fn on_event(&mut self, ev: hz_core::platform::PlatformEvent, cx: &mut Context<Self>) {
        use hz_core::platform::PlatformEvent as E;
        let Some(core) = self.core() else { return };
        match ev {
            E::Deeplink { url } => self.open_link(hz_core::app::parse_link(&url), cx),
            E::Notification {
                action, payload, ..
            } => match action.as_str() {
                "dismiss" => {}
                // The app is open: the same path as the dock, with its undo window.
                "confirm_all" => self.confirm_named(&payload, cx),
                "add_water_250" => {
                    self.stores.today.update(cx, |t, cx| t.add_water(250, cx));
                }
                "weight_done" => self.weighed(),
                _ if payload.is_empty() => self.open_link(hz_core::Link::Today, cx),
                _ => self.open_link(hz_core::app::parse_link(&payload), cx),
            },
            E::Lifecycle { state } if state == "foreground" => self.foreground(true, cx),
            E::Lifecycle { .. } => self.background(cx),
            E::PhotosChanged => self.photos_changed(cx),
            E::Shake => self.shaken(cx),
            ev @ (E::AuthRedirect { .. } | E::Share { .. }) => {
                cx.spawn(async move |this, cx| {
                    let out = core.handle_event(ev).await;
                    let _ = this.update(cx, |a, cx| a.event_done(out, cx));
                })
                .detach();
            }
        }
    }

    /// The library changed: one pass for a burst of changes, after the one running (when auto-import is on).
    fn photos_changed(&mut self, cx: &mut Context<Self>) {
        if !self.signed_in()
            || !self.stores.account.read(cx).settings.auto_import
            || self.photos_changed.is_some()
        {
            return;
        }
        self.photos_changed = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(PHOTOS_CHANGED_DEBOUNCE)
                .await;
            let _ = this.update(cx, |a, cx| {
                a.photos_changed = None;
                a.sync_now(cx);
            });
        }));
    }

    fn event_done(&mut self, out: hz_core::EventOutcome, cx: &mut Context<Self>) {
        use hz_core::EventOutcome as O;
        match out {
            O::Sent(s) => {
                self.refresh_local(cx);
                self.sent(*s, cx);
            }
            O::Synced(rep) => self.synced(*rep, None, cx),
            O::Error(e) => {
                self.refresh_local(cx);
                self.error(e, cx)
            }
            O::Open(link) => self.open_link(link, cx),
            O::Session(_) | O::Confirmed(_) | O::Nothing => {}
        }
    }

    /// Where a link points: S04 with the key filled in (no link without «Перенести данные»), a tab, the sheet.
    pub(crate) fn open_link(&mut self, link: hz_core::Link, cx: &mut Context<Self>) {
        use crate::shell::routes::{Route, Sheet, Tab};
        use hz_core::Link as L;
        if let L::Join(join) = link {
            self.open_join(join, cx);
            return;
        }
        match (&link, self.gate) {
            (L::TelegramCode(code), Gate::Pending | Gate::Ready | Gate::Consent) => {
                let code = crate::components::field::normalize_key(code);
                self.nav
                    .update(cx, |n, cx| n.push(Route::Telegram { code: Some(code) }, cx));
            }
            (_, Gate::Ready) => match link {
                L::Inbox => self.nav.update(cx, |n, cx| n.select(Tab::Inbox, cx)),
                L::Today => self.nav.update(cx, |n, cx| n.select(Tab::Today, cx)),
                L::Add => self.nav.update(cx, |n, cx| {
                    n.select(Tab::Today, cx);
                    n.open_sheet(Sheet::Add, cx)
                }),
                L::TelegramCode(_) | L::Join(_) => {}
                L::Other(_) => log::info!("live: a link the app does not know"),
            },
            // Signed out, or before the gate is known: opened once the person is in.
            (L::Other(_), _) => {}
            _ => self.pending_link = Some(link),
        }
    }

    /// The navigation moved: a few screens want data the stores do not ask for themselves.
    fn route_changed(&mut self, cx: &mut Context<Self>) {
        use crate::shell::routes::{Route, Sheet};
        if !self.signed_in() || self.core.is_none() {
            return;
        }
        let (route, sheet) = {
            let n = self.nav.read(cx);
            (n.current(self.gate), n.sheet().cloned())
        };
        // The navigation notifies for more than a new screen: each screen reads once per visit.
        let (was_route, was_sheet) = match self.last_route.take() {
            Some((r, s)) => (Some(r), s),
            None => (None, None),
        };
        self.last_route = Some((route.clone(), sheet.clone()));
        if was_route.as_ref() != Some(&route) {
            match route {
                Route::Settings => {
                    self.load_summary(cx);
                    self.load_feedback_count(cx);
                }
                Route::AdminUsers => self.load_feedback_count(cx),
                Route::DeleteAccount => self.load_summary(cx),
                Route::Targets(_) => self.load_profile(cx),
                Route::Health
                | Route::HealthSettings
                | Route::PhotosAuto
                | Route::NotificationsPrimer => self.load_device(cx),
                _ => {}
            }
        }
        if sheet == Some(Sheet::Add) && was_sheet != sheet {
            self.load_repeat(cx);
        }
    }

    /// The open drafts as the inbox holds them now (None before the first list: nothing is known to write).
    fn drafts_snapshot(&self) -> Option<pb::ListDraftsResponse> {
        if !(self.inbox.synced || self.inbox.listed) {
            return None;
        }
        Some(pb::ListDraftsResponse {
            drafts: self
                .inbox
                .drafts
                .values()
                .filter(|d| !self.inbox.sent.contains(&d.id))
                .cloned()
                .collect(),
            open_count: self.open_now() as i32,
        })
    }

    /// Re-plans the reminders from what the app holds now (the open drafts, today's day), off the UI thread
    /// and after the writes given before (a settings change, a weigh-in).
    pub(crate) fn replan(&self) {
        if self.core.is_none() || !self.signed_in() {
            return;
        }
        self.disk.replan(Snapshot {
            user_id: self.me.as_ref().map(|m| m.user_id).unwrap_or(0),
            drafts: self.drafts_snapshot(),
            day: self.day_raw.clone(),
        });
    }

    /// The person weighed (a reminder's «Взвесился», `AddWeight`): the morning weigh-in skips today.
    pub(crate) fn weighed(&self) {
        let Some(store) = self.store() else { return };
        self.disk.blocking(move || {
            if let Err(e) =
                store.update::<HealthSyncState, _>(|s| s.last_weight_ms = Some(now_ms()))
            {
                log::info!("live: the weigh-in not remembered: {e}");
            }
        });
        self.replan();
    }

    /// Everything of the person in this app goes (a sign-out, a deletion, another account): nothing of theirs is
    /// shown, asked for or written any more.
    fn forget_account(&mut self) {
        self.watch = None;
        self.disk.forget();
        self.inbox = DraftCache::default();
        self.eaten_at.clear();
        self.amending.clear();
        self.voice_texts.clear();
        if let Some((r, _)) = self.recording.take() {
            let path = r.path;
            self.disk.blocking(move || {
                let _ = std::fs::remove_file(path);
            });
        }
        self.voice_started = None;
        self.text_ids.clear();
        self.repeat_ids.clear();
        self.local = LocalQueue::default();
        self.local_refs.clear();
        self.dropping.clear();
        self.meal_names.clear();
        self.bank_raw = None;
        self.bank_view = None;
        self.day_raw = None;
        self.reports_raw.clear();
        self.day_gen += 1;
        self.day_shown = self.day_gen;
        self.health_written.clear();
        self.sync_again = false;
        self.photos_changed = None;
        self.list_failed = false;
        self.stale.clear();
        self.confirm_errors.clear();
        self.day_dirty = false;
        self.progress = Default::default();
        self.planned_for = None;
        self.announcement = None;
        self.known_credits = None;
        self.last_stop = None;
        self.last_route = None;
    }
}

/// A failed call in the log: its code and reason; the server's words only without a reason (they may name the
/// person: the preview of a Telegram key says whose diary it opens).
fn log_failure(e: &ApiError) {
    if e.reason == pb::Reason::Unspecified {
        log::info!("live: call failed: {:?}: {}", e.code, e.detail);
    } else {
        log::info!("live: call failed: {:?} {:?}", e.code, e.reason);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_backend_without_an_app_drops_intents_quietly() {
        let b = LiveBackend::default();
        assert!(b.app.borrow().is_none());
    }

    #[test]
    fn intents_are_logged_by_name_only() {
        let link = Intent::Account(
            crate::screens::settings::account::AccountIntent::LinkTelegram {
                code: "HZ7K-3MQ9".into(),
                confirm: true,
            },
        );
        assert_eq!(link.name(), "Account::LinkTelegram");
        let text = Intent::AmendDraft {
            id: 1,
            version: 2,
            text: "Сметаны было две ложки".into(),
        };
        assert_eq!(text.name(), "AmendDraft");
        assert!(!format!("{}{}", link.name(), text.name()).contains("HZ7K"));
    }
}
