//! One headless pass of everything (BRIDGE.md "Background run"), for iOS BGTasks and Android Workers, and the
//! same pass when the app opens:
//!
//! 1. restore the session (tokens from `secure.get`, refreshed if needed); signed out → nothing to do; the device
//!    zone is re-read and the account follows it;
//! 2. the photo loop (`photos::PhotoPipeline::run_pass`), leaving time for the steps after it;
//! 3. the drafts: `ListDrafts` → drafts that became ready since the last look are announced with one
//!    `notify.show` «Нашлось на фото» (category `drafts`, action `confirm_all`; its payload names the confirmable
//!    drafts with their versions; in the foreground nothing is shown, the inbox is on screen), remembered once
//!    shown, and the badge is set to the open count;
//! 4. Health (`health::HealthSync::run`);
//! 5. reminders re-planned from today's `GetDay` (`notify.schedule`);
//! 6. the next run requested (`bg.schedule`).
//!
//! Every step, and every call inside one, is bounded by the deadline: a step is not started with less than 2 s
//! left and is cut 1 s before the deadline; whatever is left stays queued for the next run.
//! [`handle_notification`] runs «Записать все» from a notification: exactly the drafts it named, at the
//! versions it showed (DESIGN.md §11).
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    time::{Duration, Instant},
};

use crate::{
    api::ApiError,
    app::{Core, SyncReason},
    auth::AuthError,
    format::{self, NBSP, words},
    health::HealthReport,
    pb,
    photos::{PassLimits, PassReport, StopReason},
    platform::{LocalNotification, NotifyAccess, NotifyCategory, Platform},
    reminders::{LINK_INBOX, LINK_TODAY, inbox_link, named_drafts},
    rt::on_rt,
    storage::{CachedDrafts, CachedMe, NamedDraft, NotifiedDrafts, SyncLog},
    time::{DAY_MS, now_ms},
};

/// How often the OS is asked to run us again.
pub const REFRESH_AFTER_MS: i64 = 30 * 60 * 1000;
/// Time left for drafts, Health, reminders and scheduling after the photo pass.
const RESERVE_AFTER_PHOTOS: Duration = Duration::from_secs(8);
const RESERVE_AFTER_HEALTH: Duration = Duration::from_secs(4);
/// A step is not started with less than this left.
const STEP_MIN: Duration = Duration::from_secs(2);
/// A step is cut this long before the deadline (`bg.schedule` comes after it).
const STEP_END: Duration = Duration::from_secs(1);
const SCHEDULE_TIMEOUT: Duration = Duration::from_secs(2);
const DRAFTS_LIMIT: i32 = 50;
const NOTIFIED_KEEP_MS: i64 = 7 * DAY_MS;
/// The title of a ready-drafts notification: «Нашлось на фото» / «Found in your photos».
pub fn found_title() -> &'static str {
    t!("Нашлось на фото", "Found in your photos")
}

/// When the run must be over. The native side passes `deadline_ms` as Unix epoch milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deadline(Option<Instant>);

impl Deadline {
    pub fn at(i: Instant) -> Self {
        Self(Some(i))
    }

    pub fn after(d: Duration) -> Self {
        Self(Some(Instant::now() + d))
    }

    /// An absolute wall-clock deadline (ms since the epoch); one in the past means "now".
    pub fn from_epoch_ms(ms: i64) -> Self {
        let left = (ms - now_ms()).max(0) as u64;
        Self::after(Duration::from_millis(left))
    }

    /// No deadline (the app is open).
    pub fn none() -> Self {
        Self(None)
    }

    pub fn instant(&self) -> Option<Instant> {
        self.0
    }

    pub fn remaining(&self) -> Option<Duration> {
        self.0.map(|d| d.saturating_duration_since(Instant::now()))
    }

    /// Less than `margin` left.
    pub fn near(&self, margin: Duration) -> bool {
        self.remaining().is_some_and(|r| r < margin)
    }

    /// The same deadline, `reserve` earlier.
    pub fn minus(&self, reserve: Duration) -> Deadline {
        Self(
            self.0
                .map(|d| d.checked_sub(reserve).unwrap_or_else(Instant::now)),
        )
    }
}

