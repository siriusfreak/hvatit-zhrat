//! «Сообщить о проблеме» (docs/app/ADR-0006-feedback-and-tour.md): what a report is on the device, what it
//! attaches about the app, and the queue that sends it.
//!
//! - [`Diagnostics`]: the app version, the phone, the server, the account, the screen, the queues and the newest
//!   lines of [`crate::diag`]; [`Diagnostics::fields`] and [`Diagnostics::preview`] are exactly what the sheet
//!   shows and [`Diagnostics::to_pb`] sends. Nothing of the person's diary is in it (§3.1).
//! - [`Outbox`] (`feedback.json`): reports waiting for a network, a screenshot as a file in [`shot_dir`]. [`flush`]
//!   sends them through a [`Remote`] (the API, a fake in the tests); `SubmitFeedback` is idempotent by
//!   `client_feedback_id`, so a repeat after a lost answer makes no second report.
//! - A server without the service answers UNIMPLEMENTED: the report leaves the queue as [`Flushed::unsupported`]
//!   (the UI offers the support contact with its text); the limit of 10 a day and a refused text leave it with the
//!   server's words; offline and hiccups keep it.

use std::path::{Path, PathBuf};

use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};

use crate::{
    api::{ApiError, Code},
    diag, pb,
    platform::AppInfo,
    storage::{StateFile, Store},
    time,
};

/// The longest text (characters after trimming, §1.2).
pub const MAX_TEXT: usize = 4000;
/// The sheet's counter shows from here.
pub const COUNTER_FROM: usize = 3500;
/// The largest screenshot the server takes.
pub const MAX_SHOT_BYTES: usize = 2 << 20;
/// The screenshot's long side as the app makes it (the server allows 4096).
pub const SHOT_EDGE: u32 = 2048;
/// JPEG quality of the screenshot.
pub const SHOT_QUALITY: f32 = 0.8;
/// The diagnostics as sent are at most this big (protobuf): the oldest log lines go first, as the server drops them
/// (it keeps 64 KB of JSON), so a report with a screenshot near [`MAX_SHOT_BYTES`] stays under its request cap.
pub const MAX_WIRE_DIAGNOSTICS: usize = 96 << 10;
/// A report that failed this many times for reasons of its own is dropped.
pub const MAX_ATTEMPTS: u32 = 8;

/// «Ошибка · Идея · Другое».
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Bug,
    Idea,
    Other,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Bug, Kind::Idea, Kind::Other];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Bug => t!("Ошибка", "Bug"),
            Kind::Idea => t!("Идея", "Idea"),
            Kind::Other => t!("Другое", "Other"),
        }
    }

    pub fn to_pb(self) -> i32 {
        (match self {
            Kind::Bug => pb::FeedbackKind::Bug,
            Kind::Idea => pb::FeedbackKind::Idea,
            Kind::Other => pb::FeedbackKind::Other,
        }) as i32
    }

    pub fn from_pb(v: i32) -> Self {
        match pb::FeedbackKind::try_from(v).unwrap_or(pb::FeedbackKind::Unspecified) {
            pb::FeedbackKind::Bug => Kind::Bug,
            pb::FeedbackKind::Idea => Kind::Idea,
            _ => Kind::Other,
        }
    }
}

/// Where the sheet was opened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    Settings,
    Shake,
}

impl Source {
    pub fn to_pb(self) -> i32 {
        (match self {
            Source::Settings => pb::FeedbackSource::Settings,
            Source::Shake => pb::FeedbackSource::Shake,
        }) as i32
    }

    pub fn from_pb(v: i32) -> Option<Self> {
        match pb::FeedbackSource::try_from(v).unwrap_or(pb::FeedbackSource::Unspecified) {
            pb::FeedbackSource::Settings => Some(Source::Settings),
            pb::FeedbackSource::Shake => Some(Source::Shake),
            pb::FeedbackSource::Unspecified => None,
        }
    }
}

/// What an administrator did with a report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    New,
    Seen,
    Done,
}

