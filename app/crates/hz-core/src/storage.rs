//! Small JSON state files in the app's data directory (`AppInfo.data_dir`): settings, the photo upload queue,
//! the scan cursor, the group→draft map, notified drafts, the Health sync state, and caches of the last
//! `GetDay` / `ListDrafts` / `GetMe` for display without a network.
//!
//! Every file is one serde type implementing [`StateFile`]. Writes are atomic (temp file, fsync, rename,
//! directory fsync). Reads are lenient: every struct is `#[serde(default)]` and unknown fields are ignored, so a
//! file written by an older or newer app version loads; the file's `version` (added on save) is handed to
//! [`StateFile::migrate`]. A file that does not parse is moved aside as `<name>.json.corrupt` and replaced by
//! its default: these files only cache what the server and the photo library know (client ids are derived
//! deterministically, see `photos`), so losing one costs a re-scan, never a duplicate.
//!
//! Read-modify-write goes through [`Store::update`], serialized per file within the process (the UI and a
//! background run may share a process).
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use base64::Engine as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned};

use crate::{
    pb,
    platform::{AssetKind, HealthGrant, HealthScopes},
    server::AuthMode,
};

/// One JSON file of state.
pub trait StateFile: Serialize + DeserializeOwned + Default + Send + 'static {
    /// File stem: `<data_dir>/<NAME>.json`.
    const NAME: &'static str;
    /// Bumped when a field changes meaning; `migrate` gets the version the file was written with (0 = none).
    const VERSION: u32 = 1;
    /// Belongs to the signed-in person: removed by [`Store::wipe_user_data`] on logout.
    const USER_DATA: bool = true;
    fn migrate(&mut self, _from: u32) {}
}

/// The data directory.
#[derive(Clone, Debug)]
pub struct Store {
    dir: Arc<PathBuf>,
}

fn lock_for(path: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let mut map = LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    map.entry(path.to_path_buf()).or_default().clone()
}

impl Store {
    pub fn open(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        Ok(Self { dir: Arc::new(dir) })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path_of(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.json"))
    }

    /// The file's value, or its default when it is missing or unreadable (logged).
    pub fn load<T: StateFile>(&self) -> T {
        let path = self.path_of(T::NAME);
        let lock = lock_for(&path);
        let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        load_unlocked(&path)
    }

    pub fn save<T: StateFile>(&self, value: &T) -> io::Result<()> {
        let path = self.path_of(T::NAME);
        let lock = lock_for(&path);
        let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        save_unlocked(&path, value)
    }

    /// Load, change, save, under the file's lock. The closure must not block.
    pub fn update<T: StateFile, R>(&self, f: impl FnOnce(&mut T) -> R) -> io::Result<R> {
        let path = self.path_of(T::NAME);
        let lock = lock_for(&path);
        let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut value: T = load_unlocked(&path);
        let out = f(&mut value);
        save_unlocked(&path, &value)?;
        Ok(out)
    }

    /// [`Store::update`] that writes only when the closure changed the value: a write is a temp file, an fsync
    /// and a directory fsync (milliseconds on a phone), too much for something that usually changes nothing (a
    /// draft event that repeats what the group map already knows).
    pub fn update_changed<T: StateFile + Clone + PartialEq, R>(
        &self,
        f: impl FnOnce(&mut T) -> R,
    ) -> io::Result<R> {
        let path = self.path_of(T::NAME);
        let lock = lock_for(&path);
        let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut value: T = load_unlocked(&path);
        let before = value.clone();
        let out = f(&mut value);
        if value != before {
            save_unlocked(&path, &value)?;
        }
        Ok(out)
    }

    pub fn remove<T: StateFile>(&self) -> io::Result<()> {
        let path = self.path_of(T::NAME);
        let lock = lock_for(&path);
        let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Everything of the signed-in person: the queue and cursors, caches, and the person-bound settings
    /// (automatic photo import and Health are switched off, so the next account never inherits them).
    pub fn wipe_user_data(&self) -> io::Result<()> {
        // Files the queue still points at (photos picked by hand that were not uploaded yet).
        let queue: PhotoQueue = self.load();
        for job in &queue.manual {
            for item in &job.items {
                let _ = fs::remove_file(&item.path);
            }
        }
        self.remove::<PhotoQueue>()?;
        self.remove::<ScanCursor>()?;
        self.remove::<GroupDrafts>()?;
        self.remove::<GalleryCleanup>()?;
        self.remove::<NotifiedDrafts>()?;
        self.remove::<HealthSyncState>()?;
        self.remove::<CachedDay>()?;
        self.remove::<CachedDrafts>()?;
        self.remove::<CachedMe>()?;
        self.remove::<SyncLog>()?;
        // The water containers and the photos of their writes not sent yet (ADR-0005).
        self.remove::<crate::containers::ContainerState>()?;
        let _ = fs::remove_dir_all(crate::containers::photo_dir(self));
        // Reports not sent yet, their screenshots, and the app's recent log (ADR-0006 §3.2): one person's log
        // never reaches another's report.
        self.remove::<crate::feedback::Outbox>()?;
        let _ = fs::remove_dir_all(crate::feedback::shot_dir(self));
        // Other people's screenshots an administrator opened.
        crate::feedback::clear_admin_shots(self);
        crate::diag::clear();
        self.update::<Settings, _>(Settings::forget_person)?;
        Ok(())
    }

    /// Everything that belongs to the server this device talked to: the person's files of
    /// [`Store::wipe_user_data`] and what was learned about the server itself. App-wide settings (theme, reminder
    /// times) stay; the tokens are the session's (`secure.*`).
    pub fn wipe_server_data(&self) -> io::Result<()> {
        self.wipe_user_data()?;
        self.remove::<KnownServer>()
    }
}

fn load_unlocked<T: StateFile>(path: &Path) -> T {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                log::warn!("storage: cannot read {}: {e}", path.display());
            }
            return T::default();
        }
    };
    let parsed = serde_json::from_slice::<serde_json::Value>(&bytes).and_then(|v| {
        let version = v.get("version").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        serde_json::from_value::<T>(v).map(|t| (t, version))
    });
    match parsed {
        Ok((mut value, version)) => {
            if version < T::VERSION {
                value.migrate(version);
            }
            value
        }
        Err(e) => {
            let aside = path.with_extension("json.corrupt");
            log::warn!(
                "storage: {} does not parse ({e}); moved to {}",
                path.display(),
                aside.display()
            );
            let _ = fs::rename(path, &aside);
            T::default()
        }
    }
}

