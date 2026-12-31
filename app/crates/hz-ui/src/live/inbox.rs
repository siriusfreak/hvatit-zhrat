//! «Нашлось» live (DESIGN.md §9.12, S13–S16): `WatchDrafts` into a cache of the server's drafts (deduplicated by
//! id and version, closed ones dropped), the photo loop's own groups as local cards («Собираю обед», «в очереди»,
//! «ждут сети», «ждут согласия»), the badge, and the answers to every draft intent. Confirms and rejects arrive
//! here when their undo window has ended; a failure brings the card back with the server's words.
//!
//! The local cards come from a copy of the photo queue read off the UI thread ([`LiveApp::refresh_local`]);
//! removing one drops its photos from the queue for good.

#[cfg(test)]
use std::collections::HashMap;
use std::{collections::HashSet, time::Instant};

use futures::StreamExt as _;
use gpui::Context;
use hz_core::{
    api::DraftEvent,
    pb,
    photos::{PhotoProgress, StopReason},
    platform::{AssetKind, PhotoAccess},
    storage::PhotoQueue,
    time::{now_ms, to_proto},
};

use super::{LiveApp, LocalQueue, LocalRef, map, persist::blocking, rpc};
use crate::{
    icons::Ic,
    model::{
        MealType,
        draft::{Draft, Status},
    },
    photo::Photos,
    screens::capture::store::DraftDetail,
    shell::routes::Tab,
    stores::{InboxBanner, RejectReason},
};

/// What a local card says while the AI may not look at photos (limited mode, DESIGN.md S03).
fn waits_for_consent() -> &'static str {
    t!(
        "Ждут согласия на ИИ — без него не уйдут",
        "Waiting for AI consent — they won't be sent without it"
    )
}

/// A stable negative id for a local card (server drafts have positive ones).
pub(crate) fn local_id(key: &str) -> i64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    -((h & 0x3fff_ffff_ffff_ffff) as i64) - 1
}

fn reject_pb(r: RejectReason) -> pb::RejectReason {
    match r {
        RejectReason::NotFood => pb::RejectReason::NotFood,
        RejectReason::NotMine => pb::RejectReason::NotMine,
        RejectReason::Duplicate => pb::RejectReason::Duplicate,
        RejectReason::Other => pb::RejectReason::Other,
    }
}

fn in_flight(status: i32) -> bool {
    matches!(
        pb::DraftStatus::try_from(status),
        Ok(pb::DraftStatus::Queued | pb::DraftStatus::Processing)
    )
}

fn is_open(status: i32) -> bool {
    matches!(
        pb::DraftStatus::try_from(status),
        Ok(pb::DraftStatus::Ready | pb::DraftStatus::NeedsAnswer | pb::DraftStatus::Failed)
    )
}

/// What a batch of confirms ended with: per draft, and the server's open count when it said one.
struct Confirmed {
    results: Vec<pb::ConfirmDraftResult>,
    open_count: Option<i32>,
}

/// A local card for the queue's group or job: its status from what the loop knows.
fn local_card(
    id: i64,
    status: Status,
    headline: Option<String>,
    first: (jiff::civil::Date, crate::fmt::Clock),
    last: crate::fmt::Clock,
    photos: Vec<gpui::SharedString>,
) -> Draft {
    let (day, from) = first;
    Draft {
        id,
        version: 0,
        status,
        day,
        meal: MealType::of_hour(from.hour()),
        from,
        to: last,
        split_days: 0,
        just_now: false,
        photo_count: photos.len() as u32,
        photos,
        proposal: None,
        headline,
        refinements: vec![],
        question: None,
        auto_confirm_at: None,
        stale_before: None,
        added_photos: 0,
        recounted: false,
        confirm_error: None,
        refinement_patches: vec![],
        joins: vec![],
        can_undo: false,
        water: None,
    }
}

impl LiveApp {
    // ------------------------------------------------ the stream

    /// `WatchDrafts` for as long as the person is in (dropping the task ends the stream; a new one replaces it).
    pub(super) fn start_watch(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        self.reset_capabilities(cx);
        let mut watch = core.api.watch_drafts();
        self.watch = Some(cx.spawn(async move |this, cx| {
            while let Some(ev) = watch.next().await {
                if this.update(cx, |a, cx| a.on_watch(ev, cx)).is_err() {
                    break;
                }
            }
        }));
    }