/// `f` unless less than [`STEP_MIN`] is left, given until [`STEP_END`] before the deadline. None = cut by the
/// deadline (the future is dropped: its RPC is cancelled, a platform call's late answer is ignored).
async fn bounded<T>(deadline: Deadline, f: impl Future<Output = T>) -> Option<T> {
    match deadline.remaining() {
        None => Some(f.await),
        Some(left) if left < STEP_MIN => None,
        Some(left) => tokio::time::timeout(left - STEP_END, f).await.ok(),
    }
}

/// What a run did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub reason: String,
    pub started_ms: i64,
    pub elapsed_ms: u64,
    pub signed_in: bool,
    pub photos: Option<PassReport>,
    pub open_drafts: i32,
    /// Drafts announced by this run.
    pub notified: Vec<i64>,
    pub health: Option<HealthReport>,
    /// Reminders handed to `notify.schedule`.
    pub reminders: Option<usize>,
    pub scheduled_next: bool,
    /// The deadline cut the run short; the rest is queued.
    pub stopped_early: bool,
    pub errors: Vec<String>,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }
}

/// What «Записать все» did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActionReport {
    pub confirmed: usize,
    pub failed: usize,
    /// Drafts that still wait for the person (not named, changed since, not confirmable, failed to confirm).
    pub left: usize,
    pub open_count: i32,
    pub errors: Vec<String>,
}

/// A headless run (iOS `hz_ios_bg_run`, Android `nativeBackgroundRun`). Never touches gpui.
pub async fn run(platform: Platform, reason: &str, deadline: Deadline) -> Report {
    let reason = reason.to_string();
    on_rt(async move {
        match Core::new(platform).await {
            Ok(core) => {
                let mut rep = run_core(&core, SyncReason::Background, deadline).await;
                rep.reason = reason;
                rep
            }
            Err(e) => Report {
                reason,
                started_ms: now_ms(),
                errors: vec![e.to_string()],
                ..Default::default()
            },
        }
    })
    .await
}

/// [`run`] from a native worker thread (blocks it; never call from async code).
pub fn run_blocking(platform: Platform, reason: &str, deadline: Deadline) -> Report {
    let reason = reason.to_string();
    crate::rt::block_on(async move { run(platform, &reason, deadline).await })
}

/// A notification action (`PlatformEvent::Notification`), e.g. from a receiver while the app is closed. Only
/// `confirm_all` does something: it confirms exactly the drafts `payload` (the notification's own) names, at the
/// versions it names; a draft changed since stays in the inbox.
pub async fn handle_notification(platform: Platform, action: &str, payload: &str) -> ActionReport {
    notification_action(platform, action, Some(payload.to_string())).await
}

/// [`handle_notification`] when the action arrives without the notification's payload (Android's
/// ConfirmAllWorker): confirms what the notifications this device showed named, at those versions.
pub async fn handle_notification_action(platform: Platform, action: &str) -> ActionReport {
    notification_action(platform, action, None).await
}

async fn notification_action(
    platform: Platform,
    action: &str,
    payload: Option<String>,
) -> ActionReport {
    if action != "confirm_all" {
        return ActionReport::default();
    }
    on_rt(async move {
        match Core::new(platform).await {
            Ok(core) => confirm_named(&core, payload.as_deref()).await,
            Err(e) => ActionReport {
                errors: vec![e.to_string()],
                ..Default::default()
            },
        }
    })
    .await
}

pub fn handle_notification_blocking(
    platform: Platform,
    action: &str,
    payload: &str,
) -> ActionReport {
    let (action, payload) = (action.to_string(), payload.to_string());
    crate::rt::block_on(async move { handle_notification(platform, &action, &payload).await })
}

pub fn handle_notification_action_blocking(platform: Platform, action: &str) -> ActionReport {
    let action = action.to_string();
    crate::rt::block_on(async move { handle_notification_action(platform, &action).await })
}

/// Notifications may be shown (authorized or provisional).
pub async fn notifications_allowed(platform: &Platform) -> bool {
    matches!(
        platform.notifier.status().await,
        Ok(NotifyAccess::Authorized | NotifyAccess::Provisional)
    )
}