impl Status {
    pub fn to_pb(self) -> i32 {
        (match self {
            Status::New => pb::FeedbackStatus::New,
            Status::Seen => pb::FeedbackStatus::Seen,
            Status::Done => pb::FeedbackStatus::Done,
        }) as i32
    }

    pub fn from_pb(v: i32) -> Self {
        match pb::FeedbackStatus::try_from(v).unwrap_or(pb::FeedbackStatus::Unspecified) {
            pb::FeedbackStatus::Seen => Status::Seen,
            pb::FeedbackStatus::Done => Status::Done,
            _ => Status::New,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Status::New => t!("новый", "new"),
            Status::Seen => t!("просмотрен", "seen"),
            Status::Done => t!("готово", "done"),
        }
    }
}

/// The text as it is sent: trimmed, 1..[`MAX_TEXT`] characters; otherwise the sheet's words.
pub fn check_text(text: &str) -> Result<String, &'static str> {
    let t = text.trim();
    if t.is_empty() {
        return Err(t!("Напиши, что случилось", "Tell what happened"));
    }
    if t.chars().count() > MAX_TEXT {
        return Err(t!("Не длиннее 4000 знаков", "4000 characters at most"));
    }
    Ok(t.to_string())
}

/// The server an app talks to as a report names it: scheme, host and port; no login, path or query.
pub fn server_origin(url: &str) -> String {
    match url::Url::parse(url.trim()) {
        Ok(u) => match u.host_str() {
            Some(h) => match u.port() {
                Some(p) => format!("{}://{h}:{p}", u.scheme()),
                None => format!("{}://{h}", u.scheme()),
            },
            None => String::new(),
        },
        Err(_) => String::new(),
    }
}

