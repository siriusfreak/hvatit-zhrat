//! Disk work of the live app, off the UI thread. A state file write is a temp file, an fsync, a rename and a
//! directory fsync: 10–30 ms on a phone, a dropped frame or two on the UI thread, and longer while a photo pass
//! holds the file's lock. So the wiring never writes a file itself: [`Disk`] runs every write on the core's
//! blocking pool, one at a time, in the order they were given (a settings change before the reminders planned
//! from it).
//!
//! Two kinds of work are coalesced: draft notes for the photo loop's group map ([`Disk::note`]: they pile up and
//! the next run takes them all, one read and at most one write of the map) and the reminder plan
//! ([`Disk::replan`]: the plan runs from the newest [`Snapshot`] of the drafts and the day the app holds, written
//! into the core's caches first, so `Core::replan_reminders` sees what the person sees).

use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use hz_core::{
    Core, pb,
    storage::{CachedDay, CachedDrafts, CachedMe, StateFile, Store},
    time::now_ms,
};

type Job = Pin<Box<dyn Future<Output = ()> + Send>>;

/// What the reminders are planned from: the open drafts and today's day as the app holds them now, for the
/// account `user_id` (a snapshot of another account is never written).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Snapshot {
    pub user_id: i64,
    pub drafts: Option<pb::ListDraftsResponse>,
    pub day: Option<pb::GetDayResponse>,
}

/// The longest a reminder plan holds the queue.
const PLAN: Duration = Duration::from_secs(20);

enum Kind {
    Run(Job),
    Notes,
    Replan,
}

#[derive(Default)]
struct Inner {
    jobs: VecDeque<Kind>,
    running: bool,
    notes: Vec<pb::Draft>,
    snapshot: Snapshot,
    core: Option<Core>,
}

/// The live app's disk worker: one at a time, in order.
#[derive(Clone, Default)]
pub(crate) struct Disk {
    inner: Arc<Mutex<Inner>>,
}

