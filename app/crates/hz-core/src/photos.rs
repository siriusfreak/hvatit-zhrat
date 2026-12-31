//! The automatic loop (ADR A11) and manual photo input.
//!
//! One [`PhotoPipeline::run_pass`] is a resumable state machine over the persisted upload queue:
//!
//! 1. **scan** the library page by page from the persisted cursor (the first run starts at local midnight of the
//!    day the person switched the loop on); keep `food`, `receipt`, `scale`, drop screenshots and `other`, and
//!    photos captured before that midnight or more than 3 days ago (the platforms page by arrival, so an
//!    archive synced today would otherwise flood the inbox);
//! 2. **group** by capture time with [`group_photos`] (food: gap ≤ 25 min, span ≤ 90 min, ≤ 8 photos; receipts
//!    and scales: consecutive shots ≤ 2 min apart); a food photo within 25 min of a submitted group whose
//!    draft is still open joins that draft instead (AddPhotosToDraft);
//! 3. **upload** each kept photo once (export ≤ 2048 px, JPEG q 0.85) with a persisted `client_photo_id`;
//! 4. **submit** every settled group (20 min without a new photo; receipts and scales after 2 min) with a
//!    persisted `client_group_id` right after its own uploads, and remember group → draft. Late photos follow,
//!    then the photos of groups still growing are uploaded ahead (their submit is quick once they settle).
//!
//! Client ids are derived from the installation and the asset (UUID v8 of a SHA-256), then persisted: if the
//! state files are lost, a re-scan produces the same ids and the server answers "duplicate" instead of
//! making a second draft. Every step is persisted before the next one; failures back off per item; a pass
//! honours a deadline (every platform call and RPC is bounded by it; uploads stop early enough to leave the
//! submits their time) and an upload cap, and publishes [`PhotoProgress`] («Нашёл 3 фото, загружаю 1 из 3»).
//!
//! Manual input (picker, camera, «Поделиться») is a [`ManualJob`]: uploaded and submitted at once, retried by
//! later passes when the network was away.
//!
//! [`cleanup`]: Settings «Удалять фото записанных приёмов из галереи» (the library photos of confirmed meals,
//! in batches behind one system confirmation).
pub mod cleanup;

use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64},
    },
    time::{Duration, Instant},
};

use futures::lock::Mutex as AsyncMutex;
use sha2::{Digest as _, Sha256};
use tonic::Code;

use crate::{
    api::{ApiError, Backend},
    events::Observable,
    format::{self, words},
    pb,
    platform::{
        AppInfo, AssetKind, ErrorCode, ExportedImage, PhotoAccess, PhotoStatus, Platform,
        PlatformError,
    },
    rt::on_rt,
    storage::{
        AutoImport, GroupDraft, GroupDrafts, ManualItem, ManualJob, PhotoQueue, QueuedPhoto,
        ScanCursor, Settings, Store,
    },
    time::{
        DAY_MS, DeviceZone, HOUR_MS, MINUTE_MS, SECOND_MS, local_midnight_ms, now_ms, to_proto,
    },
};

/// Food photos further apart than this are different meals.
pub const GAP_MS: i64 = 25 * MINUTE_MS;
/// A meal is at most this long from its first photo to its last.
pub const SPAN_MS: i64 = 90 * MINUTE_MS;
pub const MAX_GROUP: usize = 8;
/// Receipt (and scale) shots this close together are one receipt photographed in parts.
pub const RECEIPT_GAP_MS: i64 = 2 * MINUTE_MS;
/// A food group is settled after this long without a new photo.
pub const SETTLE_MS: i64 = 20 * MINUTE_MS;
/// A food photo this close to a submitted group joins its open draft.
pub const LATE_MS: i64 = 25 * MINUTE_MS;
/// SubmitPhotoGroup takes 1..10 keys.
pub const MAX_DRAFT_PHOTOS: usize = 10;
pub const EXPORT_MAX_EDGE: u32 = 2048;
pub const EXPORT_QUALITY: f32 = 0.85;
pub const SCAN_PAGE: u32 = 200;
/// A background run classifies fewer assets per `photos.scan` call (Vision / ML Kit run on every one of them).
pub const BACKGROUND_SCAN_PAGE: u32 = 50;
const DONE_KEEP_MS: i64 = 14 * DAY_MS;
const GROUP_KEEP_MS: i64 = 3 * DAY_MS;
/// After a complete scan the lower bound moves up to now − this (a reset cursor never re-reads months).
const SINCE_FLOOR_MS: i64 = 2 * DAY_MS;
const MAX_ATTEMPTS: u32 = 8;
/// Photos captured longer ago than this are not meals to log now (a restored backup, an imported archive).
pub const MAX_AGE_MS: i64 = 3 * DAY_MS;
const MANUAL_MAX_AGE_MS: i64 = DAY_MS;
const MANUAL_MAX_ATTEMPTS: u32 = 20;
/// Steps are not started when less than this is left before the deadline.
const STEP_RESERVE: Duration = Duration::from_secs(2);
/// Uploads stop this long before the deadline: the submits after them still get their time.
const SUBMIT_RESERVE: Duration = Duration::from_secs(3);
/// A bounded call gives up this long before the deadline.
const CALL_MARGIN: Duration = Duration::from_millis(500);

// ---------------------------------------------------------------------------------------------------------------
// Grouping (pure)
// ---------------------------------------------------------------------------------------------------------------

/// A kept photo, as the grouping sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub id: String,
    pub taken_ms: i64,
    pub kind: AssetKind,
}

/// Photos of one meal (or one receipt, one weigh-in).
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub kind: AssetKind,
    /// In capture order.
    pub ids: Vec<String>,
    pub first_ms: i64,
    pub last_ms: i64,
    /// No more photos are expected: submit it.
    pub settled: bool,
}

/// Groups photos by capture time, each kind on its own (a receipt shot between two plates does not split the
/// meal). `other` photos are ignored. Groups come out ordered by their first photo.
pub fn group_photos(cands: &[Candidate], now_ms: i64) -> Vec<Group> {
    let mut out = Vec::new();
    for kind in [AssetKind::Food, AssetKind::Receipt, AssetKind::Scale] {
        let mut v: Vec<&Candidate> = cands.iter().filter(|c| c.kind == kind).collect();
        v.sort_by(|a, b| a.taken_ms.cmp(&b.taken_ms).then_with(|| a.id.cmp(&b.id)));
        let mut groups: Vec<Group> = Vec::new();
        for c in v {
            match groups.last_mut() {
                Some(g) if fits(g, c.taken_ms) => {
                    g.ids.push(c.id.clone());
                    g.last_ms = c.taken_ms;
                }
                _ => groups.push(Group {
                    kind,
                    ids: vec![c.id.clone()],
                    first_ms: c.taken_ms,
                    last_ms: c.taken_ms,
                    settled: false,
                }),
            }
        }
        let n = groups.len();
        for (i, g) in groups.iter_mut().enumerate() {
            // A later group exists: no photo between can come (except a late one, which joins the draft).
            g.settled = i + 1 < n || is_closed(g, now_ms);
        }
        out.extend(groups);
    }
    out.sort_by(|a, b| a.first_ms.cmp(&b.first_ms).then_with(|| a.ids.cmp(&b.ids)));
    out
}

fn fits(g: &Group, t: i64) -> bool {
    if g.ids.len() >= MAX_GROUP {
        return false;
    }
    match g.kind {
        AssetKind::Food => t - g.last_ms <= GAP_MS && t - g.first_ms <= SPAN_MS,
        _ => t - g.last_ms <= RECEIPT_GAP_MS,
    }
}

/// By the clock now, nothing can join the group any more.
fn is_closed(g: &Group, now_ms: i64) -> bool {
    if g.ids.len() >= MAX_GROUP {
        return true;
    }
    match g.kind {
        AssetKind::Food => now_ms - g.last_ms >= SETTLE_MS || now_ms - g.first_ms > SPAN_MS,
        _ => now_ms - g.last_ms >= RECEIPT_GAP_MS,
    }
}

/// What a manual submission ended with: the draft, and whether the photos joined an existing one (ADR-0004 §5)
/// — a draft of the same meal, or an EDIT draft of a saved meal (`joined_meal_id`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sent {
    pub draft: pb::Draft,
    pub joined: bool,
    pub joined_meal_id: i64,
    /// The group's own id: `DetachDraftPhotos.join_id` splits these photos off again.
    pub group_id: String,
}

/// Whether photos sent by hand ask to join the draft of their meal: only with a real capture time (the camera's
/// shot; every picked photo dated by the library; every shared file dated by its EXIF).
pub fn joins_nearby(origin: pb::DraftOrigin, images: &[ExportedImage]) -> bool {
    match origin {
        pb::DraftOrigin::Camera => true,
        pb::DraftOrigin::Gallery | pb::DraftOrigin::Share => {
            !images.is_empty() && images.iter().all(|i| i.taken_ms.is_some())
        }
        _ => false,
    }
}

/// A stable UUID (version 8) for `kind` of `asset` on this installation: the same asset gives the same id
/// after the state files are lost.
pub fn derive_id(kind: &str, installation_id: &str, asset: &str) -> String {
    let h = Sha256::digest(format!("hvatit/{kind}/{installation_id}/{asset}").as_bytes());
    let mut b = [0u8; 16];
    b.copy_from_slice(&h[..16]);
    b[6] = (b[6] & 0x0f) | 0x80;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(b).to_string()
}

