//! What the core needs from the operating system. One implementation per shell:
//! - phones: `crate::native::NativePlatform` over the JSON bridge of `app/mobile/BRIDGE.md`
//!   (Swift on iOS, Kotlin on Android), built by `hz-mobile`;
//! - desktop and tests: `crate::fake` (files, a fixture photo folder, in-memory health and notifications).
//!
//! Every method is async and object-safe (`BoxFuture`), so the same core runs inside the gpui app and in a
//! headless background task. Types mirror BRIDGE.md one to one (serde field names are the JSON names).

use std::{path::PathBuf, sync::Arc};

use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};

/// Error of a platform call. `code` is one of BRIDGE.md's codes.
#[derive(Debug, Clone, thiserror::Error, Serialize, Deserialize, PartialEq, Eq)]
#[error("{code}: {message}")]
pub struct PlatformError {
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Unavailable,
    Denied,
    Cancelled,
    NotFound,
    InvalidArgs,
    Internal,
}

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            ErrorCode::Unavailable => "unavailable",
            ErrorCode::Denied => "denied",
            ErrorCode::Cancelled => "cancelled",
            ErrorCode::NotFound => "not_found",
            ErrorCode::InvalidArgs => "invalid_args",
            ErrorCode::Internal => "internal",
        };
        f.write_str(s)
    }
}

impl PlatformError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Unavailable, message)
    }
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message)
    }
}

pub type PResult<T> = Result<T, PlatformError>;

/// `app.info`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AppInfo {
    pub platform: String, // ios | android | desktop
    pub os_version: String,
    pub app_version: String,
    pub build: String,
    pub device_model: String,
    #[serde(default)]
    pub flavor: String, // auto | play | ""
    pub locale: String,
    pub timezone: String, // IANA
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub installation_id: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Haptic {
    Light,
    Medium,
    Success,
    Warning,
    Error,
    Selection,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum KeyboardKind {
    Default,
    Number,
    Decimal,
    Email,
}

/// `app.*`: system services that are not a feature of their own.
pub trait System: Send + Sync {
    fn info(&self) -> BoxFuture<'static, PResult<AppInfo>>;
    /// `app.languages`: the device's preferred languages, most wanted first (BCP 47: `en-US`, `ru-RU`), for the
    /// interface's language (ADR-0003). By default the locale of `app.info`.
    fn languages(&self) -> BoxFuture<'static, PResult<Vec<String>>> {
        let info = self.info();
        Box::pin(async move { Ok(vec![info.await?.locale]) })
    }
    /// `app.set_language`: the person's choice in Settings «Язык / Language» and the locale it resolves to, for
    /// the texts the native side writes itself (its errors, the iOS notification action, the Android channels).
    /// Fire and forget; by default nothing (desktop: the process has one language).
    fn set_language(&self, _choice: crate::i18n::LanguageChoice, _locale: crate::i18n::Locale) {}
    fn open_settings(&self) -> BoxFuture<'static, PResult<()>>;
    fn open_url(&self, url: String) -> BoxFuture<'static, PResult<()>>;
    fn share_text(&self, text: String) -> BoxFuture<'static, PResult<()>>;
    fn haptic(&self, kind: Haptic);
    /// Phones only: gpui inputs do not raise the keyboard by themselves on iOS.
    fn keyboard(&self, show: bool, kind: KeyboardKind);
    /// `app.status_bar`: light glyphs (time, battery) over a photo or a dark page. By default nothing.
    fn status_bar(&self, _light: bool) {}
    /// `app.move_to_back` (Android): Back on the first screen puts the app away, as the system's own Back does,
    /// and keeps it running. By default nothing.
    fn to_background(&self) {}
    /// `app.shake` (ADR-0006 §5): shake detection on or off; answers whether this device can detect one at all.
    /// An older native side (or the desktop) has none: `Ok(false)`.
    fn set_shake(&self, _enabled: bool) -> BoxFuture<'static, PResult<bool>> {
        Box::pin(async { Ok(false) })
    }
    /// `app.screenshot` (ADR-0006 §4.2): the system's picture of the app's window as a JPEG in the cache, the
    /// fallback when the UI cannot draw itself offscreen. `unavailable` without one.
    fn screenshot(&self, _max_edge: u32, _quality: f32) -> BoxFuture<'static, PResult<Screenshot>> {
        Box::pin(async { Err(PlatformError::unavailable("no screenshot here")) })
    }
}