/// A route path with its ids left out: `/inbox/draft/102` → `/inbox/draft/:id`.
pub fn screen_without_ids(path: &str) -> String {
    path.split('/')
        .map(|p| {
            if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit() || c == '-') {
                ":id"
            } else {
                p
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// What a report attaches about the app (`FeedbackDiagnostics`, §3.1).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Diagnostics {
    pub app_version: String,
    pub build: String,
    /// `ios` | `android` | `desktop`.
    pub platform: String,
    pub os_version: String,
    pub device_model: String,
    pub flavor: String,
    /// The interface's language.
    pub locale: String,
    pub device_locale: String,
    pub timezone: String,
    pub server_url: String,
    pub user_id: i64,
    pub api_revision: i32,
    pub screen: String,
    pub online: bool,
    pub queued_writes: i32,
    pub queued_uploads: i32,
    pub last_sync_ms: Option<i64>,
    pub log: Vec<diag::Line>,
    pub log_dropped: i32,
}

/// What the app knows besides `app.info` when the sheet opens.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Context {
    pub server_url: String,
    pub user_id: i64,
    pub screen: String,
    pub online: bool,
    pub queued_writes: i32,
    pub queued_uploads: i32,
    pub last_sync_ms: Option<i64>,
}

impl Diagnostics {
    /// The app's details now, with the newest [`diag::SEND`] lines of its log (scrubbed once more).
    pub fn collect(info: &AppInfo, ctx: &Context) -> Self {
        let (lines, dropped) = diag::snapshot(diag::SEND);
        Self::with_log(info, ctx, lines, dropped)
    }

    /// The same with a given log (the mock, the tests).
    pub fn with_log(info: &AppInfo, ctx: &Context, lines: Vec<diag::Line>, dropped: u32) -> Self {
        let mut dropped = dropped as i32;
        let mut log = vec![];
        for mut l in lines {
            match diag::scrub(&l.message) {
                Some(m) => {
                    l.message = m;
                    log.push(l);
                }
                None => dropped += 1,
            }
        }
        Self {
            app_version: info.app_version.clone(),
            build: info.build.clone(),
            platform: info.platform.clone(),
            os_version: info.os_version.clone(),
            device_model: info.device_model.clone(),
            flavor: info.flavor.clone(),
            locale: crate::i18n::current().code().to_string(),
            device_locale: info.locale.clone(),
            timezone: info.timezone.clone(),
            server_url: server_origin(&ctx.server_url),
            user_id: ctx.user_id,
            api_revision: crate::API_REVISION,
            screen: screen_without_ids(&ctx.screen),
            online: ctx.online,
            queued_writes: ctx.queued_writes,
            queued_uploads: ctx.queued_uploads,
            last_sync_ms: ctx.last_sync_ms,
            log,
            log_dropped: dropped,
        }
    }

    pub fn to_pb(&self) -> pb::FeedbackDiagnostics {
        let platform = match self.platform.as_str() {
            "ios" => pb::Platform::Ios,
            "android" => pb::Platform::Android,
            "desktop" => pb::Platform::Desktop,
            _ => pb::Platform::Unspecified,
        };
        pb::FeedbackDiagnostics {
            app_version: self.app_version.clone(),
            build: self.build.clone(),
            platform: platform as i32,
            os_version: self.os_version.clone(),
            device_model: self.device_model.clone(),
            flavor: self.flavor.clone(),
            locale: self.locale.clone(),
            device_locale: self.device_locale.clone(),
            timezone: self.timezone.clone(),
            server_url: self.server_url.clone(),
            user_id: self.user_id,
            api_revision: self.api_revision,
            screen: self.screen.clone(),
            online: self.online,
            queued_writes: self.queued_writes,
            queued_uploads: self.queued_uploads,
            last_sync_at: self.last_sync_ms.map(time::to_proto),
            log: self
                .log
                .iter()
                .map(|l| pb::FeedbackLogLine {
                    at: Some(time::to_proto(l.at_ms)),
                    level: l.level.clone(),
                    target: l.target.clone(),
                    message: l.message.clone(),
                })
                .collect(),
            log_dropped: self.log_dropped,
        }
    }

    pub fn from_pb(d: &pb::FeedbackDiagnostics) -> Self {
        let platform = match pb::Platform::try_from(d.platform).unwrap_or(pb::Platform::Unspecified)
        {
            pb::Platform::Ios => "ios",
            pb::Platform::Android => "android",
            pb::Platform::Desktop => "desktop",
            pb::Platform::Unspecified => "",
        };
        Self {
            app_version: d.app_version.clone(),
            build: d.build.clone(),
            platform: platform.into(),
            os_version: d.os_version.clone(),
            device_model: d.device_model.clone(),
            flavor: d.flavor.clone(),
            locale: d.locale.clone(),
            device_locale: d.device_locale.clone(),
            timezone: d.timezone.clone(),
            server_url: d.server_url.clone(),
            user_id: d.user_id,
            api_revision: d.api_revision,
            screen: d.screen.clone(),
            online: d.online,
            queued_writes: d.queued_writes,
            queued_uploads: d.queued_uploads,
            last_sync_ms: time::opt_ms(&d.last_sync_at),
            log: d
                .log
                .iter()
                .map(|l| diag::Line {
                    at_ms: l.at.as_ref().map(time::from_proto).unwrap_or(0),
                    level: l.level.clone(),
                    target: l.target.clone(),
                    message: l.message.clone(),
                })
                .collect(),
            log_dropped: d.log_dropped,
        }
    }

    /// «iOS 27.2», «Android 16 (API 36)».
    pub fn os_line(&self) -> String {
        let os = match self.platform.as_str() {
            "ios" => "iOS",
            "android" => "Android",
            "desktop" => "macOS",
            _ => "",
        };
        let v = self.os_version.trim();
        let v = v.strip_prefix("Android ").unwrap_or(v);
        match (os.is_empty(), v.is_empty()) {
            (true, _) => v.to_string(),
            (false, true) => os.to_string(),
            (false, false) => format!("{os} {v}"),
        }
    }

    /// «1.0.0 (42)».
    pub fn version_line(&self) -> String {
        match (self.app_version.is_empty(), self.build.is_empty()) {
            (true, _) => String::new(),
            (false, true) => self.app_version.clone(),
            (false, false) => format!("{} ({})", self.app_version, self.build),
        }
    }

    /// The pairs of the preview and of the admin's report (§3.1), in the person's language; empty ones left out.
    pub fn fields(&self) -> Vec<(&'static str, String)> {
        let mut v: Vec<(&'static str, String)> = vec![
            (t!("Версия", "Version"), self.version_line()),
            (t!("Система", "System"), self.os_line()),
            (t!("Телефон", "Device"), self.device_model.clone()),
            (t!("Сборка", "Flavor"), self.flavor.clone()),
            (
                t!("Язык", "Language"),
                match (self.locale.is_empty(), self.device_locale.is_empty()) {
                    (false, false) => format!("{} · {}", self.locale, self.device_locale),
                    (false, true) => self.locale.clone(),
                    _ => self.device_locale.clone(),
                },
            ),
            (t!("Часовой пояс", "Time zone"), self.timezone.clone()),
            (t!("Сервер", "Server"), self.server_url.clone()),
            (
                t!("Аккаунт", "Account"),
                if self.user_id != 0 {
                    format!("id {}", self.user_id)
                } else {
                    String::new()
                },
            ),
            (t!("Экран", "Screen"), self.screen.clone()),
            (
                t!("Связь", "Connection"),
                if self.online {
                    t!("есть", "online").to_string()
                } else {
                    t!("нет", "offline").to_string()
                },
            ),
            (
                t!("Очередь", "Queue"),
                tf!(
                    "записей {}, фото {}",
                    "writes {}, photos {}",
                    self.queued_writes,
                    self.queued_uploads
                ),
            ),
        ];
        if let Some(ms) = self.last_sync_ms {
            v.push((t!("Последний ответ", "Last answer"), stamp(ms)));
        }
        v.push((
            t!("Журнал", "Log"),
            if self.log_dropped > 0 {
                tf!(
                    "{} строк, убрано {}",
                    "{} lines, {} left out",
                    self.log.len(),
                    self.log_dropped
                )
            } else {
                tf!("{} строк", "{} lines", self.log.len())
            },
        ));
        v.retain(|(_, value)| !value.trim().is_empty());
        v
    }

    /// One line of the log as the preview shows it: `14:05:12 warn hz_core::sync: …`.
    pub fn log_line(l: &diag::Line) -> String {
        let level = match l.level.as_str() {
            "error" => "E",
            "warn" => "W",
            _ => "I",
        };
        format!("{} {level} {}: {}", clock(l.at_ms), l.target, l.message)
    }

    /// The whole of it as text («Скопировать сведения», the clipboard when the server has no reports).
    pub fn preview(&self) -> String {
        let mut s = String::new();
        for (k, v) in self.fields() {
            s.push_str(&format!("{k}: {v}\n"));
        }
        for l in &self.log {
            s.push_str(&Self::log_line(l));
            s.push('\n');
        }
        s
    }
}

/// «2026-12-29 14:05» in UTC (a report is read on another phone, in another zone).
fn stamp(ms: i64) -> String {
    let ts = jiff::Timestamp::from_millisecond(ms).unwrap_or_default();
    ts.strftime("%Y-%m-%d %H:%M UTC").to_string()
}

fn clock(ms: i64) -> String {
    let ts = jiff::Timestamp::from_millisecond(ms).unwrap_or_default();
    ts.strftime("%H:%M:%S").to_string()
}

/// A screenshot the sheet holds: a JPEG or PNG file in [`shot_dir`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Shot {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
}

