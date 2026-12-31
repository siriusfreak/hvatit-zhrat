use std::{
    path::Path,
    sync::atomic::{AtomicI64, Ordering},
};

use super::*;
use crate::{
    fake,
    rt::block_on,
    storage::Settings,
    testing::{FakeBackend, err},
};

const M: i64 = MINUTE_MS;

fn c(id: &str, min: i64, kind: AssetKind) -> Candidate {
    Candidate {
        id: id.into(),
        taken_ms: min * M,
        kind,
    }
}

fn ids(g: &Group) -> Vec<&str> {
    g.ids.iter().map(String::as_str).collect()
}

#[test]
fn gap_splits_meals() {
    let g = group_photos(
        &[
            c("a", 0, AssetKind::Food),
            c("b", 20, AssetKind::Food),
            c("c", 46, AssetKind::Food),
        ],
        1000 * M,
    );
    assert_eq!(g.len(), 2);
    assert_eq!(ids(&g[0]), vec!["a", "b"]);
    assert_eq!(ids(&g[1]), vec!["c"]);
    // Exactly 25 minutes still joins.
    let g = group_photos(
        &[c("a", 0, AssetKind::Food), c("b", 25, AssetKind::Food)],
        1000 * M,
    );
    assert_eq!(g.len(), 1);
}

#[test]
fn span_and_size_cap_a_meal() {
    // Every 20 minutes: 0..80 is a span of 80 (ok), 100 would make it 100 > 90.
    let v: Vec<_> = (0..6)
        .map(|i| c(&format!("p{i}"), i * 20, AssetKind::Food))
        .collect();
    let g = group_photos(&v, 1000 * M);
    assert_eq!(g.len(), 2);
    assert_eq!(g[0].ids.len(), 5);
    assert_eq!((g[0].first_ms, g[0].last_ms), (0, 80 * M));
    assert_eq!(ids(&g[1]), vec!["p5"]);
    // Nine photos a minute apart: eight and one.
    let v: Vec<_> = (0..9)
        .map(|i| c(&format!("q{i}"), i, AssetKind::Food))
        .collect();
    let g = group_photos(&v, 1000 * M);
    assert_eq!(
        g.iter().map(|g| g.ids.len()).collect::<Vec<_>>(),
        vec![8, 1]
    );
    assert!(g[0].settled, "a full group is settled");
}

#[test]
fn receipts_and_scales_group_only_consecutive_shots() {
    let v = [
        c("r1", 0, AssetKind::Receipt),
        c("r2", 1, AssetKind::Receipt),
        c("r3", 3, AssetKind::Receipt), // 2 min after r2: still the same receipt
        c("r4", 6, AssetKind::Receipt), // 3 min: another receipt
        c("s1", 10, AssetKind::Scale),
    ];
    let g = group_photos(&v, 1000 * M);
    assert_eq!(g.len(), 3);
    assert_eq!(ids(&g[0]), vec!["r1", "r2", "r3"]);
    assert_eq!(ids(&g[1]), vec!["r4"]);
    assert_eq!(g[2].kind, AssetKind::Scale);
}

#[test]
fn kinds_never_mix_and_other_is_ignored() {
    let v = [
        c("f1", 0, AssetKind::Food),
        c("r1", 5, AssetKind::Receipt),
        c("x", 7, AssetKind::Other),
        c("f2", 10, AssetKind::Food),
    ];
    let g = group_photos(&v, 1000 * M);
    assert_eq!(g.len(), 2);
    assert_eq!(ids(&g[0]), vec!["f1", "f2"]);
    assert_eq!(g[0].kind, AssetKind::Food);
    assert_eq!(ids(&g[1]), vec!["r1"]);
}

#[test]
fn settling_by_the_clock() {
    let v = [
        c("a", 0, AssetKind::Food),
        c("b", 10, AssetKind::Food),
        c("r", 30, AssetKind::Receipt),
    ];
    // 15 minutes after the last food photo: still waiting for more.
    let g = group_photos(&v, 25 * M);
    assert!(!g[0].settled);
    // The receipt settles after 2 quiet minutes.
    assert!(!group_photos(&v, 31 * M)[1].settled);
    assert!(group_photos(&v, 32 * M)[1].settled);
    // 20 quiet minutes settle the meal.
    assert!(group_photos(&v, 30 * M)[0].settled);
    // An earlier group is settled as soon as a later one exists.
    let g = group_photos(
        &[c("a", 0, AssetKind::Food), c("b", 60, AssetKind::Food)],
        61 * M,
    );
    assert!(g[0].settled && !g[1].settled);
    // A meal whose span is used up settles even while photos keep coming.
    let g = group_photos(
        &[c("a", 0, AssetKind::Food), c("b", 15, AssetKind::Food)],
        91 * M,
    );
    assert!(g[0].settled);
}

#[test]
fn grouping_ignores_input_order() {
    let mut v = vec![
        c("b", 10, AssetKind::Food),
        c("r", 3, AssetKind::Receipt),
        c("a", 0, AssetKind::Food),
        c("c", 50, AssetKind::Food),
    ];
    let one = group_photos(&v, 1000 * M);
    v.reverse();
    assert_eq!(group_photos(&v, 1000 * M), one);
    assert_eq!(ids(&one[0]), vec!["a", "b"]);
}

#[test]
fn ids_are_stable_uuids() {
    let a = derive_id("photo", "inst", "IMG_1");
    assert_eq!(a, derive_id("photo", "inst", "IMG_1"));
    assert_ne!(a, derive_id("photo", "inst2", "IMG_1"));
    assert_ne!(a, derive_id("group", "inst", "IMG_1"));
    let u = uuid::Uuid::parse_str(&a).unwrap();
    assert_eq!(u.get_version_num(), 8);
    assert_eq!(u.get_variant(), uuid::Variant::RFC4122);
}