/// `app.screenshot`: a JPEG file of the app's window.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Screenshot {
    pub path: PathBuf,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

/// `auth.start`: the Keycloak page in the system browser session; returns the redirect URL with `code`.
pub trait AuthBrowser: Send + Sync {
    /// The redirect URI registered in Keycloak for this shell.
    fn redirect_uri(&self) -> String;
    fn start(&self, url: String) -> BoxFuture<'static, PResult<String>>;
}

/// `secure.*`: Keychain / Android Keystore / a 0600 file on desktop.
pub trait SecureStore: Send + Sync {
    fn get(&self, key: String) -> BoxFuture<'static, PResult<Option<String>>>;
    fn set(&self, key: String, value: String) -> BoxFuture<'static, PResult<()>>;
    fn delete(&self, key: String) -> BoxFuture<'static, PResult<()>>;
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PhotoAccess {
    NotDetermined,
    Denied,
    Restricted,
    Limited,
    Authorized,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PhotoStatus {
    pub status: PhotoAccess,
    /// This build can scan the library without a picker (iOS always; Android only the `auto` flavor).
    pub auto_supported: bool,
    /// `photos.delete` works here: one system confirmation for a whole batch (iOS; Android 11+ of the `auto`
    /// flavor). False on Android 8–10, in the `play` flavor and from a native side older than the op.
    #[serde(default)]
    pub delete_supported: bool,
}

/// One asset for `photos.delete`: its id from `photos.scan` and the scan's `taken_ms`, the fingerprint the native
/// side checks before deleting (an Android MediaStore `_ID` can be reused for another photo after a media database
/// rebuild; an asset whose time differs now comes back as `missing`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteAsset {
    pub id: String,
    pub taken_ms: i64,
}

/// What `photos.delete` did. `deleted`: in Recently Deleted / the trash now. `missing`: the library no longer has
/// it, or it is not the same photo any more (deleted by hand, iCloud gone, outside a limited selection, another
/// `taken_ms`). `kept`: the person kept it for something else (a favourite, edited, in an album), never deleted.
/// `failed`: the platform failed after its dialog could have been shown (never asked about again). `not_shown`:
/// the dialog could not be shown now (no window on screen): nothing was asked, the batch waits for the next
/// foreground. Ids in no list were not touched.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DeleteOutcome {
    #[serde(default)]
    pub deleted: Vec<String>,
    #[serde(default)]
    pub missing: Vec<String>,
    #[serde(default)]
    pub kept: Vec<String>,
    #[serde(default)]
    pub failed: Vec<String>,
    #[serde(default)]
    pub not_shown: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Food,
    Receipt,
    Scale,
    Other,
}

/// One library photo, already classified on the device (`photos.scan`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Asset {
    pub id: String,
    pub taken_ms: i64,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    pub kind: AssetKind,
    #[serde(default)]
    pub score: f32,
    #[serde(default)]
    pub labels: Vec<(String, f32)>,
    #[serde(default)]
    pub screenshot: bool,
    #[serde(default)]
    pub burst: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ScanPage {
    pub assets: Vec<Asset>,
    #[serde(default)]
    pub cursor: String,
    #[serde(default)]
    pub more: bool,
}

/// A JPEG written by the platform into the cache directory (`photos.export`, `photos.pick`, `camera.capture`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExportedImage {
    pub path: PathBuf,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub bytes: u64,
    /// Capture time when known (picker items carry it when the platform exposes EXIF).
    #[serde(default)]
    pub taken_ms: Option<i64>,
}