    fn on_watch(&mut self, ev: DraftEvent, cx: &mut Context<Self>) {
        match ev {
            DraftEvent::Connected => {
                self.inbox.snapshot = Some(Default::default());
            }
            DraftEvent::Draft { draft, open_count } => {
                if let Some(s) = self.inbox.snapshot.as_mut() {
                    s.insert(draft.id);
                }
                self.inbox.open_count = open_count;
                self.upsert(*draft);
                self.after_event(cx);
            }
            DraftEvent::Synced { open_count } => {
                // Drafts shown before that did not come again were closed while the stream was down.
                if let Some(seen) = self.inbox.snapshot.take() {
                    self.inbox.drafts.retain(|id, _| seen.contains(id));
                    self.inbox.sent.retain(|id| seen.contains(id));
                }
                let back = self.inbox.offline_since.take().is_some() || self.list_failed;
                self.inbox.open_count = open_count;
                self.inbox.synced = true;
                self.list_failed = false;
                self.publish(cx);
                if back {
                    // The network is back: photos and reads that failed meanwhile are asked again.
                    Photos::retry_failed(cx);
                    self.retry_loads(cx);
                }
            }
            DraftEvent::Heartbeat { open_count } => {
                if open_count != self.inbox.open_count {
                    self.inbox.open_count = open_count;
                    self.publish(cx);
                }
            }
            DraftEvent::Disconnected { error, .. } => {
                // A closed account ends the stream with PERMISSION_DENIED + PENDING_APPROVAL / BLOCKED: the gate
                // moves now, not at the next call.
                if error.has_reason(pb::Reason::PendingApproval)
                    || error.has_reason(pb::Reason::Blocked)
                {
                    self.report(&error, cx);
                }
                if error.is_offline() && self.inbox.offline_since.is_none() {
                    self.inbox.offline_since = Some(self.clock_now());
                    self.publish(cx);
                }
            }
            DraftEvent::Stopped { error } => {
                log::info!("live: WatchDrafts stopped");
                self.report(&error, cx);
            }
        }
    }

    /// A draft event changed the list: shown, and «Сегодня» follows meals confirmed elsewhere.
    fn after_event(&mut self, cx: &mut Context<Self>) {
        self.publish(cx);
        if std::mem::take(&mut self.day_dirty) {
            self.load_today(cx);
        }
    }

    /// The server's newest copy of a draft. Closed drafts leave the cache; an older version never replaces a
    /// newer one; a copy already known changes nothing. What is new goes to the photo loop's group map (off the
    /// UI thread).
    pub(super) fn upsert(&mut self, d: pb::Draft) {
        if d.id == 0 {
            return;
        }
        let closed = matches!(
            pb::DraftStatus::try_from(d.status),
            Ok(pb::DraftStatus::Confirmed | pb::DraftStatus::Rejected)
        );
        if closed {
            let ours = self.inbox.sent.remove(&d.id);
            self.inbox.drafts.remove(&d.id);
            self.stale.remove(&d.id);
            self.confirm_errors.remove(&d.id);
            self.amending.remove(&d.id);
            self.eaten_at.remove(&d.id);
            self.edits.chain.remove(&d.id);
            self.inbox.processing_since.remove(&d.id);
            self.inbox.touched.insert(d.id, Instant::now());
            if d.status == pb::DraftStatus::Confirmed as i32 && !ours {
                // Confirmed by the server (automatic mode) or another device: the day has new meals.
                self.day_dirty = true;
            }
            self.disk.note(d);
            return;
        }
        if let Some(old) = self.inbox.drafts.get(&d.id)
            && (old.version > d.version || *old == d)
        {
            return;
        }
        if let Some(old) = self.inbox.drafts.get(&d.id)
            && old.version != d.version
        {
            // A new version: an old «не записалось» is about the old one.
            self.confirm_errors.remove(&d.id);
        }
        // How long the AI takes on this device (the processing card's «≈ 40 с»).
        if d.status == pb::DraftStatus::Processing as i32 {
            self.inbox
                .processing_since
                .entry(d.id)
                .or_insert_with(Instant::now);
        } else if let Some(t) = self.inbox.processing_since.remove(&d.id) {
            let secs = t.elapsed().as_secs() as u32;
            self.save_ui(|u| u.record_run(secs));
        }
        if !in_flight(d.status) {
            self.amending.remove(&d.id);
        }
        self.inbox.touched.insert(d.id, Instant::now());
        self.disk.note(d.clone());
        self.inbox.drafts.insert(d.id, d);
    }

    /// A whole list (`ListDrafts` of a pull or a pass, the cache at start) asked for at `asked` (None: before
    /// anything known): drafts missing from it were closed meanwhile — unless the stream told about them after
    /// the list was asked for; a newer copy from the stream stays. Drafts sent from here stay out.
    pub(super) fn replace_drafts(
        &mut self,
        list: Vec<pb::Draft>,
        open_count: i32,
        asked: Option<Instant>,
    ) {
        let listed: HashSet<i64> = list.iter().map(|d| d.id).collect();
        let touched = &self.inbox.touched;
        self.inbox.drafts.retain(|id, _| {
            listed.contains(id) || asked.is_some_and(|t| touched.get(id).is_some_and(|at| *at > t))
        });
        for d in list {
            self.upsert(d);
        }
        // The stream's count is newer than any list while it runs.
        if !self.inbox.synced {
            self.inbox.open_count = open_count;
        }
        self.inbox.listed = true;
    }

    /// The photo loop moved: its queue is read again for the local cards.
    pub(super) fn on_progress(&mut self, p: PhotoProgress, cx: &mut Context<Self>) {
        self.progress = p;
        if self.signed_in() {
            self.refresh_local(cx);
            self.publish(cx);
        }
    }

    /// The photo queue is read again off the UI thread (it waits for the file's lock while a pass writes). A
    /// read asked for while one runs follows it; cards being removed stay hidden until a read after their
    /// removal.
    pub(super) fn refresh_local(&mut self, cx: &mut Context<Self>) {
        self.local_want += 1;
        self.read_local(cx);
    }

