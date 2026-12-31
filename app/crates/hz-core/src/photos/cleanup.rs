//! Settings «Удалять фото записанных приёмов из галереи» (off by default): the gallery photos of meals the
//! person confirmed leave the phone's library in batches, each batch behind ONE system confirmation
//! (`photos.delete`, BRIDGE.md), into Recently Deleted (iOS) / the trash (Android 11+) for 30 days.
//!
//! What may go — every rule must hold, anything else is never touched (fail closed: what cannot be verified stays):
//!
//! - the cleanup AND the gallery search («Искать еду в галерее») are on: switching the search off switches the
//!   cleanup off too ([`PhotoPipeline::disable`]), and the core checks both before collecting and before a batch;
//! - the photo came from the library scan of THIS phone (a [`GroupDraft`] of the automatic loop holds its asset
//!   id and the scan's `taken_ms`, its fingerprint; picked, captured and shared photos are files, not library
//!   assets, and never qualify; a group without fingerprints never qualifies);
//! - its upload finished: its key is in the group and in the draft's photos (a draft that lists no photos keeps
//!   them all);
//! - the group is a food group by the on-device classifier, and its draft is `CONFIRMED` with the meals it became
//!   (`meal_ids` not empty). Pending, «не еда» (`NOT_FOOD`), rejected (deleted by the person), failed drafts: no.
//!   Receipts and scale shots: never, not even a recorded receipt (`RECEIPT`) — a receipt photo is a document
//!   (returns, warranty, taxes), and «фото приёмов» are meals;
//! - the draft was confirmed (its `updated_at`) while the cleanup was on (`enabled_at_ms`, a minute of clock skew
//!   allowed): switching it on never reaches back to meals confirmed before, however late their copy arrives (a
//!   WatchDrafts resync, another device, the server's automatic mode while the phone was offline);
//! - right before the batch, every meal of the draft still exists (GetDay of its days): a meal deleted after the
//!   confirmation keeps its photo ([`CleanupOutcome::MealGone`]). When the check cannot run (no network), the
//!   batch waits, at most [`PENDING_KEEP_MS`] after the confirmation ([`CleanupOutcome::Expired`]);
//! - the native side finds the asset with the same `taken_ms` (else `missing`), and the person did not keep it for
//!   something else: a favourite, an edited photo, one in an album ([`CleanupOutcome::Kept`], BRIDGE.md).
//!
//! A batch runs only while the app is in the foreground ([`PhotoPipeline::set_foreground`]: 2 s after it comes
//! back, 5 s after the last confirmation noted), one at a time, never from a background run (a system dialog
//! needs the screen), and only where the platform says `delete_supported`. The setting, the search, the foreground
//! and each photo's place in the pending set are checked again right before `photos.delete` (the meal check takes
//! seconds), and the answer is written only for photos still pending (a sign-out or the switch turned off during
//! the dialog leaves no trace in the next account's files). Every photo taken up gets an outcome and is never
//! asked about again: deleted (counted: Settings «Удалено N фото»), refused in the dialog, missing from the
//! library, kept, meal gone, expired, or failed (after the dialog could have been shown, or after repeated errors
//! before one). `not_shown` (no window on screen at that moment) retries at the next foreground; `unavailable`
//! (an older native side) waits a day.
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::atomic::Ordering,
    time::Duration,
};

use super::{PhotoPipeline, within};
use crate::{
    pb,
    platform::{AssetKind, DeleteAsset, ErrorCode, PhotoAccess},
    rt::{on_rt, spawn},
    storage::{
        CleanupDone, CleanupItem, CleanupOutcome, GalleryCleanup, GroupDraft, GroupDrafts, Settings,
    },
    time::{DAY_MS, date_to_proto, from_proto, local_date, parse_ymd},
};

