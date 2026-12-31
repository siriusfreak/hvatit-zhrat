//! Desktop and test implementations of every platform trait. [`platform`] builds the whole [`Platform`] of the
//! desktop shell; [`parts`] also hands out the concrete fakes, so the e2e harness can put photos in, read the
//! notifications and the health writes back, and switch permissions.
//!
//! - [`FileSecureStore`]: one 0600 file per key under `<data_dir>/secure/` (the desktop has no Keychain use here).
//! - [`FolderPhotoLibrary`]: a fixtures folder of JPEG/PNG files. Capture time = sidecar, else EXIF
//!   DateTimeOriginal (+ OffsetTimeOriginal), else the file's mtime. Kind = sidecar, else the file name prefix
//!   `food_`, `receipt_`, `scale_`, `screenshot_` (a screenshot), anything else `other`. Sidecar `<stem>.json`:
//!   `{"kind": "food", "taken": "2026-12-26T13:05:00+01:00", "score": 0.9, "labels": [["salad", 0.6]],
//!   "screenshot": false, "burst": "", "added_ms": 1798290000000}` (every field optional; `taken_ms` works too).
//!   The scan pages by arrival (`added_ms`, else mtime) like the phones' change tokens. `pick/` holds what the
//!   picker returns, `camera/` what the camera "takes". Export downscales with the image crate into the cache.
//! - [`MemoryHealthStore`], [`MemoryNotifier`], [`NoopBackground`]: record everything.
//! - [`LoopbackAuthBrowser`]: the system browser + a one-shot listener on 127.0.0.1:33420 (RFC 8252 §7.3), as ll.
//! - [`ScriptedAuthBrowser`]: answers the login page with a closure (tests, automated login against a fake realm).
//! - [`UnavailableAudio`], [`DesktopSystem`].
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{self, BufRead as _, BufReader, Write as _},
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant, UNIX_EPOCH},
};

use futures::future::BoxFuture;
use image::{
    DynamicImage, ImageDecoder as _, ImageReader, codecs::jpeg::JpegEncoder, imageops::FilterType,
    metadata::Orientation,
};
use jiff::tz::TimeZone;
use serde::Deserialize;

use crate::{
    events::EventBus,
    platform::*,
    rt::rt,
    storage::write_atomic,
    time::{now_ms, system_zone_name},
};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn ready<T: Send + 'static>(v: PResult<T>) -> BoxFuture<'static, PResult<T>> {
    Box::pin(futures::future::ready(v))
}

fn io_err(e: io::Error) -> PlatformError {
    match e.kind() {
        io::ErrorKind::NotFound => PlatformError::new(ErrorCode::NotFound, e.to_string()),
        io::ErrorKind::PermissionDenied => PlatformError::new(ErrorCode::Denied, e.to_string()),
        _ => PlatformError::internal(e.to_string()),
    }
}

/// Runs blocking work (file I/O, image codecs) on the runtime's blocking pool, awaitable from any executor.
fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> PResult<T> + Send + 'static,
) -> BoxFuture<'static, PResult<T>> {
    let h = rt().spawn_blocking(f);
    Box::pin(async move {
        h.await
            .map_err(|e| PlatformError::internal(format!("task failed: {e}")))?
    })
}

// ---------------------------------------------------------------------------------------------------------------
// Secure store
// ---------------------------------------------------------------------------------------------------------------

/// One owner-only file per key.
pub struct FileSecureStore {
    dir: PathBuf,
}

impl FileSecureStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn path(&self, key: &str) -> PathBuf {
        let safe: String = key
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        self.dir.join(format!("{safe}.secret"))
    }

    fn ensure_dir(&self) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
}

impl SecureStore for FileSecureStore {
    fn get(&self, key: String) -> BoxFuture<'static, PResult<Option<String>>> {
        ready(match fs::read_to_string(self.path(&key)) {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_err(e)),
        })
    }

    fn set(&self, key: String, value: String) -> BoxFuture<'static, PResult<()>> {
        let path = self.path(&key);
        ready(
            self.ensure_dir()
                .and_then(|_| write_atomic(&path, value.as_bytes(), Some(0o600)))
                .map_err(io_err),
        )
    }

    fn delete(&self, key: String) -> BoxFuture<'static, PResult<()>> {
        ready(match fs::remove_file(self.path(&key)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(io_err(e)),
            _ => Ok(()),
        })
    }
}

/// In memory (tests).
#[derive(Default)]
pub struct MemorySecureStore {
    map: Mutex<HashMap<String, String>>,
}

impl MemorySecureStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn value(&self, key: &str) -> Option<String> {
        lock(&self.map).get(key).cloned()
    }
}

impl SecureStore for MemorySecureStore {
    fn get(&self, key: String) -> BoxFuture<'static, PResult<Option<String>>> {
        ready(Ok(lock(&self.map).get(&key).cloned()))
    }

    fn set(&self, key: String, value: String) -> BoxFuture<'static, PResult<()>> {
        lock(&self.map).insert(key, value);
        ready(Ok(()))
    }

    fn delete(&self, key: String) -> BoxFuture<'static, PResult<()>> {
        lock(&self.map).remove(&key);
        ready(Ok(()))
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Photo library
// ---------------------------------------------------------------------------------------------------------------

/// A fixture photo and its file.
#[derive(Clone, Debug, PartialEq)]
pub struct FixtureAsset {
    pub asset: Asset,
    pub path: PathBuf,
    /// When it "arrived" in the library (sidecar `added_ms`, else the file's mtime): the scan cursor follows
    /// arrival, as the phones' change tokens do, so a late-synced old photo is still found.
    pub added_ms: i64,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Sidecar {
    kind: Option<AssetKind>,
    taken: Option<String>,
    taken_ms: Option<i64>,
    added_ms: Option<i64>,
    score: Option<f32>,
    labels: Option<Vec<(String, f32)>>,
    screenshot: Option<bool>,
    burst: Option<String>,
}

/// A folder of photos standing in for the phone's library.
pub struct FolderPhotoLibrary {
    dir: PathBuf,
    cache: PathBuf,
    access: Mutex<PhotoAccess>,
    auto_supported: Mutex<bool>,
    tz: TimeZone,
    /// Every `photos.delete` asked of it, in order (the files stay: deletion is a logged no-op here).
    deletes: Mutex<Vec<Vec<String>>>,
    /// Answers of the next `photos.delete` calls instead of the no-op (a refusal, an error).
    delete_answers: Mutex<std::collections::VecDeque<PResult<DeleteOutcome>>>,
}

const IMAGE_EXT: [&str; 3] = ["jpg", "jpeg", "png"];

fn is_image(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| IMAGE_EXT.contains(&e.to_ascii_lowercase().as_str()))
}