/// The folder of the screenshots of the sheet and of the queued reports.
pub fn shot_dir(store: &Store) -> PathBuf {
    store.dir().join("feedback")
}

/// The folder of the screenshots of other people's reports an administrator opened (S47, S47b). They live for
/// one run of one session: [`clear_admin_shots`] at every start and sign-out, and [`Store::wipe_user_data`].
pub fn admin_dir(store: &Store) -> PathBuf {
    store.dir().join("feedback-admin")
}

/// A new file for a downloaded screenshot of report `id` at `edge`: a new name every time (an image cache keyed
/// by the path never shows another server's or an older screenshot of the same id).
pub fn admin_shot_path(store: &Store, id: i64, edge: u32, png: bool) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let ext = if png { "png" } else { "jpg" };
    admin_dir(store).join(format!("{id}-{edge}-{}-{n}.{ext}", std::process::id()))
}

/// Removes every downloaded screenshot of other people's reports.
pub fn clear_admin_shots(store: &Store) {
    match std::fs::remove_dir_all(admin_dir(store)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            log::warn!("feedback: the admin's screenshots were not removed: {e}")
        }
        _ => {}
    }
}

/// Keeps a screenshot (`bytes` of a JPEG or PNG) as `<uuid>.<ext>` in [`shot_dir`].
pub fn keep_shot(store: &Store, bytes: &[u8], width: u32, height: u32) -> std::io::Result<Shot> {
    let dir = shot_dir(store);
    std::fs::create_dir_all(&dir)?;
    let ext = if crate::photos::sniff_mime(bytes) == "image/png" {
        "png"
    } else {
        "jpg"
    };
    let path = dir.join(format!("{}.{ext}", uuid::Uuid::new_v4()));
    std::fs::write(&path, bytes)?;
    Ok(Shot {
        path,
        width,
        height,
    })
}