/// Tokens loaded and fresh enough; false = signed out (or waiting for approval), nothing to sync.
async fn prepare_session(core: &Core) -> bool {
    // A build without its own server before the person chose one: nobody to sync with.
    if !core.api.has_server() {
        return false;
    }
    let ts = core.session.tokens();
    if !ts.has_tokens()
        && let Err(e) = ts.load().await
    {
        log::warn!("background: tokens unreadable: {e}");
    }
    let cached = core.store.load::<CachedMe>();
    let auth_enabled = cached.auth_enabled.unwrap_or(true);
    if let Some(me) = cached.me()
        && pb::Access::try_from(me.access) != Ok(pb::Access::Approved)
    {
        return false;
    }
    if !ts.has_tokens() {
        return !auth_enabled;
    }
    match ts.bearer().await {
        Ok(Some(_)) => true,
        Ok(None) => !auth_enabled,
        Err(AuthError::Rejected(_)) => {
            core.session.auth_lost();
            false
        }
        // Offline: the network steps fail fast, the local ones (reminders) still run.
        Err(_) => true,
    }
}

pub(crate) async fn run_core(core: &Core, reason: SyncReason, deadline: Deadline) -> Report {
    let started = Instant::now();
    let mut rep = Report {
        reason: format!("{reason:?}"),
        started_ms: now_ms(),
        ..Default::default()
    };
    let announce = reason == SyncReason::Background;
    match bounded(deadline, prepare_session(core)).await {
        Some(true) => {
            rep.signed_in = true;
            steps(core, announce, deadline, &mut rep).await;
        }
        Some(false) => {
            // Signed out: nothing to sync and no next run (a login schedules it again).
            rep.elapsed_ms = started.elapsed().as_millis() as u64;
            log_run(core, &rep);
            return rep;
        }
        // The token refresh did not finish in time: the next run tries again.
        None => rep.stopped_early = true,
    }

    // The next run, always (even past the deadline: it is one quick call).
    // Processing time (iOS BGProcessingTask) when photos wait, or the deadline cut the scan short.
    let settings = core.settings();
    let (photos_left, manual_left) = core.photos.pending();
    let processing =
        (settings.auto_import.enabled && (photos_left > 0 || rep.stopped_early)) || manual_left > 0;
    match tokio::time::timeout(
        SCHEDULE_TIMEOUT,
        core.platform
            .background
            .schedule(REFRESH_AFTER_MS, processing),
    )
    .await
    {
        Ok(Ok(())) => rep.scheduled_next = true,
        Ok(Err(e)) => rep.errors.push(format!("bg.schedule: {e}")),
        Err(_) => rep.errors.push("bg.schedule: timeout".into()),
    }
    rep.elapsed_ms = started.elapsed().as_millis() as u64;
    log_run(core, &rep);
    rep
}

/// Steps 2–5 of a signed-in run.
async fn steps(core: &Core, announce: bool, deadline: Deadline, rep: &mut Report) {
    // The person may have travelled since the last run: the photo loop and the reminders use the zone of now.
    if bounded(deadline, core.reload_zone()).await.is_none() {
        rep.stopped_early = true;
        return;
    }
    let settings = core.settings();

    // Photos.
    let manual_pending = core.photos.pending().1 > 0;
    if settings.auto_import.enabled || manual_pending {
        let limits = match deadline.minus(RESERVE_AFTER_PHOTOS).instant() {
            Some(d) => PassLimits::background(d),
            None => PassLimits::foreground(),
        };
        // The pass bounds itself; this only guards against a platform call that ignores it.
        let pass = bounded(deadline, core.photos.run_pass(limits))
            .await
            .unwrap_or_else(|| PassReport {
                stop: Some(StopReason::Deadline),
                ..Default::default()
            });
        if pass.stop == Some(StopReason::Deadline) {
            rep.stopped_early = true;
        }
        rep.errors.extend(pass.errors.iter().cloned());
        rep.photos = Some(pass);
    }

    // Drafts.
    let cached = core.cached_drafts();
    let mut open = cached.as_ref().map(|d| d.open_count).unwrap_or(0);
    let mut confirmable = cached
        .as_ref()
        .map(|d| confirmable_refs(&d.drafts))
        .unwrap_or_default();
    match check_drafts(core, announce, deadline).await {
        Ok(Some(seen)) => {
            open = seen.open;
            rep.notified = seen.notified;
            confirmable = seen.confirmable;
        }
        Ok(None) => rep.stopped_early = true,
        Err(e) => rep.errors.push(format!("drafts: {}", e.message)),
    }
    rep.open_drafts = open;

    // Health.
    if settings.health.any() {
        let health = core
            .health
            .run(deadline.minus(RESERVE_AFTER_HEALTH).instant());
        match bounded(deadline, health).await {
            Some(h) => {
                if h.stopped.as_deref() == Some("deadline") {
                    rep.stopped_early = true;
                }
                rep.errors.extend(h.errors.iter().cloned());
                rep.health = Some(h);
            }
            None => rep.stopped_early = true,
        }
    }

    // The account follows the device zone (UpdateMe), before today's day is read in it.
    if bounded(deadline, core.follow_zone()).await.is_none() {
        rep.stopped_early = true;
    }

    // Reminders (today's numbers decide which ones are needed).
    let day = match bounded(deadline, core.refresh_day()).await {
        Some(Ok(d)) => Some(d),
        Some(Err(e)) => {
            rep.errors.push(format!("day: {}", e.message));
            core.cached_day()
        }
        None => {
            rep.stopped_early = true;
            core.cached_day()
        }
    };
    let planned = core.schedule_reminders(day.as_ref(), open.max(0) as u32, &confirmable);
    match bounded(deadline, planned).await {
        Some(Ok(n)) => rep.reminders = Some(n),
        Some(Err(e)) => rep.errors.push(format!("reminders: {e}")),
        None => rep.stopped_early = true,
    }
}

