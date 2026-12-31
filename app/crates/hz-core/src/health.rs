//! Diary ⇄ Apple Health / Health Connect (ADR A14). Idempotent and resumable:
//!
//! - **server → phone**: `DiaryService.ListChanges` from the persisted `after_seq`; meals become
//!   `health.write_meals` with sync id `hvatit:meal:<id>` and version = `change_seq` (an upsert in HealthKit and
//!   Health Connect), deletions `health.delete_meals`; water likewise (`hvatit:water:<id>`). The cursor moves
//!   only after a page was written; a sync id already written with this version is not written again.
//! - **phone → server**: weights since the last read (`ProgressService.ReportWeights`), workouts
//!   (`ActivityService.ImportWorkouts`), steps and active energy of the last 7 days
//!   (`ProgressService.ReportDailyActivity`), all idempotent on the server by (source, external id). Reads
//!   overlap the previous one by 3 days (late watch syncs); the source is Apple Health on iOS (and the desktop
//!   fake), Health Connect on Android.
//!
//! Sync ids name the server for a server other than the build's own (`hvatit:<key>:meal:<id>`, [`SyncIds`]): meal
//! ids of two servers must never overwrite, or delete, each other's records in the health store.
//!
//! What is switched off in the settings, or refused by the OS, is skipped. Switching writing on (again) reads the
//! feed from the start and writes the whole diary, however old (a catch-up: [`HealthSyncState::catch_up`], paced,
//! resumable page by page, its count in [`HealthReport`]). Linking Telegram (the same login, now the Telegram user's
//! diary, months of it) restarts the feed the same way. Builds before history v1 wrote only the last 30 days and
//! moved the cursor past the rest: such a phone reads the feed once more from the start ([`HISTORY_V`]); what it
//! wrote then is skipped by version, the rest is an upsert by sync id, never a second record.
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use futures::lock::Mutex as AsyncMutex;

use crate::{
    api::{ApiError, Backend},
    pb,
    platform::{
        AppInfo, ErrorCode, HealthGrant, HealthMeal, HealthStatus, HealthWater, Platform,
        PlatformError,
    },
    rt::on_rt,
    storage::{CachedMe, HealthSettings, HealthSyncState, Settings, Store, Written},
    time::{DAY_MS, now_ms, opt_ms, parse_ymd, to_proto},
};

/// The sync ids of the build's own server (`HZ_SERVER`, ADR A14): `hvatit:meal:<id>`, `hvatit:water:<id>`.
pub const MEAL_PREFIX: &str = "hvatit:meal:";
pub const WATER_PREFIX: &str = "hvatit:water:";

/// The sync ids of the server the diary is on: the classic ones for the build's own server; another server's carry
/// its key (`hvatit:<key>:meal:<id>`, `ServerAddr::key`), so a meal id of one server never replaces, or deletes, a
/// record another server's meal left in the health store (the person switched servers; Health keeps both).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncIds {
    meal: String,
    water: String,
}

impl SyncIds {
    pub fn classic() -> Self {
        Self {
            meal: MEAL_PREFIX.into(),
            water: WATER_PREFIX.into(),
        }
    }

    /// For the diary on `server` in a build whose own server is `default_server` ("" = none).
    pub fn for_server(server: &str, default_server: &str) -> Self {
        if server.is_empty()
            || (!default_server.is_empty() && crate::server::same_server(server, default_server))
        {
            return Self::classic();
        }
        let key = crate::server::key_of(server);
        Self {
            meal: format!("hvatit:{key}:meal:"),
            water: format!("hvatit:{key}:water:"),
        }
    }

    pub fn meal(&self, id: i64) -> String {
        format!("{}{id}", self.meal)
    }

    pub fn water(&self, id: i64) -> String {
        format!("{}{id}", self.water)
    }
}