#[test]
fn small_helpers() {
    assert_eq!(sniff_mime(&[0xFF, 0xD8, 0xFF, 0xE0]), "image/jpeg");
    assert_eq!(sniff_mime(b"\x89PNG\r\n"), "image/png");
    assert_eq!(sniff_mime(b"RIFF\0\0\0\0WEBPVP8 "), "image/webp");
    assert_eq!(
        labels_string(&[("food".into(), 0.912), ("salad, green".into(), 0.6)]),
        "food:0.91,salad  green:0.60"
    );
    assert_eq!(hint_of(AssetKind::Receipt), pb::PhotoHint::Receipt);
    assert!(retry_delay_ms(1) >= 24_000 && retry_delay_ms(1) <= 36_000);
    assert!(retry_delay_ms(20) <= HOUR_MS * 12 / 10);
}

// ------------------------------------------------------------------------------------------------------------
// The pipeline
// ------------------------------------------------------------------------------------------------------------

/// 2026-12-26 14:00 in Berlin.
const T0: i64 = 1_798_290_000_000;

struct Rig {
    dir: tempfile::TempDir,
    parts: fake::FakeParts,
    store: Store,
    backend: FakeBackend,
    clock: Arc<AtomicI64>,
    arrivals: AtomicI64,
    pipe: PhotoPipeline,
}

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
        Self {
            dir,
            parts,
            store,
            backend,
            clock,
            arrivals: AtomicI64::new(0),
            pipe,
        }
    }

    /// A library photo taken `minutes_before` T0, arriving now (arrival order = call order).
    fn photo(&self, name: &str, minutes_before: i64) {
        let path = self.dir.path().join("photos").join(name);
        write_jpeg(&path, 64, 48);
        let side = path.with_extension("json");
        let added =
            self.clock.load(Ordering::SeqCst) + self.arrivals.fetch_add(1, Ordering::SeqCst);
        std::fs::write(
            side,
            format!(
                r#"{{"taken_ms": {}, "added_ms": {added}}}"#,
                T0 - minutes_before * M
            ),
        )
        .unwrap();
    }

    fn pass(&self) -> PassReport {
        let p = self.pipe.clone();
        block_on(async move { p.run_pass(PassLimits::foreground()).await })
    }

    fn pass_with(&self, limits: PassLimits) -> PassReport {
        let p = self.pipe.clone();
        block_on(async move { p.run_pass(limits).await })
    }

    fn advance(&self, minutes: i64) {
        self.clock.fetch_add(minutes * M, Ordering::SeqCst);
    }

    fn uploads(&self) -> usize {
        self.backend.with(|s| s.upload_requests.len())
    }

    fn photo_id(&self, name: &str) -> String {
        derive_id("photo", "inst-1", name)
    }
}

fn write_jpeg(path: &Path, w: u32, h: u32) {
    let img: image::ImageBuffer<image::Rgb<u8>, Vec<u8>> =
        image::ImageBuffer::from_fn(w, h, |x, y| image::Rgb([x as u8, y as u8, 99]));
    img.save(path).unwrap();
}

/// Breakfast (2 photos, settled), a receipt (settled), a screenshot and a cat (dropped), a snack just now.
fn breakfast(r: &Rig) {
    r.photo("food_a1.jpg", 60);
    r.photo("food_a2.jpg", 55);
    r.photo("receipt_r1.jpg", 40);
    r.photo("screenshot_s.jpg", 30);
    r.photo("cat.jpg", 35);
    r.photo("food_b1.jpg", 5);
}

#[test]
fn a_pass_uploads_everything_and_submits_settled_groups() {
    let r = Rig::new();
    breakfast(&r);
    let mut progress = r.pipe.subscribe();
    let rep = r.pass();
    assert_eq!(rep.scanned, 6);
    assert_eq!(rep.kept, 4);
    assert_eq!(
        rep.uploaded, 4,
        "settled groups first, the growing one eagerly"
    );
    assert_eq!(rep.submitted, 2);
    assert_eq!(rep.waiting, 1);
    assert_eq!(rep.stop, None);
    assert_eq!(rep.drafts.len(), 2);

    let (uploads, submits) = r
        .backend
        .with(|s| (s.upload_requests.clone(), s.submits.clone()));
    assert!(
        uploads
            .iter()
            .all(|u| u.origin == pb::DraftOrigin::Auto as i32 && u.mime == "image/jpeg")
    );
    let a1 = uploads
        .iter()
        .find(|u| u.client_photo_id == r.photo_id("food_a1.jpg"))
        .unwrap();
    assert_eq!(a1.hint, pb::PhotoHint::Food as i32);
    assert_eq!(a1.taken_at, Some(to_proto(T0 - 60 * M)));
    assert_eq!((a1.width, a1.height), (64, 48));
    assert_eq!(a1.labels, "food:0.90");
    let receipt = uploads
        .iter()
        .find(|u| u.client_photo_id == r.photo_id("receipt_r1.jpg"))
        .unwrap();
    assert_eq!(receipt.hint, pb::PhotoHint::Receipt as i32);

    let breakfast = submits
        .iter()
        .find(|s| s.hint == pb::PhotoHint::Food as i32)
        .unwrap();
    assert_eq!(
        breakfast.client_group_id,
        derive_id("group", "inst-1", "food_a1.jpg")
    );
    assert_eq!(
        breakfast.photo_keys,
        vec![
            format!("k/{}", r.photo_id("food_a1.jpg")),
            format!("k/{}", r.photo_id("food_a2.jpg"))
        ]
    );
    assert_eq!(breakfast.origin, pb::DraftOrigin::Auto as i32);

    let groups = r.store.load::<GroupDrafts>();
    assert_eq!(groups.groups.len(), 2);
    let g = &groups.groups[&breakfast.client_group_id];
    assert_eq!(g.asset_ids, vec!["food_a1.jpg", "food_a2.jpg"]);
    assert!(g.draft_id > 0 && g.is_open());
    let q = r.store.load::<PhotoQueue>();
    assert_eq!(q.photos.len(), 1);
    assert_eq!(q.photos[0].asset_id, "food_b1.jpg");
    assert!(!q.photos[0].key.is_empty());
    assert_eq!(q.stats.screenshots, 1);
    assert_eq!(q.stats.other, 1);
    // The export cache is cleaned up after the uploads.
    let left = std::fs::read_dir(r.dir.path().join("cache/export"))
        .map(|d| d.count())
        .unwrap_or(0);
    assert_eq!(left, 0);

    // Progress went through the phases, ending with a summary.
    let mut seen = Vec::new();
    while let Ok(p) = progress.try_recv() {
        seen.push(p.message);
    }
    assert!(seen.iter().any(|m| m == "Ищу новые фото…"), "{seen:?}");
    assert!(
        seen.iter()
            .any(|m| m == "Нашёл 4\u{00A0}фото, загружаю 1 из 4"),
        "{seen:?}"
    );
    assert_eq!(
        r.pipe.progress().message,
        "Готово: 2\u{00A0}черновика на разборе"
    );

    // Nothing new: nothing happens again.
    let rep = r.pass();
    assert_eq!((rep.kept, rep.uploaded, rep.submitted), (0, 0, 0));
    assert_eq!(r.uploads(), 4);
    assert_eq!(
        r.pipe.progress().message,
        "Жду — вдруг будет ещё фото к этому приёму"
    );

    // 30 minutes later the snack has settled and goes out alone.
    r.advance(30);
    let rep = r.pass();
    assert_eq!(rep.submitted, 1);
    assert_eq!(r.uploads(), 4, "already uploaded eagerly");
    assert!(r.store.load::<PhotoQueue>().photos.is_empty());
}