pub fn hint_of(kind: AssetKind) -> pb::PhotoHint {
    match kind {
        AssetKind::Food => pb::PhotoHint::Food,
        AssetKind::Receipt => pb::PhotoHint::Receipt,
        AssetKind::Scale => pb::PhotoHint::Scale,
        AssetKind::Other => pb::PhotoHint::Unspecified,
    }
}

/// "food:0.91,salad:0.62" (UploadPhotoRequest.labels, diagnostics).
pub fn labels_string(labels: &[(String, f32)]) -> String {
    labels
        .iter()
        .take(8)
        .map(|(l, s)| format!("{}:{s:.2}", l.replace([',', ':'], " ")))
        .collect::<Vec<_>>()
        .join(",")
}

/// JPEG, PNG or WebP by the file's first bytes (what UploadPhoto accepts); JPEG when unsure.
pub fn sniff_mime(head: &[u8]) -> &'static str {
    if head.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png"
    } else if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "image/jpeg"
    }
}

/// Backoff of a failed item: 30 s, 1, 2, 4 … 60 min.
fn retry_delay_ms(attempts: u32) -> i64 {
    let base = (30 * SECOND_MS).saturating_mul(1 << attempts.saturating_sub(1).min(7));
    crate::api::jitter(Duration::from_millis(base.min(HOUR_MS) as u64)).as_millis() as i64
}

// ---------------------------------------------------------------------------------------------------------------
// Progress and reports
// ---------------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Scanning,
    Uploading,
    Submitting,
}

/// Why a pass stopped before the end; the rest stays queued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    Deadline,
    UploadCap,
    Offline,
    /// The server's photo storage is down.
    StorageDown,
    /// AccountService.SetConsent(ai_photos = true) first.
    ConsentRequired,
    /// The daily limit of automatic drafts.
    Limit,
    /// No access to the library (or this build cannot scan it).
    NoAccess,
    SignedOut,
    /// Pending approval or blocked.
    AccountClosed,
}

impl StopReason {
    pub fn message(self) -> &'static str {
        match self {
            StopReason::Deadline => t!(
                "Не успел всё — догружу в следующий раз",
                "Didn't get to everything — I'll upload the rest next time"
            ),
            StopReason::UploadCap => t!(
                "Остальное догружу чуть позже",
                "I'll upload the rest a bit later"
            ),
            StopReason::Offline => t!(
                "Нет связи — догружу, когда появится",
                "No connection — I'll upload once it's back"
            ),
            StopReason::StorageDown => t!(
                "Хранилище фото на сервере прилегло — попробую позже",
                "The server's photo storage is down — I'll try later"
            ),
            StopReason::ConsentRequired => t!(
                "Нужно согласие на распознавание фото",
                "Photo recognition needs your consent"
            ),
            StopReason::Limit => t!(
                "На сегодня лимит фото исчерпан — продолжу завтра",
                "Today's photo limit is used up — I'll continue tomorrow"
            ),
            StopReason::NoAccess => t!(
                "Нет доступа к фото — разреши его в настройках",
                "No access to photos — allow it in Settings"
            ),
            StopReason::SignedOut => t!("Нужно войти заново", "Please sign in again"),
            StopReason::AccountClosed => t!(
                "Доступ к сервису пока не открыт",
                "You don't have access yet"
            ),
        }
    }

    /// The person has to do something (not just wait).
    pub fn needs_person(self) -> bool {
        matches!(
            self,
            StopReason::ConsentRequired
                | StopReason::NoAccess
                | StopReason::SignedOut
                | StopReason::AccountClosed
        )
    }
}

/// What the loop is doing, for the UI.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhotoProgress {
    pub phase: Phase,
    /// New photos kept by this pass.
    pub found: usize,
    pub to_upload: usize,
    pub uploaded: usize,
    pub submitted: usize,
    /// Photos in groups that have not settled yet.
    pub waiting: usize,
    pub stop: Option<StopReason>,
    /// In the person's language, ready to show.
    pub message: String,
}

impl PhotoProgress {
    fn render(&mut self) {
        self.message = match (self.phase, self.stop) {
            (Phase::Idle, Some(s)) => s.message().to_string(),
            (_, Some(s)) if s.needs_person() => s.message().to_string(),
            (Phase::Scanning, _) => t!("Ищу новые фото…", "Looking for new photos…").to_string(),
            (Phase::Uploading, _) => {
                let i = (self.uploaded + 1).min(self.to_upload.max(1));
                if self.found > 0 {
                    tf!(
                        "Нашёл {}, загружаю {i} из {}",
                        "Found {}, uploading {i} of {}",
                        format::count(self.found as i64, words::PHOTOS),
                        self.to_upload
                    )
                } else {
                    tf!(
                        "Загружаю фото {i} из {}",
                        "Uploading photo {i} of {}",
                        self.to_upload
                    )
                }
            }
            (Phase::Submitting, _) => {
                t!("Собираю черновики…", "Putting drafts together…").to_string()
            }
            (Phase::Idle, None) => {
                if self.submitted > 0 {
                    tf!(
                        "Готово: {} на разборе",
                        "Done: {} being analyzed",
                        format::count(self.submitted as i64, words::DRAFTS)
                    )
                } else if self.waiting > 0 {
                    t!(
                        "Жду — вдруг будет ещё фото к этому приёму",
                        "Waiting in case more photos of this meal show up"
                    )
                    .to_string()
                } else if self.found == 0 {
                    t!("Новых фото с едой нет", "No new food photos").to_string()
                } else {
                    t!("Всё загружено", "All uploaded").to_string()
                }
            }
        };
    }
}

/// One pass, as the background run reports it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PassReport {
    pub scanned: usize,
    pub kept: usize,
    pub uploaded: usize,
    pub submitted: usize,
    pub added_late: usize,
    pub manual_done: usize,
    /// Drafts created or changed by this pass (as the server answered).
    pub drafts: Vec<pb::Draft>,
    /// Photos still queued after the pass (waiting to settle, to upload or to submit).
    pub pending: usize,
    pub waiting: usize,
    pub stop: Option<StopReason>,
    pub errors: Vec<String>,
}

/// A group of the queue not submitted yet ([`PhotoPipeline::local_groups`]).
#[derive(Clone, Debug, PartialEq)]
pub struct LocalGroup {
    /// Its client_group_id; "" until the first pass has grouped its photos.
    pub id: String,
    pub kind: AssetKind,
    /// In capture order.
    pub asset_ids: Vec<String>,
    pub first_ms: i64,
    pub last_ms: i64,
    /// No more photos are expected (or the person said «Отправить»): it goes out with the next pass.
    pub settled: bool,
    /// Photos of it already on the server.
    pub uploaded: usize,
    /// The last failure of an upload or of its submit ("" = none).
    pub last_error: String,
    /// Backing off after a failure: the next try is not before this.
    pub retry_at_ms: Option<i64>,
}

impl LocalGroup {
    /// When it settles by itself (food: 20 quiet minutes after its last photo, or once its 90 minutes are used
    /// up; receipts and scales: 2 quiet minutes), as `group_photos` decides it.
    pub fn settles_at_ms(&self) -> i64 {
        if self.kind == AssetKind::Food {
            (self.last_ms + SETTLE_MS).min(self.first_ms + SPAN_MS + 1)
        } else {
            self.last_ms + RECEIPT_GAP_MS
        }
    }
}

/// Bounds of one pass.
#[derive(Clone, Copy, Debug)]
pub struct PassLimits {
    pub deadline: Option<Instant>,
    pub max_uploads: usize,
    pub max_scan_pages: usize,
    /// Assets per `photos.scan` call.
    pub scan_page: u32,
}

impl PassLimits {
    /// The app is open: no deadline.
    pub fn foreground() -> Self {
        Self {
            deadline: None,
            max_uploads: 60,
            max_scan_pages: 20,
            scan_page: SCAN_PAGE,
        }
    }

    /// A background task with its deadline.
    pub fn background(deadline: Instant) -> Self {
        Self {
            deadline: Some(deadline),
            max_uploads: 12,
            max_scan_pages: 5,
            scan_page: BACKGROUND_SCAN_PAGE,
        }
    }
}

/// Why a manual submission failed.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum CaptureError {
    #[error("{0}")]
    Platform(PlatformError),
    #[error("{0}")]
    Api(ApiError),
    #[error("{}", t!("Нечего отправлять: фото не нашлись", "Nothing to send: the photos weren't found"))]
    Empty,
}

enum Outcome {
    Stop(StopReason),
    Retry(String),
    Fail(String),
}