impl FolderPhotoLibrary {
    pub fn new(dir: impl Into<PathBuf>, cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            cache: cache_dir.into(),
            access: Mutex::new(PhotoAccess::Authorized),
            auto_supported: Mutex::new(true),
            tz: TimeZone::try_system().unwrap_or(TimeZone::UTC),
            deletes: Mutex::new(Vec::new()),
            delete_answers: Mutex::new(Default::default()),
        }
    }

    /// The zone of EXIF times without an offset (default: the system zone).
    pub fn with_zone(mut self, tz: TimeZone) -> Self {
        self.tz = tz;
        self
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn set_access(&self, a: PhotoAccess) {
        *lock(&self.access) = a;
    }

    pub fn set_auto_supported(&self, v: bool) {
        *lock(&self.auto_supported) = v;
    }

    fn status_now(&self) -> PhotoStatus {
        let auto_supported = *lock(&self.auto_supported);
        PhotoStatus {
            status: *lock(&self.access),
            auto_supported,
            delete_supported: auto_supported,
        }
    }

    /// The batches `photos.delete` was asked to delete.
    pub fn deletes(&self) -> Vec<Vec<String>> {
        lock(&self.deletes).clone()
    }

    /// The next `photos.delete` answers `answer` (e.g. `cancelled`: the person refused the system dialog).
    pub fn answer_delete(&self, answer: PResult<DeleteOutcome>) {
        lock(&self.delete_answers).push_back(answer);
    }

    fn readable(&self) -> PResult<()> {
        match *lock(&self.access) {
            PhotoAccess::Authorized | PhotoAccess::Limited => Ok(()),
            _ => Err(PlatformError::new(
                ErrorCode::Denied,
                t!("нет доступа к фото", "no access to photos"),
            )),
        }
    }

    /// Every photo of the folder, ascending by (capture time, file name).
    pub fn assets(&self) -> io::Result<Vec<FixtureAsset>> {
        let mut out = Vec::new();
        let entries = match fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(e),
        };
        for entry in entries {
            let path = entry?.path();
            if !path.is_file() || !is_image(&path) {
                continue;
            }
            out.push(self.describe(&path));
        }
        out.sort_by(|a, b| {
            a.added_ms
                .cmp(&b.added_ms)
                .then_with(|| a.asset.id.cmp(&b.asset.id))
        });
        Ok(out)
    }

    fn describe(&self, path: &Path) -> FixtureAsset {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        let sidecar: Sidecar = fs::read_to_string(path.with_extension("json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let lower = name.to_ascii_lowercase();
        let screenshot = sidecar
            .screenshot
            .unwrap_or(lower.starts_with("screenshot_"));
        let kind = sidecar.kind.unwrap_or(if lower.starts_with("food_") {
            AssetKind::Food
        } else if lower.starts_with("receipt_") {
            AssetKind::Receipt
        } else if lower.starts_with("scale_") {
            AssetKind::Scale
        } else {
            AssetKind::Other
        });
        let taken_ms = sidecar
            .taken_ms
            .or_else(|| {
                sidecar
                    .taken
                    .as_deref()
                    .and_then(|t| t.parse::<jiff::Timestamp>().ok())
                    .map(|t| t.as_millisecond())
            })
            .or_else(|| exif_taken_ms(path, &self.tz))
            .or_else(|| mtime_ms(path))
            .unwrap_or(0);
        let (width, height) = image::image_dimensions(path).unwrap_or((0, 0));
        let score = sidecar
            .score
            .unwrap_or(if kind == AssetKind::Other { 0.0 } else { 0.9 });
        let label = match kind {
            AssetKind::Food => "food",
            AssetKind::Receipt => "receipt",
            AssetKind::Scale => "weight_scale",
            AssetKind::Other => "other",
        };
        let labels = sidecar
            .labels
            .unwrap_or_else(|| vec![(label.to_string(), score)]);
        let added_ms = sidecar
            .added_ms
            .or_else(|| mtime_ms(path))
            .unwrap_or(taken_ms);
        FixtureAsset {
            asset: Asset {
                id: name,
                taken_ms,
                width,
                height,
                kind,
                score,
                labels,
                screenshot,
                burst: sidecar.burst.unwrap_or_default(),
            },
            path: path.to_path_buf(),
            added_ms,
        }
    }

    fn scan_now(&self, since_ms: i64, limit: u32, cursor: &str) -> PResult<ScanPage> {
        self.readable()?;
        let all = self.assets().map_err(io_err)?;
        let after: Option<(i64, String)> = if cursor.is_empty() {
            None
        } else {
            let (ms, id) = cursor
                .split_once('|')
                .and_then(|(a, b)| Some((a.parse::<i64>().ok()?, b.to_string())))
                .ok_or_else(|| PlatformError::new(ErrorCode::InvalidArgs, "bad cursor"))?;
            Some((ms, id))
        };
        let mut rest = all.into_iter().filter(|f| match &after {
            Some((ms, id)) => (f.added_ms, &f.asset.id) > (*ms, id),
            None => f.added_ms > since_ms,
        });
        let limit = limit.max(1) as usize;
        let page: Vec<FixtureAsset> = rest.by_ref().take(limit).collect();
        let more = rest.next().is_some();
        let cursor = match page.last() {
            Some(f) => format!("{}|{}", f.added_ms, f.asset.id),
            None => cursor.to_string(),
        };
        // Within a page, ascending capture time (BRIDGE.md).
        let mut assets: Vec<Asset> = page.into_iter().map(|f| f.asset).collect();
        assets.sort_by(|a, b| a.taken_ms.cmp(&b.taken_ms).then_with(|| a.id.cmp(&b.id)));
        Ok(ScanPage {
            assets,
            cursor,
            more,
        })
    }

    fn file_of(&self, id: &str) -> PResult<PathBuf> {
        let p = self.dir.join(id);
        if id.contains('/') || id.contains('\\') || !p.is_file() {
            return Err(PlatformError::new(
                ErrorCode::NotFound,
                tf!("нет фото {id}", "no photo {id}"),
            ));
        }
        Ok(p)
    }

    fn sub_images(&self, sub: &str) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = fs::read_dir(self.dir.join(sub))
            .map(|rd| {
                rd.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.is_file() && is_image(p))
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }
}

fn mtime_ms(path: &Path) -> Option<i64> {
    let m = fs::metadata(path).ok()?.modified().ok()?;
    Some(m.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64)
}

/// EXIF DateTimeOriginal (or DateTime) with OffsetTimeOriginal when present; else read in `tz`.
pub fn exif_taken_ms(path: &Path, tz: &TimeZone) -> Option<i64> {
    let file = fs::File::open(path).ok()?;
    let exif = exif::Reader::new()
        .read_from_container(&mut BufReader::new(file))
        .ok()?;
    let ascii = |tag| match exif.get_field(tag, exif::In::PRIMARY).map(|f| &f.value) {
        Some(exif::Value::Ascii(v)) => v.first().cloned(),
        _ => None,
    };
    let raw = ascii(exif::Tag::DateTimeOriginal).or_else(|| ascii(exif::Tag::DateTime))?;
    let mut dt = exif::DateTime::from_ascii(&raw).ok()?;
    if let Some(off) = ascii(exif::Tag::OffsetTimeOriginal) {
        let _ = dt.parse_offset(&off);
    }
    let civil = jiff::civil::DateTime::new(
        i16::try_from(dt.year).ok()?,
        dt.month as i8,
        dt.day as i8,
        dt.hour as i8,
        dt.minute as i8,
        dt.second as i8,
        0,
    )
    .ok()?;
    match dt.offset {
        Some(minutes) => jiff::tz::Offset::from_seconds(i32::from(minutes) * 60)
            .ok()?
            .to_timestamp(civil)
            .ok()
            .map(|t| t.as_millisecond()),
        None => civil
            .to_zoned_datetime(tz.clone())
            .ok()
            .map(|z| z.timestamp().as_millisecond()),
    }
}

/// Decodes, applies the EXIF orientation, fits into `max_edge`, writes a JPEG of `quality` into `cache/export/`.
pub fn export_jpeg(
    src: &Path,
    cache: &Path,
    max_edge: u32,
    quality: f32,
) -> PResult<ExportedImage> {
    let reader = ImageReader::open(src)
        .map_err(io_err)?
        .with_guessed_format()
        .map_err(io_err)?;
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| PlatformError::internal(tf!("не читается: {e}", "can't be read: {e}")))?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder)
        .map_err(|e| PlatformError::internal(tf!("не читается: {e}", "can't be read: {e}")))?;
    img.apply_orientation(orientation);
    if max_edge > 0 && img.width().max(img.height()) > max_edge {
        img = img.resize(max_edge, max_edge, FilterType::Triangle);
    }
    let rgb = img.to_rgb8();
    let dir = cache.join("export");
    fs::create_dir_all(&dir).map_err(io_err)?;
    let out = dir.join(format!("{}.jpg", uuid::Uuid::new_v4()));
    let file = io::BufWriter::new(fs::File::create(&out).map_err(io_err)?);
    let q = (quality * 100.0).round().clamp(1.0, 100.0) as u8;
    JpegEncoder::new_with_quality(file, q)
        .encode_image(&rgb)
        .map_err(|e| PlatformError::internal(format!("JPEG: {e}")))?;
    let bytes = fs::metadata(&out).map_err(io_err)?.len();
    Ok(ExportedImage {
        path: out,
        width: rgb.width(),
        height: rgb.height(),
        bytes,
        taken_ms: None,
    })
}