#[test]
fn a_late_photo_joins_the_open_draft() {
    let r = Rig::new();
    breakfast(&r);
    r.pass();
    // A photo of breakfast shows up later (synced from another device), 10 minutes after the last one.
    r.photo("food_a3.jpg", 45);
    let rep = r.pass();
    assert_eq!(rep.added_late, 1);
    assert_eq!(rep.submitted, 0);
    let adds = r.backend.with(|s| s.adds.clone());
    assert_eq!(adds.len(), 1);
    assert_eq!(
        adds[0].photo_keys,
        vec![format!("k/{}", r.photo_id("food_a3.jpg"))]
    );
    let g =
        r.store.load::<GroupDrafts>().groups[&derive_id("group", "inst-1", "food_a1.jpg")].clone();
    assert_eq!(g.asset_ids.len(), 3);
    assert_eq!(g.draft_id, adds[0].draft_id);
}

#[test]
fn a_late_photo_for_a_closed_draft_becomes_its_own() {
    let r = Rig::new();
    breakfast(&r);
    r.pass();
    let gid = derive_id("group", "inst-1", "food_a1.jpg");
    let draft_id = r.store.load::<GroupDrafts>().groups[&gid].draft_id;
    // The person confirmed breakfast; the app has not heard yet (its map still says open).
    r.backend
        .set_draft(draft_id, |d| d.status = pb::DraftStatus::Confirmed as i32);
    r.photo("food_a3.jpg", 45);
    let rep = r.pass();
    assert_eq!(rep.added_late, 0);
    assert!(!r.store.load::<GroupDrafts>().groups[&gid].is_open());
    // Next pass groups it normally: settled (45 min old), its own draft.
    let rep = r.pass();
    assert_eq!(rep.submitted, 1);
    let last = r.backend.with(|s| s.submits.last().cloned().unwrap());
    assert_eq!(
        last.photo_keys,
        vec![format!("k/{}", r.photo_id("food_a3.jpg"))]
    );
}

#[test]
fn lost_state_does_not_duplicate_drafts() {
    let r = Rig::new();
    breakfast(&r);
    r.pass();
    let drafts_before = r.backend.with(|s| s.drafts.len());
    for name in ["photos", "scan", "group_drafts"] {
        std::fs::remove_file(r.store.path_of(name)).unwrap();
    }
    let rep = r.pass();
    assert_eq!(rep.submitted, 2, "submitted again with the same ids");
    assert_eq!(
        r.backend.with(|s| s.drafts.len()),
        drafts_before,
        "the server answered duplicate"
    );
    assert_eq!(r.store.load::<GroupDrafts>().groups.len(), 2);
}

#[test]
fn offline_stops_the_pass_without_counting_attempts() {
    let r = Rig::new();
    breakfast(&r);
    r.backend.fail_next(
        "UploadPhoto",
        err(
            Code::Unavailable,
            pb::Reason::Unspecified,
            "Нет связи с сервером",
        ),
    );
    let rep = r.pass();
    assert_eq!(rep.stop, Some(StopReason::Offline));
    assert_eq!(rep.uploaded, 0);
    assert_eq!(rep.submitted, 0);
    assert!(
        r.store
            .load::<PhotoQueue>()
            .photos
            .iter()
            .all(|p| p.attempts == 0 && !p.failed)
    );
    assert_eq!(r.pipe.progress().message, StopReason::Offline.message());
    let rep = r.pass();
    assert_eq!((rep.uploaded, rep.submitted, rep.stop), (4, 2, None));
}

#[test]
fn consent_and_limits_stop_with_a_reason() {
    let r = Rig::new();
    breakfast(&r);
    r.backend.fail_next(
        "UploadPhoto",
        err(
            Code::FailedPrecondition,
            pb::Reason::ConsentRequired,
            "Нужно согласие",
        ),
    );
    let rep = r.pass();
    assert_eq!(rep.stop, Some(StopReason::ConsentRequired));
    assert!(rep.stop.unwrap().needs_person());
    assert_eq!(
        r.pipe.progress().message,
        "Нужно согласие на распознавание фото"
    );
    r.backend.fail_next(
        "SubmitPhotoGroup",
        err(Code::ResourceExhausted, pb::Reason::Limit, "Лимит"),
    );
    let rep = r.pass();
    assert_eq!(rep.stop, Some(StopReason::Limit));
    assert_eq!(rep.submitted, 0);
    let rep = r.pass();
    assert_eq!(rep.submitted, 2);
}