/// `photos.*` and `camera.capture`.
pub trait PhotoLibrary: Send + Sync {
    fn status(&self) -> BoxFuture<'static, PResult<PhotoStatus>>;
    fn request(&self) -> BoxFuture<'static, PResult<PhotoStatus>>;
    fn manage_limited(&self) -> BoxFuture<'static, PResult<()>>;
    /// Assets created after `since_ms` (or after `cursor` when non-empty), ascending by capture time.
    fn scan(
        &self,
        since_ms: i64,
        limit: u32,
        cursor: String,
    ) -> BoxFuture<'static, PResult<ScanPage>>;
    fn export(
        &self,
        id: String,
        max_edge: u32,
        quality: f32,
    ) -> BoxFuture<'static, PResult<ExportedImage>>;
    fn pick(&self, max: u32) -> BoxFuture<'static, PResult<Vec<ExportedImage>>>;
    fn capture(&self) -> BoxFuture<'static, PResult<ExportedImage>>;
    /// `photos.delete`: moves these library assets to Recently Deleted (iOS) / the trash (Android 11+) after ONE
    /// system confirmation for all of them. `cancelled` = the person said no; `unavailable` = not on this
    /// device; any error comes before a dialog (after one, the answer is [`DeleteOutcome::failed`]). Only ever
    /// called with photos of confirmed meals (`crate::photos::cleanup`).
    fn delete(&self, assets: Vec<DeleteAsset>) -> BoxFuture<'static, PResult<DeleteOutcome>> {
        let _ = assets;
        Box::pin(async {
            Err(PlatformError::unavailable(t!(
                "Удалять фото из галереи здесь нельзя",
                "Photos can't be deleted from the gallery here"
            )))
        })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct HealthStatus {
    pub available: bool,
    #[serde(default)]
    pub needs_install: bool,
    #[serde(default)]
    pub requested: bool,
}

/// What to ask for: write `nutrition`, `water`; read `weight`, `workouts`, `steps`, `active_energy`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct HealthScopes {
    pub write: Vec<String>,
    pub read: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct HealthGrant {
    #[serde(default)]
    pub granted_write: Vec<String>,
    #[serde(default)]
    pub granted_read: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HealthMeal {
    pub sync_id: String, // hvatit:meal:<id>
    pub version: i64,    // Meal.change_seq
    pub at_ms: i64,
    pub name: String,
    pub meal_type: String, // breakfast | lunch | dinner | snack | unknown
    pub kcal: f64,
    pub protein_g: f64,
    pub fat_g: f64,
    pub carbs_g: f64,
    pub fiber_g: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HealthWater {
    pub sync_id: String, // hvatit:water:<id>
    pub version: i64,
    pub at_ms: i64,
    pub ml: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WeightSample {
    pub id: String,
    pub at_ms: i64,
    pub kg: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Workout {
    pub id: String,
    pub start_ms: i64,
    pub end_ms: i64,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub active_kcal: f64,
    #[serde(default)]
    pub distance_km: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DailyActivity {
    pub date: String, // YYYY-MM-DD local
    #[serde(default)]
    pub steps: i32,
    #[serde(default)]
    pub active_kcal: i32,
}

/// `health.*`: Apple Health / Health Connect.
pub trait HealthStore: Send + Sync {
    fn status(&self) -> BoxFuture<'static, PResult<HealthStatus>>;
    fn request(&self, scopes: HealthScopes) -> BoxFuture<'static, PResult<HealthGrant>>;
    fn write_meals(&self, meals: Vec<HealthMeal>) -> BoxFuture<'static, PResult<u32>>;
    fn delete_meals(&self, sync_ids: Vec<String>) -> BoxFuture<'static, PResult<u32>>;
    fn write_water(&self, items: Vec<HealthWater>) -> BoxFuture<'static, PResult<u32>>;
    fn delete_water(&self, sync_ids: Vec<String>) -> BoxFuture<'static, PResult<u32>>;
    fn read_weights(&self, since_ms: i64) -> BoxFuture<'static, PResult<Vec<WeightSample>>>;
    fn read_workouts(&self, since_ms: i64) -> BoxFuture<'static, PResult<Vec<Workout>>>;
    fn read_daily(&self, days: u32) -> BoxFuture<'static, PResult<Vec<DailyActivity>>>;
    fn open(&self) -> BoxFuture<'static, PResult<()>>;
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NotifyAccess {
    NotDetermined,
    Denied,
    Authorized,
    Provisional,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum NotifyCategory {
    Reminder,
    Drafts,
    Summary,
    Water,
    Weight,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LocalNotification {
    pub id: String,
    pub at_ms: i64,
    pub title: String,
    pub body: String,
    pub category: NotifyCategory,
    #[serde(default)]
    pub payload: String, // hvatit://inbox, hvatit://today, …
    #[serde(default)]
    pub thread: String,
}

/// `notify.*`.
pub trait Notifier: Send + Sync {
    fn status(&self) -> BoxFuture<'static, PResult<NotifyAccess>>;
    fn request(&self) -> BoxFuture<'static, PResult<NotifyAccess>>;
    /// Replaces every pending notification scheduled before.
    fn schedule(&self, items: Vec<LocalNotification>) -> BoxFuture<'static, PResult<u32>>;
    fn show(&self, item: LocalNotification) -> BoxFuture<'static, PResult<()>>;
    fn cancel_all(&self) -> BoxFuture<'static, PResult<()>>;
    fn badge(&self, count: u32) -> BoxFuture<'static, PResult<()>>;
}

/// `bg.*`.
pub trait BackgroundScheduler: Send + Sync {
    fn schedule(&self, refresh_after_ms: i64, processing: bool) -> BoxFuture<'static, PResult<()>>;
    fn cancel(&self) -> BoxFuture<'static, PResult<()>>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Recording {
    pub path: PathBuf,
    pub mime: String,
    pub duration_ms: u64,
}

/// `audio.*`: voice input (the server transcribes with whisper).
pub trait AudioRecorder: Send + Sync {
    fn start(&self) -> BoxFuture<'static, PResult<()>>;
    fn stop(&self) -> BoxFuture<'static, PResult<Recording>>;
    fn cancel(&self) -> BoxFuture<'static, PResult<()>>;
    fn level(&self) -> f32;
}

/// Events from the platform (BRIDGE.md "Events").
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PlatformEvent {
    Deeplink {
        url: String,
    },
    Notification {
        id: String,
        #[serde(default)]
        payload: String,
        #[serde(default)]
        action: String, // open | confirm_all | dismiss
    },
    AuthRedirect {
        url: String,
    },
    PhotosChanged,
    Lifecycle {
        state: String,
    }, // foreground | background
    Share {
        paths: Vec<PathBuf>,
    },
    /// The phone was shaken while the app was in front and `app.shake` is on (ADR-0006 §5).
    Shake,
}

/// Every OS service the core and the UI use. Built once by the shell.
#[derive(Clone)]
pub struct Platform {
    pub system: Arc<dyn System>,
    pub auth: Arc<dyn AuthBrowser>,
    pub secure: Arc<dyn SecureStore>,
    pub photos: Arc<dyn PhotoLibrary>,
    pub health: Arc<dyn HealthStore>,
    pub notifier: Arc<dyn Notifier>,
    pub background: Arc<dyn BackgroundScheduler>,
    pub audio: Arc<dyn AudioRecorder>,
    /// Platform events; the shell feeds it, the app subscribes (`crate::events`).
    pub events: crate::events::EventBus,
    /// The API server, e.g. `https://hvatit.siriusfrk.me` (overridable in debug builds).
    pub server: String,
}