fn classify(e: &ApiError) -> Outcome {
    use pb::Reason as R;
    if e.is_unauthenticated() {
        return Outcome::Stop(StopReason::SignedOut);
    }
    match e.reason {
        R::ConsentRequired => return Outcome::Stop(StopReason::ConsentRequired),
        R::Limit => return Outcome::Stop(StopReason::Limit),
        R::StorageUnavailable => return Outcome::Stop(StopReason::StorageDown),
        R::PendingApproval | R::Blocked => return Outcome::Stop(StopReason::AccountClosed),
        _ => {}
    }
    match e.code {
        Code::Unavailable | Code::DeadlineExceeded => Outcome::Stop(StopReason::Offline),
        Code::ResourceExhausted => Outcome::Stop(StopReason::Limit),
        Code::PermissionDenied => Outcome::Stop(StopReason::AccountClosed),
        Code::InvalidArgument | Code::OutOfRange => Outcome::Fail(e.message.clone()),
        _ => Outcome::Retry(e.message.clone()),
    }
}

struct Budget {
    deadline: Option<Instant>,
    max_uploads: usize,
    uploads: usize,
}

impl Budget {
    fn out_of_time(&self) -> bool {
        self.deadline
            .is_some_and(|d| Instant::now() + STEP_RESERVE >= d)
    }

    /// No upload is started when it would eat the time of the submits after it.
    fn uploads_out_of_time(&self) -> bool {
        self.deadline
            .is_some_and(|d| Instant::now() + STEP_RESERVE + SUBMIT_RESERVE >= d)
    }

    fn remaining(&self) -> Option<Duration> {
        self.deadline
            .map(|d| d.saturating_duration_since(Instant::now()))
    }

    /// What an upload may use.
    fn upload_remaining(&self) -> Option<Duration> {
        self.remaining().map(|r| r.saturating_sub(SUBMIT_RESERVE))
    }
}

/// A computed group of this pass with its client_group_id.
#[derive(Clone, Debug)]
struct Planned {
    id: String,
    kind: AssetKind,
    ids: Vec<String>,
    first_ms: i64,
    last_ms: i64,
    settled: bool,
}

type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// The photo loop. Clone freely.
#[derive(Clone)]
pub struct PhotoPipeline {
    inner: Arc<Inner>,
}

struct Inner {
    platform: Platform,
    store: Store,
    backend: Arc<dyn Backend>,
    installation_id: String,
    tz: DeviceZone,
    progress: Observable<PhotoProgress>,
    running: AsyncMutex<()>,
    clock: Clock,
    /// The gallery cleanup ([`cleanup`]): one batch at a time, only in the foreground, debounced by generation.
    cleaning: AsyncMutex<()>,
    foreground: AtomicBool,
    cleanup_gen: AtomicU64,
    cleanup: Observable<cleanup::CleanupView>,
    foreground_delay_ms: AtomicU64,
    confirm_delay_ms: AtomicU64,
}

impl PhotoPipeline {
    pub fn new(
        platform: Platform,
        store: Store,
        backend: Arc<dyn Backend>,
        info: &AppInfo,
    ) -> Self {
        Self::with_clock(platform, store, backend, info, Arc::new(now_ms))
    }

    /// With another clock (tests and the e2e harness move time to settle groups).
    pub fn with_clock(
        platform: Platform,
        store: Store,
        backend: Arc<dyn Backend>,
        info: &AppInfo,
        clock: Clock,
    ) -> Self {
        let zone = DeviceZone::new(&info.timezone);
        Self::build(platform, store, backend, info, clock, zone)
    }

    /// With the device zone shared by the rest of the core ([`crate::Core`] moves it when the person travels).
    pub fn with_zone(
        platform: Platform,
        store: Store,
        backend: Arc<dyn Backend>,
        info: &AppInfo,
        zone: DeviceZone,
    ) -> Self {
        Self::build(platform, store, backend, info, Arc::new(now_ms), zone)
    }

    fn build(
        platform: Platform,
        store: Store,
        backend: Arc<dyn Backend>,
        info: &AppInfo,
        clock: Clock,
        tz: DeviceZone,
    ) -> Self {
        let mut first = PhotoProgress::default();
        first.render();
        let gallery = store.load::<crate::storage::GalleryCleanup>();
        let view = cleanup::CleanupView {
            enabled: cleanup::active(&store.load::<Settings>()),
            deleted_total: gallery.deleted_total,
            pending: gallery.pending.len(),
        };
        Self {
            inner: Arc::new(Inner {
                platform,
                store,
                backend,
                installation_id: info.installation_id.clone(),
                tz,
                progress: Observable::new(first),
                running: AsyncMutex::new(()),
                clock,
                cleaning: AsyncMutex::new(()),
                foreground: AtomicBool::new(false),
                cleanup_gen: AtomicU64::new(0),
                cleanup: Observable::new(view),
                foreground_delay_ms: AtomicU64::new(cleanup::FOREGROUND_DELAY.as_millis() as u64),
                confirm_delay_ms: AtomicU64::new(cleanup::CONFIRM_DEBOUNCE.as_millis() as u64),
            }),
        }
    }

    fn now(&self) -> i64 {
        (self.inner.clock)()
    }

    pub fn progress(&self) -> PhotoProgress {
        self.inner.progress.get()
    }

    pub fn subscribe(&self) -> futures::channel::mpsc::UnboundedReceiver<PhotoProgress> {
        self.inner.progress.subscribe()
    }

    fn show(&self, f: impl FnOnce(&mut PhotoProgress)) {
        self.inner.progress.update(|p| {
            f(p);
            p.render();
        });
    }

    /// Switches the automatic loop on: asks for library access when not asked yet; the first scan starts at
    /// local midnight of today. Errors: `unavailable` (this build cannot scan: Android `play` flavor),
    /// `denied`.
    pub async fn enable(&self) -> Result<PhotoStatus, PlatformError> {
        let s = self.clone();
        on_rt(async move {
            let photos = &s.inner.platform.photos;
            let mut st = photos.status().await?;
            if st.status == PhotoAccess::NotDetermined {
                st = photos.request().await?;
            }
            if !st.auto_supported {
                return Err(PlatformError::unavailable(t!(
                    "Эта версия приложения сама фото не смотрит — добавляй их вручную",
                    "This version of the app doesn't look through photos itself — add them by hand"
                )));
            }
            if !matches!(st.status, PhotoAccess::Authorized | PhotoAccess::Limited) {
                return Err(PlatformError::new(
                    ErrorCode::Denied,
                    t!(
                        "Нет доступа к фото — разреши его в настройках",
                        "No access to photos — allow it in Settings"
                    ),
                ));
            }
            let already = s.inner.store.load::<Settings>().auto_import.enabled;
            if !already {
                let now = s.now();
                let since = local_midnight_ms(now, &s.inner.tz.get());
                s.inner
                    .store
                    .update::<Settings, _>(|v| {
                        v.auto_import = AutoImport {
                            enabled: true,
                            enabled_at_ms: now,
                            since_ms: since,
                        }
                    })
                    .map_err(|e| PlatformError::internal(e.to_string()))?;
                s.inner
                    .store
                    .save(&ScanCursor {
                        since_ms: since,
                        ..Default::default()
                    })
                    .map_err(|e| PlatformError::internal(e.to_string()))?;
            }
            Ok(st)
        })
        .await
    }

    /// Switches the loop off; photos found but not submitted yet are forgotten (nothing more goes out). The gallery
    /// cleanup works only with the loop, so it is switched off too (what waits is dropped, the counter stays).
    pub async fn disable(&self) {
        let s = self.clone();
        on_rt(async move {
            let _one = s.inner.running.lock().await;
            let store = &s.inner.store;
            let _ = store.update::<Settings, _>(|v| v.auto_import.enabled = false);
            let _ = store.update::<PhotoQueue, _>(|q| {
                q.photos.clear();
                q.submit_retry.clear();
            });
            let _ = store.remove::<ScanCursor>();
            s.show(|p| *p = PhotoProgress::default());
            s.set_gallery_cleanup(false);
        })
        .await
    }

    /// Photos and manual jobs still queued.
    pub fn pending(&self) -> (usize, usize) {
        let q = self.inner.store.load::<PhotoQueue>();
        (
            q.photos.iter().filter(|p| !p.failed).count(),
            q.manual.len(),
        )
    }

    /// The groups of the queue that are not submitted yet, as the next pass would make them (read only): the
    /// inbox shows them as «Собираю обед», «загружаю», «ждут сети». Late photos that join a submitted draft are
    /// not among them.
    pub fn local_groups(&self) -> Vec<LocalGroup> {
        let now = self.now();
        let q = self.inner.store.load::<PhotoQueue>();
        let live: Vec<&QueuedPhoto> = q
            .photos
            .iter()
            .filter(|p| !p.failed && p.late_group.is_empty())
            .collect();
        let cands: Vec<Candidate> = live
            .iter()
            .map(|p| Candidate {
                id: p.asset_id.clone(),
                taken_ms: p.taken_ms,
                kind: p.kind,
            })
            .collect();
        group_photos(&cands, now)
            .into_iter()
            .map(|g| {
                let members: Vec<&&QueuedPhoto> = live
                    .iter()
                    .filter(|p| g.ids.contains(&p.asset_id))
                    .collect();
                let id = members
                    .iter()
                    .map(|p| p.group_id.clone())
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
                let send_now = members.iter().any(|p| p.send_now);
                let retry = q.submit_retry.get(&id).copied().unwrap_or_default();
                let backoff = members
                    .iter()
                    .filter(|p| p.key.is_empty())
                    .map(|p| p.next_try_ms)
                    .chain(std::iter::once(retry.next_try_ms))
                    .filter(|t| *t > now)
                    .max();
                let last_error = members
                    .iter()
                    .map(|p| p.last_error.clone())
                    .find(|e| !e.is_empty())
                    .unwrap_or_default();
                LocalGroup {
                    id,
                    kind: g.kind,
                    uploaded: members.iter().filter(|p| !p.key.is_empty()).count(),
                    asset_ids: g.ids,
                    first_ms: g.first_ms,
                    last_ms: g.last_ms,
                    settled: g.settled || send_now,
                    last_error,
                    retry_at_ms: backoff,
                }
            })
            .collect()
    }