/// The meal id inside a sync id this app wrote, of either form (`hvatit:meal:12`, `hvatit:1a2b3c4d:meal:12`).
pub fn meal_id_of(sync_id: &str) -> Option<i64> {
    let rest = sync_id.strip_prefix("hvatit:")?;
    let id = match rest.strip_prefix("meal:") {
        Some(id) => id,
        None => {
            let (key, tail) = rest.split_once(':')?;
            if key.len() != 8 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            tail.strip_prefix("meal:")?
        }
    };
    id.parse().ok()
}
const PAGE: i32 = 200;
const MAX_PAGES: usize = 20;
const WRITE_CHUNK: usize = 50;
const WEIGHTS_PER_CALL: usize = 500;
const WORKOUTS_PER_CALL: usize = 200;
/// What the feed writes: 1 = every meal and water of any age (0 = builds that wrote only the last 30 days).
pub const HISTORY_V: u32 = 1;
/// A pause between two writes of a catch-up: thousands of records go in small calls, not one burst (Health
/// Connect rate-limits apps; a refusal ends the run and the next one resumes at that chunk).
#[cfg(not(test))]
const CATCH_UP_PAUSE: Duration = Duration::from_millis(100);
#[cfg(test)]
const CATCH_UP_PAUSE: Duration = Duration::from_millis(1);
const READ_OVERLAP_MS: i64 = 3 * DAY_MS;
const FIRST_READ_MS: i64 = 30 * DAY_MS;
const WRITTEN_KEEP_MS: i64 = 400 * DAY_MS;
const DAILY_DAYS: u32 = 7;
const STEP_RESERVE: Duration = Duration::from_secs(2);
/// ProgressService accepts body weights in this range.
const KG_RANGE: std::ops::RangeInclusive<f64> = 30.0..=300.0;

/// What a run did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HealthReport {
    pub meals_written: u32,
    pub meals_deleted: u32,
    pub water_written: u32,
    pub water_deleted: u32,
    pub weights_sent: u32,
    pub workouts_sent: u32,
    pub days_sent: u32,
    pub after_seq: i64,
    /// The whole diary is still being written (switching writing on, a Telegram link, history v1): more pages are
    /// left after this run. A foreground sync runs again while this holds.
    pub catching_up: bool,
    /// Meals and water written since that catch-up began (over all runs).
    pub catch_up_written: u32,
    /// Nothing switched on, or no health store on this device.
    pub skipped: bool,
    /// Why the run ended early (deadline, a locked device, no network); the rest goes next time.
    pub stopped: Option<String>,
    pub errors: Vec<String>,
}

/// The sync engine. Clone freely; runs are serialized.
#[derive(Clone)]
pub struct HealthSync {
    inner: Arc<Inner>,
}

struct Inner {
    platform: Platform,
    store: Store,
    backend: Arc<dyn Backend>,
    source: pb::DataSource,
    running: AsyncMutex<()>,
}

/// Where records read on this platform come from.
pub fn source_for(platform: &str) -> pb::DataSource {
    match platform {
        "android" => pb::DataSource::HealthConnect,
        _ => pb::DataSource::AppleHealth,
    }
}

/// A saved meal as a health-store record of the build's own server (None without a time).
pub fn health_meal(m: &pb::Meal) -> Option<HealthMeal> {
    health_meal_in(&SyncIds::classic(), m)
}