fn save_unlocked<T: StateFile>(path: &Path, value: &T) -> io::Result<()> {
    let mut v = serde_json::to_value(value).map_err(io::Error::other)?;
    if let Some(obj) = v.as_object_mut() {
        obj.insert("version".into(), serde_json::Value::from(T::VERSION));
    }
    let bytes = serde_json::to_vec_pretty(&v).map_err(io::Error::other)?;
    write_atomic(path, &bytes, None)
}

/// Writes `bytes` to `path` atomically: a temp file in the same directory (created with `mode` on Unix),
/// fsync, rename over the target, fsync of the directory.
pub fn write_atomic(path: &Path, bytes: &[u8], mode: Option<u32>) -> io::Result<()> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("state");
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.tmp-{}-{seq}", std::process::id()));
    let result = (|| {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(mode.unwrap_or(0o644));
        }
        #[cfg(not(unix))]
        let _ = mode;
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result?;
    #[cfg(unix)]
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// A protobuf message as base64 inside a JSON file (the caches keep server messages verbatim).
pub fn encode_proto<M: prost::Message>(m: &M) -> String {
    base64::engine::general_purpose::STANDARD.encode(m.encode_to_vec())
}

pub fn decode_proto<M: prost::Message + Default>(s: &str) -> Option<M> {
    if s.is_empty() {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(s).ok()?;
    M::decode(bytes.as_slice()).ok()
}

// ---------------------------------------------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------------------------------------------

/// A wall-clock time of day, stored as "HH:MM".
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClockTime {
    hour: u8,
    minute: u8,
}

impl ClockTime {
    /// Panics on an impossible time (use [`ClockTime::try_new`] for input).
    pub const fn new(hour: u8, minute: u8) -> Self {
        assert!(hour < 24 && minute < 60, "clock time out of range");
        Self { hour, minute }
    }

    pub fn try_new(hour: u8, minute: u8) -> Option<Self> {
        (hour < 24 && minute < 60).then_some(Self { hour, minute })
    }

    /// "9:05", "09:05", "21:30".
    pub fn parse(s: &str) -> Option<Self> {
        let (h, m) = s.trim().split_once(':')?;
        if m.len() != 2 {
            return None;
        }
        Self::try_new(h.parse().ok()?, m.parse().ok()?)
    }

    pub fn hour(self) -> u8 {
        self.hour
    }

    pub fn minute(self) -> u8 {
        self.minute
    }

    /// Minutes since midnight.
    pub fn minutes(self) -> u32 {
        u32::from(self.hour) * 60 + u32::from(self.minute)
    }

    /// "1330", for stable notification ids.
    pub fn compact(self) -> String {
        format!("{:02}{:02}", self.hour, self.minute)
    }
}

impl std::fmt::Display for ClockTime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:02}:{:02}", self.hour, self.minute)
    }
}

impl Serialize for ClockTime {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for ClockTime {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        ClockTime::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("bad time {s:?}")))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MealSlot {
    pub time: ClockTime,
    /// «Завтрак», «Обед», «Ужин», or the person's own.
    pub label: String,
    pub enabled: bool,
}

/// The standard meal names, stored in Russian (the reference) and shown in the current language: a slot keeps
/// «Обед» in `reminders.json` and reads «Lunch» in English. A name the person typed is shown as typed.
const MEAL_NAMES: [(&str, &str); 4] = [
    ("Завтрак", "Breakfast"),
    ("Обед", "Lunch"),
    ("Ужин", "Dinner"),
    ("Перекус", "Snack"),
];

impl MealSlot {
    /// The slot's name in the current language: a standard name translated (either language's spelling), the
    /// person's own as typed, «Приём пищи» / «Meal» when empty.
    pub fn display_label(&self) -> String {
        let label = self.label.trim();
        if label.is_empty() {
            return t!("Приём пищи", "Meal").to_string();
        }
        for (ru, en) in MEAL_NAMES {
            if label.eq_ignore_ascii_case(en) || label.to_lowercase() == ru.to_lowercase() {
                return crate::i18n::current().pick(ru, en).to_string();
            }
        }
        label.to_string()
    }