/// At most this many photos in one system dialog (the rest go in the next batch).
pub const MAX_BATCH: usize = 100;
/// Outcomes are remembered this long (the group map forgets its groups after 3 days, the scan after 14).
const HANDLED_KEEP_MS: i64 = 30 * DAY_MS;
/// A photo waits for its batch at most this long after the confirmation (as long as the scan remembers it).
pub const PENDING_KEEP_MS: i64 = 14 * DAY_MS;
/// A confirmation this much older than the moment the cleanup was switched on still counts (phone vs server clock).
const ENABLE_GRACE_MS: i64 = crate::time::MINUTE_MS;
/// After this many failed batches (not refusals) their photos are given up.
const MAX_ATTEMPTS: u32 = 5;
/// GetDay of the meals' days is bounded by this.
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
/// A batch this long after the app came back to the foreground (the screen is up, the sync pass started).
pub(super) const FOREGROUND_DELAY: Duration = Duration::from_secs(2);
/// A batch this long after the last confirmation noted («Записать все» brings several at once).
pub(super) const CONFIRM_DEBOUNCE: Duration = Duration::from_secs(5);

/// What Settings shows of the cleanup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CleanupView {
    pub enabled: bool,
    /// «Удалено N фото».
    pub deleted_total: u64,
    /// Photos waiting for the next batch.
    pub pending: usize,
}

/// What one batch did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CleanupReport {
    /// Photos in the system dialog.
    pub asked: usize,
    pub deleted: usize,
    pub refused: usize,
    pub missing: usize,
    pub meal_gone: usize,
    pub kept: usize,
    pub expired: usize,
    pub failed: usize,
    /// Nothing was asked: off, nothing waits, backing off, another batch runs, not in the foreground.
    pub skipped: bool,
    /// The batch could not run and its photos wait (no network for the check, `unavailable`, an error).
    pub error: Option<String>,
}

/// The photos of `group` that may leave the gallery now that `draft` is its draft, with their fingerprints (pure:
/// the rules above).
pub fn eligible_assets(group: &GroupDraft, draft: &pb::Draft) -> Vec<DeleteAsset> {
    if draft.status != pb::DraftStatus::Confirmed as i32
        || group.kind != AssetKind::Food
        || draft.edit_meal_id != 0
        || draft.meal_ids.is_empty()
        || draft.photos.is_empty()
        || (group.draft_id != 0 && draft.id != 0 && group.draft_id != draft.id)
    {
        return Vec::new();
    }
    let in_draft: HashSet<&str> = draft.photos.iter().map(|p| p.key.as_str()).collect();
    // asset_ids, taken_ms and keys are parallel (all in capture order, late photos appended to all): an asset
    // without a key never finished its upload, one without a fingerprint cannot be told from another photo.
    group
        .asset_ids
        .iter()
        .zip(group.keys.iter())
        .enumerate()
        .filter(|(_, (a, k))| !a.is_empty() && !k.is_empty() && in_draft.contains(k.as_str()))
        .filter_map(|(i, (a, _))| {
            let taken_ms = group.taken_ms.get(i).copied().filter(|t| *t > 0)?;
            Some(DeleteAsset {
                id: a.clone(),
                taken_ms,
            })
        })
        .collect()
}

/// The local days a confirmed draft's meals may be on: around the proposal's time and the first photo's (a day
/// either side: the server keeps the day in the person's zone, the phone may be in another), the day of the
/// confirmation, and the following days of a split meal.
fn meal_days(draft: &pb::Draft, now: i64, tz: &jiff::tz::TimeZone) -> Vec<String> {
    let mut days = BTreeSet::new();
    let eaten = draft
        .proposal
        .as_ref()
        .and_then(|m| m.eaten_at.as_ref())
        .map(from_proto)
        .filter(|ms| *ms > 0);
    let first = draft
        .captured_from
        .as_ref()
        .map(from_proto)
        .filter(|ms| *ms > 0);
    let shift = |d: jiff::civil::Date, n: i64| d.checked_add(jiff::Span::new().days(n)).ok();
    for ms in [eaten, first].into_iter().flatten() {
        let d = local_date(ms, tz);
        days.extend([shift(d, -1), Some(d), shift(d, 1)].into_iter().flatten());
    }
    days.insert(local_date(now, tz));
    if let Some(start) = eaten.or(first).map(|ms| local_date(ms, tz)) {
        for i in 1..i64::from(draft.split_days.clamp(1, 14)) {
            days.extend(shift(start, i));
        }
    }
    days.into_iter().map(|d| d.to_string()).collect()
}