    /// «Отправить» on a collecting group (its client_group_id, as [`LocalGroup::id`]): it stops waiting for more
    /// photos and goes out with this pass.
    pub async fn submit_now(&self, group_id: &str) -> PassReport {
        let marked = self
            .inner
            .store
            .update::<PhotoQueue, _>(|q| {
                let mut n = 0;
                for p in q
                    .photos
                    .iter_mut()
                    .filter(|p| p.group_id == group_id && !p.failed)
                {
                    p.send_now = true;
                    n += 1;
                }
                n
            })
            .unwrap_or(0);
        if marked == 0 {
            log::info!("photos: «Отправить» for {group_id}, which is not queued any more");
        }
        self.run_pass(PassLimits::foreground()).await
    }

    /// «Повторить» on what waits for the network: every backoff is dropped (photos, submits, manual jobs) and a
    /// pass runs now. Attempts stay counted.
    pub async fn retry_now(&self) -> PassReport {
        let _ = self.inner.store.update::<PhotoQueue, _>(|q| {
            for p in q.photos.iter_mut().filter(|p| !p.failed) {
                p.next_try_ms = 0;
            }
            for r in q.submit_retry.values_mut() {
                r.next_try_ms = 0;
            }
            for j in q.manual.iter_mut() {
                j.next_try_ms = 0;
            }
        });
        self.run_pass(PassLimits::foreground()).await
    }

    /// One pass of the loop (and of the manual jobs left over). Only one pass runs at a time.
    pub async fn run_pass(&self, limits: PassLimits) -> PassReport {
        let s = self.clone();
        on_rt(async move { s.pass(limits).await }).await
    }

    async fn pass(&self, limits: PassLimits) -> PassReport {
        let _one = self.inner.running.lock().await;
        let mut r = PassReport::default();
        let mut budget = Budget {
            deadline: limits.deadline,
            max_uploads: limits.max_uploads,
            uploads: 0,
        };
        self.show(|p| {
            *p = PhotoProgress {
                phase: Phase::Scanning,
                ..Default::default()
            }
        });

        self.retry_manual(&mut budget, &mut r).await;

        let settings = self.inner.store.load::<Settings>();
        if settings.auto_import.enabled && r.stop.is_none() {
            match self.access(&budget).await {
                Ok(()) => {
                    self.scan(&settings, &limits, &budget, &mut r).await;
                    if !matches!(r.stop, Some(s) if s.needs_person()) {
                        self.send(&mut budget, &mut r).await;
                    }
                }
                Err(stop) => r.stop = Some(stop),
            }
        }
        self.prune();
        let now = self.now();
        let q = self.inner.store.load::<PhotoQueue>();
        r.pending = q.photos.iter().filter(|p| !p.failed).count() + q.manual.len();
        let _ = self.inner.store.update::<PhotoQueue, _>(|q| {
            q.stats.scanned += r.scanned as u64;
            q.stats.kept += r.kept as u64;
            q.stats.uploaded += r.uploaded as u64;
            q.stats.submitted += r.submitted as u64;
            q.stats.late_added += r.added_late as u64;
            q.stats.last_pass_ms = now;
            q.stats.last_error = r.errors.last().cloned().unwrap_or_default();
        });
        let (stop, waiting, submitted) = (r.stop, r.waiting, r.submitted + r.manual_done);
        self.show(|p| {
            p.phase = Phase::Idle;
            p.stop = stop;
            p.waiting = waiting;
            p.submitted = submitted;
        });
        r
    }

    async fn access(&self, budget: &Budget) -> Result<(), StopReason> {
        let Some(status) = within(budget.remaining(), self.inner.platform.photos.status()).await
        else {
            return Err(StopReason::Deadline);
        };
        match status {
            Ok(st)
                if st.auto_supported
                    && matches!(st.status, PhotoAccess::Authorized | PhotoAccess::Limited) =>
            {
                Ok(())
            }
            Ok(_) => Err(StopReason::NoAccess),
            Err(e) if e.code == ErrorCode::Denied || e.code == ErrorCode::Unavailable => {
                Err(StopReason::NoAccess)
            }
            Err(e) => {
                log::warn!("photos: status failed: {e}");
                Err(StopReason::NoAccess)
            }
        }
    }

    async fn scan(
        &self,
        settings: &Settings,
        limits: &PassLimits,
        budget: &Budget,
        r: &mut PassReport,
    ) {
        let store = &self.inner.store;
        let mut cursor = store.load::<ScanCursor>();
        let since = settings.auto_import.since_ms.max(cursor.since_ms);
        let mut reset_once = false;
        for _ in 0..limits.max_scan_pages.max(1) {
            if budget.out_of_time() {
                r.stop = Some(StopReason::Deadline);
                return;
            }
            let call = self.inner.platform.photos.scan(
                since,
                limits.scan_page.max(1),
                cursor.cursor.clone(),
            );
            // Cut by the deadline: the cursor stays, the page is read again next time.
            let Some(page) = within(budget.remaining(), call).await else {
                r.stop = Some(StopReason::Deadline);
                return;
            };
            let page = match page {
                Ok(p) => p,
                Err(e)
                    if e.code == ErrorCode::InvalidArgs
                        && !cursor.cursor.is_empty()
                        && !reset_once =>
                {
                    // The platform forgot its cursor (reinstall, expired change token): start over from `since`.
                    log::info!("photos: cursor refused ({e}), rescanning from the lower bound");
                    reset_once = true;
                    cursor.cursor.clear();
                    continue;
                }
                Err(e) if e.code == ErrorCode::Denied => {
                    r.stop = Some(StopReason::NoAccess);
                    return;
                }
                Err(e) => {
                    r.errors.push(format!("scan: {e}"));
                    return;
                }
            };
            let now = self.now();
            r.scanned += page.assets.len();
            let inst = self.inner.installation_id.clone();
            // The platform pages by arrival: an old photo synced today arrives today. Never older than the day
            // the loop was switched on, never older than MAX_AGE_MS.
            let floor = settings.auto_import.since_ms.max(now - MAX_AGE_MS);
            let kept = store
                .update::<PhotoQueue, _>(|q| {
                    let mut kept = 0;
                    for a in &page.assets {
                        if a.screenshot {
                            q.stats.screenshots += 1;
                            continue;
                        }
                        if a.kind == AssetKind::Other {
                            q.stats.other += 1;
                            continue;
                        }
                        if a.taken_ms < floor {
                            q.stats.old += 1;
                            continue;
                        }
                        if q.done.contains_key(&a.id) || q.photos.iter().any(|p| p.asset_id == a.id)
                        {
                            continue;
                        }
                        q.photos.push(QueuedPhoto {
                            asset_id: a.id.clone(),
                            taken_ms: a.taken_ms,
                            kind: a.kind,
                            width: a.width,
                            height: a.height,
                            score: a.score,
                            labels: a.labels.clone(),
                            client_photo_id: derive_id("photo", &inst, &a.id),
                            found_ms: now,
                            ..Default::default()
                        });
                        kept += 1;
                    }
                    kept
                })
                .unwrap_or(0);
            r.kept += kept;
            self.show(|p| p.found = r.kept);
            // The queue first, then the cursor: a crash between them only re-reads a page (deduplicated).
            cursor.cursor = page.cursor.clone();
            cursor.last_scan_ms = now;
            if !page.more {
                cursor.last_complete_ms = now;
                cursor.since_ms = cursor.since_ms.max(since).max(now - SINCE_FLOOR_MS);
            }
            if let Err(e) = store.save(&cursor) {
                log::warn!("photos: cursor not saved: {e}");
            }
            if !page.more {
                return;
            }
        }
    }

