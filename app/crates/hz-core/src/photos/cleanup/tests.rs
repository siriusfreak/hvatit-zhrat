use std::{
    path::Path,
    sync::atomic::{AtomicI64, Ordering},
};

use super::*;
use crate::{
    api::Backend as _,
    fake,
    photos::PassLimits,
    platform::{AppInfo, PlatformError},
    rt::block_on,
    storage::{AutoImport, PhotoQueue, Store},
    testing::{FakeBackend, err},
    time::{MINUTE_MS, to_proto},
};

const T0: i64 = 1_798_290_000_000;
const M: i64 = MINUTE_MS;

struct Rig {
    dir: tempfile::TempDir,
    parts: fake::FakeParts,
    store: Store,
    backend: FakeBackend,
    clock: Arc<AtomicI64>,
    pipe: PhotoPipeline,
}

use std::sync::Arc;

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("photos")).unwrap();
        let parts = fake::parts(dir.path(), "http://127.0.0.1:1");
        let store = Store::open(dir.path()).unwrap();
        let backend = FakeBackend::new();
        let clock = Arc::new(AtomicI64::new(T0));
        let info = AppInfo {
            installation_id: "inst-1".into(),
            timezone: "Europe/Berlin".into(),
            ..Default::default()
        };
        let c = clock.clone();
        let pipe = PhotoPipeline::with_clock(
            parts.platform.clone(),
            store.clone(),
            Arc::new(backend.clone()),
            &info,
            Arc::new(move || c.load(Ordering::SeqCst)),
        );
        store
            .update::<Settings, _>(|s| {
                s.auto_import = AutoImport {
                    enabled: true,
                    enabled_at_ms: T0 - DAY_MS,
                    since_ms: T0 - DAY_MS,
                }
            })
            .unwrap();
        // Scheduled batches would race the tests' own calls: only the debounce test lets them run.
        pipe.set_cleanup_delays(
            std::time::Duration::from_secs(3600),
            std::time::Duration::from_secs(3600),
        );
        pipe.inner.foreground.store(true, Ordering::SeqCst);
        Self {
            dir,
            parts,
            store,
            backend,
            clock,
            pipe,
        }
    }

    fn photo(&self, name: &str, minutes_before: i64, added: i64) {
        let path = self.dir.path().join("photos").join(name);
        write_jpeg(&path);
        std::fs::write(
            path.with_extension("json"),
            format!(
                r#"{{"taken_ms": {}, "added_ms": {}}}"#,
                T0 - minutes_before * M,
                T0 + added
            ),
        )
        .unwrap();
    }

    fn pass(&self) {
        let p = self.pipe.clone();
        block_on(async move { p.run_pass(PassLimits::foreground()).await });
    }

    fn clean(&self) -> CleanupReport {
        let p = self.pipe.clone();
        block_on(async move { p.clean_gallery().await })
    }

    fn state(&self) -> GalleryCleanup {
        self.store.load::<GalleryCleanup>()
    }

    fn deletes(&self) -> Vec<Vec<String>> {
        self.parts.photos.deletes()
    }

    /// The meals the server has today (GetDay, every day of the fake).
    fn server_meals(&self, ids: &[i64]) {
        self.backend.with(|s| {
            s.day = pb::GetDayResponse {
                day: Some(pb::Day {
                    meals: ids
                        .iter()
                        .map(|id| pb::Meal {
                            id: *id,
                            ..Default::default()
                        })
                        .collect(),
                    ..Default::default()
                }),
                ..Default::default()
            }
        });
    }

    /// A submitted group of the map, as the loop leaves it.
    fn group(&self, gid: &str, kind: AssetKind, draft_id: i64, assets: &[&str], keys: &[&str]) {
        // The library has them (the folder fake answers `missing` for ids without a file).
        for a in assets {
            std::fs::write(self.parts.photos.dir().join(a), b"x").unwrap();
        }
        self.store
            .update::<GroupDrafts, _>(|m| {
                m.groups.insert(
                    gid.into(),
                    GroupDraft {
                        client_group_id: gid.into(),
                        kind,
                        asset_ids: assets.iter().map(|s| s.to_string()).collect(),
                        taken_ms: assets.iter().map(|_| T0 - 30 * M).collect(),
                        keys: keys.iter().map(|s| s.to_string()).collect(),
                        first_ms: T0 - 30 * M,
                        last_ms: T0 - 25 * M,
                        draft_id,
                        status: pb::DraftStatus::Ready as i32,
                        draft_version: 1,
                        submitted_ms: T0 - 20 * M,
                        updated_ms: T0 - 20 * M,
                    },
                );
            })
            .unwrap();
    }
}