    fn read_local(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        if self.local_busy {
            return;
        }
        self.local_busy = true;
        let seq = self.local_want;
        cx.spawn(async move |this, cx| {
            let q = blocking(move || LocalQueue {
                groups: core.photos.local_groups(),
                manual: core.store.load::<PhotoQueue>().manual,
            })
            .await;
            let _ = this.update(cx, |a, cx| {
                a.local_busy = false;
                if a.signed_in() {
                    a.local = q;
                    a.local_read = seq;
                    a.dropping.retain(|_, after| after.is_none_or(|w| w > seq));
                    a.publish(cx);
                }
                // Asked for again while this read ran: one more, which sees everything asked until now.
                if a.local_want > seq {
                    a.read_local(cx);
                }
            });
        })
        .detach();
    }

    /// The groups of the photo loop that are not drafts yet, and the photos picked by hand waiting for the
    /// network, as cards. Without the AI consent nothing of them goes: they say so.
    fn local_cards(&mut self, consent: bool) -> Vec<Draft> {
        let tz = self.tz();
        let now = now_ms();
        let running = self.progress.phase != hz_core::photos::Phase::Idle;
        let offline = matches!(
            self.progress.stop,
            Some(StopReason::Offline | StopReason::StorageDown)
        );
        let waits = (!consent).then(|| waits_for_consent().to_string());
        let mut out = vec![];
        self.local_refs.clear();
        for g in &self.local.groups {
            if g.kind == AssetKind::Other || g.asset_ids.is_empty() {
                continue;
            }
            let key = if g.id.is_empty() {
                g.asset_ids[0].clone()
            } else {
                g.id.clone()
            };
            let id = local_id(&key);
            self.local_refs.insert(
                id,
                LocalRef::Group {
                    id: g.id.clone(),
                    assets: g.asset_ids.clone(),
                },
            );
            if self.dropping.contains_key(&id) {
                continue;
            }
            let status = if !consent {
                Status::Queued
            } else if !g.settled {
                let left = (g.settles_at_ms() - now).max(0);
                Status::Collecting {
                    send_in_min: ((left + 59_999) / 60_000).max(1) as u32,
                }
            } else if offline || (!running && (!g.last_error.is_empty() || g.retry_at_ms.is_some()))
            {
                Status::WaitingNetwork
            } else {
                Status::Queued
            };
            out.push(local_card(
                id,
                status,
                waits.clone(),
                map::local(g.first_ms, &tz),
                map::local(g.last_ms, &tz).1,
                g.asset_ids
                    .iter()
                    .map(|a| super::photos::asset_key(a).into())
                    .collect(),
            ));
        }
        for job in &self.local.manual {
            if job.items.is_empty() {
                continue;
            }
            let id = local_id(&job.client_group_id);
            self.local_refs
                .insert(id, LocalRef::Manual(job.client_group_id.clone()));
            if self.dropping.contains_key(&id) {
                continue;
            }
            let first = job
                .items
                .iter()
                .filter_map(|i| i.taken_ms)
                .min()
                .unwrap_or(job.created_ms);
            let start = map::local(first, &tz);
            let status = if !consent || job.last_error.is_empty() {
                Status::Queued
            } else {
                Status::WaitingNetwork
            };
            out.push(local_card(
                id,
                status,
                waits.clone(),
                start,
                start.1,
                job.items
                    .iter()
                    .map(|i| super::photos::file_key(&i.path).into())
                    .collect(),
            ));
        }
        out
    }

    /// The open count as the badge says it: the server's, minus what this device sent and the server has not
    /// closed yet.
    pub(super) fn open_now(&self) -> u32 {
        let open_sent = self
            .inbox
            .sent
            .iter()
            .filter(|id| self.inbox.drafts.get(id).is_some_and(|d| is_open(d.status)))
            .count() as i32;
        (self.inbox.open_count - open_sent).max(0) as u32
    }