/// Confirmed drafts into the cleanup's pending set (only groups of the map, only what [`eligible_assets`] lets
/// through, only drafts confirmed since `enabled_at_ms`, never an asset already handled). Returns how many photos
/// were added.
fn collect_into(
    c: &mut GalleryCleanup,
    groups: &GroupDrafts,
    drafts: &[pb::Draft],
    enabled_at_ms: i64,
    now: i64,
    tz: &jiff::tz::TimeZone,
) -> usize {
    let mut added = 0;
    for d in drafts.iter().filter(|d| {
        d.status == pb::DraftStatus::Confirmed as i32
            // The confirmation time; none known = too old.
            && d.updated_at.as_ref().map(from_proto).unwrap_or(0) >= enabled_at_ms - ENABLE_GRACE_MS
            && enabled_at_ms > 0
    }) {
        let group = groups
            .groups
            .get(&d.client_group_id)
            .filter(|_| !d.client_group_id.is_empty())
            .or_else(|| {
                groups
                    .groups
                    .values()
                    .find(|g| d.id != 0 && g.draft_id == d.id)
            });
        let Some(group) = group else { continue };
        let ids = eligible_assets(group, d);
        if ids.is_empty() {
            continue;
        }
        let days = meal_days(d, now, tz);
        for a in ids {
            if c.handled.contains_key(&a.id) || c.pending.contains_key(&a.id) {
                continue;
            }
            c.pending.insert(
                a.id,
                CleanupItem {
                    draft_id: d.id,
                    meal_ids: d.meal_ids.clone(),
                    days: days.clone(),
                    confirmed_ms: now,
                    taken_ms: a.taken_ms,
                },
            );
            added += 1;
        }
    }
    added
}

fn mark(c: &mut GalleryCleanup, ids: &[String], outcome: CleanupOutcome, now: i64) {
    for id in ids {
        c.pending.remove(id);
        c.handled.insert(
            id.clone(),
            CleanupDone {
                outcome,
                at_ms: now,
            },
        );
    }
}

fn retry_delay_ms(attempts: u32) -> i64 {
    // 1, 2, 4, 8 … minutes, at most a day.
    (crate::time::MINUTE_MS << attempts.saturating_sub(1).min(10)).min(DAY_MS)
}

impl PhotoPipeline {
    /// What Settings shows (counter, pending), as of now.
    pub fn cleanup_view(&self) -> CleanupView {
        let enabled = active(&self.inner.store.load::<Settings>());
        let c = self.inner.store.load::<GalleryCleanup>();
        CleanupView {
            enabled,
            deleted_total: c.deleted_total,
            pending: c.pending.len(),
        }
    }

    /// Every change of [`CleanupView`] (the current one first).
    pub fn subscribe_cleanup(&self) -> futures::channel::mpsc::UnboundedReceiver<CleanupView> {
        self.inner.cleanup.subscribe()
    }

    fn publish_cleanup(&self) {
        let v = self.cleanup_view();
        self.inner.cleanup.update(|x| *x = v);
    }

    /// Switches «Удалять фото записанных приёмов» on or off. On: meals confirmed from now on. Off: nothing
    /// waiting goes (the outcomes and the counter stay). Blocking file I/O.
    pub fn set_gallery_cleanup(&self, on: bool) {
        let now = self.now();
        let _ = self.inner.store.update::<Settings, _>(|s| {
            if s.gallery_cleanup.enabled != on {
                s.gallery_cleanup.enabled = on;
                s.gallery_cleanup.enabled_at_ms = if on { now } else { 0 };
            }
        });
        if !on {
            let _ = self.inner.store.update_changed::<GalleryCleanup, _>(|c| {
                c.pending.clear();
                c.retry = Default::default();
            });
            self.inner.cleanup_gen.fetch_add(1, Ordering::SeqCst);
        }
        self.publish_cleanup();
    }