/// Moves a screenshot the system made (`app.screenshot`, a file in the cache) into [`shot_dir`].
pub fn adopt_shot(store: &Store, from: &Path, width: u32, height: u32) -> std::io::Result<Shot> {
    let bytes = std::fs::read(from)?;
    let shot = keep_shot(store, &bytes, width, height)?;
    let _ = std::fs::remove_file(from);
    Ok(shot)
}

/// A report waiting for the network.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Queued {
    pub client_id: String,
    pub kind: Kind,
    pub source: Source,
    pub text: String,
    /// None: the person left the details out.
    pub diagnostics: Option<Diagnostics>,
    pub shot: Option<Shot>,
    pub created_ms: i64,
    pub attempts: u32,
    pub last_error: String,
}

impl Queued {
    pub fn new(
        kind: Kind,
        source: Source,
        text: String,
        diagnostics: Option<Diagnostics>,
        shot: Option<Shot>,
    ) -> Self {
        Self {
            client_id: uuid::Uuid::new_v4().to_string(),
            kind,
            source,
            text,
            diagnostics,
            shot,
            created_ms: time::now_ms(),
            attempts: 0,
            last_error: String::new(),
        }
    }

    /// The request: the screenshot read from its file (gone or too big: sent without it).
    pub fn request(&self) -> pb::SubmitFeedbackRequest {
        let (screenshot, mime) = match self.shot.as_ref().map(|s| std::fs::read(&s.path)) {
            Some(Ok(b)) if !b.is_empty() && b.len() <= MAX_SHOT_BYTES => {
                let mime = crate::photos::sniff_mime(&b).to_string();
                (b, mime)
            }
            Some(Ok(b)) if !b.is_empty() => {
                log::warn!(
                    "feedback: the screenshot is {} KB, sent without it",
                    b.len() / 1024
                );
                (vec![], String::new())
            }
            Some(Err(e)) => {
                log::warn!("feedback: the screenshot is unreadable: {e}");
                (vec![], String::new())
            }
            _ => (vec![], String::new()),
        };
        pb::SubmitFeedbackRequest {
            client_feedback_id: self.client_id.clone(),
            kind: self.kind.to_pb(),
            text: self.text.clone(),
            diagnostics: self.diagnostics.as_ref().map(|d| bounded(d.to_pb())),
            screenshot: screenshot.into(),
            screenshot_mime: mime,
            source: self.source.to_pb(),
            created_at: Some(time::to_proto(self.created_ms)),
        }
    }
}

/// `feedback.json`: the reports not sent yet, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Outbox {
    pub items: Vec<Queued>,
}

impl StateFile for Outbox {
    const NAME: &'static str = "feedback";
}

impl Outbox {
    /// Files of the queue (the sweep of [`shot_dir`] leaves them).
    pub fn files(&self) -> Vec<PathBuf> {
        self.items
            .iter()
            .filter_map(|q| q.shot.as_ref().map(|s| s.path.clone()))
            .collect()
    }
}