    /// Groups the queue; uploads every settled group's photos and submits it at once (a deadline later in the pass
    /// still leaves those drafts made); then late photos join their open drafts; then the photos of groups still
    /// growing are uploaded ahead, so their submit is quick once they settle.
    async fn send(&self, budget: &mut Budget, r: &mut PassReport) {
        let now = self.now();
        let groups = self.inner.store.load::<GroupDrafts>();
        let inst = self.inner.installation_id.clone();
        let planned = match self
            .inner
            .store
            .update::<PhotoQueue, _>(|q| assign(q, &groups, now, &inst))
        {
            Ok(p) => p,
            Err(e) => {
                r.errors.push(format!("queue: {e}"));
                return;
            }
        };
        r.waiting = planned
            .iter()
            .filter(|g| !g.settled)
            .map(|g| g.ids.len())
            .sum();

        let q = self.inner.store.load::<PhotoQueue>();
        let late: Vec<String> = q
            .photos
            .iter()
            .filter(|p| !p.late_group.is_empty())
            .map(|p| p.asset_id.clone())
            .collect();
        let growing: Vec<String> = planned
            .iter()
            .filter(|g| !g.settled)
            .flat_map(|g| g.ids.iter().cloned())
            .collect();
        // What this pass may upload, in the order it does it (for «загружаю 1 из 3»).
        let mut seen = HashSet::new();
        let total = planned
            .iter()
            .filter(|g| g.settled)
            .flat_map(|g| g.ids.iter())
            .chain(late.iter())
            .chain(growing.iter())
            .filter(|id| seen.insert(id.as_str()) && due(&q, id, now))
            .count()
            .min(budget.max_uploads.saturating_sub(budget.uploads));
        self.show(|p| {
            p.phase = Phase::Uploading;
            p.to_upload = total;
            p.uploaded = 0;
        });

        // The uploads may stop (the cap, the deadline) while the submits of what is complete still go.
        let mut uploads_stopped: Option<StopReason> = None;
        for g in planned.iter().filter(|g| g.settled) {
            if uploads_stopped.is_none()
                && let Err(stop) = self.upload_ids(&g.ids, budget, r).await
            {
                if !matches!(stop, StopReason::UploadCap | StopReason::Deadline) {
                    r.stop = Some(stop);
                    return;
                }
                uploads_stopped = Some(stop);
            }
            if budget.out_of_time() {
                r.stop = Some(StopReason::Deadline);
                return;
            }
            self.show(|p| p.phase = Phase::Submitting);
            let submitted = self.submit_group(g, budget, r).await;
            self.show(|p| p.phase = Phase::Uploading);
            if let Err(stop) = submitted {
                r.stop = Some(stop);
                return;
            }
        }
        for (ids, then_late) in [(&late, true), (&growing, false)] {
            if uploads_stopped.is_none()
                && let Err(stop) = self.upload_ids(ids, budget, r).await
            {
                if !matches!(stop, StopReason::UploadCap | StopReason::Deadline) {
                    r.stop = Some(stop);
                    return;
                }
                uploads_stopped = Some(stop);
            }
            if then_late {
                if budget.out_of_time() {
                    r.stop = Some(StopReason::Deadline);
                    return;
                }
                if let Err(stop) = self.send_late(budget, r).await {
                    r.stop = Some(stop);
                    return;
                }
            }
        }
        if uploads_stopped.is_some() {
            r.stop = uploads_stopped;
        }
    }

    /// Uploads those of `ids` that wait for it. Err = this pass's uploads stop (the cap, the deadline, offline …).
    async fn upload_ids(
        &self,
        ids: &[String],
        budget: &mut Budget,
        r: &mut PassReport,
    ) -> Result<(), StopReason> {
        let now = self.now();
        let q = self.inner.store.load::<PhotoQueue>();
        for id in ids.iter().filter(|id| due(&q, id, now)) {
            if budget.uploads >= budget.max_uploads {
                return Err(StopReason::UploadCap);
            }
            if budget.uploads_out_of_time() {
                return Err(StopReason::Deadline);
            }
            match self.upload_one(id, budget).await {
                Ok(true) => {
                    budget.uploads += 1;
                    r.uploaded += 1;
                    self.show(|p| p.uploaded = r.uploaded);
                }
                Ok(false) => {}
                Err(stop) => return Err(stop),
            }
        }
        Ok(())
    }

    /// Exports and uploads one queued photo. Ok(true) = uploaded; Ok(false) = skipped or backed off.
    async fn upload_one(&self, asset_id: &str, budget: &Budget) -> Result<bool, StopReason> {
        let q = self.inner.store.load::<PhotoQueue>();
        let Some(p) = q.photos.iter().find(|p| p.asset_id == asset_id).cloned() else {
            return Ok(false);
        };
        if !p.key.is_empty() || p.failed {
            return Ok(false);
        }
        let export =
            self.inner
                .platform
                .photos
                .export(p.asset_id.clone(), EXPORT_MAX_EDGE, EXPORT_QUALITY);
        let exported = match within(budget.upload_remaining(), export).await {
            None => return Err(StopReason::Deadline),
            Some(Ok(e)) => e,
            Some(Err(e)) if e.code == ErrorCode::NotFound => {
                self.give_up(
                    asset_id,
                    t!(
                        "фото удалено из медиатеки",
                        "the photo was deleted from the library"
                    ),
                );
                return Ok(false);
            }
            Some(Err(e)) if e.code == ErrorCode::Denied => return Err(StopReason::NoAccess),
            Some(Err(e)) => {
                self.back_off(asset_id, &e.message);
                return Ok(false);
            }
        };
        let data = std::fs::read(&exported.path);
        let _ = std::fs::remove_file(&exported.path);
        let data = match data {
            Ok(d) if !d.is_empty() => d,
            Ok(_) => {
                self.back_off(asset_id, t!("пустой файл экспорта", "empty export file"));
                return Ok(false);
            }
            Err(e) => {
                self.back_off(asset_id, &e.to_string());
                return Ok(false);
            }
        };
        let req = pb::UploadPhotoRequest {
            client_photo_id: p.client_photo_id.clone(),
            mime: sniff_mime(&data).to_string(),
            data: data.into(),
            taken_at: Some(to_proto(p.taken_ms)),
            width: exported.width as i32,
            height: exported.height as i32,
            origin: pb::DraftOrigin::Auto as i32,
            hint: hint_of(p.kind) as i32,
            labels: labels_string(&p.labels),
        };
        let resp = match within(
            budget.upload_remaining(),
            self.inner.backend.upload_photo(req),
        )
        .await
        {
            None => return Err(StopReason::Deadline),
            Some(r) => r,
        };
        match resp {
            Ok(resp) => {
                let photo = resp.photo.unwrap_or_default();
                if photo.key.is_empty() {
                    self.back_off(
                        asset_id,
                        t!(
                            "сервер не вернул ключ фото",
                            "the server returned no photo key"
                        ),
                    );
                    return Ok(false);
                }
                let _ = self.inner.store.update::<PhotoQueue, _>(|q| {
                    if let Some(x) = q.photos.iter_mut().find(|x| x.asset_id == asset_id) {
                        x.key = photo.key.clone();
                        x.width_uploaded = exported.width;
                        x.height_uploaded = exported.height;
                        x.attempts = 0;
                        x.next_try_ms = 0;
                        x.last_error.clear();
                    }
                });
                Ok(true)
            }
            Err(e) => match classify(&e) {
                // Not this photo's fault: no attempt is counted, the next pass tries again.
                Outcome::Stop(s) => Err(s),
                Outcome::Retry(m) => {
                    self.back_off(asset_id, &m);
                    Ok(false)
                }
                Outcome::Fail(m) => {
                    self.give_up(asset_id, &m);
                    Ok(false)
                }
            },
        }
    }

    fn back_off(&self, asset_id: &str, why: &str) {
        let now = self.now();
        let _ = self.inner.store.update::<PhotoQueue, _>(|q| {
            let mut gave_up = false;
            if let Some(p) = q.photos.iter_mut().find(|p| p.asset_id == asset_id) {
                p.attempts += 1;
                p.next_try_ms = now + retry_delay_ms(p.attempts);
                p.last_error = why.to_string();
                if p.attempts >= MAX_ATTEMPTS {
                    p.failed = true;
                    gave_up = true;
                }
            }
            if gave_up {
                log::info!("photos: giving up on {asset_id}: {why}");
                q.done.insert(asset_id.to_string(), now);
            }
        });
    }

    fn give_up(&self, asset_id: &str, why: &str) {
        let now = self.now();
        log::info!("photos: giving up on {asset_id}: {why}");
        let _ = self.inner.store.update::<PhotoQueue, _>(|q| {
            if let Some(p) = q.photos.iter_mut().find(|p| p.asset_id == asset_id) {
                p.failed = true;
                p.last_error = why.to_string();
            }
            q.done.insert(asset_id.to_string(), now);
        });
    }