    /// The inbox, the rows of «Сегодня», the badge and S16's details from the cache; the reminders follow the
    /// open drafts.
    pub(super) fn publish(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let tz = self.tz();
        let now = now_ms();
        let today = self.today;
        let auto = self
            .me
            .as_ref()
            .map(|m| m.auto_confirm_hours.max(0) as u32)
            .unwrap_or(0);
        let ctx = map::DraftCtx {
            tz: &tz,
            now_ms: now,
            auto_confirm_hours: auto,
            eta_s: self.ui.eta_seconds(),
        };
        let mut list: Vec<Draft> = self
            .inbox
            .drafts
            .values()
            .filter(|d| !self.inbox.sent.contains(&d.id))
            .filter_map(|src| {
                let mut d = map::draft(src, &ctx)?;
                if let Some(ms) = self.eaten_at.get(&d.id) {
                    d = map::with_eaten_at(d, src, *ms, &tz);
                }
                d.stale_before = self.stale.get(&d.id).copied();
                d.confirm_error = self.confirm_errors.get(&d.id).cloned();
                Some(d)
            })
            .collect();
        let (consent, auto_import, photos) = {
            let a = self.stores.account.read(cx);
            (a.me.ai_consent, a.settings.auto_import, a.device.photos)
        };
        let local = self.local_cards(consent);
        let have_local = !local.is_empty();
        list.extend(local);
        let open = self.open_now();

        let mut banners = vec![];
        if !consent {
            banners.push(InboxBanner::NoConsent);
        }
        let no_access = self.progress.stop == Some(StopReason::NoAccess)
            || matches!(photos, PhotoAccess::Denied | PhotoAccess::Restricted);
        if auto_import && no_access {
            banners.push(InboxBanner::PhotoAccess);
        }
        if let Some(at) = self.inbox.offline_since {
            banners.push(InboxBanner::Offline(at));
        } else if self.list_failed {
            banners.push(InboxBanner::ServerError);
        }
        let shown = self.inbox.synced || self.inbox.listed || have_local;
        self.stores.inbox.update(cx, |s, cx| {
            if s.banners != banners {
                s.banners = banners;
                cx.notify();
            }
            if shown && (s.drafts != list || s.open_count != open || s.loading) {
                s.set_drafts(list.clone(), open, cx);
            }
        });
        let rows = map::day_drafts(&list, today);
        let more = list
            .iter()
            .filter(|d| d.id > 0 && d.open() && d.day != today)
            .count();
        self.stores.today.update(cx, |t, cx| {
            if t.day.drafts != rows || t.day.more_drafts != more {
                t.day.drafts = rows;
                t.day.more_drafts = more;
                cx.notify();
            }
        });
        if self.badge != Some(open) {
            self.badge = Some(open);
            let n = core.platform.notifier.clone();
            cx.spawn(async move |_, _| {
                let _ = n.badge(open).await;
            })
            .detach();
        }
        self.sync_details(cx);
        // «Черновики ждут» names what «Записать все» would take: planned again when that changes.
        if self.inbox.synced || self.inbox.listed {
            let mut named: Vec<(i64, i32)> = self
                .inbox
                .drafts
                .values()
                .filter(|d| !self.inbox.sent.contains(&d.id) && hz_core::background::confirmable(d))
                .map(|d| (d.id, d.version))
                .collect();
            named.sort_unstable();
            let key = (open, named);
            if self.planned_for.as_ref() != Some(&key) {
                self.planned_for = Some(key);
                self.replan();
            }
        }
    }

    /// S16's thread, split and time of every cached draft (only what changed is written).
    fn sync_details(&mut self, cx: &mut Context<Self>) {
        let tz = self.tz();
        let details: Vec<(i64, DraftDetail)> = self
            .inbox
            .drafts
            .values()
            .map(|d| {
                let recounting =
                    (in_flight(d.status) && d.proposal.is_some()) || self.amending.contains(&d.id);
                (
                    d.id,
                    DraftDetail {
                        thread: map::thread(d, &self.voice_texts),
                        footnote: None,
                        split_days: d.split_days.max(0) as u32,
                        eaten_at: self.eaten_at.get(&d.id).map(|ms| map::local(*ms, &tz)),
                        recounting,
                    },
                )
            })
            .collect();
        self.stores.capture.update(cx, |c, cx| {
            for (id, d) in details {
                if c.detail(id) != Some(&d) {
                    c.set_detail(id, d, cx);
                }
            }
        });
    }

    // ------------------------------------------------ the intents