/// A saved meal as a health-store record with the sync ids of its server (None without a time).
pub fn health_meal_in(ids: &SyncIds, m: &pb::Meal) -> Option<HealthMeal> {
    let at_ms = opt_ms(&m.eaten_at)?;
    let t = m.totals.unwrap_or_default();
    let mut name = m.description.trim().to_string();
    if name.is_empty() {
        name = m
            .items
            .iter()
            .map(|i| i.name.trim())
            .filter(|n| !n.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
    }
    if name.is_empty() {
        name = t!("Приём пищи", "Meal").into();
    }
    let meal_type = match pb::MealType::try_from(m.meal_type).unwrap_or(pb::MealType::Unspecified) {
        pb::MealType::Breakfast => "breakfast",
        pb::MealType::Lunch => "lunch",
        pb::MealType::Dinner => "dinner",
        pb::MealType::Snack => "snack",
        pb::MealType::Unspecified => "unknown",
    };
    Some(HealthMeal {
        sync_id: ids.meal(m.id),
        version: m.change_seq,
        at_ms,
        name,
        meal_type: meal_type.into(),
        kcal: t.kcal,
        protein_g: t.protein_g,
        fat_g: t.fat_g,
        carbs_g: t.carbs_g,
        fiber_g: t.fiber_g,
    })
}

/// A water record of the build's own server (None without a time, or when it came from a health store: never
/// echoed back).
pub fn health_water(w: &pb::WaterEntry) -> Option<HealthWater> {
    health_water_in(&SyncIds::classic(), w)
}

/// A water record with the sync ids of its server (see [`health_water`]).
pub fn health_water_in(ids: &SyncIds, w: &pb::WaterEntry) -> Option<HealthWater> {
    let from_store = matches!(
        pb::DataSource::try_from(w.source),
        Ok(pb::DataSource::AppleHealth | pb::DataSource::HealthConnect)
    );
    if from_store || w.ml <= 0 {
        return None;
    }
    Some(HealthWater {
        sync_id: ids.water(w.id),
        version: w.change_seq,
        at_ms: opt_ms(&w.drunk_at)?,
        ml: w.ml,
    })
}

enum Step<T> {
    Done(T),
    Deadline,
}

/// The feed from the start, the whole diary to write.
fn restart_feed(st: &mut HealthSyncState) {
    st.after_seq = 0;
    st.catch_up = true;
    st.catch_up_written = 0;
    st.history_v = HISTORY_V;
}

/// A phone of a build before [`HISTORY_V`] skipped what was older than 30 days and its cursor went past it: the
/// feed once more from the start. A fresh state (cursor at 0) and one that does not write only take the version.
fn upgrade_history(st: &mut HealthSyncState, writing: bool) {
    if st.history_v >= HISTORY_V {
        return;
    }
    if writing && st.after_seq > 0 {
        log::info!(
            "health: history v{HISTORY_V}: reading the feed from the start for meals older than 30 days"
        );
        restart_feed(st);
    }
    st.history_v = HISTORY_V;
}

impl HealthSync {
    pub fn new(
        platform: Platform,
        store: Store,
        backend: Arc<dyn Backend>,
        info: &AppInfo,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                platform,
                store,
                backend,
                source: source_for(&info.platform),
                running: AsyncMutex::new(()),
            }),
        }
    }

    pub async fn status(&self) -> Result<HealthStatus, PlatformError> {
        self.inner.platform.health.status().await
    }

    /// The sync ids of the server the diary is on now (the person's choice, or the build's own).
    pub fn sync_ids(&self) -> SyncIds {
        let default = &self.inner.platform.server;
        let server = self.inner.store.load::<Settings>().server_or(default);
        SyncIds::for_server(&server, default)
    }

    /// Saves the toggles and asks the OS for what they switch on (the system sheet on first use). Turning
    /// writing on (again) re-reads the feed and writes the whole diary.
    pub async fn apply_settings(
        &self,
        settings: HealthSettings,
    ) -> Result<HealthGrant, PlatformError> {
        let s = self.clone();
        on_rt(async move {
            let _one = s.inner.running.lock().await;
            let store = &s.inner.store;
            let before = store.load::<Settings>().health;
            let scopes = settings.scopes();
            let grant = if scopes.write.is_empty() && scopes.read.is_empty() {
                HealthGrant::default()
            } else {
                s.inner.platform.health.request(scopes).await?
            };
            let internal = |e: std::io::Error| PlatformError::internal(e.to_string());
            store
                .update::<Settings, _>(|v| v.health = settings.clone())
                .map_err(internal)?;
            store
                .update::<HealthSyncState, _>(|st| {
                    st.denied.retain(|d| {
                        !grant.granted_write.contains(d) && !grant.granted_read.contains(d)
                    });
                    st.grant = Some(grant.clone());
                    let newly_writing = (settings.write_meals && !before.write_meals)
                        || (settings.write_water && !before.write_water);
                    if newly_writing {
                        restart_feed(st);
                    }
                })
                .map_err(internal)?;
            Ok(grant)
        })
        .await
    }

    /// One sync in both directions.
    pub async fn run(&self, deadline: Option<Instant>) -> HealthReport {
        let s = self.clone();
        on_rt(async move { s.run_inner(deadline).await }).await
    }

    async fn run_inner(&self, deadline: Option<Instant>) -> HealthReport {
        let _one = self.inner.running.lock().await;
        let mut rep = HealthReport::default();
        let settings = self.inner.store.load::<Settings>().health;
        if !settings.any() {
            rep.skipped = true;
            return rep;
        }
        match self.inner.platform.health.status().await {
            Ok(st) if st.available => {}
            Ok(_) => {
                rep.skipped = true;
                rep.stopped = Some(
                    t!(
                        "Здоровье на этом устройстве недоступно",
                        "Health isn't available on this device"
                    )
                    .into(),
                );
                return rep;
            }
            Err(e) => {
                rep.skipped = true;
                rep.stopped = Some(e.message);
                return rep;
            }
        }
        let mut st = self.inner.store.load::<HealthSyncState>();
        self.follow_account(&mut st);
        upgrade_history(&mut st, settings.write_meals || settings.write_water);
        if settings.write_meals || settings.write_water {
            self.push(&settings, &mut st, deadline, &mut rep).await;
        }
        if rep.stopped.is_none() && settings.read_weight && !st.is_denied("weight") {
            self.weights(&mut st, deadline, &mut rep).await;
        }
        if rep.stopped.is_none() && settings.read_workouts && !st.is_denied("workouts") {
            self.workouts(&mut st, deadline, &mut rep).await;
        }
        if rep.stopped.is_none() && settings.read_activity && !st.is_denied("steps") {
            self.daily(&mut st, deadline, &mut rep).await;
        }
        let now = now_ms();
        st.written.retain(|_, w| now - w.at_ms < WRITTEN_KEEP_MS);
        st.last_run_ms = now;
        st.last_error = rep
            .errors
            .last()
            .cloned()
            .or_else(|| rep.stopped.clone())
            .unwrap_or_default();
        rep.after_seq = st.after_seq;
        // Writing switched off mid-way: nothing more to catch up in this state (switching it on restarts the feed).
        rep.catching_up = st.catch_up && (settings.write_meals || settings.write_water);
        rep.catch_up_written = st.catch_up_written;
        self.save(&st);
        rep
    }

    /// The cursor belongs to one diary. After LinkTelegram the same login reads the Telegram user's diary, whose
    /// rows carry sequence numbers below the app account's cursor: the feed is read again from the start. Sync ids
    /// are meal ids, which the merge keeps, so meals written before are upserts, not duplicates.
    fn follow_account(&self, st: &mut HealthSyncState) {
        let Some(user_id) = self
            .inner
            .store
            .load::<CachedMe>()
            .me()
            .map(|m| m.user_id)
            .filter(|id| *id != 0)
        else {
            return;
        };
        if st.feed_user_id != 0 && st.feed_user_id != user_id {
            log::info!(
                "health: the diary changed (user {} → {user_id}), reading the feed from the start",
                st.feed_user_id
            );
            restart_feed(st);
        }
        st.feed_user_id = user_id;
    }

    fn save(&self, st: &HealthSyncState) {
        if let Err(e) = self.inner.store.save(st) {
            log::warn!("health: state not saved: {e}");
        }
    }

    async fn timed<T>(
        deadline: Option<Instant>,
        f: impl std::future::Future<Output = T>,
    ) -> Step<T> {
        match deadline {
            None => Step::Done(f.await),
            Some(d) => {
                let left = d.saturating_duration_since(Instant::now());
                if left <= STEP_RESERVE {
                    return Step::Deadline;
                }
                match tokio::time::timeout(left - STEP_RESERVE / 2, f).await {
                    Ok(v) => Step::Done(v),
                    Err(_) => Step::Deadline,
                }
            }
        }
    }

    /// The change feed into the health store.
    async fn push(
        &self,
        settings: &HealthSettings,
        st: &mut HealthSyncState,
        deadline: Option<Instant>,
        rep: &mut HealthReport,
    ) {
        let h = self.inner.platform.health.clone();
        let ids = self.sync_ids();
        for _ in 0..MAX_PAGES {
            let req = pb::ListChangesRequest {
                after_seq: st.after_seq,
                limit: PAGE,
            };
            let page = match Self::timed(deadline, self.inner.backend.list_changes(req)).await {
                Step::Deadline => {
                    rep.stopped = Some("deadline".into());
                    return;
                }
                Step::Done(Err(e)) => {
                    rep.stopped = Some(e.message.clone());
                    rep.errors.push(format!("ListChanges: {}", e.message));
                    return;
                }
                Step::Done(Ok(p)) => p,
            };
            let meals_on = settings.write_meals && !st.is_denied("nutrition");
            let water_on = settings.write_water && !st.is_denied("water");
            let mut meals = Vec::new();
            let mut meal_dels = Vec::new();
            if meals_on {
                for c in &page.meals {
                    let sid = ids.meal(c.meal_id);
                    if c.deleted {
                        meal_dels.push(sid);
                    } else if let Some(m) = c.meal.as_ref().and_then(|m| health_meal_in(&ids, m))
                        && st
                            .written
                            .get(&m.sync_id)
                            .is_none_or(|w| w.version < m.version)
                    {
                        meals.push(m);
                    }
                }
            }
            let mut water = Vec::new();
            let mut water_dels = Vec::new();
            if water_on {
                for c in &page.water {
                    let sid = ids.water(c.water_id);
                    if c.deleted {
                        water_dels.push(sid);
                    } else if let Some(w) = c.entry.as_ref().and_then(|w| health_water_in(&ids, w))
                        && st
                            .written
                            .get(&w.sync_id)
                            .is_none_or(|x| x.version < w.version)
                    {
                        water.push(w);
                    }
                }
            }
            // Meals.
            let mut meals_ok = true;
            for chunk in meals.chunks(WRITE_CHUNK) {
                if !self.pace(st, deadline, rep).await {
                    return;
                }
                match Self::timed(deadline, h.write_meals(chunk.to_vec())).await {
                    Step::Deadline => {
                        rep.stopped = Some("deadline".into());
                        self.save(st);
                        return;
                    }
                    Step::Done(Ok(n)) => {
                        rep.meals_written += n;
                        if st.catch_up {
                            st.catch_up_written += n;
                        }
                        for m in chunk {
                            st.written.insert(
                                m.sync_id.clone(),
                                Written {
                                    version: m.version,
                                    at_ms: m.at_ms,
                                },
                            );
                        }
                    }
                    Step::Done(Err(e)) => {
                        if !self.write_failed(st, "nutrition", &e, rep) {
                            self.save(st);
                            return;
                        }
                        meals_ok = false;
                        break;
                    }
                }
            }
            if meals_ok && !meal_dels.is_empty() {
                match Self::timed(deadline, h.delete_meals(meal_dels.clone())).await {
                    Step::Deadline => {
                        rep.stopped = Some("deadline".into());
                        self.save(st);
                        return;
                    }
                    Step::Done(Ok(n)) => {
                        rep.meals_deleted += n;
                        for id in &meal_dels {
                            st.written.remove(id);
                        }
                    }
                    Step::Done(Err(e)) => {
                        if !self.write_failed(st, "nutrition", &e, rep) {
                            self.save(st);
                            return;
                        }
                    }
                }
            }
            // Water.
            let mut water_ok = true;
            for chunk in water.chunks(WRITE_CHUNK) {
                if !self.pace(st, deadline, rep).await {
                    return;
                }
                match Self::timed(deadline, h.write_water(chunk.to_vec())).await {
                    Step::Deadline => {
                        rep.stopped = Some("deadline".into());
                        self.save(st);
                        return;
                    }
                    Step::Done(Ok(n)) => {
                        rep.water_written += n;
                        if st.catch_up {
                            st.catch_up_written += n;
                        }
                        for w in chunk {
                            st.written.insert(
                                w.sync_id.clone(),
                                Written {
                                    version: w.version,
                                    at_ms: w.at_ms,
                                },
                            );
                        }
                    }
                    Step::Done(Err(e)) => {
                        if !self.write_failed(st, "water", &e, rep) {
                            self.save(st);
                            return;
                        }
                        water_ok = false;
                        break;
                    }
                }
            }
            if water_ok && !water_dels.is_empty() {
                match Self::timed(deadline, h.delete_water(water_dels.clone())).await {
                    Step::Deadline => {
                        rep.stopped = Some("deadline".into());
                        self.save(st);
                        return;
                    }
                    Step::Done(Ok(n)) => {
                        rep.water_deleted += n;
                        for id in &water_dels {
                            st.written.remove(id);
                        }
                    }
                    Step::Done(Err(e)) => {
                        if !self.write_failed(st, "water", &e, rep) {
                            self.save(st);
                            return;
                        }
                    }
                }
            }
            // The page is done (a refused kind is skipped for good: switching it on again re-reads the feed).
            st.after_seq = st.after_seq.max(page.next_seq);
            if !page.has_more {
                if st.catch_up {
                    log::info!(
                        "health: the whole diary is in the health store ({} records)",
                        st.catch_up_written
                    );
                }
                st.catch_up = false;
                self.save(st);
                return;
            }
            self.save(st);
        }
    }

    /// The pause before a write of a catch-up (none otherwise). False when the deadline came (the state is saved).
    async fn pace(
        &self,
        st: &HealthSyncState,
        deadline: Option<Instant>,
        rep: &mut HealthReport,
    ) -> bool {
        if !st.catch_up {
            return true;
        }
        match Self::timed(deadline, tokio::time::sleep(CATCH_UP_PAUSE)).await {
            Step::Done(()) => true,
            Step::Deadline => {
                rep.stopped = Some("deadline".into());
                self.save(st);
                false
            }
        }
    }

    /// A refused write marks the scope denied and the run goes on (true); anything else (a locked device,
    /// the store busy) ends it without moving the cursor (false).
    fn write_failed(
        &self,
        st: &mut HealthSyncState,
        scope: &str,
        e: &PlatformError,
        rep: &mut HealthReport,
    ) -> bool {
        rep.errors.push(format!("{scope}: {}", e.message));
        if e.code == ErrorCode::Denied {
            if !st.denied.iter().any(|d| d == scope) {
                st.denied.push(scope.to_string());
            }
            true
        } else {
            rep.stopped = Some(e.message.clone());
            false
        }
    }

    fn read_failed(
        &self,
        st: &mut HealthSyncState,
        scope: &str,
        e: PlatformError,
        rep: &mut HealthReport,
    ) {
        if e.code == ErrorCode::Denied && !st.denied.iter().any(|d| d == scope) {
            st.denied.push(scope.to_string());
        }
        rep.errors.push(format!("{scope}: {}", e.message));
    }

    fn api_failed(&self, what: &str, e: ApiError, rep: &mut HealthReport) {
        rep.errors.push(format!("{what}: {}", e.message));
        if e.is_offline() || e.is_unauthenticated() {
            rep.stopped = Some(e.message);
        }
    }

    async fn weights(
        &self,
        st: &mut HealthSyncState,
        deadline: Option<Instant>,
        rep: &mut HealthReport,
    ) {
        let now = now_ms();
        let since = if st.weights_since_ms == 0 {
            now - FIRST_READ_MS
        } else {
            st.weights_since_ms - READ_OVERLAP_MS
        };
        let samples =
            match Self::timed(deadline, self.inner.platform.health.read_weights(since)).await {
                Step::Deadline => {
                    rep.stopped = Some("deadline".into());
                    return;
                }
                Step::Done(Err(e)) => return self.read_failed(st, "weight", e, rep),
                Step::Done(Ok(s)) => s,
            };
        st.last_weight_read_ms = now;
        let good: Vec<_> = samples
            .into_iter()
            .filter(|s| KG_RANGE.contains(&s.kg) && !s.id.is_empty())
            .collect();
        for chunk in good.chunks(WEIGHTS_PER_CALL) {
            let req = pb::ReportWeightsRequest {
                samples: chunk
                    .iter()
                    .map(|s| pb::WeightSample {
                        external_id: s.id.clone(),
                        measured_at: Some(to_proto(s.at_ms)),
                        kg: s.kg,
                        source: self.inner.source as i32,
                    })
                    .collect(),
            };
            match Self::timed(deadline, self.inner.backend.report_weights(req)).await {
                Step::Deadline => {
                    rep.stopped = Some("deadline".into());
                    return;
                }
                Step::Done(Err(e)) => return self.api_failed("ReportWeights", e, rep),
                Step::Done(Ok(_)) => {
                    rep.weights_sent += chunk.len() as u32;
                    let newest = chunk.iter().map(|s| s.at_ms).max().unwrap_or(0);
                    st.weights_since_ms = st.weights_since_ms.max(newest);
                    st.last_weight_ms = Some(st.last_weight_ms.unwrap_or(0).max(newest));
                }
            }
        }
        if st.weights_since_ms == 0 {
            // Nothing there: the long first look is done, later reads look back by the overlap only.
            st.weights_since_ms = now;
        }
        self.save(st);
    }

    async fn workouts(
        &self,
        st: &mut HealthSyncState,
        deadline: Option<Instant>,
        rep: &mut HealthReport,
    ) {
        let now = now_ms();
        let since = if st.workouts_since_ms == 0 {
            now - FIRST_READ_MS
        } else {
            st.workouts_since_ms - READ_OVERLAP_MS
        };
        let list =
            match Self::timed(deadline, self.inner.platform.health.read_workouts(since)).await {
                Step::Deadline => {
                    rep.stopped = Some("deadline".into());
                    return;
                }
                Step::Done(Err(e)) => return self.read_failed(st, "workouts", e, rep),
                Step::Done(Ok(w)) => w,
            };
        st.last_workout_read_ms = now;
        let good: Vec<_> = list
            .into_iter()
            .filter(|w| w.end_ms > w.start_ms && !w.id.is_empty())
            .collect();
        for chunk in good.chunks(WORKOUTS_PER_CALL) {
            let req = pb::ImportWorkoutsRequest {
                workouts: chunk
                    .iter()
                    .map(|w| pb::HealthWorkout {
                        external_id: w.id.clone(),
                        start: Some(to_proto(w.start_ms)),
                        end: Some(to_proto(w.end_ms)),
                        activity_type: w.kind.clone(),
                        title: w.title.clone(),
                        active_kcal: w.active_kcal.max(0.0),
                        distance_km: w.distance_km.max(0.0),
                        source: self.inner.source as i32,
                    })
                    .collect(),
            };
            match Self::timed(deadline, self.inner.backend.import_workouts(req)).await {
                Step::Deadline => {
                    rep.stopped = Some("deadline".into());
                    return;
                }
                Step::Done(Err(e)) => return self.api_failed("ImportWorkouts", e, rep),
                Step::Done(Ok(_)) => {
                    rep.workouts_sent += chunk.len() as u32;
                    let newest = chunk.iter().map(|w| w.start_ms).max().unwrap_or(0);
                    st.workouts_since_ms = st.workouts_since_ms.max(newest);
                }
            }
        }
        if st.workouts_since_ms == 0 {
            // Nothing there: the long first look is done, later reads look back by the overlap only.
            st.workouts_since_ms = now;
        }
        self.save(st);
    }

    async fn daily(
        &self,
        st: &mut HealthSyncState,
        deadline: Option<Instant>,
        rep: &mut HealthReport,
    ) {
        let days =
            match Self::timed(deadline, self.inner.platform.health.read_daily(DAILY_DAYS)).await {
                Step::Deadline => {
                    rep.stopped = Some("deadline".into());
                    return;
                }
                Step::Done(Err(e)) => return self.read_failed(st, "steps", e, rep),
                Step::Done(Ok(d)) => d,
            };
        let days: Vec<pb::DailyActivity> = days
            .iter()
            .filter_map(|d| {
                let date = parse_ymd(&d.date)?;
                Some(pb::DailyActivity {
                    date: Some(crate::time::date_to_proto(date)),
                    steps: d.steps.max(0),
                    active_kcal: d.active_kcal.max(0),
                    source: self.inner.source as i32,
                })
            })
            .collect();
        if days.is_empty() {
            return;
        }
        let n = days.len() as u32;
        match Self::timed(
            deadline,
            self.inner
                .backend
                .report_daily_activity(pb::ReportDailyActivityRequest { days }),
        )
        .await
        {
            Step::Deadline => rep.stopped = Some("deadline".into()),
            Step::Done(Err(e)) => self.api_failed("ReportDailyActivity", e, rep),
            Step::Done(Ok(_)) => {
                rep.days_sent += n;
                st.last_daily_ms = now_ms();
                self.save(st);
            }
        }
    }
}

#[cfg(test)]
mod tests;
