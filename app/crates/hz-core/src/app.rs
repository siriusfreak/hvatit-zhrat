//! [`Core`]: everything of the core wired once per process: the UI keeps one, a headless background run
//! builds its own (`background::run`). Also the routing of platform events and deep links, and the server the
//! core talks to: [`Core::probe_server`] asks a candidate who it is, [`Core::switch_server`] moves the whole core
//! there (only while signed out), and the state on the device always belongs to the server it is used with.
//!
//! ```ignore
//! let core = hz_core::Core::new(platform).await?;
//! core.session.restore().await;          // login gate
//! core.sync(SyncReason::AppOpen).await;  // photos, drafts, Health, reminders, next background run
//! let day = core.api.unary(pb::GetDayRequest::default(), |c, r| async move { c.diary().get_day(r).await }).await?;
//! ```
use std::{io, sync::Arc};

use jiff::tz::TimeZone;

use crate::{
    api::{Api, ApiError, Backend},
    auth::{AuthError, Http, KEY_PENDING_LOGIN, KEY_TOKENS, Session, SessionView, TokenSource},
    background::{self, ActionReport, Deadline, Report},
    health::HealthSync,
    pb,
    photos::{CaptureError, PhotoPipeline},
    platform::{AppInfo, Platform, PlatformError, PlatformEvent},
    reminders::{self, DayFacts, PlanInput},
    rt::on_rt,
    server::{
        JoinLink, PROBE_TIMEOUT, ProbeError, ServerAddr, ServerProbe, SwitchError, same_server,
    },
    storage::{CachedDay, CachedDrafts, CachedMe, HealthSyncState, KnownServer, Settings, Store},
    time::{DeviceZone, local_date, now_ms},
};

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("{}", tf!("платформа: {}", "platform: {}", .0))]
    Platform(#[from] PlatformError),
    #[error("{}", tf!("хранилище: {}", "storage: {}", .0))]
    Storage(#[from] io::Error),
    #[error("{0}")]
    Api(#[from] ApiError),
    #[error("{0}")]
    Auth(#[from] AuthError),
}

/// Why a sync pass runs (also the `reason` of background runs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncReason {
    /// The app came to the foreground: no notifications are shown, the person sees the app.
    AppOpen,
    /// The library changed while the app runs.
    PhotosChanged,
    /// An OS background task (iOS BGAppRefresh/BGProcessing, Android Worker/Job): drafts are announced.
    Background,
}

/// Where the UI should go after an event or a link.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    Inbox,
    Today,
    Add,
    /// A Telegram import key (`…/link?code=HZ7K-3MQ9`): AccountService.LinkTelegram.
    TelegramCode(String),
    /// An invite to a server (`ru.siriusfrk.hvatit:/join?server=…&code=…`, `https://<server>/join#code=…`): the
    /// login screen with the server and the code filled in. Never redeemed by itself: the person sees the server
    /// and taps «Войти».
    Join(JoinLink),
    Other(String),
}

/// Our deep links: `hvatit://inbox|today|add`, `ru.siriusfrk.hvatit:/link?code=…`,
/// `https://hvatit.siriusfrk.me/link?code=…` and the bot's form `https://hvatit.siriusfrk.me/link#code=…` (the key
/// in the fragment never reaches a server log; Universal Links and App Links hand the whole URL to the app), and
/// the invites of ADR-0002: `ru.siriusfrk.hvatit:/join?server=<url>&code=<code>`, `https://<server>/join#code=…`.
pub fn parse_link(url: &str) -> Link {
    let u = url.trim();
    if let Some(join) = crate::server::parse_join(u) {
        return Link::Join(join);
    }
    let path = u
        .split(['?', '#'])
        .next()
        .unwrap_or(u)
        .trim_end_matches('/');
    if path.ends_with("/link") || path.ends_with(":link") || path == "hvatit://link" {
        let code = crate::fake::query_param(u, "code").or_else(|| fragment_param(u, "code"));
        if let Some(code) = code.filter(|c| !c.trim().is_empty()) {
            return Link::TelegramCode(code.trim().to_string());
        }
        return Link::Other(u.to_string());
    }
    match path {
        "hvatit://inbox" => Link::Inbox,
        "hvatit://today" => Link::Today,
        "hvatit://add" => Link::Add,
        _ => Link::Other(u.to_string()),
    }
}

/// A `key=value` of a URL's fragment (`…#code=HZ7K-3MQ9&from=bot`), decoded.
fn fragment_param(url: &str, key: &str) -> Option<String> {
    let f = url.split_once('#')?.1;
    f.split('&').find_map(|kv| {
        kv.split_once('=')
            .filter(|(k, _)| *k == key)
            .map(|(_, v)| crate::auth::dec(v))
    })
}

/// What a platform event resulted in, for the UI.
#[derive(Clone, Debug, PartialEq)]
pub enum EventOutcome {
    Nothing,
    /// Navigate there.
    Open(Link),
    /// The session changed (an OAuth redirect was redeemed).
    Session(Box<SessionView>),
    /// Photos shared into the app became this draft, or joined the draft of their meal.
    Sent(Box<crate::photos::Sent>),
    /// «Записать все» from a notification ran.
    Confirmed(ActionReport),
    /// A sync pass ran (back in the foreground, photos changed).
    Synced(Box<Report>),
    /// In the person's language, presentable.
    Error(String),
}

/// The core of one process.
#[derive(Clone)]
pub struct Core {
    pub platform: Platform,
    pub info: AppInfo,
    pub store: Store,
    /// The gRPC client (all 12 services) for the screens.
    pub api: Api,
    /// What the automation calls (the same server as `api`).
    pub backend: Arc<dyn Backend>,
    pub session: Session,
    pub photos: PhotoPipeline,
    pub health: HealthSync,
    /// Shared with the session and the photo loop; moved by [`Core::refresh_zone`].
    zone: DeviceZone,
}

impl Core {
    /// Reads `app.info`, opens the data directory, connects to the server the person chose (`Settings.server`) or
    /// the build's own (`Platform.server`; "" = none yet: the login screen asks for one). State left on the device
    /// for another server is wiped first ([`KnownServer`]).
    pub async fn new(platform: Platform) -> Result<Self, CoreError> {
        let info = platform.system.info().await?;
        let store = Store::open(&info.data_dir)?;
        // The recent log of «Сообщить о проблеме» keeps a file there too (ADR-0006 §3.2).
        crate::diag::set_dir(&info.data_dir);
        // Texts of this process (notifications of a background run, errors) are in the person's language.
        Self::apply_locale(&platform, &store).await;
        let chosen = store.load::<Settings>().server_or(&platform.server);
        let http = Http::new()?;
        let tokens = TokenSource::new(http.clone(), platform.secure.clone());
        let (server, api) = match Api::new(&chosen, &info.app_version, Some(tokens.clone())) {
            Ok(api) => (chosen, api),
            Err(e) => {
                // A choice that no longer parses (a file edited by hand): the build's own server.
                log::warn!(
                    "core: the chosen server is not usable ({}), back to the build's",
                    e.detail
                );
                let _ = store.update::<Settings, _>(|s| s.server = None);
                let server = Settings::default().server_or(&platform.server);
                let api = Api::new(&server, &info.app_version, Some(tokens.clone()))?;
                (server, api)
            }
        };
        adopt_server_state(&platform, &store, &server).await;
        let backend: Arc<dyn Backend> = Arc::new(api.clone());
        Ok(Self::assemble(
            platform, info, store, api, backend, tokens, http,
        ))
    }

    /// The parts, explicitly (tests, or a backend other than `api`).
    pub fn assemble(
        platform: Platform,
        info: AppInfo,
        store: Store,
        api: Api,
        backend: Arc<dyn Backend>,
        tokens: Arc<TokenSource>,
        http: Http,
    ) -> Self {
        // The person's chosen zone wins over the phone's (S12 «Часовой пояс»).
        let zone = DeviceZone::new(&store.load::<Settings>().zone_or(&info.timezone));
        let session = Session::with_zone(
            platform.clone(),
            info.clone(),
            zone.clone(),
            store.clone(),
            backend.clone(),
            tokens,
            http,
        );
        let weak = session.downgrade();
        api.set_on_auth_lost(move || {
            if let Some(s) = weak.upgrade() {
                s.auth_lost();
            }
        });
        let photos = PhotoPipeline::with_zone(
            platform.clone(),
            store.clone(),
            backend.clone(),
            &info,
            zone.clone(),
        );
        let health = HealthSync::new(platform.clone(), store.clone(), backend.clone(), &info);
        Self {
            platform,
            info,
            store,
            api,
            backend,
            session,
            photos,
            health,
            zone,
        }
    }

    /// Sets the process's language ([`crate::i18n::set_current`]) from Settings «Язык / Language», the device's
    /// languages for «Как в системе» (`app.languages`). Returns it.
    pub async fn apply_locale(platform: &Platform, store: &Store) -> crate::i18n::Locale {
        let choice = store.load::<Settings>().language;
        let system = Self::system_locale(platform).await;
        let locale = choice.resolve(system);
        crate::i18n::set_current(locale);
        platform.system.set_language(choice, locale);
        locale
    }

    /// The language the device asks for (ru* → Russian, anything else → English).
    pub async fn system_locale(platform: &Platform) -> crate::i18n::Locale {
        match platform.system.languages().await {
            Ok(tags) => crate::i18n::Locale::from_languages(&tags),
            Err(e) => {
                log::warn!("core: app.languages: {e}");
                crate::i18n::Locale::Ru
            }
        }
    }

    /// Settings «Язык / Language»: stores the choice, sets the process's language and tells the server (UpdateMe,
    /// for the texts it writes in the background). Returns the language now in effect.
    pub async fn set_language(&self, choice: crate::i18n::LanguageChoice) -> crate::i18n::Locale {
        if let Err(e) = self.store.update::<Settings, _>(|s| s.language = choice) {
            log::warn!("core: language not saved: {e}");
        }
        let locale = Self::apply_locale(&self.platform, &self.store).await;
        self.session.sync_locale().await;
        locale
    }

    /// The device zone now.
    pub fn tz(&self) -> TimeZone {
        self.zone.get()
    }

    /// The server's URL now ("" = none chosen yet).
    pub fn server(&self) -> String {
        self.api.server()
    }

    /// The build's own server (`HZ_SERVER`; "" = a build without one).
    pub fn default_server(&self) -> &str {
        &self.platform.server
    }

    /// The core talks to the build's own server.
    pub fn on_default_server(&self) -> bool {
        let default = self.default_server();
        !default.is_empty() && same_server(&self.server(), default)
    }

    /// «Проверить» of «Свой сервер»: who answers at `addr` (`GetServerInfo` + `GetAuthConfig` within
    /// [`PROBE_TIMEOUT`]). No state changes.
    pub async fn probe_server(&self, addr: &ServerAddr) -> Result<ServerProbe, ProbeError> {
        let version = crate::auth::app_version_line(&self.info);
        crate::server::probe(addr, &version, PROBE_TIMEOUT).await
    }

    /// Moves the core to the server at `addr`: only while signed out ([`SwitchError::SignedIn`] otherwise). What
    /// this device holds of the previous server goes — tokens, caches, the photo queue and the scan cursor, group
    /// drafts, notified drafts, the Health cursor — app-wide settings (the theme, the reminders) stay. The choice
    /// is remembered (`Settings.server`; the build's own server is remembered as no choice) and the session
    /// restores against the new server: the returned view says how one signs in there.
    pub async fn switch_server(&self, addr: &ServerAddr) -> Result<SessionView, SwitchError> {
        let url = addr.url();
        let (api, backend, store) = (self.api.clone(), self.backend.clone(), self.store.clone());
        let default = self.platform.server.clone();
        let view = self
            .session
            .change_server(move || {
                api.set_server(&url)?;
                backend.set_server(&url)?;
                let own = !default.is_empty() && same_server(&url, &default);
                store.update::<Settings, _>(|s| s.server = (!own).then(|| url.clone()))?;
                store.save(&KnownServer {
                    url,
                    ..Default::default()
                })?;
                Ok(())
            })
            .await?;
        log::info!("core: server switched to {}", self.server());
        Ok(view)
    }

    pub fn zone(&self) -> &DeviceZone {
        &self.zone
    }

    /// Re-reads the device zone from `app.info` (the person travelled while the app lived on) — or keeps the
    /// zone the person chose (`Settings.timezone`): reminders, "today" and the photo loop use it at once. True
    /// when it moved. No network.
    pub async fn reload_zone(&self) -> bool {
        match self.platform.system.info().await {
            Ok(info) => {
                let name = self.settings().zone_or(&info.timezone);
                let moved = self.zone.set(&name);
                if moved {
                    log::info!("core: the device zone is {name} now");
                }
                moved
            }
            Err(e) => {
                log::debug!("core: app.info failed, keeping the zone: {e}");
                false
            }
        }
    }

    /// [`Core::reload_zone`], then [`Core::follow_zone`]. Every sync pass does both (the second after the photos
    /// and drafts, so a slow server never holds up the rest).
    pub async fn refresh_zone(&self) -> bool {
        let moved = self.reload_zone().await;
        self.follow_zone().await;
        moved
    }

    /// The account follows the device zone with UpdateMe when they differ (the server's day boundaries and meal
    /// types); offline it is tried again by the next pass.
    pub async fn follow_zone(&self) {
        let device = self.zone.name();
        let account = self.store.load::<CachedMe>().me().map(|m| m.timezone);
        if !device.is_empty() && account.is_some_and(|tz| tz != device) {
            self.session.sync_timezone().await;
        }
    }

    pub fn settings(&self) -> Settings {
        self.store.load()
    }

    /// Changes the settings (the reminders are re-planned by the next sync or [`Core::replan_reminders`]).
    pub fn update_settings(&self, f: impl FnOnce(&mut Settings)) -> io::Result<Settings> {
        self.store.update::<Settings, _>(|s| {
            f(s);
            s.clone()
        })
    }

    /// Today as last fetched (offline display); None when it is from another day.
    pub fn cached_day(&self) -> Option<pb::GetDayResponse> {
        let c = self.store.load::<CachedDay>();
        let resp = c.response()?;
        let today = local_date(now_ms(), &self.zone.get());
        let d = resp
            .day
            .as_ref()?
            .date
            .as_ref()
            .and_then(crate::time::date_from_proto)?;
        (d == today).then_some(resp)
    }

    /// The open drafts as last fetched.
    pub fn cached_drafts(&self) -> Option<pb::ListDraftsResponse> {
        self.store.load::<CachedDrafts>().response()
    }

    /// `DiaryService.GetDay` of today, cached for offline display and the reminders.
    pub async fn refresh_day(&self) -> Result<pb::GetDayResponse, ApiError> {
        let resp = self
            .backend
            .get_day(pb::GetDayRequest { date: None })
            .await?;
        if let Err(e) = self.store.save(&CachedDay::new(&resp, now_ms())) {
            log::warn!("core: day not cached: {e}");
        }
        Ok(resp)
    }

    /// Plans the next 48 hours of reminders from the cached day and drafts (no network) in the device zone as it
    /// is now, and hands them to `notify.schedule`. Call after the person logged something or changed reminder
    /// settings.
    pub async fn replan_reminders(&self) -> Result<usize, PlatformError> {
        let s = self.clone();
        on_rt(async move {
            s.reload_zone().await;
            let day = s.store.load::<CachedDay>().response();
            let drafts = s.cached_drafts();
            let open = drafts
                .as_ref()
                .map(|d| d.open_count.max(0) as u32)
                .unwrap_or(0);
            let named = drafts
                .as_ref()
                .map(|d| background::confirmable_refs(&d.drafts))
                .unwrap_or_default();
            s.schedule_reminders(day.as_ref(), open, &named).await
        })
        .await
    }

    /// `named`: the confirmable drafts the «Черновики ждут» reminders offer to «Записать все».
    pub(crate) async fn schedule_reminders(
        &self,
        day: Option<&pb::GetDayResponse>,
        open_drafts: u32,
        named: &[pb::DraftRef],
    ) -> Result<usize, PlatformError> {
        let settings = self.settings();
        let facts = day
            .and_then(|d| d.day.as_ref())
            .and_then(DayFacts::from_day);
        let last_weight_ms = self.store.load::<HealthSyncState>().last_weight_ms;
        let tz = self.zone.get();
        let items = reminders::plan(&PlanInput {
            now_ms: now_ms(),
            tz: &tz,
            settings: &settings.reminders,
            today: facts.as_ref(),
            open_drafts,
            named_drafts: named,
            last_weight_ms,
        });
        if !background::notifications_allowed(&self.platform).await {
            return Ok(0);
        }
        let n = items.len();
        self.platform.notifier.schedule(items).await?;
        Ok(n)
    }

    /// One pass of everything (photos, drafts, Health, reminders, the next background run). On the core's runtime
    /// (its steps use tokio's timers), so it can be awaited from gpui's executor too.
    pub async fn sync(&self, reason: SyncReason) -> Report {
        let deadline = match reason {
            SyncReason::Background => Deadline::after(std::time::Duration::from_secs(25)),
            _ => Deadline::none(),
        };
        let s = self.clone();
        on_rt(async move { background::run_core(&s, reason, deadline).await }).await
    }

    /// «Записать все» of a notification whose payload is not at hand: the drafts the notifications this device
    /// showed named, at the versions they named (a draft changed since stays in the inbox).
    pub async fn confirm_all(&self) -> ActionReport {
        let s = self.clone();
        on_rt(async move { background::confirm_named(&s, None).await }).await
    }

    /// «Записать все» of the notification with this payload: exactly the drafts it names, at those versions.
    pub async fn confirm_notification(&self, payload: &str) -> ActionReport {
        let (s, payload) = (self.clone(), payload.to_string());
        on_rt(async move { background::confirm_named(&s, Some(&payload)).await }).await
    }

    /// Routes a platform event: redeems OAuth redirects, runs a pass on foreground and library changes,
    /// sends shared photos, runs notification actions, turns links into [`Link`]s for the UI.
    pub async fn handle_event(&self, ev: PlatformEvent) -> EventOutcome {
        let s = self.clone();
        on_rt(async move { s.route_event(ev).await }).await
    }

    async fn route_event(&self, ev: PlatformEvent) -> EventOutcome {
        match ev {
            PlatformEvent::AuthRedirect { url } => {
                EventOutcome::Session(Box::new(self.session.complete_redirect(url).await))
            }
            PlatformEvent::Deeplink { url } => EventOutcome::Open(parse_link(&url)),
            PlatformEvent::Notification {
                action, payload, ..
            } => match action.as_str() {
                "confirm_all" => EventOutcome::Confirmed(self.confirm_notification(&payload).await),
                "dismiss" => EventOutcome::Nothing,
                _ if payload.is_empty() => EventOutcome::Open(Link::Today),
                _ => EventOutcome::Open(parse_link(&payload)),
            },
            PlatformEvent::Lifecycle { state } if state == "foreground" => {
                // The old connection may be dead after a suspension; the pass re-reads the device zone first.
                self.api.rebuild();
                EventOutcome::Synced(Box::new(self.sync(SyncReason::AppOpen).await))
            }
            PlatformEvent::Lifecycle { .. } => EventOutcome::Nothing,
            PlatformEvent::PhotosChanged => {
                if self.settings().auto_import.enabled {
                    EventOutcome::Synced(Box::new(self.sync(SyncReason::PhotosChanged).await))
                } else {
                    EventOutcome::Nothing
                }
            }
            PlatformEvent::Share { paths } => match self.photos.share(paths, String::new()).await {
                Ok(d) => EventOutcome::Sent(Box::new(d)),
                Err(CaptureError::Empty) => EventOutcome::Nothing,
                Err(e) => EventOutcome::Error(e.to_string()),
            },
            // The UI asks «Сообщить о проблеме?» itself (ADR-0006 §5.4).
            PlatformEvent::Shake => EventOutcome::Nothing,
        }
    }
}

/// The state on this device belongs to the server it was made with ([`KnownServer::url`]): used with another one
/// (the desktop's `--server`, a build with a new default, a data directory copied over) it starts from scratch,
/// the tokens included — they were issued for the other server. State of an app version before ADR-0002 has no
/// stamp: it is the build's server's, and keeps working.
async fn adopt_server_state(platform: &Platform, store: &Store, server: &str) {
    if server.is_empty() {
        return;
    }
    let known = store.load::<KnownServer>();
    if !known.url.is_empty() && !same_server(&known.url, server) {
        log::info!("core: the state on this device is another server's, starting from scratch");
        let _ = platform.secure.delete(KEY_TOKENS.into()).await;
        let _ = platform.secure.delete(KEY_PENDING_LOGIN.into()).await;
        if let Err(e) = store.wipe_server_data() {
            log::warn!("core: the other server's state not wiped: {e}");
        }
    }
    if known.url != server
        && let Err(e) = store.update::<KnownServer, _>(|k| k.url = server.to_string())
    {
        log::warn!("core: the server not recorded: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links() {
        assert_eq!(parse_link("hvatit://inbox"), Link::Inbox);
        assert_eq!(parse_link("hvatit://today/"), Link::Today);
        assert_eq!(parse_link("hvatit://add"), Link::Add);
        assert_eq!(
            parse_link("ru.siriusfrk.hvatit:/link?code=HZ7K-3MQ9"),
            Link::TelegramCode("HZ7K-3MQ9".into())
        );
        assert_eq!(
            parse_link("https://hvatit.siriusfrk.me/link?code=hz7k%203mq9"),
            Link::TelegramCode("hz7k 3mq9".into())
        );
        assert_eq!(
            parse_link("https://hvatit.siriusfrk.me/link"),
            Link::Other("https://hvatit.siriusfrk.me/link".into())
        );
        // The bot's link since the key left the query (internal/bot/applink.go): the fragment form.
        assert_eq!(
            parse_link("https://hvatit.siriusfrk.me/link#code=HZ7K-3MQ9"),
            Link::TelegramCode("HZ7K-3MQ9".into())
        );
        assert_eq!(
            parse_link("https://hvatit.siriusfrk.me/link/#from=bot&code=hz7k%2D3mq9"),
            Link::TelegramCode("hz7k-3mq9".into())
        );
        assert_eq!(
            parse_link("https://hvatit.siriusfrk.me/link#code="),
            Link::Other("https://hvatit.siriusfrk.me/link#code=".into())
        );
        // A query wins over a fragment.
        assert_eq!(
            parse_link("https://hvatit.siriusfrk.me/link?code=AAAA-BBBB#code=CCCC-DDDD"),
            Link::TelegramCode("AAAA-BBBB".into())
        );
        assert_eq!(
            parse_link("https://example.org"),
            Link::Other("https://example.org".into())
        );
    }

    #[test]
    fn join_links_name_the_server_and_the_code() {
        assert_eq!(
            parse_link(
                "ru.siriusfrk.hvatit:/join?server=https%3A%2F%2Fhvatit.example.org&code=k7qm-3xpv-9dna"
            ),
            Link::Join(JoinLink {
                server: "https://hvatit.example.org".into(),
                code: "K7QM-3XPV-9DNA".into(),
            })
        );
        assert_eq!(
            parse_link("https://hvatit.example.org/join#code=K7QM-3XPV-9DNA"),
            Link::Join(JoinLink {
                server: "https://hvatit.example.org".into(),
                code: "K7QM-3XPV-9DNA".into(),
            })
        );
        // The Telegram key's links are not invites.
        assert_eq!(
            parse_link("https://hvatit.siriusfrk.me/link#code=HZ7K-3MQ9"),
            Link::TelegramCode("HZ7K-3MQ9".into())
        );
    }
}