    /// Confirmed drafts noted by the group map (`note_drafts`, `note_open_drafts`): their gallery photos join
    /// the pending set when the cleanup is on, and a batch follows shortly while the app is in the foreground.
    pub(super) fn collect_confirmed(&self, drafts: &[pb::Draft]) {
        if !drafts
            .iter()
            .any(|d| d.status == pb::DraftStatus::Confirmed as i32)
        {
            return;
        }
        let settings = self.inner.store.load::<Settings>();
        if !active(&settings) {
            return;
        }
        let since = settings.gallery_cleanup.enabled_at_ms;
        let now = self.now();
        let groups = self.inner.store.load::<GroupDrafts>();
        let tz = self.inner.tz.get();
        let added = self
            .inner
            .store
            .update_changed::<GalleryCleanup, _>(|c| {
                collect_into(c, &groups, drafts, since, now, &tz)
            })
            .unwrap_or(0);
        if added > 0 {
            log::info!("photos: {added} gallery photo(s) of confirmed meals may be deleted");
            self.publish_cleanup();
            self.schedule_cleanup(self.delay(&self.inner.confirm_delay_ms));
        }
    }

    /// The app came to the foreground (true) or left it: batches run only in the foreground, the first one a
    /// moment after it came back.
    pub fn set_foreground(&self, on: bool) {
        let was = self.inner.foreground.swap(on, Ordering::SeqCst);
        if !on {
            // A debounced batch that has not started does not start in the background.
            self.inner.cleanup_gen.fetch_add(1, Ordering::SeqCst);
        } else if !was {
            self.schedule_cleanup(self.delay(&self.inner.foreground_delay_ms));
        }
    }

    fn delay(&self, ms: &std::sync::atomic::AtomicU64) -> Duration {
        Duration::from_millis(ms.load(Ordering::Relaxed))
    }

    /// Other delays of the scheduled batches (tests).
    #[cfg(test)]
    pub(crate) fn set_cleanup_delays(&self, foreground: Duration, confirm: Duration) {
        self.inner
            .foreground_delay_ms
            .store(foreground.as_millis() as u64, Ordering::Relaxed);
        self.inner
            .confirm_delay_ms
            .store(confirm.as_millis() as u64, Ordering::Relaxed);
    }

    /// A batch after `delay`, unless another schedule comes first (debounce) or the app leaves the foreground.
    fn schedule_cleanup(&self, delay: Duration) {
        if !self.inner.foreground.load(Ordering::SeqCst) {
            return;
        }
        let generation = self.inner.cleanup_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let s = self.clone();
        spawn(async move {
            tokio::time::sleep(delay).await;
            if s.inner.cleanup_gen.load(Ordering::SeqCst) == generation {
                let r = s.clean_gallery().await;
                if !r.skipped {
                    log::info!("photos: gallery cleanup {r:?}");
                }
            }
        });
    }

    /// One batch now (the scheduled ones call it): see the module docs. Never blocks the UI: on the core's
    /// runtime; the system dialog is the platform's.
    pub async fn clean_gallery(&self) -> CleanupReport {
        let s = self.clone();
        on_rt(async move { s.clean_batch().await }).await
    }