    /// The label to store for a name shown as `shown`: a standard name goes back to its Russian key.
    pub fn stored_label(shown: &str) -> String {
        let shown = shown.trim();
        MEAL_NAMES
            .iter()
            .find(|(ru, en)| {
                shown.eq_ignore_ascii_case(en) || shown.to_lowercase() == ru.to_lowercase()
            })
            .map(|(ru, _)| (*ru).to_string())
            .unwrap_or_else(|| shown.to_string())
    }
}

impl Default for MealSlot {
    fn default() -> Self {
        Self {
            time: ClockTime::new(13, 30),
            label: "Обед".into(),
            enabled: true,
        }
    }
}

/// Local reminders (`reminders::plan`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReminderSettings {
    pub enabled: bool,
    pub meals: Vec<MealSlot>,
    /// Every 2 h 10:00–20:00, only while behind the pace of the water goal.
    pub water: bool,
    pub weigh_in: bool,
    pub weigh_in_time: ClockTime,
    pub summary: bool,
    pub summary_time: ClockTime,
    /// «Черновики ждут» while drafts wait for the person.
    pub drafts: bool,
    pub drafts_times: Vec<ClockTime>,
    /// Nothing is scheduled inside [quiet_from, quiet_to) (wraps past midnight); equal = no quiet hours.
    pub quiet_from: ClockTime,
    pub quiet_to: ClockTime,
}

impl Default for ReminderSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            meals: vec![
                MealSlot {
                    time: ClockTime::new(9, 0),
                    label: "Завтрак".into(),
                    enabled: true,
                },
                MealSlot {
                    time: ClockTime::new(13, 30),
                    label: "Обед".into(),
                    enabled: true,
                },
                MealSlot {
                    time: ClockTime::new(19, 30),
                    label: "Ужин".into(),
                    enabled: true,
                },
            ],
            water: true,
            weigh_in: false,
            weigh_in_time: ClockTime::new(8, 30),
            summary: true,
            summary_time: ClockTime::new(21, 30),
            drafts: true,
            drafts_times: vec![ClockTime::new(12, 0), ClockTime::new(18, 0)],
            quiet_from: ClockTime::new(22, 30),
            quiet_to: ClockTime::new(7, 30),
        }
    }
}

/// The automatic photo loop.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoImport {
    pub enabled: bool,
    pub enabled_at_ms: i64,
    /// Local midnight of the day it was switched on: older photos are never looked at.
    pub since_ms: i64,
}

/// «Удалять фото записанных приёмов из галереи».
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GalleryCleanupSettings {
    pub enabled: bool,
    pub enabled_at_ms: i64,
}

/// What goes to and comes from Apple Health / Health Connect.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HealthSettings {
    pub write_meals: bool,
    pub write_water: bool,
    pub read_weight: bool,
    pub read_workouts: bool,
    /// Steps and active energy per day (shown only, never credited).
    pub read_activity: bool,
}

impl HealthSettings {
    pub fn all() -> Self {
        Self {
            write_meals: true,
            write_water: true,
            read_weight: true,
            read_workouts: true,
            read_activity: true,
        }
    }

    pub fn any(&self) -> bool {
        self.write_meals
            || self.write_water
            || self.read_weight
            || self.read_workouts
            || self.read_activity
    }

    /// The BRIDGE.md scopes of `health.request` for what is switched on.
    pub fn scopes(&self) -> HealthScopes {
        let mut s = HealthScopes::default();
        if self.write_meals {
            s.write.push("nutrition".into());
        }
        if self.write_water {
            s.write.push("water".into());
        }
        if self.read_weight {
            s.read.push("weight".into());
        }
        if self.read_workouts {
            s.read.push("workouts".into());
        }
        if self.read_activity {
            s.read.push("steps".into());
            s.read.push("active_energy".into());
        }
        s
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub reminders: ReminderSettings,
    pub auto_import: AutoImport,
    pub health: HealthSettings,
    pub theme: Theme,
    /// The server the person chose (the login screen's «Свой сервер», a join link); None = the build's own
    /// (`Platform.server`, `HZ_SERVER`). App-wide: a sign-out keeps it.
    pub server: Option<String>,
    /// The diary's zone the person chose (S12 «Часовой пояс», an IANA name); None = the phone's own
    /// (`app.info.timezone`, followed when the person travels).
    pub timezone: Option<String>,
    /// Settings «Язык / Language» (ADR-0003): the device's language, or one the person chose. App-wide: a
    /// sign-out keeps it.
    pub language: crate::i18n::LanguageChoice,
    /// Settings «Удалять фото записанных приёмов из галереи» (off by default, `crate::photos::cleanup`).
    pub gallery_cleanup: GalleryCleanupSettings,
    /// Settings «Встряхнуть, чтобы сообщить» (ADR-0006 §9, on by default). App-wide: a sign-out keeps it.
    pub shake_to_report: bool,
    /// The version of the first-run tour this device has seen (`crate::TOUR_VERSION`; 0 = never). App-wide: the
    /// tour explains this device, not a person's data.
    pub tour_seen: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            reminders: Default::default(),
            auto_import: Default::default(),
            health: Default::default(),
            theme: Default::default(),
            server: None,
            timezone: None,
            language: Default::default(),
            gallery_cleanup: Default::default(),
            shake_to_report: true,
            tour_seen: 0,
        }
    }
}