    async fn submit_group(
        &self,
        g: &Planned,
        budget: &Budget,
        r: &mut PassReport,
    ) -> Result<(), StopReason> {
        let now = self.now();
        let q = self.inner.store.load::<PhotoQueue>();
        if q.submit_retry
            .get(&g.id)
            .is_some_and(|x| x.next_try_ms > now)
        {
            return Ok(());
        }
        let mut members: Vec<&QueuedPhoto> = q
            .photos
            .iter()
            .filter(|p| p.group_id == g.id && !p.failed && p.late_group.is_empty())
            .collect();
        if members.is_empty() {
            // Every photo of it was given up: forget the group.
            let _ = self.inner.store.update::<PhotoQueue, _>(|q| {
                q.photos.retain(|p| p.group_id != g.id);
                q.submit_retry.remove(&g.id);
            });
            return Ok(());
        }
        if members.iter().any(|p| p.key.is_empty()) {
            return Ok(()); // waits for its uploads
        }
        members.sort_by_key(|p| p.taken_ms);
        let keys: Vec<String> = members
            .iter()
            .map(|p| p.key.clone())
            .take(MAX_DRAFT_PHOTOS)
            .collect();
        let req = pb::SubmitPhotoGroupRequest {
            client_group_id: g.id.clone(),
            photo_keys: keys.clone(),
            caption: String::new(),
            origin: pb::DraftOrigin::Auto as i32,
            hint: hint_of(g.kind) as i32,
            join_nearby: false,
        };
        // Cut by the deadline: nothing is recorded; the next pass submits again with the same id ("duplicate").
        let Some(submitted) = within(
            budget.remaining(),
            self.inner.backend.submit_photo_group(req),
        )
        .await
        else {
            return Err(StopReason::Deadline);
        };
        match submitted {
            Ok(resp) => {
                let mut draft = resp.draft.unwrap_or_default();
                if resp.duplicate {
                    // Submitted before (a crash between the call and saving it): add what the draft misses.
                    let have: HashSet<&str> = draft.photos.iter().map(|p| p.key.as_str()).collect();
                    let missing: Vec<String> = keys
                        .iter()
                        .filter(|k| !have.contains(k.as_str()))
                        .cloned()
                        .collect();
                    if !missing.is_empty() {
                        let add =
                            self.inner
                                .backend
                                .add_photos_to_draft(pb::AddPhotosToDraftRequest {
                                    draft_id: draft.id,
                                    photo_keys: missing,
                                });
                        match within(budget.remaining(), add).await {
                            None => return Err(StopReason::Deadline),
                            Some(Ok(a)) => {
                                if let Some(d) = a.draft {
                                    draft = d;
                                }
                            }
                            Some(Err(e)) => {
                                log::info!("photos: the duplicate draft keeps its photos: {e}")
                            }
                        }
                    }
                }
                let asset_ids: Vec<String> = members.iter().map(|p| p.asset_id.clone()).collect();
                let entry = GroupDraft {
                    client_group_id: g.id.clone(),
                    kind: g.kind,
                    asset_ids: asset_ids.clone(),
                    taken_ms: members.iter().map(|p| p.taken_ms).collect(),
                    keys,
                    first_ms: members.first().map(|p| p.taken_ms).unwrap_or(g.first_ms),
                    last_ms: members.last().map(|p| p.taken_ms).unwrap_or(g.last_ms),
                    draft_id: draft.id,
                    status: draft.status,
                    draft_version: draft.version,
                    submitted_ms: now,
                    updated_ms: now,
                };
                let _ = self.inner.store.update::<GroupDrafts, _>(|m| {
                    m.groups.insert(g.id.clone(), entry);
                });
                let _ = self.inner.store.update::<PhotoQueue, _>(|q| {
                    q.photos
                        .retain(|p| p.group_id != g.id || p.failed || !p.late_group.is_empty());
                    for a in &asset_ids {
                        q.done.insert(a.clone(), now);
                    }
                    q.submit_retry.remove(&g.id);
                });
                r.submitted += 1;
                r.drafts.push(draft);
                self.show(|p| p.submitted = r.submitted);
                Ok(())
            }
            Err(e) => {
                let outcome = classify(&e);
                if let Outcome::Stop(s) = outcome {
                    return Err(s);
                }
                let refused = matches!(outcome, Outcome::Fail(_));
                let _ = self.inner.store.update::<PhotoQueue, _>(|q| {
                    let retry = q.submit_retry.entry(g.id.clone()).or_default();
                    retry.attempts += 1;
                    retry.next_try_ms = now + retry_delay_ms(retry.attempts);
                    let give_up = retry.attempts >= MAX_ATTEMPTS;
                    for p in q.photos.iter_mut().filter(|p| p.group_id == g.id) {
                        p.last_error = e.message.clone();
                        if refused {
                            // The server did not take the keys: upload again (same client ids).
                            p.key.clear();
                        }
                        if give_up {
                            p.failed = true;
                        }
                    }
                    if give_up {
                        let ids: Vec<String> = q
                            .photos
                            .iter()
                            .filter(|p| p.group_id == g.id)
                            .map(|p| p.asset_id.clone())
                            .collect();
                        for id in ids {
                            q.done.insert(id, now);
                        }
                        q.submit_retry.remove(&g.id);
                    }
                });
                r.errors.push(format!("submit: {}", e.message));
                Ok(())
            }
        }
    }

    async fn send_late(&self, budget: &Budget, r: &mut PassReport) -> Result<(), StopReason> {
        let q = self.inner.store.load::<PhotoQueue>();
        let groups = self.inner.store.load::<GroupDrafts>();
        let mut by_group: BTreeMap<String, Vec<QueuedPhoto>> = BTreeMap::new();
        for p in q
            .photos
            .iter()
            .filter(|p| !p.late_group.is_empty() && !p.failed)
        {
            by_group
                .entry(p.late_group.clone())
                .or_default()
                .push(p.clone());
        }
        for (gid, mut photos) in by_group {
            let target = groups
                .groups
                .get(&gid)
                .filter(|g| g.is_open() && g.draft_id > 0);
            let Some(target) = target else {
                self.release_late(&gid, None);
                continue;
            };
            photos.sort_by_key(|p| p.taken_ms);
            let room = MAX_DRAFT_PHOTOS.saturating_sub(target.keys.len());
            if room == 0 {
                self.release_late(&gid, None);
                continue;
            }
            let ready: Vec<&QueuedPhoto> = photos
                .iter()
                .filter(|p| !p.key.is_empty())
                .take(room)
                .collect();
            if ready.is_empty() {
                continue;
            }
            let keys: Vec<String> = ready.iter().map(|p| p.key.clone()).collect();
            let ids: Vec<String> = ready.iter().map(|p| p.asset_id.clone()).collect();
            let last = ready
                .iter()
                .map(|p| p.taken_ms)
                .max()
                .unwrap_or(target.last_ms);
            let first = ready
                .iter()
                .map(|p| p.taken_ms)
                .min()
                .unwrap_or(target.first_ms);
            if budget.out_of_time() {
                return Err(StopReason::Deadline);
            }
            let add = self
                .inner
                .backend
                .add_photos_to_draft(pb::AddPhotosToDraftRequest {
                    draft_id: target.draft_id,
                    photo_keys: keys.clone(),
                });
            let Some(added) = within(budget.remaining(), add).await else {
                return Err(StopReason::Deadline);
            };
            match added {
                Ok(resp) => {
                    let now = self.now();
                    let draft = resp.draft.unwrap_or_default();
                    let _ = self.inner.store.update::<GroupDrafts, _>(|m| {
                        if let Some(g) = m.groups.get_mut(&gid) {
                            // A group noted before `taken_ms` existed: unknown fingerprints for its first photos.
                            g.taken_ms.resize(g.asset_ids.len(), 0);
                            g.asset_ids.extend(ids.iter().cloned());
                            g.taken_ms.extend(ready.iter().map(|p| p.taken_ms));
                            g.keys.extend(keys.iter().cloned());
                            g.first_ms = g.first_ms.min(first);
                            g.last_ms = g.last_ms.max(last);
                            if draft.id != 0 {
                                g.status = draft.status;
                                g.draft_version = draft.version;
                            }
                            g.updated_ms = now;
                        }
                    });
                    let _ = self.inner.store.update::<PhotoQueue, _>(|q| {
                        q.photos.retain(|p| !ids.contains(&p.asset_id));
                        for id in &ids {
                            q.done.insert(id.clone(), now);
                        }
                    });
                    r.added_late += ids.len();
                    if draft.id != 0 {
                        r.drafts.push(draft);
                    }
                }
                Err(e) if matches!(e.code, Code::FailedPrecondition | Code::NotFound) => {
                    // The draft closed meanwhile: these photos make a draft of their own next time.
                    self.release_late(&gid, Some(0));
                }
                Err(e) => match classify(&e) {
                    Outcome::Stop(s) => return Err(s),
                    Outcome::Retry(m) | Outcome::Fail(m) => {
                        for id in &ids {
                            self.back_off(id, &m);
                        }
                    }
                },
            }
        }
        Ok(())
    }

    /// Late photos of `gid` go back to normal grouping; `closed_status` marks the group's draft closed.
    fn release_late(&self, gid: &str, closed_status: Option<i32>) {
        let _ = self.inner.store.update::<PhotoQueue, _>(|q| {
            for p in q.photos.iter_mut().filter(|p| p.late_group == gid) {
                p.late_group.clear();
            }
        });
        if let Some(status) = closed_status {
            let _ = self.inner.store.update::<GroupDrafts, _>(|m| {
                if let Some(g) = m.groups.get_mut(gid) {
                    g.status = status;
                }
            });
        }
    }

    fn prune(&self) {
        let now = self.now();
        let mut stale_files: Vec<PathBuf> = Vec::new();
        let _ = self.inner.store.update::<PhotoQueue, _>(|q| {
            q.done.retain(|_, at| now - *at < DONE_KEEP_MS);
            q.photos.retain(|p| !p.failed);
            let ids: HashSet<String> = q.photos.iter().map(|p| p.group_id.clone()).collect();
            q.submit_retry.retain(|g, _| ids.contains(g));
            q.manual.retain(|j| {
                let keep =
                    now - j.created_ms < MANUAL_MAX_AGE_MS && j.attempts < MANUAL_MAX_ATTEMPTS;
                if !keep {
                    log::info!(
                        "photos: dropping the manual job {} ({})",
                        j.client_group_id,
                        j.last_error
                    );
                    stale_files.extend(j.items.iter().map(|i| i.path.clone()));
                }
                keep
            });
        });
        for f in stale_files {
            let _ = std::fs::remove_file(f);
        }
        let _ = self.inner.store.update::<GroupDrafts, _>(|m| {
            m.groups.retain(|_, g| now - g.submitted_ms < GROUP_KEEP_MS)
        });
    }