fn write_jpeg(path: &Path) {
    let img: image::ImageBuffer<image::Rgb<u8>, Vec<u8>> =
        image::ImageBuffer::from_fn(32, 24, |x, y| image::Rgb([x as u8, y as u8, 99]));
    img.save(path).unwrap();
}

fn confirmed(id: i64, gid: &str, keys: &[&str], meals: &[i64]) -> pb::Draft {
    pb::Draft {
        id,
        version: 2,
        status: pb::DraftStatus::Confirmed as i32,
        client_group_id: gid.into(),
        photos: keys
            .iter()
            .map(|k| pb::Photo {
                key: k.to_string(),
                ..Default::default()
            })
            .collect(),
        meal_ids: meals.to_vec(),
        captured_from: Some(to_proto(T0 - 30 * M)),
        // Confirmed at T0, when the rigs switch the cleanup on.
        updated_at: Some(to_proto(T0)),
        ..Default::default()
    }
}

fn ids(a: Vec<DeleteAsset>) -> Vec<String> {
    a.into_iter().map(|a| a.id).collect()
}

// ---------------------------------------------------------------------------------------------------------------
// Eligibility (pure)
// ---------------------------------------------------------------------------------------------------------------

fn food_group(assets: &[&str], keys: &[&str]) -> GroupDraft {
    GroupDraft {
        client_group_id: "g1".into(),
        kind: AssetKind::Food,
        asset_ids: assets.iter().map(|s| s.to_string()).collect(),
        taken_ms: (1..=assets.len() as i64).collect(),
        keys: keys.iter().map(|s| s.to_string()).collect(),
        draft_id: 7,
        ..Default::default()
    }
}

#[test]
fn only_uploaded_photos_of_a_confirmed_food_draft_are_eligible() {
    let g = food_group(&["a", "b", "c"], &["ka", "kb"]);
    let d = confirmed(7, "g1", &["ka", "kb"], &[70]);
    // "c" has no key: its upload never finished. The fingerprints go along.
    assert_eq!(
        eligible_assets(&g, &d),
        vec![
            DeleteAsset {
                id: "a".into(),
                taken_ms: 1
            },
            DeleteAsset {
                id: "b".into(),
                taken_ms: 2
            }
        ]
    );
    // A key the draft does not hold (the server dropped it) keeps its photo.
    let d = confirmed(7, "g1", &["ka"], &[70]);
    assert_eq!(ids(eligible_assets(&g, &d)), vec!["a"]);
}

#[test]
fn what_cannot_be_verified_keeps_its_photos() {
    let g = food_group(&["a", "b"], &["ka", "kb"]);
    // A draft that lists no photos (an older server, photos dropped after retention): none.
    assert!(eligible_assets(&g, &confirmed(7, "g1", &[], &[70])).is_empty());
    // Confirmed without the meals it became (merged into another meal, an older server): none.
    assert!(eligible_assets(&g, &confirmed(7, "g1", &["ka", "kb"], &[])).is_empty());
    // A group noted before the fingerprints existed: its unknown photos stay, a late one with a time goes.
    let mut old = g.clone();
    old.taken_ms = vec![0, 5];
    assert_eq!(
        ids(eligible_assets(
            &old,
            &confirmed(7, "g1", &["ka", "kb"], &[70])
        )),
        vec!["b"]
    );
    old.taken_ms.clear();
    assert!(eligible_assets(&old, &confirmed(7, "g1", &["ka", "kb"], &[70])).is_empty());
}