impl Settings {
    /// What must not carry over to another account on this device.
    pub fn forget_person(&mut self) {
        self.auto_import = AutoImport::default();
        self.gallery_cleanup = GalleryCleanupSettings::default();
        self.health = HealthSettings::default();
        self.timezone = None;
    }

    /// The zone the core keeps the day in: the person's choice when it is a zone jiff knows, else `device`.
    pub fn zone_or(&self, device: &str) -> String {
        match self.timezone.as_deref().map(str::trim) {
            Some(z) if !z.is_empty() && jiff::tz::TimeZone::get(z).is_ok() => z.to_string(),
            _ => device.to_string(),
        }
    }

    /// The server to talk to.
    pub fn server_or(&self, default: &str) -> String {
        match self.server.as_deref().map(str::trim) {
            Some(s) if !s.is_empty() => s.trim_end_matches('/').to_string(),
            _ => default.trim_end_matches('/').to_string(),
        }
    }
}

impl StateFile for Settings {
    const NAME: &'static str = "settings";
    const USER_DATA: bool = false;
}

/// What this device knows of the server it talks to (`server.json`): the server its per-server state belongs to
/// (tokens, queues, cursors, caches), and its login mode and `GetServerInfo` as last seen, so the login screen and
/// the consent name it without a network. Not the person's: a sign-out keeps it; another server replaces it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KnownServer {
    /// The URL the state on this device belongs to; "" = not recorded yet (an app version before ADR-0002: its
    /// state is the build's server's).
    pub url: String,
    pub auth_mode: Option<AuthMode>,
    /// `GetServerInfoResponse` as last seen, base64 protobuf.
    pub info: String,
    pub saved_ms: i64,
}

impl KnownServer {
    pub fn info(&self) -> Option<pb::GetServerInfoResponse> {
        decode_proto(&self.info)
    }

    pub fn set_info(&mut self, info: &pb::GetServerInfoResponse, now_ms: i64) {
        self.info = encode_proto(info);
        self.saved_ms = now_ms;
    }
}

impl StateFile for KnownServer {
    const NAME: &'static str = "server";
    const USER_DATA: bool = false;
}

// ---------------------------------------------------------------------------------------------------------------
// Photo pipeline: upload queue, scan cursor, group → draft map
// ---------------------------------------------------------------------------------------------------------------

/// A library photo the automatic loop keeps (food, receipt, scale), until it is part of a submitted draft.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QueuedPhoto {
    pub asset_id: String,
    pub taken_ms: i64,
    pub kind: AssetKind,
    pub width: u32,
    pub height: u32,
    pub score: f32,
    pub labels: Vec<(String, f32)>,
    /// Idempotency key of UploadPhoto (derived from the installation and the asset, then kept).
    pub client_photo_id: String,
    /// client_group_id of the not yet submitted group it belongs to ("" = not grouped yet).
    pub group_id: String,
    /// client_group_id of a submitted group whose open draft it joins (AddPhotosToDraft).
    pub late_group: String,
    /// Photo.key once uploaded.
    pub key: String,
    pub width_uploaded: u32,
    pub height_uploaded: u32,
    pub attempts: u32,
    pub next_try_ms: i64,
    pub last_error: String,
    /// Given up: deleted from the library or refused by the server. Excluded from groups.
    pub failed: bool,
    pub found_ms: i64,
    /// The person tapped «Отправить» on its collecting group: the group counts as settled.
    pub send_now: bool,
}

impl Default for QueuedPhoto {
    fn default() -> Self {
        Self {
            asset_id: String::new(),
            taken_ms: 0,
            kind: AssetKind::Food,
            width: 0,
            height: 0,
            score: 0.0,
            labels: Vec::new(),
            client_photo_id: String::new(),
            group_id: String::new(),
            late_group: String::new(),
            key: String::new(),
            width_uploaded: 0,
            height_uploaded: 0,
            attempts: 0,
            next_try_ms: 0,
            last_error: String::new(),
            failed: false,
            found_ms: 0,
            send_now: false,
        }
    }
}

/// One image of a manual submission (picked, captured, shared).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ManualItem {
    pub path: PathBuf,
    pub client_photo_id: String,
    pub taken_ms: Option<i64>,
    pub width: u32,
    pub height: u32,
    pub mime: String,
    pub key: String,
}

/// Photos the person sent by hand: uploaded, then submitted as one draft. Survives a crash or no network.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ManualJob {
    pub client_group_id: String,
    /// pb::DraftOrigin as i32 (camera, gallery, share).
    pub origin: i32,
    pub caption: String,
    /// Ask the server to join the draft of the same meal (`SubmitPhotoGroupRequest.join_nearby`): the photos have
    /// a real capture time. A retry sends the same flag with the same client_group_id.
    pub join: bool,
    pub created_ms: i64,
    pub items: Vec<ManualItem>,
    pub attempts: u32,
    pub next_try_ms: i64,
    pub last_error: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhotoStats {
    pub scanned: u64,
    pub kept: u64,
    pub screenshots: u64,
    pub other: u64,
    /// Taken before the loop was switched on or longer ago than it looks back.
    pub old: u64,
    pub uploaded: u64,
    pub submitted: u64,
    pub late_added: u64,
    pub last_pass_ms: i64,
    pub last_error: String,
}