fn log_run(core: &Core, rep: &Report) {
    let _ = core.store.update::<SyncLog, _>(|l| {
        l.last_run_ms = rep.started_ms;
        l.last_reason = rep.reason.clone();
        l.last_ok = rep.ok() && rep.signed_in;
        l.last_error = rep.errors.last().cloned().unwrap_or_default();
        l.runs += 1;
    });
    log::info!(
        "sync {}: signed_in={} photos={:?} open={} notified={:?} reminders={:?} early={} errors={:?} in {} ms",
        rep.reason,
        rep.signed_in,
        rep.photos
            .as_ref()
            .map(|p| (p.kept, p.uploaded, p.submitted, p.stop)),
        rep.open_drafts,
        rep.notified,
        rep.reminders,
        rep.stopped_early,
        rep.errors,
        rep.elapsed_ms
    );
}

fn is_waiting(d: &pb::Draft) -> bool {
    matches!(
        pb::DraftStatus::try_from(d.status),
        Ok(pb::DraftStatus::Ready | pb::DraftStatus::NeedsAnswer)
    )
}

/// What «Записать все» takes (DESIGN.md §9.12): READY drafts, those with a question too (confirming keeps
/// its default answer), never a LOW-confidence guess; NEEDS_ANSWER, in-flight, failed, receipts and not-food
/// never.
pub fn confirmable(d: &pb::Draft) -> bool {
    d.status == pb::DraftStatus::Ready as i32
        && d.proposal
            .as_ref()
            .is_some_and(|m| m.confidence != pb::Confidence::Low as i32)
}

fn draft_ref(d: &pb::Draft) -> pb::DraftRef {
    pb::DraftRef {
        draft_id: d.id,
        version: d.version,
    }
}

/// The confirmable drafts of a list, at their versions (what the drafts reminders name).
pub(crate) fn confirmable_refs(drafts: &[pb::Draft]) -> Vec<pb::DraftRef> {
    drafts
        .iter()
        .filter(|d| confirmable(d))
        .map(draft_ref)
        .collect()
}

/// What the drafts step saw.
struct DraftsSeen {
    open: i32,
    /// Announced by this run.
    notified: Vec<i64>,
    /// Confirmable now (named by the drafts reminders).
    confirmable: Vec<pb::DraftRef>,
}