impl PhotoLibrary for FolderPhotoLibrary {
    fn status(&self) -> BoxFuture<'static, PResult<PhotoStatus>> {
        ready(Ok(self.status_now()))
    }

    fn request(&self) -> BoxFuture<'static, PResult<PhotoStatus>> {
        let mut a = lock(&self.access);
        if *a == PhotoAccess::NotDetermined {
            *a = PhotoAccess::Authorized;
        }
        drop(a);
        ready(Ok(self.status_now()))
    }

    fn manage_limited(&self) -> BoxFuture<'static, PResult<()>> {
        ready(Ok(()))
    }

    fn scan(
        &self,
        since_ms: i64,
        limit: u32,
        cursor: String,
    ) -> BoxFuture<'static, PResult<ScanPage>> {
        ready(self.scan_now(since_ms, limit, &cursor))
    }

    fn export(
        &self,
        id: String,
        max_edge: u32,
        quality: f32,
    ) -> BoxFuture<'static, PResult<ExportedImage>> {
        let src = match self.readable().and_then(|_| self.file_of(&id)) {
            Ok(p) => p,
            Err(e) => return ready(Err(e)),
        };
        let cache = self.cache.clone();
        blocking(move || export_jpeg(&src, &cache, max_edge, quality))
    }

    fn pick(&self, max: u32) -> BoxFuture<'static, PResult<Vec<ExportedImage>>> {
        let files: Vec<PathBuf> = self
            .sub_images("pick")
            .into_iter()
            .take(max.max(1) as usize)
            .collect();
        if files.is_empty() {
            return ready(Err(PlatformError::new(
                ErrorCode::Cancelled,
                t!("ничего не выбрано", "nothing selected"),
            )));
        }
        let (cache, tz) = (self.cache.clone(), self.tz.clone());
        blocking(move || {
            files
                .iter()
                .map(|f| {
                    let mut e = export_jpeg(f, &cache, 2048, 0.85)?;
                    e.taken_ms = exif_taken_ms(f, &tz).or_else(|| mtime_ms(f));
                    Ok(e)
                })
                .collect()
        })
    }

    /// A logged no-op: the folder is the developer's, nothing is removed from it. Ids without a file come back as
    /// `missing`, the rest as `deleted`.
    /// The folder is keyed by file name, which never names another photo: the `taken_ms` fingerprint is not
    /// checked here (the phones check it).
    fn delete(&self, assets: Vec<DeleteAsset>) -> BoxFuture<'static, PResult<DeleteOutcome>> {
        let ids: Vec<String> = assets.into_iter().map(|a| a.id).collect();
        lock(&self.deletes).push(ids.clone());
        if let Some(answer) = lock(&self.delete_answers).pop_front() {
            log::info!(
                "photos.delete (fake): {} photo(s), scripted answer",
                ids.len()
            );
            return ready(answer);
        }
        if let Err(e) = self.readable() {
            return ready(Err(e));
        }
        let (deleted, missing): (Vec<String>, Vec<String>) =
            ids.into_iter().partition(|id| self.file_of(id).is_ok());
        log::info!(
            "photos.delete (fake, no-op): would delete {} photo(s), {} missing: {:?}",
            deleted.len(),
            missing.len(),
            deleted
        );
        ready(Ok(DeleteOutcome {
            deleted,
            missing,
            ..Default::default()
        }))
    }

    fn capture(&self) -> BoxFuture<'static, PResult<ExportedImage>> {
        let Some(file) = self.sub_images("camera").into_iter().next() else {
            return ready(Err(PlatformError::new(
                ErrorCode::Unavailable,
                t!("камеры нет", "no camera"),
            )));
        };
        let cache = self.cache.clone();
        blocking(move || {
            let mut e = export_jpeg(&file, &cache, 2048, 0.85)?;
            e.taken_ms = Some(now_ms());
            Ok(e)
        })
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Health
// ---------------------------------------------------------------------------------------------------------------