#[test]
fn a_photo_deleted_from_the_library_is_skipped() {
    let r = Rig::new();
    r.photo("food_a1.jpg", 60);
    r.photo("food_a2.jpg", 55);
    // Scan only (no uploads allowed), then the person deletes one photo.
    let rep = r.pass_with(PassLimits {
        deadline: None,
        max_uploads: 0,
        max_scan_pages: 5,
        scan_page: SCAN_PAGE,
    });
    assert_eq!(rep.stop, Some(StopReason::UploadCap));
    std::fs::remove_file(r.dir.path().join("photos/food_a2.jpg")).unwrap();
    let rep = r.pass();
    assert_eq!(rep.uploaded, 1);
    assert_eq!(rep.submitted, 1);
    let s = r.backend.with(|s| s.submits.last().cloned().unwrap());
    assert_eq!(s.photo_keys.len(), 1);
    assert!(
        r.store
            .load::<PhotoQueue>()
            .done
            .contains_key("food_a2.jpg")
    );
}

#[test]
fn caps_and_deadlines() {
    let r = Rig::new();
    breakfast(&r);
    let rep = r.pass_with(PassLimits {
        deadline: None,
        max_uploads: 2,
        max_scan_pages: 5,
        scan_page: SCAN_PAGE,
    });
    assert_eq!(rep.uploaded, 2);
    assert_eq!(rep.stop, Some(StopReason::UploadCap));
    // Breakfast was complete after two uploads and is submitted in the same pass.
    assert_eq!(rep.submitted, 1);
    let r2 = Rig::new();
    breakfast(&r2);
    let rep = r2.pass_with(PassLimits {
        deadline: Some(Instant::now()),
        max_uploads: 10,
        max_scan_pages: 5,
        scan_page: SCAN_PAGE,
    });
    assert_eq!(rep.stop, Some(StopReason::Deadline));
    assert_eq!(rep.uploaded, 0);
}

#[test]
fn rejected_images_are_given_up_and_the_rest_goes_on() {
    let r = Rig::new();
    r.photo("food_a1.jpg", 60);
    r.photo("food_a2.jpg", 55);
    r.backend.fail_next(
        "UploadPhoto",
        err(
            Code::InvalidArgument,
            pb::Reason::Unspecified,
            "Это не картинка",
        ),
    );
    let rep = r.pass();
    assert_eq!(rep.uploaded, 1);
    assert_eq!(rep.submitted, 1);
    let q = r.store.load::<PhotoQueue>();
    assert!(q.photos.is_empty());
    assert_eq!(q.done.len(), 2);
}

#[test]
fn old_photos_arriving_now_are_not_imported() {
    let r = Rig::new();
    // An archive synced today: taken four days ago, and before the loop was switched on.
    r.photo("food_archive.jpg", 4 * 24 * 60);
    r.photo("food_today.jpg", 30);
    let rep = r.pass();
    assert_eq!(rep.scanned, 2);
    assert_eq!(rep.kept, 1);
    assert_eq!(r.store.load::<PhotoQueue>().stats.old, 1);
}

#[test]
fn disabled_or_denied_loops_do_not_scan() {
    let r = Rig::new();
    breakfast(&r);
    r.store
        .update::<Settings, _>(|s| s.auto_import.enabled = false)
        .unwrap();
    let rep = r.pass();
    assert_eq!((rep.scanned, rep.uploaded), (0, 0));
    r.store
        .update::<Settings, _>(|s| s.auto_import.enabled = true)
        .unwrap();
    r.parts.photos.set_access(PhotoAccess::Denied);
    let rep = r.pass();
    assert_eq!(rep.stop, Some(StopReason::NoAccess));
    r.parts.photos.set_access(PhotoAccess::Authorized);
    r.parts.photos.set_auto_supported(false);
    assert_eq!(r.pass().stop, Some(StopReason::NoAccess));
}

#[test]
fn enable_starts_at_local_midnight_and_disable_forgets_the_queue() {
    let r = Rig::new();
    r.store
        .update::<Settings, _>(|s| s.auto_import = AutoImport::default())
        .unwrap();
    let st = block_on({
        let p = r.pipe.clone();
        async move { p.enable().await }
    })
    .unwrap();
    assert_eq!(st.status, PhotoAccess::Authorized);
    let s = r.store.load::<Settings>();
    assert!(s.auto_import.enabled);
    assert_eq!(s.auto_import.since_ms, 1_798_239_600_000); // 2026-12-26 00:00 Berlin
    // A photo from yesterday evening is not looked at, one from this morning is.
    r.photo("food_yesterday.jpg", 15 * 60);
    r.photo("food_morning.jpg", 5 * 60);
    let rep = r.pass();
    assert_eq!(rep.kept, 1);
    r.photo("food_now.jpg", 1);
    r.pass();
    assert!(!r.store.load::<PhotoQueue>().photos.is_empty());
    block_on({
        let p = r.pipe.clone();
        async move { p.disable().await }
    });
    assert!(!r.store.load::<Settings>().auto_import.enabled);
    assert!(r.store.load::<PhotoQueue>().photos.is_empty());
    // This build cannot scan (Android play flavor): enabling explains why.
    r.parts.photos.set_auto_supported(false);
    let e = block_on({
        let p = r.pipe.clone();
        async move { p.enable().await }
    })
    .unwrap_err();
    assert_eq!(e.code, ErrorCode::Unavailable);
}