/// Backoff state of one retried step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Retry {
    pub attempts: u32,
    pub next_try_ms: i64,
}

/// The upload queue (`photos.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhotoQueue {
    pub photos: Vec<QueuedPhoto>,
    pub manual: Vec<ManualJob>,
    /// Assets already handled (submitted, added, given up) → when: a rescan never brings them back.
    pub done: BTreeMap<String, i64>,
    /// client_group_id → backoff of its SubmitPhotoGroup.
    pub submit_retry: BTreeMap<String, Retry>,
    pub stats: PhotoStats,
}

impl StateFile for PhotoQueue {
    const NAME: &'static str = "photos";
}

/// Where the library scan stopped (`scan.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScanCursor {
    /// Lower bound of the scan; raised after complete scans (a reset cursor never re-reads months).
    pub since_ms: i64,
    /// The platform's opaque cursor ("" = start from `since_ms`).
    pub cursor: String,
    pub last_scan_ms: i64,
    pub last_complete_ms: i64,
}

impl StateFile for ScanCursor {
    const NAME: &'static str = "scan";
}

/// A submitted group and its draft.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupDraft {
    pub client_group_id: String,
    pub kind: AssetKind,
    pub asset_ids: Vec<String>,
    /// The scan's `taken_ms` of each asset, parallel to `asset_ids` (0 = not known: a group noted before the field
    /// existed). The gallery cleanup sends it with `photos.delete` as the asset's fingerprint: an Android MediaStore
    /// `_ID` can name another photo after a media database rebuild.
    pub taken_ms: Vec<i64>,
    pub keys: Vec<String>,
    pub first_ms: i64,
    pub last_ms: i64,
    pub draft_id: i64,
    /// pb::DraftStatus as i32, as last seen.
    pub status: i32,
    pub draft_version: i32,
    pub submitted_ms: i64,
    pub updated_ms: i64,
}

impl Default for GroupDraft {
    fn default() -> Self {
        Self {
            client_group_id: String::new(),
            kind: AssetKind::Food,
            asset_ids: Vec::new(),
            taken_ms: Vec::new(),
            keys: Vec::new(),
            first_ms: 0,
            last_ms: 0,
            draft_id: 0,
            status: 0,
            draft_version: 0,
            submitted_ms: 0,
            updated_ms: 0,
        }
    }
}

impl GroupDraft {
    /// The draft still accepts photos (late photos join it).
    pub fn is_open(&self) -> bool {
        use pb::DraftStatus as S;
        matches!(
            S::try_from(self.status).unwrap_or(S::Unspecified),
            S::Queued | S::Processing | S::Ready | S::NeedsAnswer
        )
    }
}

/// client_group_id → submitted group (`group_drafts.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupDrafts {
    pub groups: BTreeMap<String, GroupDraft>,
}

impl StateFile for GroupDrafts {
    const NAME: &'static str = "group_drafts";
}

/// A gallery photo of a confirmed meal, waiting for the next batch of `photos.delete`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CleanupItem {
    pub draft_id: i64,
    /// The meals the draft became (`Draft.meal_ids`): a photo goes only while every one of them still exists.
    pub meal_ids: Vec<i64>,
    /// Local days (`YYYY-MM-DD`) those meals may be on, for the GetDay check before a batch.
    pub days: Vec<String>,
    /// When the phone noted the confirmation (the batch order; a photo waits at most [`crate::photos::cleanup`]'s
    /// `PENDING_KEEP_MS` after it).
    pub confirmed_ms: i64,
    /// The scan's `taken_ms` of the asset: its fingerprint for `photos.delete`.
    pub taken_ms: i64,
}

/// What became of a photo the cleanup took up: it is never asked about again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupOutcome {
    /// In Recently Deleted / the trash now.
    #[default]
    Deleted,
    /// The person said no in the system dialog.
    Refused,
    /// The library did not have it any more.
    Missing,
    /// Its meal was deleted (or moved out of sight) after the confirmation, or the entry cannot be verified (no
    /// meals, no fingerprint): the photo stays.
    MealGone,
    /// The platform kept failing, or failed after its dialog could have been shown; given up.
    Failed,
    /// The person kept it for something else (a favourite, edited, in an album): the platform left it alone.
    Kept,
    /// It waited longer than the cleanup keeps a photo (no network for the meal check, a device that cannot
    /// delete): given up.
    Expired,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CleanupDone {
    pub outcome: CleanupOutcome,
    pub at_ms: i64,
}

/// The gallery cleanup (`gallery_cleanup.json`): photos that may go, what became of those taken up, the counter
/// of Settings «Удалено N фото».
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GalleryCleanup {
    /// Asset id → why it may go.
    pub pending: BTreeMap<String, CleanupItem>,
    /// Asset id → its outcome: never collected or asked about again.
    pub handled: BTreeMap<String, CleanupDone>,
    /// Photos deleted from the gallery so far.
    pub deleted_total: u64,
    /// Backoff of a batch that failed (not a refusal).
    pub retry: Retry,
    pub last_error: String,
    pub last_run_ms: i64,
}

impl StateFile for GalleryCleanup {
    const NAME: &'static str = "gallery_cleanup";
}

/// A draft a notification offered to «Записать все», at the version it showed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NamedDraft {
    pub version: i32,
    pub at_ms: i64,
}