#[test]
fn nothing_but_confirmed_meals_is_eligible() {
    use pb::DraftStatus as S;
    let g = food_group(&["a"], &["ka"]);
    for status in [
        S::Unspecified,
        S::Queued,
        S::Processing,
        S::Ready,
        S::NeedsAnswer,
        S::Receipt,
        S::NotFood,
        S::Failed,
        S::Rejected,
    ] {
        let mut d = confirmed(7, "g1", &["ka"], &[70]);
        d.status = status as i32;
        assert!(eligible_assets(&g, &d).is_empty(), "{status:?}");
    }
    // Receipts and scales never, even confirmed.
    for kind in [AssetKind::Receipt, AssetKind::Scale, AssetKind::Other] {
        let g = GroupDraft {
            kind,
            ..food_group(&["a"], &["ka"])
        };
        assert!(eligible_assets(&g, &confirmed(7, "g1", &["ka"], &[70])).is_empty());
    }
    // Another draft than the group's, or an edit of a meal: no.
    assert!(eligible_assets(&g, &confirmed(8, "g1", &["ka"], &[70])).is_empty());
    let mut edit = confirmed(7, "g1", &["ka"], &[70]);
    edit.edit_meal_id = 5;
    assert!(eligible_assets(&g, &edit).is_empty());
}

#[test]
fn meal_days_cover_the_meal_and_a_split() {
    let tz = jiff::tz::TimeZone::get("Europe/Berlin").unwrap();
    // 2026-12-27 12:00 Berlin.
    let noon = 1_798_369_200_000;
    let mut d = confirmed(1, "g", &[], &[1]);
    d.captured_from = Some(to_proto(noon));
    d.proposal = Some(pb::Meal {
        eaten_at: Some(to_proto(noon)),
        ..Default::default()
    });
    assert_eq!(
        meal_days(&d, noon, &tz),
        vec!["2026-12-26", "2026-12-27", "2026-12-28"]
    );
    d.split_days = 3;
    assert_eq!(meal_days(&d, noon, &tz).last().unwrap(), "2026-12-29");
}

// ---------------------------------------------------------------------------------------------------------------
// Collection and batches
// ---------------------------------------------------------------------------------------------------------------

#[test]
fn off_by_default_nothing_is_collected() {
    let r = Rig::new();
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    assert!(r.state().pending.is_empty());
    assert!(r.clean().skipped);
    assert!(r.deletes().is_empty());
}

#[test]
fn a_confirmed_meal_goes_in_one_batch_and_is_counted() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a", "b"], &["ka", "kb"]);
    r.group("g2", AssetKind::Food, 8, &["c"], &["kc"]);
    r.group("g3", AssetKind::Receipt, 9, &["r"], &["kr"]);
    r.server_meals(&[70, 80, 90]);
    r.pipe.note_drafts(&[
        confirmed(7, "g1", &["ka", "kb"], &[70]),
        confirmed(8, "g2", &["kc"], &[80]),
        confirmed(9, "g3", &["kr"], &[90]),
    ]);
    // A draft of another device or a manual one (no group in the map) never qualifies.
    r.pipe
        .note_drafts(&[confirmed(10, "other", &["kx"], &[100])]);
    assert_eq!(r.state().pending.len(), 3);
    let rep = r.clean();
    assert_eq!((rep.asked, rep.deleted), (3, 3));
    // ONE call for the whole batch, nothing outside it.
    assert_eq!(r.deletes(), vec![vec!["a", "b", "c"]]);
    let s = r.state();
    assert!(s.pending.is_empty());
    assert_eq!(s.deleted_total, 3);
    assert_eq!(r.pipe.cleanup_view().deleted_total, 3);
    // Nothing left: no second dialog; the same confirmation noted again is not collected again.
    r.pipe
        .note_drafts(&[confirmed(7, "g1", &["ka", "kb"], &[70])]);
    assert!(r.clean().skipped);
    assert_eq!(r.deletes().len(), 1);
}

#[test]
fn a_refusal_is_remembered_and_never_asked_again() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.server_meals(&[70]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    r.parts
        .photos
        .answer_delete(Err(PlatformError::new(ErrorCode::Cancelled, "no")));
    let rep = r.clean();
    assert_eq!(rep.refused, 1);
    let s = r.state();
    assert_eq!(s.handled["a"].outcome, CleanupOutcome::Refused);
    assert_eq!(s.deleted_total, 0);
    // Seen again (a stream repeat, a rescan): stays refused.
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    assert!(r.state().pending.is_empty());
    assert!(r.clean().skipped);
    assert_eq!(r.deletes().len(), 1);
}