#[test]
fn manual_pick_submits_one_draft_and_survives_a_network_error() {
    let r = Rig::new();
    r.store
        .update::<Settings, _>(|s| s.auto_import.enabled = false)
        .unwrap();
    let pick = r.dir.path().join("photos/pick");
    std::fs::create_dir_all(&pick).unwrap();
    write_jpeg(&pick.join("plate.jpg"), 40, 30);
    write_jpeg(&pick.join("glass.jpg"), 40, 30);
    let d = block_on({
        let p = r.pipe.clone();
        async move { p.pick(5, "обед".into()).await }
    })
    .unwrap()
    .unwrap();
    assert_eq!(d.draft.origin, pb::DraftOrigin::Gallery as i32);
    assert_eq!(d.draft.caption, "обед");
    assert_eq!(d.draft.photos.len(), 2);
    let (uploads, submit) = r.backend.with(|s| {
        (
            s.upload_requests.clone(),
            s.submits.last().cloned().unwrap(),
        )
    });
    assert!(
        uploads
            .iter()
            .all(|u| u.origin == pb::DraftOrigin::Gallery as i32
                && u.hint == pb::PhotoHint::Unspecified as i32)
    );
    assert_eq!(submit.origin, pb::DraftOrigin::Gallery as i32);
    assert!(r.store.load::<PhotoQueue>().manual.is_empty());
    assert_eq!(
        std::fs::read_dir(r.dir.path().join("cache/export"))
            .unwrap()
            .count(),
        0,
        "picked files deleted"
    );

    // Offline: the job stays queued, a later pass finishes it.
    r.backend.fail_next(
        "SubmitPhotoGroup",
        err(Code::Unavailable, pb::Reason::Unspecified, "Нет связи"),
    );
    let e = block_on({
        let p = r.pipe.clone();
        async move { p.pick(1, String::new()).await }
    })
    .unwrap_err();
    assert!(
        matches!(&e, CaptureError::Api(a) if a.is_offline()),
        "{e:?}"
    );
    assert_eq!(r.store.load::<PhotoQueue>().manual.len(), 1);
    let rep = r.pass();
    assert_eq!(rep.manual_done, 0, "backing off");
    r.advance(2);
    let rep = r.pass();
    assert_eq!(rep.manual_done, 1);
    assert!(r.store.load::<PhotoQueue>().manual.is_empty());

    // The camera folder is empty: unavailable; a closed picker is not an error.
    let none = block_on({
        let p = r.pipe.clone();
        async move { p.capture(String::new()).await }
    });
    assert!(matches!(none, Err(CaptureError::Platform(ref e)) if e.code == ErrorCode::Unavailable));
    std::fs::remove_dir_all(&pick).unwrap();
    let closed = block_on({
        let p = r.pipe.clone();
        async move { p.pick(3, String::new()).await }
    })
    .unwrap();
    assert!(closed.is_none());
}

#[test]
fn share_sends_the_shared_files() {
    let r = Rig::new();
    let shared = r.dir.path().join("shared.png");
    image::ImageBuffer::from_pixel(10, 10, image::Rgb([1u8, 2, 3]))
        .save(&shared)
        .unwrap();
    let d = block_on({
        let (p, f) = (r.pipe.clone(), shared.clone());
        async move { p.share(vec![f], String::new()).await }
    })
    .unwrap();
    assert_eq!(d.draft.origin, pb::DraftOrigin::Share as i32);
    let u = r.backend.with(|s| s.upload_requests[0].clone());
    assert_eq!(u.mime, "image/png");
    assert!(!shared.exists());
    let e = block_on({
        let p = r.pipe.clone();
        async move { p.share(vec![], String::new()).await }
    })
    .unwrap_err();
    assert_eq!(e, CaptureError::Empty);
}

#[test]
fn open_draft_notes_close_groups() {
    let r = Rig::new();
    breakfast(&r);
    let rep = r.pass();
    let breakfast_draft = rep
        .drafts
        .iter()
        .find(|d| d.hint == pb::PhotoHint::Food as i32)
        .unwrap()
        .clone();
    // ListDrafts (complete) without the receipt draft: that group is closed now.
    r.pipe
        .note_open_drafts(std::slice::from_ref(&breakfast_draft), true);
    let groups = r.store.load::<GroupDrafts>();
    let open: Vec<bool> = groups.groups.values().map(|g| g.is_open()).collect();
    assert_eq!(open.iter().filter(|o| **o).count(), 1);
    // WatchDrafts says breakfast was confirmed.
    let mut d = breakfast_draft.clone();
    d.status = pb::DraftStatus::Confirmed as i32;
    r.pipe.note_draft(&d);
    assert!(
        r.store
            .load::<GroupDrafts>()
            .groups
            .values()
            .all(|g| !g.is_open())
    );
}

// ------------------------------------------------------------------------------------------------------------
// Deadlines, timeouts and refused images
// ------------------------------------------------------------------------------------------------------------

/// A library whose `photos.scan` never answers (Vision stuck on a huge page); everything else is the fixture.
struct StuckScan(Arc<fake::FolderPhotoLibrary>);

impl crate::platform::PhotoLibrary for StuckScan {
    fn status(&self) -> futures::future::BoxFuture<'static, crate::platform::PResult<PhotoStatus>> {
        self.0.status()
    }
    fn request(
        &self,
    ) -> futures::future::BoxFuture<'static, crate::platform::PResult<PhotoStatus>> {
        self.0.request()
    }
    fn manage_limited(&self) -> futures::future::BoxFuture<'static, crate::platform::PResult<()>> {
        self.0.manage_limited()
    }
    fn scan(
        &self,
        _since_ms: i64,
        _limit: u32,
        _cursor: String,
    ) -> futures::future::BoxFuture<'static, crate::platform::PResult<crate::platform::ScanPage>>
    {
        Box::pin(futures::future::pending())
    }
    fn export(
        &self,
        id: String,
        max_edge: u32,
        quality: f32,
    ) -> futures::future::BoxFuture<'static, crate::platform::PResult<ExportedImage>> {
        self.0.export(id, max_edge, quality)
    }
    fn pick(
        &self,
        max: u32,
    ) -> futures::future::BoxFuture<'static, crate::platform::PResult<Vec<ExportedImage>>> {
        self.0.pick(max)
    }
    fn capture(
        &self,
    ) -> futures::future::BoxFuture<'static, crate::platform::PResult<ExportedImage>> {
        self.0.capture()
    }
}

fn background_limits(secs: u64) -> PassLimits {
    PassLimits::background(Instant::now() + Duration::from_secs(secs))
}