impl Disk {
    fn with<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        f(&mut self.inner.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn set_core(&self, core: Core) {
        self.with(|i| i.core = Some(core));
    }

    /// Runs `job` after everything given before.
    pub fn run(&self, job: impl Future<Output = ()> + Send + 'static) {
        self.push(Kind::Run(Box::pin(job)));
    }

    /// Runs blocking file work `f` on the blocking pool after everything given before.
    pub fn blocking(&self, f: impl FnOnce() + Send + 'static) {
        self.run(async move { blocking(f).await });
    }

    /// Writes `value` into its state file.
    pub fn save<T: StateFile>(&self, store: &Store, value: T) {
        let store = store.clone();
        self.blocking(move || {
            if let Err(e) = store.save(&value) {
                log::warn!("live: {} not saved: {e}", T::NAME);
            }
        });
    }

    /// A draft for the photo loop's group map (late photos join only open drafts).
    pub fn note(&self, d: pb::Draft) {
        let coalesce = self.with(|i| {
            i.notes.push(d);
            matches!(i.jobs.back(), Some(Kind::Notes))
        });
        if !coalesce {
            self.push(Kind::Notes);
        }
    }

    /// Plans the reminders from `snap` (newer snapshots given before it runs replace it).
    pub fn replan(&self, snap: Snapshot) {
        let coalesce = self.with(|i| {
            i.snapshot = snap;
            matches!(i.jobs.back(), Some(Kind::Replan))
        });
        if !coalesce {
            self.push(Kind::Replan);
        }
    }

    /// The person left: nothing of theirs is written any more (pending notes and plans are dropped).
    pub fn forget(&self) {
        self.with(|i| {
            i.notes.clear();
            i.snapshot = Snapshot::default();
            i.jobs.retain(|k| matches!(k, Kind::Run(_)));
        });
    }

    fn push(&self, kind: Kind) {
        let start = self.with(|i| {
            i.jobs.push_back(kind);
            !std::mem::replace(&mut i.running, true)
        });
        if !start {
            return;
        }
        let me = self.clone();
        hz_core::rt::spawn(async move {
            loop {
                let next = me.with(|i| match i.jobs.pop_front() {
                    Some(k) => Some((k, i.core.clone())),
                    None => {
                        i.running = false;
                        None
                    }
                });
                let Some((kind, core)) = next else { return };
                match kind {
                    Kind::Run(job) => job.await,
                    Kind::Notes => {
                        let batch = me.with(|i| std::mem::take(&mut i.notes));
                        if let Some(core) = core
                            && !batch.is_empty()
                        {
                            blocking(move || core.photos.note_drafts(&batch)).await;
                        }
                    }
                    Kind::Replan => {
                        let snap = me.with(|i| i.snapshot.clone());
                        if let Some(core) = core {
                            // The system's side of it may not answer: the writes behind it go on.
                            if tokio::time::timeout(PLAN, plan(&core, snap)).await.is_err() {
                                log::warn!("live: the reminder plan took too long");
                            }
                        }
                    }
                }
            }
        });
    }
}

/// The snapshot into the caches (only for the account signed in on the device), then the plan.
async fn plan(core: &Core, snap: Snapshot) {
    let store = core.store.clone();
    blocking(move || {
        let owner = store.load::<CachedMe>().me().map(|m| m.user_id);
        if snap.user_id == 0 || owner != Some(snap.user_id) {
            return;
        }
        let now = now_ms();
        if let Some(d) = &snap.drafts
            && let Err(e) = store.save(&CachedDrafts::new(d, now))
        {
            log::info!("live: drafts not cached: {e}");
        }
        if let Some(d) = &snap.day
            && let Err(e) = store.save(&CachedDay::new(d, now))
        {
            log::info!("live: day not cached: {e}");
        }
    })
    .await;
    if let Err(e) = core.replan_reminders().await {
        log::info!("live: reminders not planned: {e}");
    }
}

/// Blocking file work on the core runtime's blocking pool, awaited from any executor.
pub(crate) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let h = hz_core::rt::rt().spawn_blocking(f);
    match h.await {
        Ok(v) => v,
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        Err(e) => panic!("blocking task cancelled: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
    #[serde(default)]
    struct Probe {
        seen: Vec<u32>,
    }
    impl StateFile for Probe {
        const NAME: &'static str = "disk-probe";
    }

    fn wait(mut done: impl FnMut() -> bool) {
        for _ in 0..300 {
            if done() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out");
    }

    #[test]
    fn writes_run_one_at_a_time_in_order() {
        let dir = std::env::temp_dir().join(format!("hz-disk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(&dir).unwrap();
        let disk = Disk::default();
        let running = Arc::new(AtomicUsize::new(0));
        for i in 0..25 {
            let (store, running) = (store.clone(), running.clone());
            disk.blocking(move || {
                assert_eq!(running.fetch_add(1, Ordering::SeqCst), 0, "overlap");
                store.update::<Probe, _>(|p| p.seen.push(i)).unwrap();
                running.fetch_sub(1, Ordering::SeqCst);
            });
        }
        wait(|| store.load::<Probe>().seen.len() == 25);
        assert_eq!(store.load::<Probe>().seen, (0..25).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn notes_and_plans_coalesce_but_runs_between_them_keep_their_place() {
        let disk = Disk::default();
        let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        // Hold the worker so everything below queues up behind it.
        let gate = Arc::new(Mutex::new(()));
        let held = gate.lock().unwrap();
        {
            let gate = gate.clone();
            disk.blocking(move || drop(gate.lock().unwrap()));
        }
        // The worker took it and waits on the gate.
        wait(|| disk.with(|i| i.jobs.is_empty()));
        for n in 0..3 {
            disk.note(pb::Draft {
                id: n,
                ..Default::default()
            });
        }
        disk.replan(Snapshot {
            user_id: 1,
            ..Default::default()
        });
        disk.replan(Snapshot {
            user_id: 2,
            ..Default::default()
        });
        {
            let order = order.clone();
            disk.blocking(move || order.lock().unwrap().push("run"));
        }
        disk.note(pb::Draft::default());
        let kinds: Vec<&str> = disk.with(|i| {
            i.jobs
                .iter()
                .map(|k| match k {
                    Kind::Run(_) => "run",
                    Kind::Notes => "notes",
                    Kind::Replan => "replan",
                })
                .collect()
        });
        assert_eq!(kinds, vec!["notes", "replan", "run", "notes"]);
        assert_eq!(disk.with(|i| (i.notes.len(), i.snapshot.user_id)), (4, 2));
        // A sign-out drops what is the person's, not the plain writes.
        disk.forget();
        assert_eq!(disk.with(|i| i.jobs.len()), 1);
        assert_eq!(disk.with(|i| (i.notes.len(), i.snapshot.user_id)), (0, 0));
        drop(held);
        wait(|| order.lock().unwrap().len() == 1);
        wait(|| !disk.with(|i| i.running));
    }
}