    /// The person sent photos by hand (picker, camera, share): uploaded and submitted as one draft now.
    /// When the network is away the job stays queued and later passes finish it.
    ///
    /// Photos with a real capture time ask to join the draft of the same meal (`join_nearby`, ADR-0004 §5.1):
    /// the camera's always, the picker's when every photo has its library date, shared ones when every file has
    /// an EXIF time (the time of sharing says nothing: an old photo can be shared).
    pub async fn submit_images(
        &self,
        images: Vec<ExportedImage>,
        origin: pb::DraftOrigin,
        caption: String,
    ) -> Result<Sent, CaptureError> {
        let s = self.clone();
        on_rt(async move {
            if images.is_empty() {
                return Err(CaptureError::Empty);
            }
            let now = s.now();
            let join = joins_nearby(origin, &images);
            let job = ManualJob {
                client_group_id: uuid::Uuid::new_v4().to_string(),
                origin: origin as i32,
                caption,
                join,
                created_ms: now,
                // Processed right here; a pass picks it up only if this attempt dies with the process.
                next_try_ms: now + 5 * MINUTE_MS,
                items: images
                    .into_iter()
                    .map(|im| {
                        let head = std::fs::read(&im.path)
                            .map(|b| b.into_iter().take(16).collect::<Vec<u8>>())
                            .unwrap_or_default();
                        ManualItem {
                            mime: sniff_mime(&head).to_string(),
                            path: im.path,
                            client_photo_id: uuid::Uuid::new_v4().to_string(),
                            taken_ms: im.taken_ms,
                            width: im.width,
                            height: im.height,
                            key: String::new(),
                        }
                    })
                    .collect(),
                ..Default::default()
            };
            let id = job.client_group_id.clone();
            s.inner
                .store
                .update::<PhotoQueue, _>(|q| q.manual.push(job))
                .map_err(|e| CaptureError::Platform(PlatformError::internal(e.to_string())))?;
            s.process_manual(&id).await
        })
        .await
    }

    /// The system picker → one draft (`None` when the person closed the picker).
    pub async fn pick(&self, max: u32, caption: String) -> Result<Option<Sent>, CaptureError> {
        let items = match self.inner.platform.photos.pick(max).await {
            Ok(items) => items,
            Err(e) if e.code == ErrorCode::Cancelled => return Ok(None),
            Err(e) => return Err(CaptureError::Platform(e)),
        };
        if items.is_empty() {
            return Ok(None);
        }
        self.submit_images(items, pb::DraftOrigin::Gallery, caption)
            .await
            .map(Some)
    }

    /// The camera → one draft (`None` when the person closed it).
    pub async fn capture(&self, caption: String) -> Result<Option<Sent>, CaptureError> {
        let shot = match self.inner.platform.photos.capture().await {
            Ok(s) => s,
            Err(e) if e.code == ErrorCode::Cancelled => return Ok(None),
            Err(e) => return Err(CaptureError::Platform(e)),
        };
        let mut shot = shot;
        shot.taken_ms = shot.taken_ms.or(Some(self.now()));
        self.submit_images(vec![shot], pb::DraftOrigin::Camera, caption)
            .await
            .map(Some)
    }

    /// Images shared into the app (`PlatformEvent::Share`).
    pub async fn share(&self, paths: Vec<PathBuf>, caption: String) -> Result<Sent, CaptureError> {
        let tz = self.inner.tz.get();
        let images = paths
            .into_iter()
            .map(|path| ExportedImage {
                // The EXIF time when the file has one: such photos may join the draft of their meal.
                taken_ms: crate::fake::exif_taken_ms(&path, &tz),
                path,
                width: 0,
                height: 0,
                bytes: 0,
            })
            .collect();
        self.submit_images(images, pb::DraftOrigin::Share, caption)
            .await
    }

    async fn process_manual(&self, id: &str) -> Result<Sent, CaptureError> {
        let store = &self.inner.store;
        let Some(job) = store
            .load::<PhotoQueue>()
            .manual
            .into_iter()
            .find(|j| j.client_group_id == id)
        else {
            return Err(CaptureError::Empty);
        };
        // Not this job's fault (offline, signed out, no consent yet …): retried later without counting an attempt.
        let fail = |e: &ApiError| {
            let now = self.now();
            let counted = !matches!(classify(e), Outcome::Stop(_));
            let _ = store.update::<PhotoQueue, _>(|q| {
                if let Some(j) = q.manual.iter_mut().find(|j| j.client_group_id == id) {
                    if counted {
                        j.attempts += 1;
                    }
                    j.next_try_ms = now + retry_delay_ms(j.attempts);
                    j.last_error = e.message.clone();
                }
            });
        };
        let drop_item = |path: &PathBuf| {
            let _ = store.update::<PhotoQueue, _>(|q| {
                if let Some(j) = q.manual.iter_mut().find(|j| j.client_group_id == id) {
                    j.items.retain(|i| &i.path != path);
                }
            });
        };
        // The last image the server refused for good (the answer when nothing else is left to send).
        let mut refused: Option<ApiError> = None;
        for item in job.items.iter().filter(|i| i.key.is_empty()) {
            let data = match std::fs::read(&item.path) {
                Ok(d) if !d.is_empty() => d,
                _ => {
                    // The file is gone (the cache was cleared): send what is left.
                    drop_item(&item.path);
                    continue;
                }
            };
            let req = pb::UploadPhotoRequest {
                client_photo_id: item.client_photo_id.clone(),
                data: data.into(),
                mime: item.mime.clone(),
                taken_at: Some(to_proto(item.taken_ms.unwrap_or(job.created_ms))),
                width: item.width as i32,
                height: item.height as i32,
                origin: job.origin,
                hint: pb::PhotoHint::Unspecified as i32,
                labels: String::new(),
            };
            match self.inner.backend.upload_photo(req).await {
                Ok(resp) => {
                    let key = resp.photo.map(|p| p.key).unwrap_or_default();
                    let path = item.path.clone();
                    let _ = store.update::<PhotoQueue, _>(|q| {
                        if let Some(it) = q
                            .manual
                            .iter_mut()
                            .find(|j| j.client_group_id == id)
                            .and_then(|j| j.items.iter_mut().find(|i| i.path == path))
                        {
                            it.key = key;
                        }
                    });
                }
                Err(e) => {
                    if let Outcome::Fail(why) = classify(&e) {
                        // This image is refused for good (not a picture, too large …): the others still go.
                        log::info!("photos: a picked image was refused, sending the rest: {why}");
                        drop_item(&item.path);
                        let _ = std::fs::remove_file(&item.path);
                        refused = Some(e);
                        continue;
                    }
                    fail(&e);
                    return Err(CaptureError::Api(e));
                }
            }
        }
        let Some(job) = store
            .load::<PhotoQueue>()
            .manual
            .into_iter()
            .find(|j| j.client_group_id == id)
        else {
            return Err(CaptureError::Empty);
        };
        let mut items: Vec<&ManualItem> = job.items.iter().filter(|i| !i.key.is_empty()).collect();
        if items.is_empty() {
            let _ = store.update::<PhotoQueue, _>(|q| q.manual.retain(|j| j.client_group_id != id));
            for i in &job.items {
                let _ = std::fs::remove_file(&i.path);
            }
            return Err(refused.map_or(CaptureError::Empty, CaptureError::Api));
        }
        items.sort_by_key(|i| i.taken_ms.unwrap_or(job.created_ms));
        let req = pb::SubmitPhotoGroupRequest {
            client_group_id: job.client_group_id.clone(),
            photo_keys: items
                .iter()
                .map(|i| i.key.clone())
                .take(MAX_DRAFT_PHOTOS)
                .collect(),
            caption: job.caption.clone(),
            origin: job.origin,
            hint: pb::PhotoHint::Unspecified as i32,
            join_nearby: job.join,
        };
        match self.inner.backend.submit_photo_group(req).await {
            Ok(resp) => {
                let _ =
                    store.update::<PhotoQueue, _>(|q| q.manual.retain(|j| j.client_group_id != id));
                for i in &job.items {
                    let _ = std::fs::remove_file(&i.path);
                }
                Ok(Sent {
                    draft: resp.draft.unwrap_or_default(),
                    joined: resp.joined,
                    joined_meal_id: resp.joined_meal_id,
                    group_id: job.client_group_id.clone(),
                })
            }
            Err(e) => {
                fail(&e);
                Err(CaptureError::Api(e))
            }
        }
    }