#[test]
fn a_settled_group_is_submitted_before_eager_uploads_run_out_of_time() {
    let r = Rig::new();
    // Breakfast is over (settled); lunch is still being photographed: seven photos in the last minutes. Every
    // upload takes a second: all eight would not fit before the deadline.
    r.photo("food_a1.jpg", 60);
    for i in 0..7 {
        r.photo(&format!("food_l{i}.jpg"), 8 - i);
    }
    r.backend
        .with(|s| s.delay.insert("UploadPhoto", Duration::from_secs(1)));
    let started = Instant::now();
    let rep = r.pass_with(PassLimits {
        max_uploads: 20,
        ..background_limits(8)
    });
    // Breakfast went out right after its own upload; lunch's eager uploads stopped early enough for the submits.
    assert_eq!(rep.submitted, 1, "{rep:?}");
    assert_eq!(rep.stop, Some(StopReason::Deadline));
    // How many of lunch's uploads fit depends on the machine; never all of them.
    assert!(rep.uploaded >= 1 && rep.uploaded <= 5, "{rep:?}");
    assert_eq!(rep.waiting, 7);
    assert!(
        started.elapsed() < Duration::from_secs(13),
        "{:?}",
        started.elapsed()
    );
    let submits = r.backend.with(|s| s.submits.clone());
    assert_eq!(
        submits[0].photo_keys,
        vec![format!("k/{}", r.photo_id("food_a1.jpg"))]
    );
    assert_eq!(r.store.load::<GroupDrafts>().groups.len(), 1);
}

#[test]
fn a_stuck_submit_or_scan_is_cut_by_the_deadline() {
    let r = Rig::new();
    breakfast(&r);
    r.backend.set_hang("SubmitPhotoGroup", true);
    let started = Instant::now();
    let rep = r.pass_with(background_limits(6));
    assert_eq!(rep.stop, Some(StopReason::Deadline));
    // Breakfast's two photos went up, then its submit hung until the deadline cut it.
    assert_eq!((rep.uploaded, rep.submitted), (2, 0));
    // Unbounded it would wait forever. (The whole suite shares one small runtime whose workers also do the
    // fixtures' file I/O: timers can fire late, hence the margin over the 6 s.)
    assert!(
        started.elapsed() < Duration::from_secs(11),
        "{:?}",
        started.elapsed()
    );
    // Nothing was recorded for the cut submit: the next pass submits with the same id.
    assert!(r.store.load::<GroupDrafts>().groups.is_empty());
    r.backend.set_hang("SubmitPhotoGroup", false);
    let rep = r.pass();
    assert_eq!(rep.submitted, 2);

    // A platform scan that never answers is cut too; the cursor stays where it was.
    let mut parts = fake::parts(r.dir.path(), "http://127.0.0.1:1");
    parts.platform.photos = Arc::new(StuckScan(parts.photos.clone()));
    let pipe = PhotoPipeline::new(
        parts.platform.clone(),
        r.store.clone(),
        Arc::new(r.backend.clone()),
        &AppInfo {
            installation_id: "inst-1".into(),
            timezone: "Europe/Berlin".into(),
            ..Default::default()
        },
    );
    let cursor = r.store.load::<ScanCursor>();
    let started = Instant::now();
    let rep = block_on(async move { pipe.run_pass(background_limits(3)).await });
    assert_eq!(rep.stop, Some(StopReason::Deadline));
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(r.store.load::<ScanCursor>(), cursor);
}

#[test]
fn background_passes_scan_smaller_pages() {
    let r = Rig::new();
    for i in 0..60 {
        r.photo(&format!("other_{i}.jpg"), 30);
    }
    // One page of a background pass is fifty assets; the foreground reads two hundred at a time.
    let rep = r.pass_with(PassLimits {
        max_scan_pages: 1,
        ..background_limits(30)
    });
    assert_eq!(rep.scanned, BACKGROUND_SCAN_PAGE as usize);
    assert_eq!(r.store.load::<ScanCursor>().last_complete_ms, 0);
    let rep = r.pass();
    assert_eq!(rep.scanned, 10);
    assert!(r.store.load::<ScanCursor>().last_complete_ms > 0);
}

#[test]
fn a_timed_out_upload_is_offline_not_a_failed_attempt() {
    let r = Rig::new();
    breakfast(&r);
    for _ in 0..12 {
        // tonic's own deadline arrives as CANCELLED "Timeout expired".
        r.backend.fail_next(
            "UploadPhoto",
            ApiError::from_status(&tonic::Status::cancelled("Timeout expired")),
        );
        let rep = r.pass();
        assert_eq!(rep.stop, Some(StopReason::Offline));
    }
    let q = r.store.load::<PhotoQueue>();
    assert!(
        q.photos.iter().all(|p| p.attempts == 0 && !p.failed),
        "{q:?}"
    );
    assert!(q.done.is_empty());
    let rep = r.pass();
    assert_eq!((rep.uploaded, rep.submitted, rep.stop), (4, 2, None));
}

fn picked(r: &Rig, names: &[&str]) -> std::path::PathBuf {
    let pick = r.dir.path().join("photos/pick");
    std::fs::create_dir_all(&pick).unwrap();
    for n in names {
        write_jpeg(&pick.join(n), 40, 30);
    }
    pick
}

#[test]
fn one_refused_image_does_not_block_a_manual_submission() {
    let r = Rig::new();
    r.store
        .update::<Settings, _>(|s| s.auto_import.enabled = false)
        .unwrap();
    picked(&r, &["a_plate.jpg", "b_glass.jpg"]);
    r.backend.fail_next(
        "UploadPhoto",
        err(
            Code::InvalidArgument,
            pb::Reason::Unspecified,
            "Это не похоже на картинку",
        ),
    );
    let d = block_on({
        let p = r.pipe.clone();
        async move { p.pick(5, String::new()).await }
    })
    .unwrap()
    .unwrap();
    assert_eq!(
        d.draft.photos.len(),
        1,
        "the other image still became the draft"
    );
    assert!(r.store.load::<PhotoQueue>().manual.is_empty());
    assert_eq!(
        std::fs::read_dir(r.dir.path().join("cache/export"))
            .unwrap()
            .count(),
        0,
        "both files are gone, the refused one too"
    );

    // Every image refused: the server's reason, and nothing stays queued.
    std::fs::remove_dir_all(r.dir.path().join("photos/pick")).unwrap();
    picked(&r, &["c_only.jpg"]);
    r.backend.fail_next(
        "UploadPhoto",
        err(
            Code::InvalidArgument,
            pb::Reason::Unspecified,
            "Это не похоже на картинку",
        ),
    );
    let e = block_on({
        let p = r.pipe.clone();
        async move { p.pick(5, String::new()).await }
    })
    .unwrap_err();
    assert!(
        matches!(&e, CaptureError::Api(a) if a.code == Code::InvalidArgument),
        "{e:?}"
    );
    assert!(r.store.load::<PhotoQueue>().manual.is_empty());
}