    async fn clean_batch(&self) -> CleanupReport {
        let skipped = CleanupReport {
            skipped: true,
            ..Default::default()
        };
        let Some(_one) = self.inner.cleaning.try_lock() else {
            return skipped;
        };
        if !self.may_ask() {
            return skipped;
        }
        let store = &self.inner.store;
        let now = self.now();
        // Forget old outcomes; give up photos that waited too long.
        let expired = store
            .update_changed::<GalleryCleanup, _>(|c| {
                c.handled.retain(|_, d| now - d.at_ms < HANDLED_KEEP_MS);
                let old: Vec<String> = c
                    .pending
                    .iter()
                    .filter(|(_, it)| now - it.confirmed_ms >= PENDING_KEEP_MS)
                    .map(|(id, _)| id.clone())
                    .collect();
                mark(c, &old, CleanupOutcome::Expired, now);
                old.len()
            })
            .unwrap_or(0);
        let state = store.load::<GalleryCleanup>();
        if state.pending.is_empty() || state.retry.next_try_ms > now {
            if expired > 0 {
                self.publish_cleanup();
            }
            return CleanupReport { expired, ..skipped };
        }
        // Only where one system confirmation covers the batch (iOS, Android 11+ of the `auto` flavor).
        match self.inner.platform.photos.status().await {
            Ok(st)
                if st.delete_supported
                    && matches!(st.status, PhotoAccess::Authorized | PhotoAccess::Limited) => {}
            _ => {
                return CleanupReport { expired, ..skipped };
            }
        }
        let mut batch: Vec<(String, CleanupItem)> = state
            .pending
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        batch.sort_by(|a, b| a.1.confirmed_ms.cmp(&b.1.confirmed_ms).then(a.0.cmp(&b.0)));
        batch.truncate(MAX_BATCH);
        let mut r = CleanupReport {
            expired,
            ..Default::default()
        };

        // The meals must still exist: GetDay of every day they may be on.
        let days: BTreeSet<&str> = batch
            .iter()
            .filter(|(_, it)| !it.meal_ids.is_empty())
            .flat_map(|(_, it)| it.days.iter().map(String::as_str))
            .collect();
        let mut existing: HashSet<i64> = HashSet::new();
        for day in days {
            let Some(date) = parse_ymd(day) else { continue };
            let req = pb::GetDayRequest {
                date: Some(date_to_proto(date)),
            };
            match within(Some(CHECK_TIMEOUT), self.inner.backend.get_day(req)).await {
                Some(Ok(resp)) => {
                    existing.extend(resp.day.iter().flat_map(|d| d.meals.iter().map(|m| m.id)));
                }
                Some(Err(e)) => {
                    r.error = Some(e.message);
                    return r;
                }
                None => {
                    r.error =
                        Some(t!("сервер не ответил", "the server did not answer").to_string());
                    return r;
                }
            }
        }
        // A photo without meals or without a fingerprint (an older entry) cannot be verified: it stays.
        let (alive, gone): (Vec<_>, Vec<_>) = batch.into_iter().partition(|(_, it)| {
            !it.meal_ids.is_empty()
                && it.taken_ms > 0
                && it.meal_ids.iter().all(|m| existing.contains(m))
        });
        let gone: Vec<String> = gone.into_iter().map(|(id, _)| id).collect();
        r.meal_gone = gone.len();
        if !gone.is_empty() {
            log::info!(
                "photos: {} gallery photo(s) stay: their meal was deleted",
                gone.len()
            );
            let _ = store.update_changed::<GalleryCleanup, _>(|c| {
                let still: Vec<String> = gone
                    .iter()
                    .filter(|id| c.pending.contains_key(*id))
                    .cloned()
                    .collect();
                mark(c, &still, CleanupOutcome::MealGone, now)
            });
        }

        // The check took seconds: the switch, the search, the foreground and the pending set again, right before
        // the dialog (switched off, signed out, the app left the screen: nothing is asked).
        if !self.may_ask() {
            self.publish_cleanup();
            return CleanupReport { skipped: true, ..r };
        }
        let pending = store.load::<GalleryCleanup>().pending;
        let assets: Vec<DeleteAsset> = alive
            .into_iter()
            .filter(|(id, _)| pending.contains_key(id))
            .map(|(id, it)| DeleteAsset {
                id,
                taken_ms: it.taken_ms,
            })
            .collect();
        if assets.is_empty() {
            self.publish_cleanup();
            return r;
        }
        let ids: Vec<String> = assets.iter().map(|a| a.id.clone()).collect();
        r.asked = ids.len();
        let answer = self.inner.platform.photos.delete(assets).await;
        let now = self.now();
        // Only photos still pending get their outcome: after a sign-out or the switch turned off during the dialog,
        // nothing is written (the next account's files stay clean).
        let _ = store.update_changed::<GalleryCleanup, _>(|c| {
            let ids: Vec<String> = ids
                .iter()
                .filter(|id| c.pending.contains_key(*id))
                .cloned()
                .collect();
            if ids.is_empty() {
                return;
            }
            c.last_run_ms = now;
            match answer {
                Ok(out) if out.not_shown => {
                    // No window on screen at that moment: nothing was asked; the next foreground tries again.
                    let msg = t!(
                        "окно подтверждения не открылось",
                        "the confirmation did not open"
                    )
                    .to_string();
                    c.last_error = msg.clone();
                    r.error = Some(msg);
                }
                Ok(out) => {
                    let asked: HashSet<&String> = ids.iter().collect();
                    let mut seen: HashSet<String> = HashSet::new();
                    let mut take = |list: Vec<String>| -> Vec<String> {
                        list.into_iter()
                            .filter(|id| asked.contains(id) && seen.insert(id.clone()))
                            .collect()
                    };
                    let deleted = take(out.deleted);
                    let missing = take(out.missing);
                    let kept = take(out.kept);
                    let failed = take(out.failed);
                    // In no list: the platform left them alone — not asked again either.
                    let untouched: Vec<String> = ids
                        .iter()
                        .filter(|id| !seen.contains(*id))
                        .cloned()
                        .collect();
                    mark(c, &deleted, CleanupOutcome::Deleted, now);
                    mark(c, &missing, CleanupOutcome::Missing, now);
                    mark(c, &kept, CleanupOutcome::Kept, now);
                    mark(c, &failed, CleanupOutcome::Failed, now);
                    mark(c, &untouched, CleanupOutcome::Refused, now);
                    c.deleted_total += deleted.len() as u64;
                    c.retry = Default::default();
                    c.last_error.clear();
                    r.deleted = deleted.len();
                    r.missing = missing.len();
                    r.kept = kept.len();
                    r.failed = failed.len();
                    r.refused = untouched.len();
                }
                Err(e) if e.code == ErrorCode::Cancelled => {
                    mark(c, &ids, CleanupOutcome::Refused, now);
                    c.retry = Default::default();
                    c.last_error.clear();
                    r.refused = ids.len();
                }
                Err(e) if e.code == ErrorCode::NotFound => {
                    mark(c, &ids, CleanupOutcome::Missing, now);
                    r.missing = ids.len();
                }
                Err(e) if e.code == ErrorCode::Unavailable => {
                    // `delete_supported` said yes, the op says no (a native side older than the op): asked again no
                    // sooner than in a day.
                    c.retry.next_try_ms = now + DAY_MS;
                    c.last_error = e.message.clone();
                    r.error = Some(e.message);
                }
                Err(e) => {
                    // Before any dialog (BRIDGE.md: errors after one come back as `failed`): back off, then give up.
                    c.retry.attempts += 1;
                    c.retry.next_try_ms = now + retry_delay_ms(c.retry.attempts);
                    c.last_error = e.message.clone();
                    if c.retry.attempts >= MAX_ATTEMPTS {
                        mark(c, &ids, CleanupOutcome::Failed, now);
                        c.retry = Default::default();
                        r.failed = ids.len();
                    }
                    r.error = Some(e.message);
                }
            }
        });
        self.publish_cleanup();
        r
    }

    /// A system dialog may be shown now: the cleanup and the gallery search are on, the app is on screen.
    fn may_ask(&self) -> bool {
        self.inner.foreground.load(Ordering::SeqCst) && active(&self.inner.store.load::<Settings>())
    }
}

/// The cleanup works: its switch AND the gallery search are on (the core's own truth; Settings shows exactly this).
pub fn active(s: &Settings) -> bool {
    s.gallery_cleanup.enabled && s.auto_import.enabled
}

/// For tests and diagnostics: outcome → how many photos.
pub fn outcome_counts(c: &GalleryCleanup) -> BTreeMap<CleanupOutcome, usize> {
    let mut m = BTreeMap::new();
    for d in c.handled.values() {
        *m.entry(d.outcome).or_insert(0) += 1;
    }
    m
}

#[cfg(test)]
mod tests;