/// Drafts the person was already told about (`notified.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotifiedDrafts {
    /// Draft id → when it was announced (or seen in the open app): never announced again.
    pub ids: BTreeMap<i64, i64>,
    /// Draft id → what a shown or scheduled notification named for «Записать все». Used when the action
    /// arrives without the notification's payload (Android's ConfirmAllWorker): only these versions are
    /// confirmed.
    pub named: BTreeMap<i64, NamedDraft>,
}

impl StateFile for NotifiedDrafts {
    const NAME: &'static str = "notified";
}

// ---------------------------------------------------------------------------------------------------------------
// Health
// ---------------------------------------------------------------------------------------------------------------

/// A record the app wrote into the health store, by sync id.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Written {
    pub version: i64,
    pub at_ms: i64,
}

/// Health sync state (`health.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HealthSyncState {
    /// DiaryService.ListChanges cursor (one sequence for meals and water).
    pub after_seq: i64,
    /// `Me.user_id` of the diary the cursor belongs to (0 = not known yet). Linking Telegram moves the same login
    /// onto the Telegram user's diary, whose rows carry older sequence numbers: a change restarts the feed.
    pub feed_user_id: i64,
    /// What the feed writes (`health::HISTORY_V`; 0 = a build that wrote only the last 30 days, whose cursor went past
    /// the older meals). An older value reads the feed once more from the start.
    pub history_v: u32,
    /// The whole diary is being written (writing switched on, a Telegram link, a history upgrade) until a page says
    /// there is nothing more.
    pub catch_up: bool,
    /// Meals and water written since that catch-up began.
    pub catch_up_written: u32,
    /// sync_id → what was written (skips rewriting the same version after an interrupted page).
    pub written: BTreeMap<String, Written>,
    /// Newest weight / workout sample sent to the server (reads overlap a little: the server is idempotent).
    pub weights_since_ms: i64,
    pub workouts_since_ms: i64,
    pub last_weight_read_ms: i64,
    pub last_workout_read_ms: i64,
    pub last_daily_ms: i64,
    /// Measurement time of the newest weight seen (the morning weigh-in reminder skips a weighed day).
    pub last_weight_ms: Option<i64>,
    /// What the OS granted at the last request (iOS reports requested reads as granted).
    pub grant: Option<HealthGrant>,
    /// Scopes the OS refused at write/read time ("nutrition", "water", "weight", ...).
    pub denied: Vec<String>,
    pub last_run_ms: i64,
    pub last_error: String,
}

impl HealthSyncState {
    pub fn is_denied(&self, scope: &str) -> bool {
        self.denied.iter().any(|s| s == scope)
            || self.grant.as_ref().is_some_and(|g| {
                let write = matches!(scope, "nutrition" | "water");
                let list = if write {
                    &g.granted_write
                } else {
                    &g.granted_read
                };
                !list.iter().any(|s| s == scope)
            })
    }
}

impl StateFile for HealthSyncState {
    const NAME: &'static str = "health";
}

// ---------------------------------------------------------------------------------------------------------------
// Caches for display without a network
// ---------------------------------------------------------------------------------------------------------------

/// The last `DiaryService.GetDay` of today.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CachedDay {
    pub saved_ms: i64,
    /// "YYYY-MM-DD" of the day inside.
    pub date: String,
    pub proto: String,
}

impl CachedDay {
    pub fn new(resp: &pb::GetDayResponse, now_ms: i64) -> Self {
        let date = resp
            .day
            .as_ref()
            .and_then(|d| d.date.as_ref())
            .map(|d| format!("{:04}-{:02}-{:02}", d.year, d.month, d.day))
            .unwrap_or_default();
        Self {
            saved_ms: now_ms,
            date,
            proto: encode_proto(resp),
        }
    }

    pub fn response(&self) -> Option<pb::GetDayResponse> {
        decode_proto(&self.proto)
    }

    /// The day's water as an `AddWater` / `UndoLastWater` answer says it (the reminders plan from this cache:
    /// «Вода» must not nag about a glass just logged). False when there is no day inside.
    pub fn set_water(&mut self, ml: i32, now_ms: i64) -> bool {
        let Some(mut resp) = self.response() else {
            return false;
        };
        let Some(day) = resp.day.as_mut() else {
            return false;
        };
        day.water_ml = ml;
        self.proto = encode_proto(&resp);
        self.saved_ms = now_ms;
        true
    }
}

impl StateFile for CachedDay {
    const NAME: &'static str = "cache_day";
}

/// The last `CaptureService.ListDrafts` (open drafts).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CachedDrafts {
    pub saved_ms: i64,
    pub proto: String,
}

impl CachedDrafts {
    pub fn new(resp: &pb::ListDraftsResponse, now_ms: i64) -> Self {
        Self {
            saved_ms: now_ms,
            proto: encode_proto(resp),
        }
    }

    pub fn response(&self) -> Option<pb::ListDraftsResponse> {
        decode_proto(&self.proto)
    }
}

impl StateFile for CachedDrafts {
    const NAME: &'static str = "cache_drafts";
}

/// The last `AccountService.GetMe`, and what the session learned about the server.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CachedMe {
    pub saved_ms: i64,
    pub proto: String,
    /// GetAuthConfig.enabled as last seen (a background run without tokens knows whether it may go on).
    pub auth_enabled: Option<bool>,
    /// `<user id>|<app version>|<installation id>` of the last successful RegisterDevice.
    pub device_registered: String,
}