#[test]
fn missing_assets_are_noted_and_the_rest_deleted() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a", "b"], &["ka", "kb"]);
    r.server_meals(&[70]);
    r.pipe
        .note_drafts(&[confirmed(7, "g1", &["ka", "kb"], &[70])]);
    r.parts
        .photos
        .answer_delete(Ok(crate::platform::DeleteOutcome {
            deleted: vec!["a".into(), "zzz".into()],
            missing: vec!["b".into()],
            ..Default::default()
        }));
    let rep = r.clean();
    assert_eq!((rep.deleted, rep.missing), (1, 1));
    let s = r.state();
    // An id the core never asked for is not counted.
    assert_eq!(s.deleted_total, 1);
    assert_eq!(s.handled["b"].outcome, CleanupOutcome::Missing);
    assert!(!s.handled.contains_key("zzz"));
    // The whole batch missing (NotFound) is noted too.
    r.group("g2", AssetKind::Food, 8, &["c"], &["kc"]);
    r.server_meals(&[80]);
    r.pipe.note_drafts(&[confirmed(8, "g2", &["kc"], &[80])]);
    r.parts
        .photos
        .answer_delete(Err(PlatformError::new(ErrorCode::NotFound, "gone")));
    assert_eq!(r.clean().missing, 1);
    assert_eq!(r.state().handled["c"].outcome, CleanupOutcome::Missing);
}

#[test]
fn a_meal_deleted_after_the_confirmation_keeps_its_photos() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.group("g2", AssetKind::Food, 8, &["b"], &["kb"]);
    r.pipe.note_drafts(&[
        confirmed(7, "g1", &["ka"], &[70]),
        confirmed(8, "g2", &["kb"], &[80]),
    ]);
    // Meal 70 was deleted meanwhile.
    r.server_meals(&[80]);
    let rep = r.clean();
    assert_eq!((rep.meal_gone, rep.asked), (1, 1));
    assert_eq!(r.deletes(), vec![vec!["b"]]);
    assert_eq!(r.state().handled["a"].outcome, CleanupOutcome::MealGone);
}

#[test]
fn without_the_meal_check_nothing_is_deleted_and_the_photos_wait() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    r.backend.fail_next(
        "GetDay",
        err(tonic::Code::Unavailable, pb::Reason::Unspecified, "offline"),
    );
    let rep = r.clean();
    assert!(rep.error.is_some());
    assert!(r.deletes().is_empty());
    assert_eq!(r.state().pending.len(), 1);
    r.server_meals(&[70]);
    assert_eq!(r.clean().deleted, 1);
}

#[test]
fn platform_errors_back_off_then_give_up_and_unavailable_waits() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.server_meals(&[70]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    // A native side older than the op: waits a day, nothing marked.
    r.parts
        .photos
        .answer_delete(Err(PlatformError::unavailable("no such op")));
    assert!(r.clean().error.is_some());
    assert_eq!(r.state().pending.len(), 1);
    assert!(r.clean().skipped, "backing off");
    r.clock.fetch_add(DAY_MS, Ordering::SeqCst);
    for i in 0..MAX_ATTEMPTS {
        r.parts
            .photos
            .answer_delete(Err(PlatformError::internal("PhotoKit")));
        let rep = r.clean();
        assert!(rep.error.is_some());
        r.clock.fetch_add(DAY_MS, Ordering::SeqCst);
        if i + 1 < MAX_ATTEMPTS {
            assert_eq!(r.state().pending.len(), 1);
        } else {
            assert_eq!(rep.failed, 1);
        }
    }
    let s = r.state();
    assert!(s.pending.is_empty());
    assert_eq!(s.handled["a"].outcome, CleanupOutcome::Failed);
}

#[test]
fn switching_off_drops_what_waits_and_background_never_asks() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.server_meals(&[70]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    // Not in the foreground (a background run, the app behind another): no dialog.
    r.pipe.set_foreground(false);
    assert!(r.clean().skipped);
    r.pipe.set_foreground(true);
    r.pipe.set_gallery_cleanup(false);
    assert!(r.state().pending.is_empty());
    assert!(!r.pipe.cleanup_view().enabled);
    assert!(r.clean().skipped);
    assert!(r.deletes().is_empty());
}

#[test]
fn batches_are_capped() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    let assets: Vec<String> = (0..MAX_BATCH + 5).map(|i| format!("a{i:03}")).collect();
    let keys: Vec<String> = assets.iter().map(|a| format!("k{a}")).collect();
    let a: Vec<&str> = assets.iter().map(String::as_str).collect();
    let k: Vec<&str> = keys.iter().map(String::as_str).collect();
    r.group("g1", AssetKind::Food, 7, &a, &k);
    r.server_meals(&[70]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &k, &[70])]);
    assert_eq!(r.clean().asked, MAX_BATCH);
    assert_eq!(r.clean().asked, 5);
    assert_eq!(r.state().deleted_total, (MAX_BATCH + 5) as u64);
}