/// What the device asks the server for (the API; a fake in the tests).
pub trait Remote: Send + Sync {
    fn submit(
        &self,
        req: pb::SubmitFeedbackRequest,
    ) -> BoxFuture<'static, Result<pb::SubmitFeedbackResponse, ApiError>>;
}

impl Remote for crate::api::Api {
    fn submit(
        &self,
        req: pb::SubmitFeedbackRequest,
    ) -> BoxFuture<'static, Result<pb::SubmitFeedbackResponse, ApiError>> {
        let api = self.clone();
        // A screenshot is up to 2 MB: the upload's time, not the 20 s of a unary call.
        Box::pin(async move {
            api.upload(
                req,
                |c, r| async move { c.feedback().submit_feedback(r).await },
            )
            .await
        })
    }
}

/// One report sent.
#[derive(Clone, Debug, PartialEq)]
pub struct Sent {
    pub client_id: String,
    pub feedback_id: i64,
    pub duplicate: bool,
}

/// One report that left the queue without going in.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    pub client_id: String,
    /// The server's words (the limit of 10 a day, a text it did not take).
    pub message: String,
    /// The report's text (the UI keeps it for the person: the clipboard, the contact).
    pub text: String,
}

/// The diagnostics within [`MAX_WIRE_DIAGNOSTICS`]: the oldest log lines are left out (and counted).
fn bounded(mut d: pb::FeedbackDiagnostics) -> pb::FeedbackDiagnostics {
    use prost::Message as _;
    let mut cut = 0;
    while d.encoded_len() > MAX_WIRE_DIAGNOSTICS && !d.log.is_empty() {
        d.log.remove(0);
        cut += 1;
    }
    d.log_dropped = d.log_dropped.saturating_add(cut);
    d
}

/// What a [`flush`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flushed {
    pub sent: Vec<Sent>,
    pub refused: Vec<Refused>,
    /// The server has no `FeedbackService` (UNIMPLEMENTED): the reports left the queue.
    pub unsupported: Vec<Refused>,
    /// The queue stopped here: offline, a hiccup.
    pub stopped: Option<ApiError>,
    /// Reports still waiting.
    pub waiting: usize,
}

/// A report that cannot go through as it is.
fn refused_for_good(e: &ApiError) -> bool {
    matches!(
        e.code,
        Code::InvalidArgument
            | Code::NotFound
            | Code::AlreadyExists
            | Code::OutOfRange
            | Code::PermissionDenied
            | Code::FailedPrecondition
    ) || (e.code == Code::ResourceExhausted && e.has_reason(pb::Reason::Limit))
}

/// Adds a report to the queue.
pub fn enqueue(store: &Store, q: Queued) -> std::io::Result<()> {
    store.update::<Outbox, _>(|o| {
        if !o.items.iter().any(|i| i.client_id == q.client_id) {
            o.items.push(q);
        }
    })
}

fn remove(store: &Store, client_id: &str) {
    let gone = store
        .update::<Outbox, _>(|o| {
            let i = o.items.iter().position(|q| q.client_id == client_id)?;
            Some(o.items.remove(i))
        })
        .ok()
        .flatten();
    if let Some(s) = gone.and_then(|q| q.shot) {
        let _ = std::fs::remove_file(s.path);
    }
}