impl CachedMe {
    pub fn me(&self) -> Option<pb::Me> {
        decode_proto(&self.proto)
    }

    pub fn set_me(&mut self, me: &pb::Me, now_ms: i64) {
        self.proto = encode_proto(me);
        self.saved_ms = now_ms;
    }
}

impl StateFile for CachedMe {
    const NAME: &'static str = "cache_me";
}

/// The last background or foreground sync pass (for «синхронизировано 5 мин назад»).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncLog {
    pub last_run_ms: i64,
    pub last_reason: String,
    pub last_ok: bool,
    pub last_error: String,
    pub runs: u64,
}

impl StateFile for SyncLog {
    const NAME: &'static str = "sync_log";
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(dir.path().join("data")).unwrap();
        (dir, s)
    }

    #[test]
    fn missing_file_is_default_and_round_trips() {
        let (_d, s) = store();
        assert_eq!(s.load::<Settings>(), Settings::default());
        let mut v = Settings {
            theme: Theme::Dark,
            ..Default::default()
        };
        v.reminders.meals[1].time = ClockTime::new(14, 0);
        s.save(&v).unwrap();
        assert_eq!(s.load::<Settings>(), v);
        let raw = fs::read_to_string(s.path_of("settings")).unwrap();
        assert!(raw.contains("\"version\": 1"), "{raw}");
        assert!(raw.contains("\"14:00\""), "{raw}");
    }

    #[test]
    fn old_files_load_with_defaults_for_new_fields() {
        let (_d, s) = store();
        // A file from an older app: no version, only some fields, plus a field this version does not know.
        fs::write(
            s.path_of("settings"),
            r#"{"theme":"light","reminders":{"water":false},"gone":1}"#,
        )
        .unwrap();
        let v: Settings = s.load();
        assert_eq!(v.theme, Theme::Light);
        assert!(!v.reminders.water);
        assert_eq!(v.reminders.meals.len(), 3);
        assert_eq!(v.reminders.summary_time, ClockTime::new(21, 30));
        fs::write(s.path_of("health"), r#"{"after_seq":42}"#).unwrap();
        let h: HealthSyncState = s.load();
        assert_eq!(h.after_seq, 42);
        assert!(h.written.is_empty());
    }

    #[test]
    fn corrupt_file_is_moved_aside() {
        let (_d, s) = store();
        fs::write(s.path_of("scan"), b"{not json").unwrap();
        let v: ScanCursor = s.load();
        assert_eq!(v, ScanCursor::default());
        assert!(s.path_of("scan").with_extension("json.corrupt").exists());
        assert!(!s.path_of("scan").exists());
    }

    #[test]
    fn update_and_atomic_write_leave_no_temp_files() {
        let (_d, s) = store();
        for i in 0..20 {
            s.update::<NotifiedDrafts, _>(|n| {
                n.ids.insert(i, i * 10);
            })
            .unwrap();
        }
        let n: NotifiedDrafts = s.load();
        assert_eq!(n.ids.len(), 20);
        assert_eq!(n.ids[&7], 70);
        let names: Vec<String> = fs::read_dir(s.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.contains(".tmp-")), "{names:?}");
    }

    #[test]
    fn concurrent_updates_are_serialized() {
        let (_d, s) = store();
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let s = s.clone();
                std::thread::spawn(move || {
                    for i in 0..25 {
                        s.update::<NotifiedDrafts, _>(|n| {
                            n.ids.insert(t * 100 + i, 1);
                        })
                        .unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(s.load::<NotifiedDrafts>().ids.len(), 200);
    }

    #[test]
    fn wipe_keeps_device_settings_only() {
        let (_d, s) = store();
        let file = s.dir().join("picked.jpg");
        fs::write(&file, b"x").unwrap();
        s.update::<Settings, _>(|v| {
            v.theme = Theme::Dark;
            v.auto_import.enabled = true;
            v.health = HealthSettings::all();
        })
        .unwrap();
        s.update::<PhotoQueue, _>(|q| {
            q.manual.push(ManualJob {
                items: vec![ManualItem {
                    path: file.clone(),
                    ..Default::default()
                }],
                ..Default::default()
            })
        })
        .unwrap();
        s.save(&HealthSyncState {
            after_seq: 9,
            ..Default::default()
        })
        .unwrap();
        s.save(&CachedMe {
            auth_enabled: Some(true),
            ..Default::default()
        })
        .unwrap();
        // A screenshot of someone else's report the administrator opened.
        let theirs = crate::feedback::admin_shot_path(&s, 7, 1280, false);
        std::fs::create_dir_all(theirs.parent().unwrap()).unwrap();
        std::fs::write(&theirs, b"jpeg").unwrap();
        assert_ne!(
            theirs,
            crate::feedback::admin_shot_path(&s, 7, 1280, false),
            "a new name per download"
        );
        s.wipe_user_data().unwrap();
        assert!(!crate::feedback::admin_dir(&s).exists());
        let v: Settings = s.load();
        assert_eq!(v.theme, Theme::Dark);
        assert!(!v.auto_import.enabled);
        assert!(!v.health.any());
        assert_eq!(s.load::<HealthSyncState>().after_seq, 0);
        assert!(s.load::<PhotoQueue>().manual.is_empty());
        assert_eq!(s.load::<CachedMe>().auth_enabled, None);
        assert!(!file.exists());
    }

    #[test]
    fn proto_caches() {
        let (_d, s) = store();
        let resp = pb::GetDayResponse {
            day: Some(pb::Day {
                date: Some(pb::LocalDate {
                    year: 2026,
                    month: 12,
                    day: 26,
                }),
                water_ml: 750,
                ..Default::default()
            }),
            open_drafts: 2,
            ..Default::default()
        };
        s.save(&CachedDay::new(&resp, 5)).unwrap();
        let mut c: CachedDay = s.load();
        assert_eq!(c.date, "2026-12-26");
        assert_eq!(c.response(), Some(resp));
        assert_eq!(decode_proto::<pb::Me>("not base64!"), None);
        // An AddWater answer moves the cached day's water (and only that).
        assert!(c.set_water(1000, 9));
        let after = c.response().unwrap();
        assert_eq!(after.day.as_ref().unwrap().water_ml, 1000);
        assert_eq!(after.open_drafts, 2);
        assert_eq!((c.saved_ms, c.date.as_str()), (9, "2026-12-26"));
        assert!(!CachedDay::default().set_water(250, 1), "nothing cached");
    }

    #[test]
    fn update_changed_writes_only_a_change() {
        let (_d, s) = store();
        let path = s.path_of("notified");
        let wrote = s
            .update_changed::<NotifiedDrafts, _>(|n| {
                n.ids.insert(1, 10);
                "first"
            })
            .unwrap();
        assert_eq!(wrote, "first");
        let first = fs::metadata(&path).unwrap().modified().unwrap();
        // The same value again: no write (the file is the one written before, byte for byte and by time).
        std::thread::sleep(std::time::Duration::from_millis(20));
        s.update_changed::<NotifiedDrafts, _>(|n| {
            n.ids.insert(1, 10);
        })
        .unwrap();
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), first);
        // A real change is written.
        s.update_changed::<NotifiedDrafts, _>(|n| {
            n.ids.insert(2, 20);
        })
        .unwrap();
        assert_eq!(s.load::<NotifiedDrafts>().ids.len(), 2);
        // Nothing at all: no file is made.
        s.update_changed::<GroupDrafts, _>(|_| ()).unwrap();
        assert!(!s.path_of("group_drafts").exists());
    }

    #[test]
    fn clock_times() {
        assert_eq!(ClockTime::parse("9:05"), Some(ClockTime::new(9, 5)));
        assert_eq!(ClockTime::parse("24:00"), None);
        assert_eq!(ClockTime::parse("12:5"), None);
        assert_eq!(ClockTime::new(13, 30).compact(), "1330");
        assert_eq!(ClockTime::new(7, 30).minutes(), 450);
        assert!(serde_json::from_str::<ClockTime>("\"25:00\"").is_err());
    }

    #[test]
    fn health_scopes_and_denials() {
        let s = HealthSettings {
            write_meals: true,
            read_activity: true,
            ..Default::default()
        }
        .scopes();
        assert_eq!(s.write, vec!["nutrition"]);
        assert_eq!(s.read, vec!["steps", "active_energy"]);
        let mut st = HealthSyncState::default();
        assert!(!st.is_denied("nutrition"));
        st.grant = Some(HealthGrant {
            granted_write: vec!["water".into()],
            granted_read: vec!["weight".into()],
        });
        assert!(st.is_denied("nutrition"));
        assert!(!st.is_denied("water"));
        assert!(!st.is_denied("weight"));
        assert!(st.is_denied("workouts"));
    }

    #[test]
    fn the_known_server_outlives_a_sign_out_but_not_a_new_server() {
        let (_d, s) = store();
        let info = pb::GetServerInfoResponse {
            instance_name: "Семейный дневник".into(),
            ..Default::default()
        };
        s.update::<KnownServer, _>(|k| {
            k.url = "https://a.example".into();
            k.auth_mode = Some(AuthMode::Local);
            k.set_info(&info, 7);
        })
        .unwrap();
        s.update::<Settings, _>(|v| v.theme = Theme::Dark).unwrap();
        s.save(&CachedMe {
            auth_enabled: Some(true),
            ..Default::default()
        })
        .unwrap();
        s.wipe_user_data().unwrap();
        let k: KnownServer = s.load();
        assert_eq!(k.url, "https://a.example");
        assert_eq!(k.info().unwrap().instance_name, "Семейный дневник");
        s.wipe_server_data().unwrap();
        assert_eq!(s.load::<KnownServer>(), KnownServer::default());
        assert_eq!(s.load::<CachedMe>().auth_enabled, None);
        assert_eq!(
            s.load::<Settings>().theme,
            Theme::Dark,
            "app-wide settings stay"
        );
    }

    #[test]
    fn server_override() {
        let mut s = Settings::default();
        assert_eq!(
            s.server_or("https://hvatit.siriusfrk.me/"),
            "https://hvatit.siriusfrk.me"
        );
        s.server = Some(" http://127.0.0.1:9090/ ".into());
        assert_eq!(s.server_or("https://x"), "http://127.0.0.1:9090");
        s.server = Some("".into());
        assert_eq!(s.server_or("https://x"), "https://x");
    }
}