#[test]
fn a_confirmation_in_the_foreground_starts_a_debounced_batch() {
    let r = Rig::new();
    r.pipe.set_cleanup_delays(
        std::time::Duration::from_millis(20),
        // Long enough that both confirmations land in it on a loaded machine (the suite's passes fsync a lot).
        std::time::Duration::from_millis(300),
    );
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.group("g2", AssetKind::Food, 8, &["b"], &["kb"]);
    r.server_meals(&[70, 80]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    r.pipe.note_drafts(&[confirmed(8, "g2", &["kb"], &[80])]);
    let mut waited = 0;
    // Generous: the core's runtime is shared with the other tests' passes.
    while r.deletes().is_empty() && waited < 500 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        waited += 1;
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    // Both confirmations in one dialog.
    assert_eq!(r.deletes(), vec![vec!["a", "b"]]);
    // In the background a confirmation waits for the next foreground.
    r.pipe.set_foreground(false);
    r.group("g3", AssetKind::Food, 9, &["c"], &["kc"]);
    r.server_meals(&[90]);
    r.pipe.note_drafts(&[confirmed(9, "g3", &["kc"], &[90])]);
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert_eq!(r.deletes().len(), 1);
    r.pipe.set_foreground(true);
    let mut waited = 0;
    while r.deletes().len() < 2 && waited < 500 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        waited += 1;
    }
    assert_eq!(r.deletes()[1], vec!["c"]);
}

#[test]
fn logout_forgets_the_cleanup() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    r.store.wipe_user_data().unwrap();
    assert!(r.state().pending.is_empty());
    assert!(!r.store.load::<Settings>().gallery_cleanup.enabled);
}

/// End to end with the fake backend and the folder library: the loop finds a breakfast, a receipt and a
/// screenshot, uploads and submits; the person confirms the breakfast; one batch deletes exactly its two photos.
#[test]
fn end_to_end_with_the_fake_backend() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.photo("food_a1.jpg", 60, 0);
    r.photo("food_a2.jpg", 55, 1);
    r.photo("receipt_r1.jpg", 40, 2);
    r.photo("screenshot_s.jpg", 30, 3);
    r.photo("food_b1.jpg", 5, 4);
    r.pass();
    let drafts = r.backend.with(|s| s.drafts.clone());
    assert_eq!(drafts.len(), 2, "breakfast and the receipt");
    let (&breakfast, _) = drafts
        .iter()
        .find(|(_, d)| d.hint == pb::PhotoHint::Food as i32)
        .unwrap();
    let (&receipt, _) = drafts
        .iter()
        .find(|(_, d)| d.hint == pb::PhotoHint::Receipt as i32)
        .unwrap();
    // The AI is done; the person confirms the breakfast, the receipt was recorded.
    r.backend
        .set_draft(breakfast, |d| d.status = pb::DraftStatus::Ready as i32);
    r.backend
        .set_draft(receipt, |d| d.status = pb::DraftStatus::Receipt as i32);
    let version = r.backend.with(|s| s.drafts[&breakfast].version);
    block_on(r.backend.confirm_drafts(pb::ConfirmDraftsRequest {
        drafts: vec![pb::DraftRef {
            draft_id: breakfast,
            version,
        }],
    }))
    .unwrap();
    // The server stamps the confirmation.
    r.backend
        .set_draft(breakfast, |d| d.updated_at = Some(to_proto(T0 + M)));
    let after: Vec<pb::Draft> = r.backend.with(|s| s.drafts.values().cloned().collect());
    r.server_meals(&[breakfast * 10]);
    r.pipe.note_drafts(&after);
    let rep = r.clean();
    assert_eq!(rep.deleted, 2);
    assert_eq!(
        r.deletes(),
        vec![vec!["food_a1.jpg".to_string(), "food_a2.jpg".to_string()]]
    );
    // The files stay (a no-op on desktop), the queue never brings them back.
    assert!(r.dir.path().join("photos/food_a1.jpg").is_file());
    let q = r.store.load::<PhotoQueue>();
    assert!(q.done.contains_key("food_a1.jpg"));
    assert_eq!(r.pipe.cleanup_view().deleted_total, 2);
}