/// ListDrafts; announces drafts that became ready since the last look (when `announce`), remembers them once
/// shown, sets the badge. None = the deadline cut it.
async fn check_drafts(
    core: &Core,
    announce: bool,
    deadline: Deadline,
) -> Result<Option<DraftsSeen>, ApiError> {
    let req = pb::ListDraftsRequest {
        include_closed: false,
        limit: DRAFTS_LIMIT,
    };
    let Some(resp) = bounded(deadline, core.backend.list_drafts(req)).await else {
        return Ok(None);
    };
    let resp = resp?;
    let now = now_ms();
    if let Err(e) = core.store.save(&CachedDrafts::new(&resp, now)) {
        log::warn!("background: drafts not cached: {e}");
    }
    let complete = (resp.drafts.len() as i32) < DRAFTS_LIMIT;
    core.photos.note_open_drafts(&resp.drafts, complete);
    let known = core.store.load::<NotifiedDrafts>();
    let fresh: Vec<&pb::Draft> = resp
        .drafts
        .iter()
        .filter(|d| is_waiting(d) && !known.ids.contains_key(&d.id))
        .collect();
    // Fresh drafts are remembered once the person was told (or sees the open app, or notifications are off):
    // a failed or cut `notify.show` leaves them for the next run.
    let mut remember = !announce || fresh.is_empty();
    let mut announced = Vec::new();
    let mut named = Vec::new();
    let mut cut = false;
    if announce && !fresh.is_empty() {
        match bounded(deadline, notifications_allowed(&core.platform)).await {
            None => cut = true,
            Some(false) => remember = true,
            Some(true) => {
                let ios = core.info.platform == "ios";
                let n = drafts_notification(&fresh, now, ios);
                match bounded(deadline, core.platform.notifier.show(n)).await {
                    None => cut = true,
                    Some(Ok(())) => {
                        remember = true;
                        announced = fresh.iter().map(|d| d.id).collect();
                        named = fresh
                            .iter()
                            .copied()
                            .filter(|d| confirmable(d))
                            .map(draft_ref)
                            .collect();
                    }
                    Some(Err(e)) => {
                        log::warn!("background: notify.show failed, next run again: {e}")
                    }
                }
            }
        }
    }
    let open_ids: HashSet<i64> = resp.drafts.iter().map(|d| d.id).collect();
    let fresh_ids: Vec<i64> = fresh.iter().map(|d| d.id).collect();
    let _ = core.store.update::<NotifiedDrafts, _>(|n| {
        if remember {
            for id in &fresh_ids {
                n.ids.insert(*id, now);
            }
        }
        for r in &named {
            n.named.insert(
                r.draft_id,
                NamedDraft {
                    version: r.version,
                    at_ms: now,
                },
            );
        }
        n.ids
            .retain(|id, at| open_ids.contains(id) || now - *at < NOTIFIED_KEEP_MS);
        // A draft gone from a complete list was confirmed or rejected: «Записать все» has nothing to do with it.
        n.named.retain(|id, d| {
            open_ids.contains(id) || (!complete && now - d.at_ms < NOTIFIED_KEEP_MS)
        });
    });
    if cut {
        return Ok(None);
    }
    if bounded(
        deadline,
        core.platform.notifier.badge(resp.open_count.max(0) as u32),
    )
    .await
    .is_none()
    {
        return Ok(None);
    }
    Ok(Some(DraftsSeen {
        open: resp.open_count,
        notified: announced,
        confirmable: confirmable_refs(&resp.drafts),
    }))
}

/// «Нашлось на фото» (DESIGN.md §11): one notification for the drafts that became ready since the last look
/// (category `drafts`: the action «Записать все»). The payload names the confirmable ones with their versions;
/// the text names the default answers «Записать все» keeps. `ios`: actions show only after a long press, so
/// the body ends with a hint.
pub fn drafts_notification(fresh: &[&pb::Draft], now_ms: i64, ios: bool) -> LocalNotification {
    let mut fresh: Vec<&pb::Draft> = fresh.to_vec();
    fresh.sort_by_key(|d| (eaten_ms(d), d.id));
    let named: Vec<&pb::Draft> = fresh.iter().copied().filter(|d| confirmable(d)).collect();
    let refs: Vec<pb::DraftRef> = named.iter().map(|d| draft_ref(d)).collect();
    let max_id = fresh.iter().map(|d| d.id).max().unwrap_or(0);
    let mut body = found_text(&fresh, &named);
    if ios && !named.is_empty() {
        body.push(' ');
        body.push_str(match named.len() {
            1 => t!("Удержи, чтобы записать.", "Hold to log."),
            2 => t!("Удержи, чтобы записать оба.", "Hold to log both."),
            _ => t!("Удержи, чтобы записать все.", "Hold to log all."),
        });
    }
    LocalNotification {
        id: format!("drafts-ready-{max_id}"),
        at_ms: now_ms,
        title: found_title().into(),
        body,
        category: NotifyCategory::Drafts,
        payload: inbox_link(&refs),
        thread: "drafts".into(),
    }
}