    async fn retry_manual(&self, budget: &mut Budget, r: &mut PassReport) {
        let now = self.now();
        let jobs: Vec<String> = self
            .inner
            .store
            .load::<PhotoQueue>()
            .manual
            .iter()
            .filter(|j| j.next_try_ms <= now)
            .map(|j| j.client_group_id.clone())
            .collect();
        for id in jobs {
            if budget.out_of_time() {
                r.stop = Some(StopReason::Deadline);
                return;
            }
            match within(budget.remaining(), self.process_manual(&id)).await {
                None => {
                    r.stop = Some(StopReason::Deadline);
                    return;
                }
                Some(Ok(sent)) => {
                    r.manual_done += 1;
                    r.drafts.push(sent.draft);
                }
                Some(Err(CaptureError::Api(e))) => {
                    r.errors.push(format!("manual: {}", e.message));
                    if let Outcome::Stop(s) = classify(&e) {
                        r.stop = Some(s);
                        return;
                    }
                }
                Some(Err(e)) => r.errors.push(format!("manual: {e}")),
            }
        }
    }

    /// A draft from WatchDrafts or any RPC: keeps the group → draft map current (late photos join only open
    /// drafts). Blocking file I/O: call it off the UI thread. The map is written only when a group it knows
    /// changed status or version.
    pub fn note_draft(&self, d: &pb::Draft) {
        self.note_drafts(std::slice::from_ref(d));
    }

    /// [`PhotoPipeline::note_draft`] for many drafts at once (one read and at most one write of the map).
    pub fn note_drafts(&self, drafts: &[pb::Draft]) {
        if drafts.is_empty() {
            return;
        }
        let now = self.now();
        let _ = self
            .inner
            .store
            .update_changed::<GroupDrafts, _>(|m| note_into(m, drafts, now));
        self.collect_confirmed(drafts);
    }

    /// The open drafts (ListDrafts without closed ones). `complete` = the list was not cut by its limit, so
    /// groups whose draft is missing are closed. Blocking file I/O, at most one write.
    pub fn note_open_drafts(&self, drafts: &[pb::Draft], complete: bool) {
        let now = self.now();
        let _ = self.inner.store.update_changed::<GroupDrafts, _>(|m| {
            note_into(m, drafts, now);
            if complete {
                let open: HashSet<i64> = drafts.iter().map(|d| d.id).collect();
                for g in m.groups.values_mut().filter(|g| {
                    g.draft_id != 0
                        && !open.contains(&g.draft_id)
                        && g.status != pb::DraftStatus::Unspecified as i32
                }) {
                    g.status = pb::DraftStatus::Unspecified as i32;
                    g.updated_ms = now;
                }
            }
        });
        self.collect_confirmed(drafts);
    }

    /// The person removed a card of a group that never left the phone («Удалить черновик» on S13): its photos
    /// are dropped from the queue and remembered as handled, so neither a pass nor a rescan sends them. A group
    /// is named by its client_group_id ([`LocalGroup::id`]) or, before a pass grouped it, by its photos. Returns
    /// how many photos were dropped. Blocking file I/O.
    pub fn drop_group(&self, group_id: &str, asset_ids: &[String]) -> usize {
        let now = self.now();
        let dropped = self
            .inner
            .store
            .update::<PhotoQueue, _>(|q| {
                let gone: Vec<String> = q
                    .photos
                    .iter()
                    .filter(|p| {
                        p.late_group.is_empty()
                            && ((!group_id.is_empty() && p.group_id == group_id)
                                || asset_ids.contains(&p.asset_id))
                    })
                    .map(|p| p.asset_id.clone())
                    .collect();
                q.photos.retain(|p| !gone.contains(&p.asset_id));
                for id in &gone {
                    q.done.insert(id.clone(), now);
                }
                if !group_id.is_empty() {
                    q.submit_retry.remove(group_id);
                }
                gone.len()
            })
            .unwrap_or(0);
        if dropped > 0 {
            log::info!("photos: {dropped} photos of a group removed by hand");
        }
        dropped
    }

    /// The person removed the card of photos picked, captured or shared by hand that wait for the network: the
    /// job and its files go. False when it is not queued any more (it was sent meanwhile). Blocking file I/O.
    pub fn drop_manual(&self, client_group_id: &str) -> bool {
        let mut files = Vec::new();
        let found = self
            .inner
            .store
            .update::<PhotoQueue, _>(|q| {
                let before = q.manual.len();
                q.manual.retain(|j| {
                    let keep = j.client_group_id != client_group_id;
                    if !keep {
                        files.extend(j.items.iter().map(|i| i.path.clone()));
                    }
                    keep
                });
                q.manual.len() != before
            })
            .unwrap_or(false);
        for f in files {
            let _ = std::fs::remove_file(f);
        }
        if found {
            log::info!("photos: a manual job removed by hand");
        }
        found
    }
}

/// The drafts into the group → draft map: a group (found by its client_group_id, else by its draft id) takes a
/// draft's status and version when they are new to it.
fn note_into(m: &mut GroupDrafts, drafts: &[pb::Draft], now: i64) {
    for d in drafts {
        let key = if !d.client_group_id.is_empty() && m.groups.contains_key(&d.client_group_id) {
            Some(d.client_group_id.clone())
        } else {
            m.groups
                .iter()
                .find(|(_, g)| g.draft_id == d.id && d.id != 0)
                .map(|(k, _)| k.clone())
        };
        if let Some(g) = key.and_then(|k| m.groups.get_mut(&k))
            && (g.status != d.status || g.draft_version != d.version)
        {
            g.status = d.status;
            g.draft_version = d.version;
            g.updated_ms = now;
        }
    }
}

/// `f`, given at most `left` minus a margin (None = no bound). None = cut by the deadline (the future is dropped:
/// an RPC is cancelled, a platform call's late answer is ignored).
async fn within<T>(left: Option<Duration>, f: impl std::future::Future<Output = T>) -> Option<T> {
    match left {
        None => Some(f.await),
        Some(left) => tokio::time::timeout(left.saturating_sub(CALL_MARGIN), f)
            .await
            .ok(),
    }
}

/// The photo still waits for its upload (and is not backing off).
fn due(q: &PhotoQueue, asset_id: &str, now: i64) -> bool {
    q.photos
        .iter()
        .any(|p| p.asset_id == asset_id && p.key.is_empty() && !p.failed && p.next_try_ms <= now)
}

/// Late photos and groups of the queue (persisted ids), for this pass.
fn assign(q: &mut PhotoQueue, groups: &GroupDrafts, now: i64, inst: &str) -> Vec<Planned> {
    // A group is saved before its photos leave the queue: photos a saved group holds are done (a crash between
    // the two writes must not submit them again under another id).
    let submitted: HashSet<&str> = groups
        .groups
        .values()
        .flat_map(|g| g.asset_ids.iter().map(String::as_str))
        .collect();
    let mut finished = Vec::new();
    q.photos.retain(|p| {
        let gone = submitted.contains(p.asset_id.as_str());
        if gone {
            finished.push(p.asset_id.clone());
        }
        !gone
    });
    for id in finished {
        q.done.insert(id, now);
    }
    for p in q.photos.iter_mut().filter(|p| {
        !p.failed && p.kind == AssetKind::Food && p.group_id.is_empty() && p.late_group.is_empty()
    }) {
        if let Some(g) = late_target(groups, p.taken_ms) {
            p.late_group = g.client_group_id.clone();
        }
    }
    let cands: Vec<Candidate> = q
        .photos
        .iter()
        .filter(|p| !p.failed && p.late_group.is_empty())
        .map(|p| Candidate {
            id: p.asset_id.clone(),
            taken_ms: p.taken_ms,
            kind: p.kind,
        })
        .collect();
    let mut used: HashSet<String> = groups.groups.keys().cloned().collect();
    let mut planned = Vec::new();
    for g in group_photos(&cands, now) {
        let existing = g
            .ids
            .iter()
            .filter_map(|id| q.photos.iter().find(|p| &p.asset_id == id))
            .map(|p| p.group_id.clone())
            .find(|s| !s.is_empty() && !used.contains(s));
        let mut id = existing.unwrap_or_else(|| derive_id("group", inst, &g.ids[0]));
        let mut n = 1;
        while used.contains(&id) {
            n += 1;
            id = derive_id(&format!("group{n}"), inst, &g.ids[0]);
        }
        used.insert(id.clone());
        let mut send_now = false;
        for p in q.photos.iter_mut().filter(|p| g.ids.contains(&p.asset_id)) {
            p.group_id = id.clone();
            send_now |= p.send_now;
        }
        planned.push(Planned {
            id,
            kind: g.kind,
            ids: g.ids,
            first_ms: g.first_ms,
            last_ms: g.last_ms,
            // «Отправить» on the collecting card: no more waiting for photos of this meal.
            settled: g.settled || send_now,
        });
    }
    planned
}

/// The submitted food group with an open draft that a photo taken at `t` belongs to.
fn late_target(groups: &GroupDrafts, t: i64) -> Option<&GroupDraft> {
    groups
        .groups
        .values()
        .filter(|g| {
            g.kind == AssetKind::Food
                && g.is_open()
                && g.draft_id > 0
                && g.keys.len() < MAX_DRAFT_PHOTOS
                && t >= g.first_ms - LATE_MS
                && t <= g.last_ms + LATE_MS
        })
        .min_by_key(|g| {
            if t < g.first_ms {
                g.first_ms - t
            } else {
                (t - g.last_ms).max(0)
            }
        })
}

#[cfg(test)]
mod tests;