/// Everything a [`MemoryHealthStore`] holds and was asked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HealthMemory {
    pub available: bool,
    pub needs_install: bool,
    pub requested: bool,
    /// sync_id → the newest version written.
    pub meals: BTreeMap<String, HealthMeal>,
    pub water: BTreeMap<String, HealthWater>,
    pub deleted: Vec<String>,
    /// Served by the read_* calls.
    pub weights: Vec<WeightSample>,
    pub workouts: Vec<Workout>,
    pub daily: Vec<DailyActivity>,
    /// Scopes whose writes/reads fail with `denied`.
    pub denied: HashSet<String>,
    pub requests: Vec<HealthScopes>,
    pub write_calls: u32,
    /// The next meal or water write fails with this code (a locked device, Health Connect's rate limit).
    pub fail_next_write: Option<ErrorCode>,
}

/// In memory, with HealthKit's upsert semantics (a write replaces only with a greater version).
pub struct MemoryHealthStore {
    state: Mutex<HealthMemory>,
}

impl Default for MemoryHealthStore {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryHealthStore {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(HealthMemory {
                available: true,
                ..Default::default()
            }),
        }
    }

    pub fn snapshot(&self) -> HealthMemory {
        lock(&self.state).clone()
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut HealthMemory) -> R) -> R {
        f(&mut lock(&self.state))
    }

    fn check(&self, scope: &str) -> PResult<()> {
        let s = lock(&self.state);
        if !s.available {
            return Err(PlatformError::unavailable(t!(
                "Здоровье недоступно",
                "Health is unavailable"
            )));
        }
        if s.denied.contains(scope) {
            return Err(PlatformError::new(
                ErrorCode::Denied,
                tf!("{scope}: нет разрешения", "{scope}: no permission"),
            ));
        }
        Ok(())
    }
}

impl HealthStore for MemoryHealthStore {
    fn status(&self) -> BoxFuture<'static, PResult<HealthStatus>> {
        let s = lock(&self.state);
        ready(Ok(HealthStatus {
            available: s.available,
            needs_install: s.needs_install,
            requested: s.requested,
        }))
    }

    fn request(&self, scopes: HealthScopes) -> BoxFuture<'static, PResult<HealthGrant>> {
        let mut s = lock(&self.state);
        if !s.available {
            return ready(Err(PlatformError::unavailable(t!(
                "Здоровье недоступно",
                "Health is unavailable"
            ))));
        }
        s.requested = true;
        s.requests.push(scopes.clone());
        let keep = |v: &[String]| {
            v.iter()
                .filter(|x| !s.denied.contains(*x))
                .cloned()
                .collect::<Vec<_>>()
        };
        let grant = HealthGrant {
            granted_write: keep(&scopes.write),
            granted_read: keep(&scopes.read),
        };
        ready(Ok(grant))
    }

    fn write_meals(&self, meals: Vec<HealthMeal>) -> BoxFuture<'static, PResult<u32>> {
        if let Err(e) = self.check("nutrition") {
            return ready(Err(e));
        }
        let mut s = lock(&self.state);
        if let Some(code) = s.fail_next_write.take() {
            return ready(Err(PlatformError::new(code, "write refused")));
        }
        s.write_calls += 1;
        let mut n = 0;
        for m in meals {
            if s.meals
                .get(&m.sync_id)
                .is_none_or(|old| m.version > old.version)
            {
                s.meals.insert(m.sync_id.clone(), m);
                n += 1;
            }
        }
        ready(Ok(n))
    }

    fn delete_meals(&self, sync_ids: Vec<String>) -> BoxFuture<'static, PResult<u32>> {
        if let Err(e) = self.check("nutrition") {
            return ready(Err(e));
        }
        let mut s = lock(&self.state);
        let n = sync_ids
            .iter()
            .filter(|id| s.meals.remove(*id).is_some())
            .count() as u32;
        s.deleted.extend(sync_ids);
        ready(Ok(n))
    }

    fn write_water(&self, items: Vec<HealthWater>) -> BoxFuture<'static, PResult<u32>> {
        if let Err(e) = self.check("water") {
            return ready(Err(e));
        }
        let mut s = lock(&self.state);
        if let Some(code) = s.fail_next_write.take() {
            return ready(Err(PlatformError::new(code, "write refused")));
        }
        s.write_calls += 1;
        let mut n = 0;
        for w in items {
            if s.water
                .get(&w.sync_id)
                .is_none_or(|old| w.version > old.version)
            {
                s.water.insert(w.sync_id.clone(), w);
                n += 1;
            }
        }
        ready(Ok(n))
    }

    fn delete_water(&self, sync_ids: Vec<String>) -> BoxFuture<'static, PResult<u32>> {
        if let Err(e) = self.check("water") {
            return ready(Err(e));
        }
        let mut s = lock(&self.state);
        let n = sync_ids
            .iter()
            .filter(|id| s.water.remove(*id).is_some())
            .count() as u32;
        s.deleted.extend(sync_ids);
        ready(Ok(n))
    }

    fn read_weights(&self, since_ms: i64) -> BoxFuture<'static, PResult<Vec<WeightSample>>> {
        if let Err(e) = self.check("weight") {
            return ready(Err(e));
        }
        ready(Ok(lock(&self.state)
            .weights
            .iter()
            .filter(|w| w.at_ms >= since_ms)
            .cloned()
            .collect()))
    }

    fn read_workouts(&self, since_ms: i64) -> BoxFuture<'static, PResult<Vec<Workout>>> {
        if let Err(e) = self.check("workouts") {
            return ready(Err(e));
        }
        ready(Ok(lock(&self.state)
            .workouts
            .iter()
            .filter(|w| w.start_ms >= since_ms)
            .cloned()
            .collect()))
    }

    fn read_daily(&self, days: u32) -> BoxFuture<'static, PResult<Vec<DailyActivity>>> {
        if let Err(e) = self.check("steps") {
            return ready(Err(e));
        }
        let s = lock(&self.state);
        let skip = s.daily.len().saturating_sub(days as usize);
        ready(Ok(s.daily[skip..].to_vec()))
    }

    fn open(&self) -> BoxFuture<'static, PResult<()>> {
        ready(Ok(()))
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Notifications, background, audio
// ---------------------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct NotifierMemory {
    pub access: NotifyAccess,
    /// The plan of the last `schedule` (it replaces the previous one).
    pub scheduled: Vec<LocalNotification>,
    pub schedule_calls: u32,
    pub shown: Vec<LocalNotification>,
    pub badge: u32,
    pub cancelled: u32,
    /// `show` fails with this (a full notification center, a revoked permission) until cleared.
    pub fail_show: Option<PlatformError>,
}

/// Records notifications.
pub struct MemoryNotifier {
    state: Mutex<NotifierMemory>,
}