/// Sends the queue in order; stops at the first report that has to wait.
pub async fn flush(remote: &dyn Remote, store: &Store) -> Flushed {
    let mut out = Flushed::default();
    loop {
        let outbox: Outbox = store.load();
        let Some(q) = outbox.items.first().cloned() else {
            break;
        };
        match remote.submit(q.request()).await {
            Ok(r) => {
                log::info!(
                    "feedback: report {} sent{}",
                    r.feedback_id,
                    if r.duplicate { " (a repeat)" } else { "" }
                );
                remove(store, &q.client_id);
                out.sent.push(Sent {
                    client_id: q.client_id,
                    feedback_id: r.feedback_id,
                    duplicate: r.duplicate,
                });
            }
            Err(e) if e.code == Code::Unimplemented => {
                log::info!("feedback: the server takes no reports");
                remove(store, &q.client_id);
                out.unsupported.push(Refused {
                    client_id: q.client_id,
                    message: e.message,
                    text: q.text,
                });
            }
            Err(e) if refused_for_good(&e) => {
                log::warn!("feedback: a report refused ({:?})", e.code);
                remove(store, &q.client_id);
                out.refused.push(Refused {
                    client_id: q.client_id,
                    message: e.message,
                    text: q.text,
                });
            }
            Err(e) => {
                let counted = !e.is_offline() && !e.is_unauthenticated();
                let gave_up = store
                    .update::<Outbox, _>(|o| {
                        let Some(first) = o.items.first_mut() else {
                            return false;
                        };
                        if first.client_id != q.client_id {
                            return false;
                        }
                        if counted {
                            first.attempts += 1;
                        }
                        first.last_error = e.message.clone();
                        first.attempts >= MAX_ATTEMPTS
                    })
                    .unwrap_or(false);
                if gave_up {
                    remove(store, &q.client_id);
                    out.refused.push(Refused {
                        client_id: q.client_id,
                        message: e.message.clone(),
                        text: q.text,
                    });
                    continue;
                }
                out.stopped = Some(e);
                break;
            }
        }
    }
    out.waiting = store.load::<Outbox>().items.len();
    sweep(store);
    out
}

/// Screenshots of sheets closed without sending: an hour later they go, unless a queued report carries them.
pub fn sweep(store: &Store) {
    let Ok(dir) = std::fs::read_dir(shot_dir(store)) else {
        return;
    };
    let keep = store.load::<Outbox>().files();
    let hour = std::time::Duration::from_secs(3600);
    for e in dir.flatten() {
        let path = e.path();
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > hour);
        if old && !keep.contains(&path) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A report as the administrator reads it (S47 / S47b).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub id: i64,
    pub received_ms: i64,
    pub created_ms: Option<i64>,
    pub user_id: i64,
    pub display_name: String,
    pub username: String,
    pub kind: Kind,
    pub source: Option<Source>,
    pub text: String,
    pub diagnostics: Option<Diagnostics>,
    pub has_screenshot: bool,
    pub screenshot_width: i32,
    pub screenshot_height: i32,
    pub status: Status,
    pub status_ms: Option<i64>,
    pub status_by: i64,
}

impl Report {
    pub fn from_pb(r: &pb::FeedbackReport) -> Self {
        Self {
            id: r.id,
            received_ms: r.received_at.as_ref().map(time::from_proto).unwrap_or(0),
            created_ms: time::opt_ms(&r.created_at),
            user_id: r.user_id,
            display_name: r.display_name.trim().to_string(),
            username: r.username.trim().trim_start_matches('@').to_string(),
            kind: Kind::from_pb(r.kind),
            source: Source::from_pb(r.source),
            text: r.text.clone(),
            diagnostics: r.diagnostics.as_ref().map(Diagnostics::from_pb),
            has_screenshot: r.has_screenshot,
            screenshot_width: r.screenshot_width,
            screenshot_height: r.screenshot_height,
            status: Status::from_pb(r.status),
            status_ms: time::opt_ms(&r.status_at),
            status_by: r.status_by_user_id,
        }
    }

    /// The author as the list names them: the name, else @username, else «id 412».
    pub fn author(&self) -> String {
        if !self.display_name.is_empty() {
            self.display_name.clone()
        } else if !self.username.is_empty() {
            format!("@{}", self.username)
        } else {
            format!("id {}", self.user_id)
        }
    }

    /// `https://t.me/<username>` when the author has a Telegram name (S47b «Написать в Telegram»).
    pub fn telegram_url(&self) -> Option<String> {
        let u = &self.username;
        (!u.is_empty() && u.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
            .then(|| format!("https://t.me/{u}"))
    }
}

#[cfg(test)]
mod tests;