// ---------------------------------------------------------------------------------------------------------------
// The review's cases: the core is the one source of truth, nothing reaches back, re-checks before the dialog
// ---------------------------------------------------------------------------------------------------------------

#[test]
fn switching_the_gallery_search_off_switches_the_cleanup_off() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.server_meals(&[70]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    assert_eq!(r.state().pending.len(), 1);
    let mut views = r.pipe.subscribe_cleanup();
    let p = r.pipe.clone();
    block_on(async move { p.disable().await });
    assert!(!r.store.load::<Settings>().gallery_cleanup.enabled);
    assert!(r.state().pending.is_empty());
    assert!(!r.pipe.cleanup_view().enabled);
    // Settings hears it (the row's toggle reads off and is off).
    let mut last = None;
    while let Ok(v) = views.try_recv() {
        last = Some(v);
    }
    assert!(!last.unwrap().enabled);
    // A confirmation of a group still in the map: nothing collected, nothing asked.
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    assert!(r.state().pending.is_empty());
    assert!(r.clean().skipped);
    assert!(r.deletes().is_empty());
}

#[test]
fn the_search_off_by_any_way_stops_collection_and_batches() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.group("g2", AssetKind::Food, 8, &["b"], &["kb"]);
    r.server_meals(&[70, 80]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    // The search off without `disable` (an older settings file, another code path): the core checks it itself.
    r.store
        .update::<Settings, _>(|s| s.auto_import.enabled = false)
        .unwrap();
    assert!(!r.pipe.cleanup_view().enabled);
    r.pipe.note_drafts(&[confirmed(8, "g2", &["kb"], &[80])]);
    assert_eq!(r.state().pending.len(), 1, "g2 not collected");
    assert!(r.clean().skipped);
    assert!(r.deletes().is_empty());
}

#[test]
fn a_device_that_cannot_delete_is_never_asked() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.server_meals(&[70]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    // `delete_supported: false` (Android 8–10, the `play` flavor).
    r.parts.photos.set_auto_supported(false);
    assert!(r.clean().skipped);
    assert!(r.deletes().is_empty());
    assert_eq!(r.state().pending.len(), 1);
    assert!(!r.backend.calls().iter().any(|c| c == "GetDay"));
}

#[test]
fn confirmations_from_before_the_switch_never_qualify() {
    let r = Rig::new();
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.group("g2", AssetKind::Food, 8, &["b"], &["kb"]);
    r.group("g3", AssetKind::Food, 9, &["c"], &["kc"]);
    r.group("g4", AssetKind::Food, 10, &["d"], &["kd"]);
    r.server_meals(&[70, 80, 90, 100]);
    // Switched on an hour after T0.
    r.clock.fetch_add(60 * M, Ordering::SeqCst);
    r.pipe.set_gallery_cleanup(true);
    // Confirmed before the switch (another device, the server's automatic mode, a WatchDrafts resync of a closed
    // draft), noted only now.
    let before = confirmed(7, "g1", &["ka"], &[70]);
    // No confirmation time at all: too old.
    let mut unknown = confirmed(8, "g2", &["kb"], &[80]);
    unknown.updated_at = None;
    // Within the clock-skew minute, and well after.
    let mut skew = confirmed(9, "g3", &["kc"], &[90]);
    skew.updated_at = Some(to_proto(T0 + 60 * M - 30_000));
    let mut after = confirmed(10, "g4", &["kd"], &[100]);
    after.updated_at = Some(to_proto(T0 + 61 * M));
    r.pipe.note_drafts(&[before, unknown, skew, after]);
    let pending: Vec<String> = r.state().pending.keys().cloned().collect();
    assert_eq!(pending, vec!["c", "d"]);
}

/// Runs `clean` on another thread while GetDay is slowed down, calls `meanwhile` during the check.
fn during_the_check(r: &Rig, meanwhile: impl FnOnce()) -> CleanupReport {
    r.backend.with(|s| {
        s.delay
            .insert("GetDay", std::time::Duration::from_millis(400))
    });
    let p = r.pipe.clone();
    let h = std::thread::spawn(move || block_on(async move { p.clean_gallery().await }));
    std::thread::sleep(std::time::Duration::from_millis(150));
    meanwhile();
    let rep = h.join().unwrap();
    r.backend.with(|s| s.delay.clear());
    rep
}