impl Default for MemoryNotifier {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryNotifier {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(NotifierMemory {
                access: NotifyAccess::Authorized,
                scheduled: Vec::new(),
                schedule_calls: 0,
                shown: Vec::new(),
                badge: 0,
                cancelled: 0,
                fail_show: None,
            }),
        }
    }

    pub fn snapshot(&self) -> NotifierMemory {
        lock(&self.state).clone()
    }

    pub fn set_access(&self, a: NotifyAccess) {
        lock(&self.state).access = a;
    }

    /// Makes `show` fail (Some) or work again (None).
    pub fn set_fail_show(&self, e: Option<PlatformError>) {
        lock(&self.state).fail_show = e;
    }
}

impl Notifier for MemoryNotifier {
    fn status(&self) -> BoxFuture<'static, PResult<NotifyAccess>> {
        ready(Ok(lock(&self.state).access))
    }

    fn request(&self) -> BoxFuture<'static, PResult<NotifyAccess>> {
        let mut s = lock(&self.state);
        if s.access == NotifyAccess::NotDetermined {
            s.access = NotifyAccess::Authorized;
        }
        ready(Ok(s.access))
    }

    fn schedule(&self, items: Vec<LocalNotification>) -> BoxFuture<'static, PResult<u32>> {
        let mut s = lock(&self.state);
        s.schedule_calls += 1;
        let n = items.len() as u32;
        s.scheduled = items;
        ready(Ok(n))
    }

    fn show(&self, item: LocalNotification) -> BoxFuture<'static, PResult<()>> {
        let mut s = lock(&self.state);
        if let Some(e) = s.fail_show.clone() {
            return ready(Err(e));
        }
        s.shown.push(item);
        ready(Ok(()))
    }

    fn cancel_all(&self) -> BoxFuture<'static, PResult<()>> {
        let mut s = lock(&self.state);
        s.scheduled.clear();
        s.cancelled += 1;
        ready(Ok(()))
    }

    fn badge(&self, count: u32) -> BoxFuture<'static, PResult<()>> {
        lock(&self.state).badge = count;
        ready(Ok(()))
    }
}

/// Remembers the last `bg.schedule`.
#[derive(Default)]
pub struct NoopBackground {
    last: Mutex<Option<(i64, bool)>>,
}

impl NoopBackground {
    pub fn new() -> Self {
        Self::default()
    }

    /// (refresh_after_ms, processing) of the last schedule; None after cancel or never.
    pub fn last(&self) -> Option<(i64, bool)> {
        *lock(&self.last)
    }
}

impl BackgroundScheduler for NoopBackground {
    fn schedule(&self, refresh_after_ms: i64, processing: bool) -> BoxFuture<'static, PResult<()>> {
        *lock(&self.last) = Some((refresh_after_ms, processing));
        ready(Ok(()))
    }

    fn cancel(&self) -> BoxFuture<'static, PResult<()>> {
        *lock(&self.last) = None;
        ready(Ok(()))
    }
}

/// No microphone on this shell.
pub struct UnavailableAudio;

impl AudioRecorder for UnavailableAudio {
    fn start(&self) -> BoxFuture<'static, PResult<()>> {
        ready(Err(PlatformError::unavailable(t!(
            "микрофон здесь недоступен",
            "the microphone isn't available here"
        ))))
    }

    fn stop(&self) -> BoxFuture<'static, PResult<Recording>> {
        ready(Err(PlatformError::unavailable(t!(
            "микрофон здесь недоступен",
            "the microphone isn't available here"
        ))))
    }

    fn cancel(&self) -> BoxFuture<'static, PResult<()>> {
        ready(Ok(()))
    }

    fn level(&self) -> f32 {
        0.0
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Login
// ---------------------------------------------------------------------------------------------------------------

/// The loopback port of the desktop build (registered in Keycloak; ll uses 33419).
pub const LOOPBACK_PORT: u16 = 33420;

type Opener = Arc<dyn Fn(&str) -> io::Result<()> + Send + Sync>;

/// The Keycloak page in the system browser and a one-shot HTTP listener on the loopback redirect.
pub struct LoopbackAuthBrowser {
    port: u16,
    opener: Opener,
    timeout: Duration,
}

impl Default for LoopbackAuthBrowser {
    fn default() -> Self {
        Self::new()
    }
}

impl LoopbackAuthBrowser {
    pub fn new() -> Self {
        Self {
            port: LOOPBACK_PORT,
            opener: Arc::new(open_browser),
            timeout: Duration::from_secs(300),
        }
    }

    /// Another port and another way to "open" the URL (tests drive the page themselves).
    pub fn with(
        port: u16,
        opener: impl Fn(&str) -> io::Result<()> + Send + Sync + 'static,
        timeout: Duration,
    ) -> Self {
        Self {
            port,
            opener: Arc::new(opener),
            timeout,
        }
    }
}

impl AuthBrowser for LoopbackAuthBrowser {
    fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}/callback", self.port)
    }

    fn start(&self, url: String) -> BoxFuture<'static, PResult<String>> {
        let (port, opener, timeout) = (self.port, self.opener.clone(), self.timeout);
        blocking(move || loopback_login(&url, port, &*opener, timeout))
    }
}

fn loopback_login(
    url: &str,
    port: u16,
    opener: &(dyn Fn(&str) -> io::Result<()> + Send + Sync),
    timeout: Duration,
) -> PResult<String> {
    // Bind before the browser opens, so the redirect cannot arrive at a closed port.
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| {
        PlatformError::unavailable(tf!(
            "порт {port} занят: закрой другой вход ({e})",
            "port {port} is busy: close the other sign-in ({e})"
        ))
    })?;
    listener.set_nonblocking(true).map_err(io_err)?;
    opener(url).map_err(|e| {
        PlatformError::unavailable(tf!(
            "не удалось открыть браузер: {e}",
            "couldn't open the browser: {e}"
        ))
    })?;
    let deadline = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                stream.set_nonblocking(false).map_err(io_err)?;
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .map_err(io_err)?;
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_err() {
                    continue;
                }
                // "GET /callback?code=…&state=… HTTP/1.1"
                let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                if !path.starts_with("/callback") {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    continue;
                }
                let text = if path.contains("error=") {
                    t!(
                        "Вход отменён. Можно закрыть вкладку.",
                        "Sign-in cancelled. You can close this tab."
                    )
                } else {
                    t!(
                        "Вход выполнен, можно вернуться в приложение.",
                        "Signed in. You can go back to the app."
                    )
                };
                let (lang, title) = (crate::i18n::current().code(), crate::i18n::app_name());
                let body = format!(
                    "<!doctype html><html lang={lang}><meta charset=utf-8><title>{title}</title><body style='font-family:sans-serif;padding:3em'>{text}</body>"
                );
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                return Ok(format!("http://127.0.0.1:{port}{path}"));
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() > deadline {
                    return Err(PlatformError::new(
                        ErrorCode::Cancelled,
                        t!(
                            "не дождался входа в браузере",
                            "gave up waiting for the browser sign-in"
                        ),
                    ));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(io_err(e)),
        }
    }
}

