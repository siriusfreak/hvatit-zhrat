//! Against a local `foodbot api` with `HZ_AUTH=off HZ_FAKE_AGENT=1`:
//!
//! ```sh
//! HZ_TEST_SERVER=http://127.0.0.1:9090 cargo test -p hz-core --test live -- --nocapture
//! ```
//!
//! Skipped when `HZ_TEST_SERVER` is not set. Uses only the public API, the way the shells do: the desktop fake
//! platform, a `Core`, the session, the photo loop, WatchDrafts, «Записать все», Health.
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use hz_core::{
    Core, SyncReason,
    api::DraftEvent,
    pb,
    rt::block_on,
    storage::{AutoImport, HealthSettings},
    time::{DAY_MS, MINUTE_MS, now_ms},
};

fn server() -> Option<String> {
    std::env::var("HZ_TEST_SERVER")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[test]
fn against_a_local_foodbot_api() {
    let Some(server) = server() else {
        eprintln!("HZ_TEST_SERVER is not set: the live test is skipped");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("photos")).unwrap();
    let parts = hz_core::fake::parts(dir.path(), server.clone());
    let core = block_on({
        let p = parts.platform.clone();
        async move { Core::new(p).await }
    })
    .expect("core");

    // A development server: no login, the dev user is approved.
    let v = block_on({
        let s = core.session.clone();
        async move { s.restore().await }
    });
    assert!(!v.auth_enabled, "{v:?}");
    let hz_core::auth::SessionState::SignedIn { me } = &v.state else {
        panic!("not signed in: {v:?}")
    };
    let info = v.server_info.clone().expect("GetServerInfo");
    eprintln!(
        "server {} (api {}), me {} tz {}",
        info.server_version, info.api_revision, me.user_id, me.timezone
    );
    assert!(!v.update_required);

    // Consent to AI on photos (CaptureService refuses photos without it).
    let me = block_on({
        let api = core.api.clone();
        async move {
            api.unary(
                pb::SetConsentRequest { ai_photos: true },
                |c, r| async move { c.account().set_consent(r).await },
            )
            .await
        }
    })
    .expect("SetConsent")
    .me
    .expect("me");
    assert!(me.ai_consent);

    // Errors: a message for people in the person's language (English or Russian) and the code.
    let nf = block_on({
        let api = core.api.clone();
        async move {
            api.unary(
                pb::GetDraftRequest { draft_id: i64::MAX },
                |c, r| async move { c.capture().get_draft(r).await },
            )
            .await
        }
    })
    .unwrap_err();
    eprintln!(
        "GetDraft(max) → {:?} {:?} «{}»",
        nf.code, nf.reason, nf.message
    );
    assert_eq!(nf.code, tonic::Code::NotFound);
    assert!(nf.human && !nf.message.trim().is_empty(), "{nf:?}");

    // WatchDrafts: the snapshot is complete with Synced.
    let mut watch = core.api.watch_drafts();
    let synced = block_on(async move {
        let started = Instant::now();
        let mut seen = Vec::new();
        while started.elapsed() < Duration::from_secs(15) {
            match tokio::time::timeout(Duration::from_secs(15), watch.next()).await {
                Ok(Some(ev)) => {
                    let done = matches!(ev, DraftEvent::Synced { .. });
                    seen.push(ev);
                    if done {
                        return (watch, seen);
                    }
                }
                _ => break,
            }
        }
        panic!("no Synced from WatchDrafts: {seen:?}");
    });
    let (mut watch, seen) = synced;
    assert_eq!(seen.first(), Some(&DraftEvent::Connected));

    // The photo loop: a plate photographed an hour ago.
    let photo = dir.path().join("photos/food_live.jpg");
    image::ImageBuffer::from_fn(320, 240, |x, y| {
        image::Rgb([(x % 255) as u8, (y % 255) as u8, 80u8])
    })
    .save(&photo)
    .unwrap();
    let taken = now_ms() - 60 * MINUTE_MS;
    std::fs::write(
        photo.with_extension("json"),
        format!(r#"{{"taken_ms": {taken}, "added_ms": {}}}"#, now_ms()),
    )
    .unwrap();
    core.update_settings(|s| {
        s.auto_import = AutoImport {
            enabled: true,
            enabled_at_ms: now_ms() - DAY_MS,
            since_ms: now_ms() - DAY_MS,
        }
    })
    .unwrap();
    // A background run, as on a phone after the picture was taken (it announces what is ready).
    let rep = block_on({
        let c = core.clone();
        async move { c.sync(SyncReason::Background).await }
    });
    eprintln!("sync: {:?}", rep.photos);
    let p = rep.photos.clone().expect("photo pass");
    assert_eq!((p.kept, p.uploaded, p.submitted), (1, 1, 1), "{p:?}");
    let draft = p.drafts[0].clone();
    assert_eq!(draft.origin, pb::DraftOrigin::Auto as i32);
    assert_eq!(draft.photos.len(), 1);
    assert!(rep.reminders.is_some(), "{rep:?}");
    assert!(rep.scheduled_next);

    // The fake agent fills it in; WatchDrafts tells.
    let ready = block_on(async move {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(40) {
            match tokio::time::timeout(Duration::from_secs(40), watch.next()).await {
                Ok(Some(DraftEvent::Draft { draft: d, .. })) if d.id == draft.id => {
                    let st =
                        pb::DraftStatus::try_from(d.status).unwrap_or(pb::DraftStatus::Unspecified);
                    eprintln!("watch: draft {} {:?} v{}", d.id, st, d.version);
                    if !matches!(st, pb::DraftStatus::Queued | pb::DraftStatus::Processing) {
                        return *d;
                    }
                }
                Ok(Some(_)) => {}
                _ => break,
            }
        }
        panic!("the draft did not get ready");
    });
    eprintln!(
        "ready: status {:?} confident {} proposal {:?}",
        pb::DraftStatus::try_from(ready.status),
        ready.confident,
        ready.proposal.as_ref().map(|m| &m.description)
    );

    // Submitting the same group again is idempotent.
    let again = block_on({
        let (b, d) = (core.backend.clone(), ready.clone());
        async move {
            b.submit_photo_group(pb::SubmitPhotoGroupRequest {
                client_group_id: d.client_group_id.clone(),
                photo_keys: d.photos.iter().map(|p| p.key.clone()).collect(),
                caption: String::new(),
                origin: pb::DraftOrigin::Auto as i32,
                hint: pb::PhotoHint::Food as i32,
                join_nearby: false,
            })
            .await
        }
    })
    .expect("SubmitPhotoGroup again");
    assert!(again.duplicate);
    assert_eq!(again.draft.map(|d| d.id), Some(ready.id));

    // «Нашлось на фото»: the run that saw it ready announced it (the fake agent may be done within the first run),
    // naming it at its version for «Записать все».
    let bg = block_on({
        let c = core.clone();
        async move { c.sync(SyncReason::Background).await }
    });
    eprintln!(
        "background: notified {:?} then {:?}",
        rep.notified, bg.notified
    );
    assert!(
        rep.notified.contains(&ready.id) || bg.notified.contains(&ready.id),
        "{rep:?} {bg:?}"
    );
    let shown = parts
        .notifier
        .snapshot()
        .shown
        .last()
        .cloned()
        .expect("a notification");
    eprintln!(
        "shown: {} / {} / {}",
        shown.title, shown.body, shown.payload
    );
    assert_eq!(shown.title, hz_core::background::found_title());
    let confirmable = hz_core::background::confirmable(&ready);
    let named = hz_core::reminders::named_drafts(&shown.payload);
    let this = pb::DraftRef {
        draft_id: ready.id,
        version: ready.version,
    };
    // (Drafts of earlier runs against the same database may be named next to it.)
    assert_eq!(named.contains(&this), confirmable, "{named:?}");

    // «Записать все» from that notification, then the meal goes to Health.
    let a = block_on({
        let (c, payload) = (core.clone(), shown.payload.clone());
        async move { c.confirm_notification(&payload).await }
    });
    eprintln!("confirm_all: {a:?}");
    let after = block_on({
        let api = core.api.clone();
        async move {
            api.unary(
                pb::GetDraftRequest { draft_id: ready.id },
                |c, r| async move { c.capture().get_draft(r).await },
            )
            .await
        }
    })
    .expect("GetDraft")
    .draft
    .expect("draft");
    let confirmed = after.status == pb::DraftStatus::Confirmed as i32;
    assert_eq!(confirmed, confirmable, "{after:?}");
    assert!(a.confirmed >= usize::from(confirmable), "{a:?}");
    if a.confirmed > 0 {
        core.update_settings(|s| s.health.write_meals = true)
            .unwrap();
        let h = block_on({
            let c = core.clone();
            async move { c.health.run(None).await }
        });
        eprintln!("health: {h:?}");
        assert!(h.meals_written >= 1, "{h:?}");
        assert!(
            parts
                .health
                .snapshot()
                .meals
                .keys()
                .any(|k| k.starts_with("hvatit:meal:"))
        );

        // A meal of months ago (a Telegram diary) reaches Health too: writing switched on writes the whole diary.
        let sid = parts
            .health
            .snapshot()
            .meals
            .keys()
            .find(|k| k.starts_with("hvatit:meal:"))
            .cloned()
            .unwrap();
        let meal_id = hz_core::health::meal_id_of(&sid).unwrap();
        let months_ago = (now_ms() - 120 * DAY_MS) / 1000 * 1000;
        block_on({
            let api = core.api.clone();
            async move {
                api.unary(
                    pb::UpdateMealRequest {
                        meal_id,
                        eaten_at: Some(hz_core::time::to_proto(months_ago)),
                        ..Default::default()
                    },
                    |c, r| async move { c.diary().update_meal(r).await },
                )
                .await
            }
        })
        .expect("UpdateMeal");
        for on in [false, true] {
            block_on({
                let h = core.health.clone();
                async move {
                    h.apply_settings(HealthSettings {
                        write_meals: on,
                        ..Default::default()
                    })
                    .await
                }
            })
            .expect("health settings");
        }
        let h = block_on({
            let c = core.clone();
            async move { c.health.run(None).await }
        });
        eprintln!("health, whole diary: {h:?}");
        assert!(!h.catching_up && h.stopped.is_none(), "{h:?}");
        let written = parts.health.snapshot().meals[&sid].clone();
        assert_eq!(
            written.at_ms, months_ago,
            "the meal of 120 days ago is in Health at its time"
        );
    } else {
        eprintln!("the fake agent's draft is not confirmable at once: «Записать все» left it");
    }
}