#[test]
fn an_offline_manual_job_counts_no_attempts() {
    let r = Rig::new();
    r.store
        .update::<Settings, _>(|s| s.auto_import.enabled = false)
        .unwrap();
    picked(&r, &["plate.jpg"]);
    r.backend.fail_next(
        "UploadPhoto",
        err(Code::Unavailable, pb::Reason::Unspecified, "Нет связи"),
    );
    let e = block_on({
        let p = r.pipe.clone();
        async move { p.pick(1, String::new()).await }
    })
    .unwrap_err();
    assert!(matches!(&e, CaptureError::Api(a) if a.is_offline()));
    let job = r.store.load::<PhotoQueue>().manual[0].clone();
    assert_eq!(job.attempts, 0);
    assert!(job.next_try_ms > T0);
    // A server error counts.
    r.advance(2);
    r.backend.fail_next(
        "UploadPhoto",
        err(Code::Internal, pb::Reason::Unspecified, "Ошибка сервера"),
    );
    r.pass();
    assert_eq!(r.store.load::<PhotoQueue>().manual[0].attempts, 1);
    r.advance(5);
    assert_eq!(r.pass().manual_done, 1);
}

#[test]
fn local_groups_show_what_waits_and_send_now_submits_a_collecting_meal() {
    let r = Rig::new();
    breakfast(&r);
    r.pass();
    // Breakfast and the receipt went out; the snack 5 minutes ago is still collecting.
    let local = r.pipe.local_groups();
    assert_eq!(local.len(), 1);
    let snack = &local[0];
    assert_eq!(snack.asset_ids, vec!["food_b1.jpg"]);
    assert_eq!(snack.kind, AssetKind::Food);
    assert!(!snack.settled);
    assert_eq!(snack.uploaded, 1, "uploaded ahead while it grows");
    assert_eq!(snack.id, derive_id("group", "inst-1", "food_b1.jpg"));
    assert_eq!(snack.settles_at_ms(), T0 - 5 * M + SETTLE_MS);
    assert!(snack.last_error.is_empty() && snack.retry_at_ms.is_none());

    // «Отправить»: no more waiting, submitted by this pass.
    let rep = block_on({
        let (p, id) = (r.pipe.clone(), snack.id.clone());
        async move { p.submit_now(&id).await }
    });
    assert_eq!(rep.submitted, 1);
    assert!(r.pipe.local_groups().is_empty());
    let last = r.backend.with(|s| s.submits.last().cloned().unwrap());
    assert_eq!(last.client_group_id, snack.id);
    // An unknown group is harmless.
    let rep = block_on({
        let p = r.pipe.clone();
        async move { p.submit_now("nope").await }
    });
    assert_eq!(rep.submitted, 0);
}

#[test]
fn retry_now_drops_the_backoff_of_what_waits_for_the_network() {
    let r = Rig::new();
    r.photo("food_a1.jpg", 60);
    // The server refuses for a moment (not offline: a retried failure backs the photo off).
    r.backend.fail_next(
        "UploadPhoto",
        err(Code::Internal, pb::Reason::Unspecified, "Ошибка сервера"),
    );
    let rep = r.pass();
    assert_eq!(rep.submitted, 0);
    let local = r.pipe.local_groups();
    assert_eq!(local.len(), 1);
    assert!(local[0].settled);
    assert_eq!(local[0].last_error, "Ошибка сервера");
    assert!(local[0].retry_at_ms.is_some_and(|t| t > T0));
    // A plain pass waits for the backoff; «Повторить» does not.
    assert_eq!(r.pass().submitted, 0);
    let rep = block_on({
        let p = r.pipe.clone();
        async move { p.retry_now().await }
    });
    assert_eq!((rep.uploaded, rep.submitted), (1, 1));
    assert!(r.pipe.local_groups().is_empty());
}

#[test]
fn a_group_removed_by_hand_never_goes_out() {
    let r = Rig::new();
    breakfast(&r);
    // No consent yet: the photos are found, grouped and wait on the phone.
    r.backend.fail_next(
        "UploadPhoto",
        err(
            Code::FailedPrecondition,
            pb::Reason::ConsentRequired,
            "Нужно согласие",
        ),
    );
    assert_eq!(r.pass().stop, Some(StopReason::ConsentRequired));
    let local = r.pipe.local_groups();
    let meal = local
        .iter()
        .find(|g| g.asset_ids == ["food_a1.jpg", "food_a2.jpg"])
        .unwrap()
        .clone();
    assert!(meal.settled && !meal.id.is_empty());
    // «Удалить черновик» on its card.
    assert_eq!(r.pipe.drop_group(&meal.id, &meal.asset_ids), 2);
    assert!(r.pipe.local_groups().iter().all(|g| g.id != meal.id));
    assert_eq!(r.pipe.drop_group(&meal.id, &meal.asset_ids), 0, "gone");
    // The next passes send the rest, never these two; a rescan from the start does not bring them back.
    r.pass();
    r.store.remove::<ScanCursor>().unwrap();
    r.advance(30);
    r.pass();
    let sent: Vec<String> = r.backend.with(|s| {
        s.upload_requests
            .iter()
            .map(|u| u.client_photo_id.clone())
            .collect()
    });
    assert!(!sent.contains(&r.photo_id("food_a1.jpg")), "{sent:?}");
    assert!(!sent.contains(&r.photo_id("food_a2.jpg")));
    assert!(sent.contains(&r.photo_id("receipt_r1.jpg")));
    let submitted = r.backend.with(|s| s.submits.len());
    assert_eq!(submitted, 2, "the receipt and the snack");
    let q = r.store.load::<PhotoQueue>();
    assert!(q.done.contains_key("food_a1.jpg") && q.done.contains_key("food_a2.jpg"));
}