/// Opens a URL in the system browser.
pub fn open_browser(url: &str) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    let mut cmd = std::process::Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = std::process::Command::new("xdg-open");
    #[cfg(windows)]
    let mut cmd = {
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    };
    cmd.arg(url).spawn().map(drop)
}

type Script = Arc<dyn Fn(String) -> PResult<String> + Send + Sync>;

/// Answers `auth.start` with a closure: the authorization URL in, the redirect URL out.
pub struct ScriptedAuthBrowser {
    redirect_uri: String,
    script: Script,
}

impl ScriptedAuthBrowser {
    pub fn new(
        redirect_uri: impl Into<String>,
        script: impl Fn(String) -> PResult<String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            redirect_uri: redirect_uri.into(),
            script: Arc::new(script),
        }
    }
}

impl AuthBrowser for ScriptedAuthBrowser {
    fn redirect_uri(&self) -> String {
        self.redirect_uri.clone()
    }

    fn start(&self, url: String) -> BoxFuture<'static, PResult<String>> {
        let script = self.script.clone();
        blocking(move || script(url))
    }
}

/// A query parameter of a URL (decoded); the fragment is not part of the query.
pub fn query_param(url: &str, key: &str) -> Option<String> {
    let q = url.split_once('?')?.1;
    let q = q.split('#').next().unwrap_or(q);
    q.split('&').find_map(|kv| {
        kv.split_once('=')
            .filter(|(k, _)| *k == key)
            .map(|(_, v)| crate::auth::dec(v))
    })
}

// ---------------------------------------------------------------------------------------------------------------
// System
// ---------------------------------------------------------------------------------------------------------------

/// `app.*` of the desktop: AppInfo from the environment, URLs in the system browser.
pub struct DesktopSystem {
    info: Mutex<AppInfo>,
}

impl DesktopSystem {
    pub fn new(data_dir: impl Into<PathBuf>, cache_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        let id_file = data_dir.join("installation_id");
        let installation_id = match fs::read_to_string(&id_file) {
            Ok(s) if !s.trim().is_empty() => s.trim().to_string(),
            _ => {
                let id = uuid::Uuid::new_v4().to_string();
                if let Err(e) = write_atomic(&id_file, id.as_bytes(), None) {
                    log::warn!("fake: installation id not saved: {e}");
                }
                id
            }
        };
        let locale = std::env::var("LANG")
            .ok()
            .and_then(|l| l.split('.').next().map(str::to_string))
            .filter(|l| !l.is_empty());
        let timezone = std::env::var("TZ")
            .ok()
            .filter(|t| TimeZone::get(t).is_ok())
            .unwrap_or_else(system_zone_name);
        Self {
            info: Mutex::new(AppInfo {
                platform: "desktop".into(),
                os_version: std::env::consts::OS.into(),
                app_version: env!("CARGO_PKG_VERSION").into(),
                build: "dev".into(),
                device_model: std::env::consts::ARCH.into(),
                flavor: String::new(),
                locale: locale.unwrap_or_else(|| "ru_RU".into()),
                timezone,
                data_dir,
                cache_dir: cache_dir.into(),
                installation_id,
            }),
        }
    }

    pub fn info_now(&self) -> AppInfo {
        lock(&self.info).clone()
    }

    /// The person "travelled": later `app.info` calls report this IANA zone.
    pub fn set_timezone(&self, tz: impl Into<String>) {
        lock(&self.info).timezone = tz.into();
    }
}

/// The desktop's languages: `HZ_LOCALE` (`ru`, `en`: the gallery, e2e runs), else the OS's preferred languages
/// (macOS AppleLanguages, `LANG`/`LANGUAGE` elsewhere), else `LANG`; Russian in the core's own tests.
pub fn desktop_languages() -> Vec<String> {
    if let Some(l) = std::env::var("HZ_LOCALE")
        .ok()
        .filter(|l| !l.trim().is_empty())
    {
        return vec![l.trim().to_string()];
    }
    // The core's own tests are written against Russian, whatever the machine's languages.
    if cfg!(test) {
        return vec!["ru".into()];
    }
    let langs: Vec<String> = sys_locale::get_locales().collect();
    if !langs.is_empty() {
        return langs;
    }
    std::env::var("LANG").ok().into_iter().collect()
}

impl System for DesktopSystem {
    fn info(&self) -> BoxFuture<'static, PResult<AppInfo>> {
        ready(Ok(self.info_now()))
    }

    fn languages(&self) -> BoxFuture<'static, PResult<Vec<String>>> {
        ready(Ok(desktop_languages()))
    }

    fn open_settings(&self) -> BoxFuture<'static, PResult<()>> {
        ready(Ok(()))
    }

    fn open_url(&self, url: String) -> BoxFuture<'static, PResult<()>> {
        ready(open_browser(&url).map_err(|e| {
            PlatformError::unavailable(tf!(
                "не удалось открыть ссылку: {e}",
                "couldn't open the link: {e}"
            ))
        }))
    }

    fn share_text(&self, text: String) -> BoxFuture<'static, PResult<()>> {
        log::info!("share: {text}");
        ready(Ok(()))
    }

    fn haptic(&self, _kind: Haptic) {}

    fn keyboard(&self, _show: bool, _kind: KeyboardKind) {}
}

// ---------------------------------------------------------------------------------------------------------------
// Assembly
// ---------------------------------------------------------------------------------------------------------------

/// The desktop platform and its concrete parts.
pub struct FakeParts {
    pub platform: Platform,
    pub system: Arc<DesktopSystem>,
    pub secure: Arc<FileSecureStore>,
    pub photos: Arc<FolderPhotoLibrary>,
    pub health: Arc<MemoryHealthStore>,
    pub notifier: Arc<MemoryNotifier>,
    pub background: Arc<NoopBackground>,
}

/// Everything under `data_dir`: state files, `cache/`, `secure/`, and the photo fixtures in `photos/` (or in
/// `$HZ_PHOTOS`). The login opens the system browser with the loopback redirect.
pub fn parts(data_dir: impl Into<PathBuf>, server: impl Into<String>) -> FakeParts {
    let data_dir = data_dir.into();
    let cache = data_dir.join("cache");
    let photos_dir = std::env::var_os("HZ_PHOTOS")
        .map(PathBuf::from)
        .unwrap_or_else(|| data_dir.join("photos"));
    let system = Arc::new(DesktopSystem::new(data_dir.clone(), cache.clone()));
    let secure = Arc::new(FileSecureStore::new(data_dir.join("secure")));
    let photos = Arc::new(FolderPhotoLibrary::new(photos_dir, cache));
    let health = Arc::new(MemoryHealthStore::new());
    let notifier = Arc::new(MemoryNotifier::new());
    let background = Arc::new(NoopBackground::new());
    let platform = Platform {
        system: system.clone(),
        auth: Arc::new(LoopbackAuthBrowser::new()),
        secure: secure.clone(),
        photos: photos.clone(),
        health: health.clone(),
        notifier: notifier.clone(),
        background: background.clone(),
        audio: Arc::new(UnavailableAudio),
        events: EventBus::new(),
        server: server.into(),
    };
    FakeParts {
        platform,
        system,
        secure,
        photos,
        health,
        notifier,
        background,
    }
}