    /// `ConfirmDraft` once its undo window ended (also «Сохранить правку» of an EDIT draft).
    pub(super) fn confirm_draft(&mut self, id: i64, version: i32, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        // Instant edits on their way: the confirm follows them (the person confirmed what they saw).
        if self.edits_busy(id) {
            self.confirm_later(id);
            return;
        }
        let version = self.fresh_version(id, version);
        let before = self
            .inbox
            .drafts
            .get(&id)
            .and_then(|d| d.proposal.as_ref())
            .map(|m| m.totals.map(|t| t.kcal.round() as i64).unwrap_or(0))
            .unwrap_or(0);
        let edit_of = self
            .inbox
            .drafts
            .get(&id)
            .map(|d| d.edit_meal_id)
            .filter(|m| *m != 0);
        self.inbox.sent.insert(id);
        let req = pb::ConfirmDraftRequest {
            draft_id: id,
            version,
            eaten_at: self.eaten_at.get(&id).map(|ms| to_proto(*ms)),
        };
        let fut = rpc!(core, capture.confirm_draft(req));
        let tz = self.tz();
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                a.eaten_at.remove(&id);
                a.inbox.sent.remove(&id);
                a.inbox.drafts.remove(&id);
                a.stale.remove(&id);
                a.confirm_errors.remove(&id);
                // «Сегодня» has the meal at once; the `GetDay` asked below brings the rest (macros, the bank).
                // One asked before this answer may not know the meal yet: it is dropped.
                if edit_of.is_none() {
                    let today = a.today;
                    let rows = r
                        .meals
                        .iter()
                        .filter(|m| {
                            hz_core::time::opt_ms(&m.eaten_at)
                                .is_some_and(|ms| map::local(ms, &tz).0 == today)
                        })
                        .map(|m| map::meal_row(m, &tz))
                        .collect();
                    a.day_shown = a.day_gen;
                    a.stores.today.update(cx, |t, cx| t.confirmed(id, rows, cx));
                }
                for m in &r.meals {
                    let in_health = a.written_to_health(m.id);
                    let meal = map::meal(m, &tz, in_health);
                    // A meal on a past day (or an edit of one) shows in the feed under «Сегодня».
                    let (meal_id, day) = (meal.id, meal.day);
                    a.stores
                        .history
                        .update(cx, |h, cx| h.meal_changed(meal_id, Some(day), cx));
                    a.stores.meals.update(cx, |s, cx| s.set_meal(meal, cx));
                }
                if let Some(meal_id) = edit_of {
                    a.stores
                        .meals
                        .update(cx, |s, cx| s.set_edit_draft(meal_id, None, cx));
                }
                a.publish(cx);
                a.load_today(cx);
                a.health_sync(cx);
            }
            Err(e) if e.has_reason(pb::Reason::StaleVersion) => {
                a.inbox.sent.remove(&id);
                a.stores.today.update(cx, |t, cx| t.confirm_failed(id, cx));
                a.refetch_stale(id, before, cx);
            }
            Err(e) => {
                a.inbox.sent.remove(&id);
                a.stores.today.update(cx, |t, cx| t.confirm_failed(id, cx));
                a.confirm_errors.insert(id, {
                    let m = &e.message;
                    tf!("Не записалось: {m}", "Not saved: {m}")
                });
                a.publish(cx);
                a.error(e.message, cx);
            }
        });
    }

    /// STALE_VERSION: the draft changed under the person's eyes; its new version comes back marked.
    pub(super) fn refetch_stale(&mut self, id: i64, before_kcal: i64, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(
            core,
            capture.get_draft(pb::GetDraftRequest { draft_id: id })
        );
        self.call(cx, fut, move |a, res, cx| {
            if let Ok(r) = res
                && let Some(d) = r.draft
            {
                a.upsert(d);
            }
            a.stale.insert(id, before_kcal);
            a.publish(cx);
            a.info(
                Ic::TriangleAlert,
                t!(
                    "Черновик обновился — проверь",
                    "The draft changed — take a look"
                ),
                cx,
            );
        });
    }

    /// «Записать все» once its window ended. A draft whose time the person changed goes as its own
    /// `ConfirmDraft(eaten_at)` (a `DraftRef` carries no time), the rest as one `ConfirmDrafts`; what failed
    /// comes back with the server's words and «Повторить».
    pub(super) fn confirm_drafts(
        &mut self,
        items: Vec<(i64, i32, Option<usize>)>,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core() else { return };
        // A draft with instant edits still on their way is confirmed after them, alone (as `confirm_draft`
        // does): the person confirmed what they saw, and its version is not known yet.
        let (later, items): (Vec<_>, Vec<_>) = items
            .into_iter()
            .partition(|(id, _, _)| self.edits_busy(*id));
        for (id, _, _) in later {
            self.confirm_later(id);
        }
        if items.is_empty() {
            return;
        }
        for (id, _, _) in &items {
            self.inbox.sent.insert(*id);
        }
        let items: Vec<(i64, i32, Option<usize>)> = items
            .into_iter()
            .map(|(id, v, a)| (id, self.fresh_version(id, v), a))
            .collect();
        let ids: Vec<i64> = items.iter().map(|i| i.0).collect();
        let mut timed = vec![];
        let mut refs = vec![];
        for (id, version, _) in &items {
            match self.eaten_at.get(id) {
                Some(ms) => timed.push(pb::ConfirmDraftRequest {
                    draft_id: *id,
                    version: *version,
                    eaten_at: Some(to_proto(*ms)),
                }),
                None => refs.push(pb::DraftRef {
                    draft_id: *id,
                    version: *version,
                }),
            }
        }
        let api = core.api.clone();
        let session = core.session.clone();
        let fut = async move {
            let mut results = vec![];
            let mut first_error = None;
            for req in timed {
                let id = req.draft_id;
                let res = api
                    .unary(
                        req,
                        |c, r| async move { c.capture().confirm_draft(r).await },
                    )
                    .await;
                results.push(match res {
                    Ok(r) => pb::ConfirmDraftResult {
                        draft_id: id,
                        ok: true,
                        error: String::new(),
                        meal_ids: r.meals.iter().map(|m| m.id).collect(),
                        water_ids: r.water.iter().map(|w| w.id).collect(),
                    },
                    Err(e) => {
                        let r = pb::ConfirmDraftResult {
                            draft_id: id,
                            ok: false,
                            error: e.message.clone(),
                            meal_ids: vec![],
                            water_ids: vec![],
                        };
                        first_error.get_or_insert(e);
                        r
                    }
                });
            }
            let mut open_count = None;
            if !refs.is_empty() {
                let ids: Vec<i64> = refs.iter().map(|r| r.draft_id).collect();
                let req = pb::ConfirmDraftsRequest { drafts: refs };
                match api
                    .unary(
                        req,
                        |c, r| async move { c.capture().confirm_drafts(r).await },
                    )
                    .await
                {
                    Ok(r) => {
                        open_count = Some(r.open_count);
                        results.extend(r.results);
                    }
                    Err(e) => {
                        results.extend(ids.into_iter().map(|id| pb::ConfirmDraftResult {
                            draft_id: id,
                            ok: false,
                            error: e.message.clone(),
                            meal_ids: vec![],
                            water_ids: vec![],
                        }));
                        first_error.get_or_insert(e);
                    }
                }
            }
            if let Some(e) = &first_error {
                log::info!("live: confirm all: {:?} {:?}", e.code, e.reason);
                session.handle_error(e).await;
            }
            Confirmed {
                results,
                open_count,
            }
        };
        cx.spawn(async move |this, cx| {
            let out = fut.await;
            let _ = this.update(cx, |a, cx| a.confirmed_all(&ids, out, cx));
        })
        .detach();
    }

    fn confirmed_all(&mut self, ids: &[i64], out: Confirmed, cx: &mut Context<Self>) {
        let mut failed: Vec<(i64, String)> = vec![];
        let mut written = 0;
        let mut days = vec![];
        let tz = self.tz();
        for x in &out.results {
            self.inbox.sent.remove(&x.draft_id);
            if x.ok {
                written += 1;
                self.stores
                    .today
                    .update(cx, |t, _| t.answered(x.draft_id, &x.meal_ids));
                // The day the draft's meal went to (its own time, or the photo's), for the feed under «Сегодня».
                let ms = self.eaten_at.get(&x.draft_id).copied().or_else(|| {
                    let d = self.inbox.drafts.get(&x.draft_id)?;
                    hz_core::time::opt_ms(&d.proposal.as_ref()?.eaten_at)
                });
                days.extend(ms.map(|ms| map::local(ms, &tz).0));
                self.inbox.drafts.remove(&x.draft_id);
                self.stale.remove(&x.draft_id);
                self.eaten_at.remove(&x.draft_id);
                self.confirm_errors.remove(&x.draft_id);
            } else {
                let msg = if x.error.is_empty() {
                    t!(
                        "черновик изменился, пока ты смотрел.",
                        "the draft changed while you were looking."
                    )
                    .to_string()
                } else {
                    map::clean(&x.error)
                };
                failed.push((x.draft_id, tf!("Не записалось: {msg}", "Not saved: {msg}")));
            }
        }
        // Anything the answers did not mention is not written.
        for id in ids {
            if self.inbox.sent.remove(id) {
                failed.push((
                    *id,
                    t!(
                        "Не записалось: сервер не ответил.",
                        "Not saved: the server didn't answer."
                    )
                    .into(),
                ));
            }
        }
        match out.open_count {
            Some(n) => self.inbox.open_count = n,
            None => self.inbox.open_count = (self.inbox.open_count - written).max(0),
        }
        for (id, msg) in &failed {
            self.confirm_errors.insert(*id, msg.clone());
            self.stores
                .today
                .update(cx, |t, cx| t.confirm_failed(*id, cx));
        }
        if !failed.is_empty() {
            let tz = self.tz();
            let ctx = map::DraftCtx {
                tz: &tz,
                now_ms: now_ms(),
                auto_confirm_hours: 0,
                eta_s: self.ui.eta_seconds(),
            };
            let views: Vec<(Draft, String)> = failed
                .iter()
                .filter_map(|(id, msg)| {
                    let src = self.inbox.drafts.get(id)?;
                    let mut d = map::draft(src, &ctx)?;
                    if let Some(ms) = self.eaten_at.get(id) {
                        d = map::with_eaten_at(d, src, *ms, &tz);
                    }
                    Some((d, msg.clone()))
                })
                .collect();
            self.stores
                .inbox
                .update(cx, |s, cx| s.confirm_failed(written as usize, views, cx));
        }
        self.publish(cx);
        if written > 0 {
            // A `GetDay` asked before this answer may not know the meals yet: it is dropped.
            self.day_shown = self.day_gen;
            self.stores
                .history
                .update(cx, |h, cx| h.refresh_days(days, cx));
            self.load_today(cx);
            self.health_sync(cx);
        }
    }

    /// `RejectDraft` once its window ended; a local card's photos leave the phone's queue instead.
    pub(super) fn reject_draft(
        &mut self,
        id: i64,
        reason: RejectReason,
        delete_receipt: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core() else { return };
        if id < 0 {
            self.drop_local(id, cx);
            return;
        }
        let edit_of = self
            .inbox
            .drafts
            .get(&id)
            .map(|d| d.edit_meal_id)
            .filter(|m| *m != 0);
        self.inbox.sent.insert(id);
        let req = pb::RejectDraftRequest {
            draft_id: id,
            reason: reject_pb(reason) as i32,
            delete_receipt,
        };
        let fut = rpc!(core, capture.reject_draft(req));
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                a.inbox.sent.remove(&id);
                a.inbox.drafts.remove(&id);
                a.eaten_at.remove(&id);
                a.inbox.open_count = r.open_count;
                if let Some(meal_id) = edit_of {
                    a.stores
                        .meals
                        .update(cx, |s, cx| s.set_edit_draft(meal_id, None, cx));
                }
                if delete_receipt {
                    a.load_receipts(cx);
                }
                a.publish(cx);
            }
            Err(e) => {
                a.inbox.sent.remove(&id);
                a.publish(cx);
                a.error(e.message, cx);
            }
        });
    }

    /// «Удалить черновик» of a card of photos that never left the phone, once its undo window ended: they leave
    /// the queue for good (a rescan does not bring them back), the card stays hidden meanwhile.
    fn drop_local(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let Some(what) = self.local_refs.get(&id).cloned() else {
            log::info!("live: a local card to remove is not in the queue any more");
            self.refresh_local(cx);
            return;
        };
        self.dropping.insert(id, None);
        self.publish(cx);
        cx.spawn(async move |this, cx| {
            let photos = core.photos.clone();
            let gone = blocking(move || match what {
                LocalRef::Group { id, assets } => photos.drop_group(&id, &assets) > 0,
                LocalRef::Manual(job) => photos.drop_manual(&job),
            })
            .await;
            let _ = this.update(cx, |a, cx| {
                if !gone {
                    log::info!("live: a local card was gone from the queue before its removal");
                }
                // Hidden until a read of the queue that starts now.
                a.refresh_local(cx);
                let after = a.local_want;
                if let Some(slot) = a.dropping.get_mut(&id) {
                    *slot = Some(after);
                }
            });
        })
        .detach();
    }

    /// The new copy of a draft from a call's answer; a stale version is read again.
    fn draft_answered(
        &mut self,
        res: Result<Option<pb::Draft>, hz_core::api::ApiError>,
        id: i64,
        cx: &mut Context<Self>,
    ) {
        match res {
            Ok(Some(d)) => {
                self.upsert(d);
                self.publish(cx);
            }
            Ok(None) => self.publish(cx),
            Err(e) if e.has_reason(pb::Reason::StaleVersion) => {
                let before = self
                    .inbox
                    .drafts
                    .get(&id)
                    .and_then(|d| d.proposal.as_ref())
                    .and_then(|m| m.totals)
                    .map(|t| t.kcal.round() as i64)
                    .unwrap_or(0);
                self.refetch_stale(id, before, cx);
            }
            Err(e) => {
                // The card goes back to what the server has.
                self.publish(cx);
                self.error(e.message, cx);
            }
        }
    }

    pub(super) fn answer_question(
        &mut self,
        id: i64,
        version: i32,
        option: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core() else { return };
        let req = pb::AnswerDraftQuestionRequest {
            draft_id: id,
            version: self.fresh_version(id, version),
            option_index: option as i32,
            text: String::new(),
        };
        let fut = rpc!(core, capture.answer_draft_question(req));
        self.call(cx, fut, move |a, res, cx| {
            a.draft_answered(res.map(|r| r.draft), id, cx)
        });
    }

    pub(super) fn apply_refinement(
        &mut self,
        id: i64,
        version: i32,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core() else { return };
        let req = pb::ApplyRefinementRequest {
            draft_id: id,
            version: self.fresh_version(id, version),
            index: index as i32,
        };
        let fut = rpc!(core, capture.apply_refinement(req));
        self.call(cx, fut, move |a, res, cx| {
            a.draft_answered(res.map(|r| r.draft), id, cx)
        });
    }

    pub(super) fn retry_draft(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let fut = rpc!(
            core,
            capture.retry_draft(pb::RetryDraftRequest { draft_id: id })
        );
        self.call(cx, fut, move |a, res, cx| {
            a.draft_answered(res.map(|r| r.draft), id, cx)
        });
    }

    /// S16's correction in words: the AI re-runs with the whole draft (the result comes on the stream).
    pub(super) fn amend_draft(
        &mut self,
        id: i64,
        version: i32,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core() else { return };
        self.amending.insert(id);
        let version = self.fresh_version(id, version);
        let req = pb::AmendDraftRequest {
            draft_id: id,
            version,
            text,
        };
        let fut = rpc!(core, capture.amend_draft(req));
        self.call(cx, fut, move |a, res, cx| match res {
            Ok(r) => {
                if let Some(d) = r.draft {
                    a.upsert(d);
                }
                a.publish(cx);
            }
            Err(e) => {
                a.amending.remove(&id);
                a.stores
                    .capture
                    .update(cx, |c, cx| c.amend_failed(id, &e.message, cx));
                a.publish(cx);
            }
        });
    }

    /// S16 «Разбить на дни» of a draft (`SetDraftSplit`; the server refuses it for an EDIT draft).
    pub(super) fn set_draft_split(
        &mut self,
        id: i64,
        version: i32,
        days: u32,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core() else { return };
        let req = pb::SetDraftSplitRequest {
            draft_id: id,
            version: self.fresh_version(id, version),
            days: days.clamp(1, 14) as i32,
        };
        let fut = rpc!(core, capture.set_draft_split(req));
        self.call(cx, fut, move |a, res, cx| {
            a.draft_answered(res.map(|r| r.draft), id, cx)
        });
    }

    /// «Отправить» on a collecting card: its group goes out now.
    pub(super) fn submit_group(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        let group = match self.local_refs.get(&id) {
            Some(LocalRef::Group { id, .. }) if !id.is_empty() => id.clone(),
            // Not grouped yet (the first pass is still on): a pass groups and submits what is settled.
            _ => {
                self.sync_now(cx);
                return;
            }
        };
        cx.spawn(async move |this, cx| {
            let rep = core.photos.submit_now(&group).await;
            let _ = this.update(cx, |a, cx| a.pass_done(rep, cx));
        })
        .detach();
    }

    /// «Повторить» on what waits for the network.
    pub(super) fn retry_uploads(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        cx.spawn(async move |this, cx| {
            let rep = core.photos.retry_now().await;
            let _ = this.update(cx, |a, cx| a.pass_done(rep, cx));
        })
        .detach();
    }

    fn pass_done(&mut self, rep: hz_core::photos::PassReport, cx: &mut Context<Self>) {
        for d in rep.drafts {
            self.upsert(d);
        }
        if let Some(stop) = rep.stop
            && stop.needs_person()
        {
            if stop == StopReason::AccountClosed {
                self.check_account(cx);
            }
            self.error(stop.message(), cx);
        }
        self.refresh_local(cx);
        self.publish(cx);
    }

    /// S13 pulled down: `ListDrafts` (and the photos that failed), and the photo loop looks for new photos.
    pub(super) fn refresh_inbox(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core() else { return };
        Photos::retry_failed(cx);
        let asked = Instant::now();
        let req = pb::ListDraftsRequest {
            include_closed: false,
            limit: 100,
        };
        let fut = rpc!(core, capture.list_drafts(req));
        self.call(cx, fut, move |a, res, cx| {
            match res {
                Ok(r) => {
                    let came_back = a.list_failed;
                    a.list_failed = false;
                    if let Some(core) = a.core() {
                        let (drafts, complete) = (r.drafts.clone(), r.drafts.len() < 100);
                        a.disk
                            .blocking(move || core.photos.note_open_drafts(&drafts, complete));
                    }
                    a.replace_drafts(r.drafts, r.open_count, Some(asked));
                    a.publish(cx);
                    // The list is the same as before: the spinner still ends.
                    a.stores.inbox.update(cx, |s, cx| {
                        if s.refreshing {
                            let (d, o) = (s.drafts.clone(), s.open_count);
                            s.set_drafts(d, o, cx);
                        }
                    });
                    if came_back {
                        a.retry_loads(cx);
                    }
                }
                Err(e) => {
                    a.list_failed = !e.is_offline();
                    if e.is_offline() && a.inbox.offline_since.is_none() {
                        a.inbox.offline_since = Some(a.clock_now());
                    }
                    a.publish(cx);
                    a.stores.inbox.update(cx, |s, cx| {
                        let (d, o) = (s.drafts.clone(), s.open_count);
                        s.set_drafts(d, o, cx);
                    });
                }
            }
            a.sync_now(cx);
        });
    }

    /// «Записать все» of a notification while the app is open: the drafts it named, at the versions it named,
    /// through the button's path (the same undo window); the inbox shows them going.
    pub(super) fn confirm_named(&mut self, payload: &str, cx: &mut Context<Self>) {
        let named = hz_core::reminders::named_drafts(payload);
        let ids: Vec<i64> = named
            .iter()
            .filter(|r| {
                self.inbox
                    .drafts
                    .get(&r.draft_id)
                    .is_some_and(|d| d.version == r.version && hz_core::background::confirmable(d))
            })
            .map(|r| r.draft_id)
            .collect();
        self.nav.update(cx, |n, cx| n.select(Tab::Inbox, cx));
        if ids.is_empty() {
            // The first of them that is still there is the card to look at.
            if let Some(r) = named
                .iter()
                .find(|r| self.inbox.drafts.contains_key(&r.draft_id))
            {
                self.stores.inbox.read(cx).focus(r.draft_id);
            }
            self.info(
                Ic::Images,
                t!(
                    "Черновики изменились — проверь их здесь",
                    "The drafts changed — check them here"
                ),
                cx,
            );
            return;
        }
        self.stores
            .inbox
            .update(cx, |s, cx| s.confirm_ids(&ids, cx));
    }

    /// A voice text the person said, for the «голосом» bubble of S16.
    pub(super) fn said(&mut self, text: &str, secs: u32) {
        self.voice_texts.insert(map::clean(text), secs);
    }
}