fn eaten_ms(d: &pb::Draft) -> i64 {
    d.proposal
        .as_ref()
        .and_then(|m| crate::time::opt_ms(&m.eaten_at))
        .or_else(|| crate::time::opt_ms(&d.captured_from))
        .unwrap_or(0)
}

/// «завтрак», «обед», «ужин», «перекус»; None when the AI did not say.
fn meal_word(d: &pb::Draft) -> Option<&'static str> {
    let t = d.proposal.as_ref().map(|m| m.meal_type).unwrap_or(0);
    match pb::MealType::try_from(t).unwrap_or(pb::MealType::Unspecified) {
        pb::MealType::Breakfast => Some(t!("завтрак", "breakfast")),
        pb::MealType::Lunch => Some(t!("обед", "lunch")),
        pb::MealType::Dinner => Some(t!("ужин", "dinner")),
        pb::MealType::Snack => Some(t!("перекус", "snack")),
        pb::MealType::Unspecified => None,
    }
}

/// «Гречка с курицей» → «гречка с курицей» (an abbreviation like «BBQ» stays).
fn lower_first(s: &str) -> String {
    let mut it = s.chars();
    match (it.next(), it.clone().next()) {
        (Some(a), Some(b)) if a.is_uppercase() && b.is_lowercase() => {
            a.to_lowercase().chain(it).collect()
        }
        _ => s.to_string(),
    }
}