/// The desktop platform (see [`parts`]).
pub fn platform(data_dir: impl Into<PathBuf>, server: impl Into<String>) -> Platform {
    parts(data_dir, server).platform
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    fn jpeg(path: &Path, w: u32, h: u32) {
        let img: ImageBuffer<Rgb<u8>, Vec<u8>> =
            ImageBuffer::from_fn(w, h, |x, y| Rgb([(x % 256) as u8, (y % 256) as u8, 128]));
        img.save(path).unwrap();
    }

    /// A minimal JPEG with an EXIF APP1 segment carrying DateTimeOriginal (+ OffsetTimeOriginal).
    pub(crate) fn jpeg_with_exif(path: &Path, when: &str, offset: Option<&str>) {
        let mut buf = Vec::new();
        let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_pixel(16, 8, Rgb([200, 10, 10]));
        DynamicImage::ImageRgb8(img)
            .write_to(&mut io::Cursor::new(&mut buf), image::ImageFormat::Jpeg)
            .unwrap();
        // TIFF, little endian: IFD0 with one entry (ExifIFDPointer) → Exif IFD with DateTimeOriginal [+ offset].
        let mut entries: Vec<(u16, Vec<u8>)> = vec![(0x9003, format!("{when}\0").into_bytes())];
        if let Some(o) = offset {
            entries.push((0x9011, format!("{o}\0").into_bytes()));
        }
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8u32.to_le_bytes());
        // IFD0 at 8: 1 entry, then next IFD = 0.
        tiff.extend_from_slice(&1u16.to_le_bytes());
        let exif_ifd_at: u32 = 8 + 2 + 12 + 4;
        tiff.extend_from_slice(&0x8769u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes()); // LONG
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&exif_ifd_at.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        // Exif IFD.
        let n = entries.len() as u16;
        let data_at = exif_ifd_at + 2 + 12 * u32::from(n) + 4;
        tiff.extend_from_slice(&n.to_le_bytes());
        let mut data = Vec::new();
        for (tag, value) in &entries {
            tiff.extend_from_slice(&tag.to_le_bytes());
            tiff.extend_from_slice(&2u16.to_le_bytes()); // ASCII
            tiff.extend_from_slice(&(value.len() as u32).to_le_bytes());
            if value.len() <= 4 {
                let mut v = value.clone();
                v.resize(4, 0);
                tiff.extend_from_slice(&v);
            } else {
                tiff.extend_from_slice(&(data_at + data.len() as u32).to_le_bytes());
                data.extend_from_slice(value);
            }
        }
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(&data);
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
        out.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(&app1);
        out.extend_from_slice(&buf[2..]); // the encoder's JPEG without its SOI
        fs::write(path, out).unwrap();
    }

    #[test]
    fn folder_library_scans_by_arrival_with_a_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let lib = FolderPhotoLibrary::new(dir.path(), dir.path().join("cache"))
            .with_zone(TimeZone::get("Europe/Berlin").unwrap());
        let added = |name: &str, ms: i64| {
            fs::write(dir.path().join(name), format!(r#"{{"added_ms": {ms}}}"#)).unwrap()
        };
        jpeg_with_exif(
            &dir.path().join("food_lunch.jpg"),
            "2026:12:26 13:05:00",
            None,
        );
        added("food_lunch.json", 20);
        jpeg_with_exif(
            &dir.path().join("receipt_1.jpg"),
            "2026:12:26 13:40:00",
            Some("+01:00"),
        );
        added("receipt_1.json", 30);
        jpeg(&dir.path().join("screenshot_1.png"), 8, 8);
        fs::write(
            dir.path().join("screenshot_1.json"),
            r#"{"taken_ms": 1798280000000, "added_ms": 10}"#,
        )
        .unwrap();
        jpeg(&dir.path().join("cat.jpg"), 8, 8);
        fs::write(
            dir.path().join("cat.json"),
            r#"{"taken": "2026-12-26T14:00:00+01:00", "kind": "other", "added_ms": 40}"#,
        )
        .unwrap();
        fs::write(dir.path().join("notes.txt"), "not a photo").unwrap();

        let all = lib.assets().unwrap();
        let ids: Vec<&str> = all.iter().map(|a| a.asset.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "screenshot_1.png",
                "food_lunch.jpg",
                "receipt_1.jpg",
                "cat.jpg"
            ]
        );
        let food = &all[1].asset;
        assert_eq!(food.kind, AssetKind::Food);
        assert_eq!(food.taken_ms, 1_798_286_700_000); // 13:05 Berlin from EXIF without an offset
        assert_eq!((food.width, food.height), (16, 8));
        assert_eq!(all[2].asset.taken_ms, 1_798_288_800_000); // 13:40 +01:00
        assert!(all[0].asset.screenshot);
        assert_eq!(all[3].asset.kind, AssetKind::Other);

        let p1 = lib.scan_now(0, 2, "").unwrap();
        assert_eq!(p1.assets.len(), 2);
        assert!(p1.more);
        let p2 = lib.scan_now(0, 2, &p1.cursor).unwrap();
        assert_eq!(
            p2.assets.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            vec!["receipt_1.jpg", "cat.jpg"]
        );
        assert!(!p2.more);
        let p3 = lib.scan_now(0, 2, &p2.cursor).unwrap();
        assert!(p3.assets.is_empty() && !p3.more && p3.cursor == p2.cursor);
        // An old photo that arrives later (synced from another device) comes after the cursor.
        jpeg(&dir.path().join("food_old.jpg"), 8, 8);
        fs::write(
            dir.path().join("food_old.json"),
            r#"{"taken_ms": 1798270000000, "added_ms": 50}"#,
        )
        .unwrap();
        let p4 = lib.scan_now(0, 2, &p2.cursor).unwrap();
        assert_eq!(
            p4.assets.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            vec!["food_old.jpg"]
        );
        let since = lib.scan_now(25, 10, "").unwrap();
        assert_eq!(since.assets.len(), 3);
        assert_eq!(
            lib.scan_now(0, 2, "garbage").unwrap_err().code,
            ErrorCode::InvalidArgs
        );
        lib.set_access(PhotoAccess::Denied);
        assert_eq!(lib.scan_now(0, 2, "").unwrap_err().code, ErrorCode::Denied);
    }

    #[test]
    fn export_downscales_into_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        jpeg(&dir.path().join("food_big.jpg"), 400, 300);
        let lib = FolderPhotoLibrary::new(dir.path(), dir.path().join("cache"));
        let out = crate::rt::block_on(lib.export("food_big.jpg".into(), 100, 0.85)).unwrap();
        assert_eq!((out.width, out.height), (100, 75));
        assert!(out.path.starts_with(dir.path().join("cache")));
        assert_eq!(out.bytes, fs::metadata(&out.path).unwrap().len());
        assert_eq!(&fs::read(&out.path).unwrap()[..2], &[0xFF, 0xD8]);
        let small = crate::rt::block_on(lib.export("food_big.jpg".into(), 2048, 0.85)).unwrap();
        assert_eq!((small.width, small.height), (400, 300));
        let missing = crate::rt::block_on(lib.export("nope.jpg".into(), 100, 0.85)).unwrap_err();
        assert_eq!(missing.code, ErrorCode::NotFound);
        let escape =
            crate::rt::block_on(lib.export("../food_big.jpg".into(), 100, 0.85)).unwrap_err();
        assert_eq!(escape.code, ErrorCode::NotFound);
    }

    #[test]
    fn pick_and_capture_folders() {
        let dir = tempfile::tempdir().unwrap();
        let lib = FolderPhotoLibrary::new(dir.path(), dir.path().join("cache"));
        assert_eq!(
            crate::rt::block_on(lib.pick(3)).unwrap_err().code,
            ErrorCode::Cancelled
        );
        fs::create_dir_all(dir.path().join("pick")).unwrap();
        for n in ["a.jpg", "b.jpg", "c.jpg"] {
            jpeg(&dir.path().join("pick").join(n), 20, 10);
        }
        let picked = crate::rt::block_on(lib.pick(2)).unwrap();
        assert_eq!(picked.len(), 2);
        assert!(picked.iter().all(|p| p.taken_ms.is_some() && p.width == 20));
        assert_eq!(
            crate::rt::block_on(lib.capture()).unwrap_err().code,
            ErrorCode::Unavailable
        );
        fs::create_dir_all(dir.path().join("camera")).unwrap();
        jpeg(&dir.path().join("camera").join("shot.jpg"), 30, 30);
        let shot = crate::rt::block_on(lib.capture()).unwrap();
        assert_eq!(shot.width, 30);
    }

    #[test]
    fn file_secure_store_is_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let s = FileSecureStore::new(dir.path().join("secure"));
        crate::rt::block_on(async move {
            assert_eq!(s.get("tokens".into()).await.unwrap(), None);
            s.set("tokens".into(), "{\"a\":1}".into()).await.unwrap();
            assert_eq!(
                s.get("tokens".into()).await.unwrap().as_deref(),
                Some("{\"a\":1}")
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode = fs::metadata(s.path("tokens")).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600);
                let dmode = fs::metadata(&s.dir).unwrap().permissions().mode() & 0o777;
                assert_eq!(dmode, 0o700);
            }
            s.delete("tokens".into()).await.unwrap();
            s.delete("tokens".into()).await.unwrap();
            assert_eq!(s.get("tokens".into()).await.unwrap(), None);
            // Keys cannot escape the directory.
            assert!(s.path("../../etc/passwd").starts_with(&s.dir));
        });
    }

    #[test]
    fn memory_health_store_upserts_by_version() {
        let h = MemoryHealthStore::new();
        let meal = |v| HealthMeal {
            sync_id: "hvatit:meal:1".into(),
            version: v,
            at_ms: 1,
            name: "Борщ".into(),
            meal_type: "lunch".into(),
            kcal: 640.0,
            protein_g: 1.0,
            fat_g: 1.0,
            carbs_g: 1.0,
            fiber_g: 1.0,
        };
        crate::rt::block_on(async move {
            assert_eq!(h.write_meals(vec![meal(5)]).await.unwrap(), 1);
            assert_eq!(h.write_meals(vec![meal(5)]).await.unwrap(), 0);
            assert_eq!(h.write_meals(vec![meal(3)]).await.unwrap(), 0);
            assert_eq!(h.write_meals(vec![meal(7)]).await.unwrap(), 1);
            assert_eq!(h.snapshot().meals["hvatit:meal:1"].version, 7);
            assert_eq!(
                h.delete_meals(vec!["hvatit:meal:1".into()]).await.unwrap(),
                1
            );
            h.with(|s| {
                s.denied.insert("nutrition".into());
            });
            assert_eq!(
                h.write_meals(vec![meal(9)]).await.unwrap_err().code,
                ErrorCode::Denied
            );
            let g = h
                .request(HealthScopes {
                    write: vec!["nutrition".into(), "water".into()],
                    read: vec![],
                })
                .await
                .unwrap();
            assert_eq!(g.granted_write, vec!["water"]);
        });
    }

    #[test]
    fn loopback_login_returns_the_callback() {
        // A free port, then the "browser" requests the callback itself.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let b = LoopbackAuthBrowser::with(
            port,
            move |_url| {
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(100));
                    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
                    write!(s, "GET /favicon.ico HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
                    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
                    write!(
                        s,
                        "GET /callback?code=abc&state=xyz HTTP/1.1\r\nHost: x\r\n\r\n"
                    )
                    .unwrap();
                    let mut resp = String::new();
                    let _ = io::Read::read_to_string(&mut s, &mut resp);
                    assert!(resp.contains("Вход выполнен"));
                });
                Ok(())
            },
            Duration::from_secs(10),
        );
        assert_eq!(
            b.redirect_uri(),
            format!("http://127.0.0.1:{port}/callback")
        );
        let url = crate::rt::block_on(b.start("https://idp/auth".into())).unwrap();
        assert_eq!(
            url,
            format!("http://127.0.0.1:{port}/callback?code=abc&state=xyz")
        );
        assert_eq!(query_param(&url, "code").as_deref(), Some("abc"));
        // Nobody comes: cancelled after the timeout.
        let b = LoopbackAuthBrowser::with(port, |_| Ok(()), Duration::from_millis(300));
        assert_eq!(
            crate::rt::block_on(b.start("x".into())).unwrap_err().code,
            ErrorCode::Cancelled
        );
    }

    #[test]
    fn desktop_platform_assembles() {
        let dir = tempfile::tempdir().unwrap();
        let p = parts(dir.path(), "http://127.0.0.1:9090");
        let info = crate::rt::block_on(p.platform.system.info()).unwrap();
        assert_eq!(info.platform, "desktop");
        assert_eq!(info.data_dir, dir.path());
        assert!(!info.installation_id.is_empty());
        // The installation id is stable.
        let again = DesktopSystem::new(dir.path(), dir.path().join("cache")).info_now();
        assert_eq!(again.installation_id, info.installation_id);
        assert_eq!(p.platform.auth.redirect_uri(), crate::DESKTOP_REDIRECT_URI);
        assert_eq!(p.platform.server, "http://127.0.0.1:9090");
    }
}