/// The open drafts of a list that «Записать все» would take, by id.
#[cfg(test)]
pub(crate) fn confirmable_ids(drafts: &HashMap<i64, pb::Draft>) -> Vec<i64> {
    let mut v: Vec<i64> = drafts
        .values()
        .filter(|d| hz_core::background::confirmable(d))
        .map(|d| d.id)
        .collect();
    v.sort_unstable();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_ids_are_negative_and_stable() {
        let a = local_id("group-1");
        assert!(a < 0);
        assert_eq!(a, local_id("group-1"));
        assert_ne!(a, local_id("group-2"));
        assert!(local_id("") < 0);
    }

    #[test]
    fn open_and_in_flight_statuses() {
        assert!(is_open(pb::DraftStatus::Ready as i32));
        assert!(is_open(pb::DraftStatus::Failed as i32));
        assert!(!is_open(pb::DraftStatus::Processing as i32));
        assert!(in_flight(pb::DraftStatus::Queued as i32));
        assert!(!in_flight(pb::DraftStatus::Ready as i32));
        let mut m = HashMap::new();
        m.insert(
            2,
            pb::Draft {
                id: 2,
                status: pb::DraftStatus::Ready as i32,
                proposal: Some(pb::Meal {
                    confidence: pb::Confidence::High as i32,
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        m.insert(
            3,
            pb::Draft {
                id: 3,
                status: pb::DraftStatus::Ready as i32,
                proposal: Some(pb::Meal {
                    confidence: pb::Confidence::Low as i32,
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        assert_eq!(confirmable_ids(&m), vec![2]);
        assert_eq!(reject_pb(RejectReason::NotMine), pb::RejectReason::NotMine);
    }

    #[test]
    fn a_local_card_waiting_for_consent_says_so() {
        let first = (
            jiff::civil::date(2026, 12, 26),
            crate::fmt::Clock::hm(8, 40),
        );
        let d = local_card(
            -5,
            Status::Queued,
            Some(waits_for_consent().into()),
            first,
            crate::fmt::Clock::hm(8, 45),
            vec!["asset:a".into(), "asset:b".into()],
        );
        assert_eq!(d.photo_count, 2);
        assert_eq!(d.meal, MealType::Breakfast);
        assert_eq!(d.headline.as_deref(), Some(waits_for_consent()));
        assert!(!d.open() && !d.confirmable());
    }
}