#[test]
fn photos_not_grouped_yet_are_removed_by_their_ids() {
    let r = Rig::new();
    r.store
        .update::<PhotoQueue, _>(|q| {
            for id in ["x1", "x2", "y1"] {
                q.photos.push(QueuedPhoto {
                    asset_id: id.into(),
                    taken_ms: T0 - 60 * M,
                    ..Default::default()
                });
            }
        })
        .unwrap();
    assert_eq!(r.pipe.drop_group("", &["x1".into(), "x2".into()]), 2);
    let q = r.store.load::<PhotoQueue>();
    assert_eq!(
        q.photos
            .iter()
            .map(|p| p.asset_id.as_str())
            .collect::<Vec<_>>(),
        vec!["y1"]
    );
    assert!(q.done.contains_key("x1"));
}

#[test]
fn a_manual_job_removed_by_hand_goes_with_its_files() {
    let r = Rig::new();
    r.store
        .update::<Settings, _>(|s| s.auto_import.enabled = false)
        .unwrap();
    picked(&r, &["plate.jpg"]);
    r.backend.fail_next(
        "UploadPhoto",
        err(Code::Unavailable, pb::Reason::Unspecified, "Нет связи"),
    );
    let e = block_on({
        let p = r.pipe.clone();
        async move { p.pick(1, String::new()).await }
    })
    .unwrap_err();
    assert!(matches!(&e, CaptureError::Api(a) if a.is_offline()));
    let job = r.store.load::<PhotoQueue>().manual[0].clone();
    let file = job.items[0].path.clone();
    assert!(file.exists());
    assert!(r.pipe.drop_manual(&job.client_group_id));
    assert!(r.store.load::<PhotoQueue>().manual.is_empty());
    assert!(!file.exists());
    assert!(!r.pipe.drop_manual(&job.client_group_id), "already gone");
    r.advance(10);
    r.pass();
    assert_eq!(r.backend.with(|s| s.submits.len()), 0);
}

#[test]
fn draft_notes_write_the_group_map_only_when_it_changes() {
    let r = Rig::new();
    breakfast(&r);
    let rep = r.pass();
    let d = rep.drafts[0].clone();
    let path = r.store.path_of("group_drafts");
    let written = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    // The same draft again (every WatchDrafts snapshot repeats it): nothing is written.
    r.pipe.note_drafts(&[d.clone(), d.clone()]);
    r.pipe.note_open_drafts(&rep.drafts, false);
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        written
    );
    // A new version is.
    let mut next = d.clone();
    next.version += 1;
    next.status = pb::DraftStatus::Ready as i32;
    r.pipe.note_drafts(&[next.clone()]);
    let g = r
        .store
        .load::<GroupDrafts>()
        .groups
        .into_values()
        .find(|g| g.draft_id == d.id)
        .unwrap();
    assert_eq!((g.draft_version, g.status), (next.version, next.status));
    // A complete list without it closes its group, once.
    r.pipe.note_open_drafts(&[], true);
    assert!(
        r.store
            .load::<GroupDrafts>()
            .groups
            .values()
            .all(|g| !g.is_open())
    );
    let closed = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    r.pipe.note_open_drafts(&[], true);
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        closed
    );
}

#[test]
fn photos_by_hand_with_a_capture_time_join_the_draft_of_their_meal() {
    let r = Rig::new();
    r.store
        .update::<Settings, _>(|s| s.auto_import.enabled = false)
        .unwrap();
    // A shared file without EXIF has no capture time: it never asks to join.
    let shared = r.dir.path().join("shared.png");
    image::ImageBuffer::from_pixel(10, 10, image::Rgb([1u8, 2, 3]))
        .save(&shared)
        .unwrap();
    let first = block_on({
        let (p, f) = (r.pipe.clone(), shared.clone());
        async move { p.share(vec![f], String::new()).await }
    })
    .unwrap();
    assert!(!first.joined);
    assert!(!r.backend.with(|s| s.submits.last().unwrap().join_nearby));

    // A lunch draft with a photo of 13:05; the camera's shot of 13:20 joins it.
    let at = |h: i8, m: i8| {
        jiff::civil::date(2026, 12, 26)
            .at(h, m, 0, 0)
            .to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp()
            .as_millisecond()
    };
    r.backend.with(|s| {
        s.drafts.insert(
            7,
            pb::Draft {
                id: 7,
                version: 3,
                status: pb::DraftStatus::Ready as i32,
                photos: vec![pb::Photo {
                    key: "lunch".into(),
                    taken_at: Some(crate::time::to_proto(at(13, 5))),
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
    });
    let images = |ms: Option<i64>| {
        let f = r.dir.path().join(format!("cam-{}.jpg", ms.unwrap_or(0)));
        write_jpeg(&f, 40, 30);
        vec![ExportedImage {
            path: f,
            width: 40,
            height: 30,
            bytes: 0,
            taken_ms: ms,
        }]
    };
    let sent = block_on({
        let (p, im) = (r.pipe.clone(), images(Some(at(13, 20))));
        async move {
            p.submit_images(im, pb::DraftOrigin::Camera, String::new())
                .await
        }
    })
    .unwrap();
    assert!(sent.joined);
    assert_eq!(sent.draft.id, 7);
    assert_eq!(sent.draft.joins.len(), 1);
    assert_eq!(sent.draft.joins[0].client_group_id, sent.group_id);
    assert!(r.backend.with(|s| s.submits.last().unwrap().join_nearby));

    // A picked photo without its library date never asks; one of 16:00 is too far and makes its own draft.
    assert!(!joins_nearby(pb::DraftOrigin::Gallery, &images(None)));
    assert!(!joins_nearby(pb::DraftOrigin::Auto, &images(Some(1))));
    let far = block_on({
        let (p, im) = (r.pipe.clone(), images(Some(at(16, 0))));
        async move {
            p.submit_images(im, pb::DraftOrigin::Gallery, String::new())
                .await
        }
    })
    .unwrap();
    assert!(!far.joined);
    assert_ne!(far.draft.id, 7);
}