#[test]
fn switched_off_during_the_meal_check_asks_nothing() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.server_meals(&[70]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    let rep = during_the_check(&r, || r.pipe.set_gallery_cleanup(false));
    assert!(rep.skipped);
    assert_eq!(rep.asked, 0);
    assert!(r.deletes().is_empty());
    assert!(r.state().handled.is_empty());
}

#[test]
fn leaving_the_screen_during_the_meal_check_asks_nothing() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.server_meals(&[70]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    let rep = during_the_check(&r, || r.pipe.set_foreground(false));
    assert!(rep.skipped);
    assert!(r.deletes().is_empty());
    // The photo still waits, no backoff: the next foreground asks.
    assert_eq!(r.state().pending.len(), 1);
    r.pipe.inner.foreground.store(true, Ordering::SeqCst);
    assert_eq!(r.clean().deleted, 1);
}

#[test]
fn a_sign_out_during_the_meal_check_leaves_no_trace() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.server_meals(&[70]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    let rep = during_the_check(&r, || r.store.wipe_user_data().unwrap());
    assert!(rep.skipped);
    assert!(r.deletes().is_empty());
    // No gallery_cleanup.json for the next account.
    assert!(!r.dir.path().join("gallery_cleanup.json").exists());
    assert_eq!(r.state(), GalleryCleanup::default());
}

#[test]
fn a_dialog_that_could_not_open_retries_at_the_next_foreground() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.server_meals(&[70]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    r.parts
        .photos
        .answer_delete(Ok(crate::platform::DeleteOutcome {
            not_shown: true,
            ..Default::default()
        }));
    let rep = r.clean();
    assert!(rep.error.is_some());
    let s = r.state();
    assert_eq!(s.pending.len(), 1);
    assert!(s.handled.is_empty());
    assert_eq!(s.retry.next_try_ms, 0, "no day of waiting");
    // Right away (the next foreground): asked again.
    assert_eq!(r.clean().deleted, 1);
}

#[test]
fn kept_and_failed_photos_are_final_and_never_asked_again() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group(
        "g1",
        AssetKind::Food,
        7,
        &["a", "b", "c"],
        &["ka", "kb", "kc"],
    );
    r.server_meals(&[70]);
    r.pipe
        .note_drafts(&[confirmed(7, "g1", &["ka", "kb", "kc"], &[70])]);
    r.parts
        .photos
        .answer_delete(Ok(crate::platform::DeleteOutcome {
            deleted: vec!["a".into()],
            kept: vec!["b".into()],
            failed: vec!["c".into()],
            ..Default::default()
        }));
    let rep = r.clean();
    assert_eq!((rep.deleted, rep.kept, rep.failed), (1, 1, 1));
    let s = r.state();
    assert_eq!(s.handled["b"].outcome, CleanupOutcome::Kept);
    assert_eq!(s.handled["c"].outcome, CleanupOutcome::Failed);
    assert_eq!(s.deleted_total, 1);
    assert_eq!(s.retry.attempts, 0);
    r.pipe
        .note_drafts(&[confirmed(7, "g1", &["ka", "kb", "kc"], &[70])]);
    assert!(r.clean().skipped);
    assert_eq!(r.deletes().len(), 1);
}

#[test]
fn photos_that_wait_too_long_expire() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    // Two weeks without the meal check.
    r.clock.fetch_add(PENDING_KEEP_MS, Ordering::SeqCst);
    r.server_meals(&[70]);
    let rep = r.clean();
    assert_eq!(rep.expired, 1);
    assert!(r.deletes().is_empty());
    assert_eq!(r.state().handled["a"].outcome, CleanupOutcome::Expired);
}

#[test]
fn the_fingerprint_goes_with_every_photo() {
    let r = Rig::new();
    r.pipe.set_gallery_cleanup(true);
    r.group("g1", AssetKind::Food, 7, &["a"], &["ka"]);
    r.server_meals(&[70]);
    r.pipe.note_drafts(&[confirmed(7, "g1", &["ka"], &[70])]);
    assert_eq!(r.state().pending["a"].taken_ms, T0 - 30 * M);
    // An entry without one (an older file) is never sent.
    r.store
        .update::<GalleryCleanup, _>(|c| c.pending.get_mut("a").unwrap().taken_ms = 0)
        .unwrap();
    let rep = r.clean();
    assert_eq!(rep.asked, 0);
    assert!(r.deletes().is_empty());
    assert_eq!(r.state().handled["a"].outcome, CleanupOutcome::MealGone);
}