fn description(d: &pb::Draft) -> String {
    let Some(m) = d.proposal.as_ref() else {
        return String::new();
    };
    let desc = m.description.trim();
    if !desc.is_empty() {
        return desc.to_string();
    }
    m.items
        .iter()
        .map(|i| i.name.trim())
        .filter(|n| !n.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The dish a question is about, for «Сырники посчитал «на масле»».
fn dish(d: &pb::Draft) -> String {
    let first = d
        .proposal
        .as_ref()
        .and_then(|m| m.items.first())
        .map(|i| i.name.trim().to_string())
        .filter(|n| !n.is_empty());
    let name = first.unwrap_or_else(|| description(d));
    if name.is_empty() {
        format::capitalize(meal_word(d).unwrap_or(t!("приём пищи", "meal")))
    } else {
        format::capitalize(&name)
    }
}

fn proposal_kcal(d: &pb::Draft) -> f64 {
    d.proposal
        .as_ref()
        .and_then(|m| m.totals.as_ref())
        .map(|t| t.kcal)
        .unwrap_or(0.0)
}

fn approx_kcal(v: f64) -> String {
    format!("≈{NBSP}{}", format::kcal(v))
}

/// The answer a question's draft assumes: «на масле»; None without a question; Some("") when it assumes none.
fn assumed(d: &pb::Draft) -> Option<String> {
    let q = d.question.as_ref().filter(|q| !q.text.trim().is_empty())?;
    let opt = usize::try_from(q.default_option)
        .ok()
        .and_then(|i| q.options.get(i))
        .map(|o| o.trim().to_string())
        .unwrap_or_default();
    Some(opt)
}

/// «Ужин: гречка с курицей, ≈ 612 ккал.»
fn meal_line(d: &pb::Draft) -> String {
    let label = format::capitalize(meal_word(d).unwrap_or(t!("приём пищи", "meal")));
    let desc = lower_first(&description(d));
    let kcal = proposal_kcal(d);
    match (desc.is_empty(), kcal > 0.0) {
        (false, true) => format!("{label}: {desc}, {}.", approx_kcal(kcal)),
        (false, false) => format!("{label}: {desc}."),
        (true, true) => format!("{label}, {}.", approx_kcal(kcal)),
        (true, false) => format!("{label}."),
    }
}

/// «Завтрак и обед», «Завтрак, обед и ужин»; None when a meal type is unknown.
fn meal_words(drafts: &[&pb::Draft]) -> Option<String> {
    let mut words: Vec<&str> = Vec::new();
    for d in drafts {
        let w = meal_word(d)?;
        if !words.contains(&w) {
            words.push(w);
        }
    }
    let joined = match words.as_slice() {
        [] => return None,
        [one] => (*one).to_string(),
        [rest @ .., last] => tf!("{} и {last}", "{} and {last}", rest.join(", ")),
    };
    Some(format::capitalize(&joined))
}

fn found_text(fresh: &[&pb::Draft], named: &[&pb::Draft]) -> String {
    let others = (fresh.len() - named.len()) as i64;
    let mut out = match named {
        // Nothing to confirm without a look: a question without an answer, a guess.
        [] => {
            return match fresh {
                [d] => match d
                    .question
                    .as_ref()
                    .map(|q| q.text.trim())
                    .filter(|t| !t.is_empty())
                {
                    Some(q) => tf!("Есть вопрос: {}", "Quick question: {}", lower_first(q)),
                    None => tf!(
                        "{} Тут я не уверен — глянь сам.",
                        "{} Not sure about this one — take a look.",
                        meal_line(d)
                    ),
                },
                _ => tf!(
                    "{} {} твоего взгляда — загляни в «Нашлось».",
                    "{} {} your eye — open Found.",
                    format::capitalize(&format::count(fresh.len() as i64, words::DRAFTS)),
                    waits(fresh.len() as i64)
                ),
            };
        }
        [d] => {
            let mut line = meal_line(d);
            match assumed(d) {
                Some(opt) if !opt.is_empty() => {
                    line.push_str(&tf!(" Посчитал «{opt}».", " Counted it as “{opt}”."))
                }
                Some(_) => line.push_str(t!(
                    " Посчитал по фото, без ответа.",
                    " Counted from the photo, no answer."
                )),
                None => {}
            }
            line.push_str(t!(" Записать?", " Log it?"));
            line
        }
        several => {
            let n = several.len() as i64;
            let total: f64 = several.iter().map(|d| proposal_kcal(d)).sum();
            let mut line = match meal_words(several) {
                Some(w) => format!(
                    "{w} — {}, {}.",
                    format::count(n, words::MEALS),
                    approx_kcal(total)
                ),
                None => format!(
                    "{}, {}.",
                    format::capitalize(&format::count(n, words::MEALS_FOOD)),
                    approx_kcal(total)
                ),
            };
            // The defaults «Записать все» keeps are named (two at most: the lock screen has two lines).
            for d in several.iter().filter(|d| assumed(d).is_some()).take(2) {
                match assumed(d) {
                    Some(opt) if !opt.is_empty() => line.push_str(&tf!(
                        " {} посчитал «{opt}».",
                        " {}: counted as “{opt}”.",
                        dish(d)
                    )),
                    _ => line.push_str(&tf!(
                        " {} посчитал по фото, без ответа.",
                        " {}: counted from the photo, no answer.",
                        dish(d)
                    )),
                }
            }
            line
        }
    };
    if others > 0 {
        out.push_str(&tf!(
            " Ещё {} — глянь сам.",
            " Plus {} — take a look.",
            format::count(others, words::DRAFTS)
        ));
    }
    out
}

/// «ждёт» / «ждут»; English «needs» / «need» (its sentences say «3 drafts need your eye»).
fn waits(n: i64) -> &'static str {
    if format::plural_of(n) == format::Plural::One {
        t!("ждёт", "needs")
    } else {
        t!("ждут", "need")
    }
}

/// «Записать все» of a notification: the drafts `payload` names (None: the notifications this device showed),
/// each only at the version named and only while it is still confirmable.
pub(crate) async fn confirm_named(core: &Core, payload: Option<&str>) -> ActionReport {
    let mut rep = ActionReport::default();
    if !prepare_session(core).await {
        rep.errors
            .push(t!("Нужно войти заново", "Please sign in again").into());
        return rep;
    }
    let named: Vec<pb::DraftRef> = match payload.filter(|p| !p.trim().is_empty()) {
        Some(p) => named_drafts(p),
        None => core
            .store
            .load::<NotifiedDrafts>()
            .named
            .iter()
            .map(|(id, n)| pb::DraftRef {
                draft_id: *id,
                version: n.version,
            })
            .collect(),
    };
    let list = match core
        .backend
        .list_drafts(pb::ListDraftsRequest {
            include_closed: false,
            limit: DRAFTS_LIMIT,
        })
        .await
    {
        Ok(l) => l,
        Err(e) => {
            rep.errors.push(e.message);
            return rep;
        }
    };
    let current: HashMap<i64, &pb::Draft> = list.drafts.iter().map(|d| (d.id, d)).collect();
    let targets: Vec<pb::DraftRef> = named
        .iter()
        .filter(|r| {
            current
                .get(&r.draft_id)
                .is_some_and(|d| d.version == r.version && confirmable(d))
        })
        .copied()
        .collect();
    let waiting = list.drafts.iter().filter(|d| is_waiting(d)).count();
    let now = now_ms();
    let show = |title: String, body: String, payload: &str| LocalNotification {
        id: format!("drafts-confirmed-{now}"),
        at_ms: now,
        title,
        body,
        category: NotifyCategory::Summary,
        payload: payload.into(),
        thread: "drafts".into(),
    };
    if targets.is_empty() {
        rep.left = waiting;
        rep.open_count = list.open_count;
        if waiting > 0 && notifications_allowed(&core.platform).await {
            let n = waiting as i64;
            let note = show(
                t!("Тут лучше глазами", "Better with your own eyes").into(),
                tf!(
                    "{} {} в «Нашлось» — вслепую такое не записываю.",
                    "{} {} a look in Found — I won't log those blind.",
                    format::capitalize(&format::count(n, words::DRAFTS)),
                    waits(n)
                ),
                LINK_INBOX,
            );
            let _ = core.platform.notifier.show(note).await;
        }
        return rep;
    }
    let resp = match core
        .backend
        .confirm_drafts(pb::ConfirmDraftsRequest {
            drafts: targets.clone(),
        })
        .await
    {
        Ok(r) => r,
        Err(e) => {
            rep.errors.push(e.message.clone());
            if notifications_allowed(&core.platform).await {
                let _ = core
                    .platform
                    .notifier
                    .show(show(
                        t!("Не получилось записать", "Couldn't save that").into(),
                        e.message,
                        LINK_INBOX,
                    ))
                    .await;
            }
            return rep;
        }
    };
    // What a notification named is used up: confirmed now, or changed meanwhile.
    let _ = core.store.update::<NotifiedDrafts, _>(|n| {
        for r in &targets {
            n.named.remove(&r.draft_id);
        }
    });
    rep.confirmed = resp.results.iter().filter(|r| r.ok).count();
    rep.failed = resp.results.len() - rep.confirmed;
    rep.left = waiting.saturating_sub(rep.confirmed);
    rep.open_count = resp.open_count;
    rep.errors.extend(
        resp.results
            .iter()
            .filter(|r| !r.ok)
            .map(|r| r.error.clone()),
    );
    if notifications_allowed(&core.platform).await {
        let title = tf!(
            "Записал {} в дневник",
            "Saved {} to your diary",
            format::count(rep.confirmed as i64, words::MEALS)
        );
        let (body, link) = if rep.left > 0 {
            let n = rep.left as i64;
            (
                tf!(
                    "Ещё {} {} проверки в «Нашлось» — вслепую такое не записываю.",
                    "{} still {} checking in Found — I won't log those blind.",
                    format::count(n, words::DRAFTS),
                    waits(n)
                ),
                LINK_INBOX,
            )
        } else {
            (
                t!(
                    "Всё в дневнике. Хватит жрать — до следующего раза!",
                    "All in the diary. See you next meal!"
                )
                .to_string(),
                LINK_TODAY,
            )
        };
        let _ = core.platform.notifier.show(show(title, body, link)).await;
    }
    let _ = core
        .platform
        .notifier
        .badge(resp.open_count.max(0) as u32)
        .await;
    // The meals are in the diary now: the check-ins around them are not needed, Health gets them.
    let done: HashSet<i64> = resp
        .results
        .iter()
        .filter(|r| r.ok)
        .map(|r| r.draft_id)
        .collect();
    let still: Vec<pb::DraftRef> = confirmable_refs(&list.drafts)
        .into_iter()
        .filter(|r| !done.contains(&r.draft_id))
        .collect();
    if let Ok(day) = core.refresh_day().await {
        let _ = core
            .schedule_reminders(Some(&day), resp.open_count.max(0) as u32, &still)
            .await;
    }
    if core.settings().health.write_meals {
        core.health
            .run(Some(Instant::now() + Duration::from_secs(10)))
            .await;
    }
    rep
}

#[cfg(test)]
mod tests;
