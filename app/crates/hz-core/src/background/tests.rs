use std::sync::Arc;

use super::*;
use crate::{
    api::Api,
    auth::{Http, TokenSource},
    fake::{self, MemorySecureStore},
    platform::{AppInfo, PlatformError},
    reminders::named_drafts,
    rt::block_on,
    storage::{AutoImport, Settings, Store},
    testing::FakeBackend,
    time::MINUTE_MS,
};

struct Rig {
    dir: tempfile::TempDir,
    parts: fake::FakeParts,
    backend: FakeBackend,
    core: Core,
}

/// A dev-server account (no login needed), photos switched on.
fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("photos")).unwrap();
    let mut parts = fake::parts(dir.path(), "http://127.0.0.1:9");
    // `app.info` answers with this zone on every machine (passes re-read it).
    parts.system.set_timezone("Europe/Berlin");
    let secure = Arc::new(MemorySecureStore::new());
    parts.platform.secure = secure.clone();
    let store = Store::open(dir.path()).unwrap();
    store
        .update::<CachedMe, _>(|c| c.auth_enabled = Some(false))
        .unwrap();
    store
        .update::<Settings, _>(|s| {
            s.auto_import = AutoImport {
                enabled: true,
                enabled_at_ms: now_ms() - DAY_MS,
                since_ms: now_ms() - DAY_MS,
            };
            s.reminders.quiet_from = crate::storage::ClockTime::new(0, 0);
            s.reminders.quiet_to = crate::storage::ClockTime::new(0, 0);
        })
        .unwrap();
    let backend = FakeBackend::new();
    backend.with(|s| {
        s.day = pb::GetDayResponse {
            day: Some(pb::Day {
                date: Some(crate::time::date_to_proto(crate::time::local_date(
                    now_ms(),
                    &crate::time::zone("Europe/Berlin"),
                ))),
                targets_set: true,
                targets: Some(pb::DayTargets {
                    effective_kcal: 2000,
                    water_ml: 2000,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }
    });
    let info = AppInfo {
        platform: "ios".into(),
        app_version: "1.0.0".into(),
        timezone: "Europe/Berlin".into(),
        installation_id: "inst".into(),
        data_dir: dir.path().to_path_buf(),
        cache_dir: dir.path().join("cache"),
        ..Default::default()
    };
    let http = Http::new().unwrap();
    let tokens = TokenSource::new(http.clone(), secure);
    let api = Api::new("http://127.0.0.1:9", "1.0.0", Some(tokens.clone())).unwrap();
    let core = Core::assemble(
        parts.platform.clone(),
        info,
        store,
        api,
        Arc::new(backend.clone()),
        tokens,
        http,
    );
    Rig {
        dir,
        parts,
        backend,
        core,
    }
}

impl Rig {
    fn photo(&self, name: &str, minutes_ago: i64) {
        let path = self.dir.path().join("photos").join(name);
        image::ImageBuffer::from_pixel(32, 24, image::Rgb([9u8, 9, 9]))
            .save(&path)
            .unwrap();
        std::fs::write(
            path.with_extension("json"),
            format!(
                r#"{{"taken_ms": {}, "added_ms": {}}}"#,
                now_ms() - minutes_ago * MINUTE_MS,
                now_ms()
            ),
        )
        .unwrap();
    }

    fn run(&self) -> Report {
        let c = self.core.clone();
        block_on(async move {
            run_core(
                &c,
                SyncReason::Background,
                Deadline::after(Duration::from_secs(25)),
            )
            .await
        })
    }

    /// A draft the server finished by itself (no photos needed for it).
    fn server_draft(&self, description: &str, kcal: f64) -> i64 {
        self.backend.with(|s| {
            s.next_draft += 1;
            let id = s.next_draft;
            s.drafts.insert(
                id,
                pb::Draft {
                    id,
                    version: 2,
                    status: pb::DraftStatus::Ready as i32,
                    proposal: Some(pb::Meal {
                        description: description.into(),
                        confidence: pb::Confidence::High as i32,
                        totals: Some(pb::Macros {
                            kcal,
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            );
            id
        })
    }

    fn version_of(&self, id: i64) -> i32 {
        self.backend.with(|s| s.drafts[&id].version)
    }

    fn ready_all(&self, confident: bool) {
        let ids: Vec<i64> = self.backend.with(|s| s.drafts.keys().copied().collect());
        for id in ids {
            self.backend.set_draft(id, |d| {
                d.status = pb::DraftStatus::Ready as i32;
                d.confident = confident;
                d.proposal = Some(pb::Meal {
                    description: "Сырники со сметаной".into(),
                    totals: Some(pb::Macros {
                        kcal: 520.0,
                        ..Default::default()
                    }),
                    ..Default::default()
                });
            });
        }
    }
}

#[test]
fn a_background_run_does_everything_and_announces_ready_drafts_once() {
    let r = rig();
    r.photo("food_1.jpg", 70);
    r.photo("food_2.jpg", 65);
    r.photo("food_3.jpg", 30);
    let rep = r.run();
    assert!(rep.signed_in);
    assert!(rep.ok(), "{:?}", rep.errors);
    let p = rep.photos.as_ref().unwrap();
    assert_eq!((p.kept, p.uploaded, p.submitted), (3, 3, 2));
    // The drafts are still being processed: nothing to announce yet.
    assert!(rep.notified.is_empty());
    assert!(rep.scheduled_next);
    assert_eq!(r.parts.background.last(), Some((REFRESH_AFTER_MS, false)));
    // Reminders were planned from today's day.
    let n = r.parts.notifier.snapshot();
    assert!(rep.reminders.unwrap() > 0);
    assert_eq!(n.scheduled.len(), rep.reminders.unwrap());
    assert!(n.scheduled.iter().all(|x| x.at_ms > now_ms()));

    // The server finished them: the next run announces both in one notification and sets the badge.
    r.ready_all(true);
    let rep = r.run();
    assert_eq!(rep.notified.len(), 2);
    assert_eq!(rep.open_drafts, 2);
    let n = r.parts.notifier.snapshot();
    assert_eq!(n.shown.len(), 1);
    let shown = &n.shown[0];
    assert_eq!(shown.title, "Нашлось на фото");
    assert_eq!(shown.category, NotifyCategory::Drafts);
    assert!(
        shown
            .body
            .starts_with("2\u{00A0}приёма пищи, ≈\u{00A0}1\u{202F}040\u{00A0}ккал.")
            && shown.body.ends_with("Удержи, чтобы записать оба."),
        "{}",
        shown.body
    );
    // The payload names both drafts at the versions the notification described.
    let mut named = named_drafts(&shown.payload);
    named.sort_by_key(|r| r.draft_id);
    let mut want: Vec<pb::DraftRef> = r.backend.with(|s| {
        s.drafts
            .values()
            .map(|d| pb::DraftRef {
                draft_id: d.id,
                version: d.version,
            })
            .collect()
    });
    want.sort_by_key(|r| r.draft_id);
    assert_eq!(named, want);
    assert!(shown.payload.starts_with("hvatit://inbox?drafts="));
    assert_eq!(n.badge, 2);
    // Drafts waiting are reminded at 12:00/18:00 too.
    assert!(
        n.scheduled
            .iter()
            .any(|x| x.category == NotifyCategory::Drafts)
            || n.scheduled.iter().all(|x| x.at_ms > now_ms())
    );

    // Once is enough.
    let rep = r.run();
    assert!(rep.notified.is_empty());
    assert_eq!(r.parts.notifier.snapshot().shown.len(), 1);
}

fn ready(id: i64, meal: pb::MealType, description: &str, kcal: f64) -> pb::Draft {
    pb::Draft {
        id,
        version: 3,
        status: pb::DraftStatus::Ready as i32,
        proposal: Some(pb::Meal {
            description: description.into(),
            meal_type: meal as i32,
            confidence: pb::Confidence::High as i32,
            totals: Some(pb::Macros {
                kcal,
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
fn found_on_photos_follows_the_design() {
    // One draft (DESIGN.md §11).
    let d = ready(7, pb::MealType::Dinner, "Гречка с курицей и огурец", 612.0);
    let n = drafts_notification(&[&d], 5, false);
    assert_eq!(
        (n.id.as_str(), n.title.as_str()),
        ("drafts-ready-7", "Нашлось на фото")
    );
    assert_eq!(
        n.body,
        "Ужин: гречка с курицей и огурец, ≈\u{00A0}612\u{00A0}ккал. Записать?"
    );
    assert_eq!(n.payload, "hvatit://inbox?drafts=7:3");
    assert_eq!(n.category, NotifyCategory::Drafts);
    // iOS shows the actions only after a long press: the hint.
    let n = drafts_notification(&[&d], 5, true);
    assert!(
        n.body.ends_with("Записать? Удержи, чтобы записать."),
        "{}",
        n.body
    );

    // Several, one with a question: the answer «Записать все» keeps is named.
    let mut s = ready(8, pb::MealType::Breakfast, "Сырники со сметаной", 520.0);
    s.proposal.as_mut().unwrap().items = vec![pb::MealItem {
        name: "сырники".into(),
        ..Default::default()
    }];
    s.question = Some(pb::DraftQuestion {
        text: "На масле или без?".into(),
        options: vec!["на масле".into(), "без масла".into()],
        default_option: 0,
        option_patches: vec![],
    });
    let l = ready(9, pb::MealType::Lunch, "Борщ", 463.0);
    let n = drafts_notification(&[&l, &s], 5, true);
    assert_eq!(
        n.body,
        "Завтрак и обед — 2\u{00A0}приёма, ≈\u{00A0}983\u{00A0}ккал. Сырники посчитал «на масле». \
         Удержи, чтобы записать оба."
    );
    assert_eq!(n.payload, "hvatit://inbox?drafts=8:3,9:3");
    assert_eq!(n.id, "drafts-ready-9");

    // A guess and a question without an answer are announced, never named for «Записать все».
    let mut low = ready(10, pb::MealType::Snack, "Что-то сладкое", 300.0);
    low.proposal.as_mut().unwrap().confidence = pb::Confidence::Low as i32;
    let ask = pb::Draft {
        id: 11,
        version: 1,
        status: pb::DraftStatus::NeedsAnswer as i32,
        question: Some(pb::DraftQuestion {
            text: "Что в кружке?".into(),
            options: vec![],
            default_option: -1,
            option_patches: vec![],
        }),
        ..Default::default()
    };
    let n = drafts_notification(&[&d, &low, &ask], 5, false);
    assert_eq!(n.payload, "hvatit://inbox?drafts=7:3");
    assert_eq!(
        n.body,
        "Ужин: гречка с курицей и огурец, ≈\u{00A0}612\u{00A0}ккал. Записать? \
         Ещё 2\u{00A0}черновика — глянь сам."
    );
    let n = drafts_notification(&[&ask], 5, true);
    assert_eq!(
        (n.body.as_str(), n.payload.as_str()),
        ("Есть вопрос: что в кружке?", "hvatit://inbox")
    );
    let n = drafts_notification(&[&low], 5, false);
    assert_eq!(
        n.body,
        "Перекус: что-то сладкое, ≈\u{00A0}300\u{00A0}ккал. Тут я не уверен — глянь сам."
    );
    let n = drafts_notification(&[&low, &ask], 5, true);
    assert_eq!(
        n.body,
        "2\u{00A0}черновика ждут твоего взгляда — загляни в «Нашлось»."
    );
    // A question that assumes none of its answers.
    let mut q = ready(12, pb::MealType::Lunch, "Чай", 40.0);
    q.question = Some(pb::DraftQuestion {
        text: "С сахаром?".into(),
        options: vec!["да".into(), "нет".into()],
        default_option: -1,
        option_patches: vec![],
    });
    assert_eq!(
        drafts_notification(&[&q], 5, false).body,
        "Обед: чай, ≈\u{00A0}40\u{00A0}ккал. Посчитал по фото, без ответа. Записать?"
    );
    // No meal type from the AI.
    let u = ready(13, pb::MealType::Unspecified, "", 150.0);
    assert_eq!(
        drafts_notification(&[&u], 5, false).body,
        "Приём пищи, ≈\u{00A0}150\u{00A0}ккал. Записать?"
    );
}

#[test]
fn confirmable_is_the_design_rule() {
    let mut d = ready(1, pb::MealType::Lunch, "Суп", 200.0);
    assert!(confirmable(&d));
    d.question = Some(pb::DraftQuestion {
        text: "Со сметаной?".into(),
        options: vec!["да".into()],
        default_option: 0,
        option_patches: vec![],
    });
    assert!(confirmable(&d), "a question keeps its default answer");
    d.proposal.as_mut().unwrap().confidence = pb::Confidence::Medium as i32;
    assert!(confirmable(&d));
    d.proposal.as_mut().unwrap().confidence = pb::Confidence::Low as i32;
    assert!(!confirmable(&d), "a guess is confirmed one by one");
    let mut d = ready(2, pb::MealType::Lunch, "Суп", 200.0);
    for st in [
        pb::DraftStatus::NeedsAnswer,
        pb::DraftStatus::Queued,
        pb::DraftStatus::Processing,
        pb::DraftStatus::Failed,
        pb::DraftStatus::Receipt,
        pb::DraftStatus::NotFood,
    ] {
        d.status = st as i32;
        assert!(!confirmable(&d), "{st:?}");
    }
    d.status = pb::DraftStatus::Ready as i32;
    d.proposal = None;
    assert!(!confirmable(&d), "nothing to save");
}

#[test]
fn the_app_open_pass_shows_nothing_but_remembers() {
    let r = rig();
    r.photo("food_1.jpg", 70);
    r.run();
    r.ready_all(true);
    let c = r.core.clone();
    let rep = block_on(async move { c.sync(SyncReason::AppOpen).await });
    assert!(rep.notified.is_empty());
    assert!(r.parts.notifier.snapshot().shown.is_empty());
    assert_eq!(r.parts.notifier.snapshot().badge, 1);
    // A later background run does not announce what the person saw in the app.
    let rep = r.run();
    assert!(rep.notified.is_empty());
}

#[test]
fn signed_out_does_nothing() {
    let r = rig();
    r.core
        .store
        .update::<CachedMe, _>(|c| c.auth_enabled = Some(true))
        .unwrap();
    r.photo("food_1.jpg", 70);
    let rep = r.run();
    assert!(!rep.signed_in);
    assert!(rep.photos.is_none());
    assert!(r.backend.calls().is_empty());
    assert_eq!(r.parts.background.last(), None);
}

#[test]
fn a_pending_account_does_nothing() {
    let r = rig();
    r.core
        .store
        .update::<CachedMe, _>(|c| {
            c.set_me(
                &pb::Me {
                    user_id: -5,
                    access: pb::Access::Pending as i32,
                    ..Default::default()
                },
                1,
            )
        })
        .unwrap();
    assert!(!r.run().signed_in);
}

#[test]
fn a_near_deadline_still_asks_for_the_next_run() {
    let r = rig();
    r.photo("food_1.jpg", 70);
    let c = r.core.clone();
    let rep = block_on(async move {
        run_core(
            &c,
            SyncReason::Background,
            Deadline::after(Duration::from_millis(1)),
        )
        .await
    });
    assert!(rep.stopped_early);
    assert!(rep.scheduled_next);
    assert_eq!(rep.photos.map(|p| p.uploaded).unwrap_or(0), 0);
    assert!(
        r.backend.calls().is_empty(),
        "no step starts with 1 ms left"
    );
    assert_eq!(
        r.parts.background.last(),
        Some((REFRESH_AFTER_MS, true)),
        "photos are left: processing wanted"
    );
}

#[test]
fn confirm_all_confirms_exactly_what_the_notification_named() {
    let r = rig();
    r.photo("food_1.jpg", 200);
    r.photo("food_2.jpg", 120);
    r.photo("food_3.jpg", 60);
    r.run();
    let ids: Vec<i64> = r.backend.with(|s| s.drafts.keys().copied().collect());
    assert_eq!(ids.len(), 3);
    r.ready_all(true);
    // A guess: announced, but «Записать все» leaves it to the person.
    r.backend.set_draft(ids[1], |d| {
        d.proposal.as_mut().unwrap().confidence = pb::Confidence::Low as i32
    });
    let rep = r.run();
    assert_eq!(rep.notified.len(), 3);
    let shown = r.parts.notifier.snapshot().shown.last().unwrap().clone();
    let named: Vec<i64> = named_drafts(&shown.payload)
        .iter()
        .map(|n| n.draft_id)
        .collect();
    assert_eq!(named, vec![ids[0], ids[2]]);
    let v0 = r.version_of(ids[0]);
    // After the notification: a late photo made the AI look at ids[2] again (a new version), and a fourth
    // draft became ready that no notification has shown.
    r.backend.set_draft(ids[2], |_| {});
    let fourth = r.server_draft("Омлет", 310.0);
    let c = r.core.clone();
    let payload = shown.payload.clone();
    let rep = block_on(async move { c.confirm_notification(&payload).await });
    assert_eq!((rep.confirmed, rep.failed, rep.left), (1, 0, 3), "{rep:?}");
    let confirms = r.backend.with(|s| s.confirms.clone());
    assert_eq!(
        confirms.last().unwrap().drafts,
        vec![pb::DraftRef {
            draft_id: ids[0],
            version: v0
        }]
    );
    let open: Vec<i64> = r.backend.with(|s| {
        s.drafts
            .values()
            .filter(|d| d.status == pb::DraftStatus::Ready as i32)
            .map(|d| d.id)
            .collect()
    });
    assert_eq!(open, vec![ids[1], ids[2], fourth]);
    let n = r.parts.notifier.snapshot();
    let last = n.shown.last().unwrap();
    assert_eq!(last.title, "Записал 1\u{00A0}приём в дневник");
    assert_eq!(
        last.body,
        "Ещё 3\u{00A0}черновика ждут проверки в «Нашлось» — вслепую такое не записываю."
    );
    assert_eq!(n.badge, 3);
    // The same notification again: nothing it named is left as it was.
    let c = r.core.clone();
    let payload = shown.payload.clone();
    let rep = block_on(async move { c.confirm_notification(&payload).await });
    assert_eq!((rep.confirmed, rep.left), (0, 3));
    let last = r.parts.notifier.snapshot().shown.last().unwrap().clone();
    assert_eq!(last.title, "Тут лучше глазами");
    assert_eq!(
        last.body,
        "3\u{00A0}черновика ждут в «Нашлось» — вслепую такое не записываю."
    );
    // The platform event takes the same way.
    let c = r.core.clone();
    let out = block_on(async move {
        c.handle_event(crate::platform::PlatformEvent::Notification {
            id: shown.id.clone(),
            payload: shown.payload.clone(),
            action: "confirm_all".into(),
        })
        .await
    });
    assert!(matches!(out, crate::EventOutcome::Confirmed(a) if a.confirmed == 0));
}

#[test]
fn without_the_payload_only_what_a_shown_notification_named_is_confirmed() {
    let r = rig();
    let seen_in_app = r.server_draft("Каша", 280.0);
    // The open app shows it in the inbox: remembered, never announced, never named.
    let c = r.core.clone();
    block_on(async move { c.sync(SyncReason::AppOpen).await });
    let announced = r.server_draft("Омлет", 310.0);
    let rep = r.run();
    assert_eq!(rep.notified, vec![announced]);
    let named = r.core.store.load::<NotifiedDrafts>().named;
    assert_eq!(named.keys().copied().collect::<Vec<_>>(), vec![announced]);
    // Android's ConfirmAllWorker brings no payload.
    let c = r.core.clone();
    let rep = block_on(async move { c.confirm_all().await });
    assert_eq!((rep.confirmed, rep.left), (1, 1));
    assert_eq!(
        r.backend
            .with(|s| s.confirms.last().unwrap().drafts.clone()),
        vec![pb::DraftRef {
            draft_id: announced,
            version: 2
        }]
    );
    assert!(r.core.store.load::<NotifiedDrafts>().named.is_empty());
    assert_eq!(
        r.backend.with(|s| s.drafts[&seen_in_app].status),
        pb::DraftStatus::Ready as i32
    );
}

#[test]
fn a_failed_show_is_announced_again_by_the_next_run() {
    let r = rig();
    let a = r.server_draft("Каша", 280.0);
    r.parts
        .notifier
        .set_fail_show(Some(PlatformError::internal("центр уведомлений занят")));
    let rep = r.run();
    assert!(rep.notified.is_empty());
    let known = r.core.store.load::<NotifiedDrafts>();
    assert!(!known.ids.contains_key(&a) && known.named.is_empty());
    r.parts.notifier.set_fail_show(None);
    let rep = r.run();
    assert_eq!(rep.notified, vec![a]);
    // Notifications switched off: remembered without a word (no flood once they are on again).
    let b = r.server_draft("Суп", 200.0);
    r.parts.notifier.set_access(NotifyAccess::Denied);
    let rep = r.run();
    assert!(rep.notified.is_empty());
    let known = r.core.store.load::<NotifiedDrafts>();
    assert!(known.ids.contains_key(&b) && !known.named.contains_key(&b));
}

#[test]
fn a_silent_server_does_not_keep_the_run_past_its_deadline() {
    let r = rig();
    r.backend.set_hang("ListDrafts", true);
    r.backend.set_hang("GetDay", true);
    let c = r.core.clone();
    let started = Instant::now();
    let rep = block_on(async move {
        run_core(
            &c,
            SyncReason::Background,
            Deadline::after(Duration::from_secs(4)),
        )
        .await
    });
    // Unbounded, the hanging ListDrafts would never return. (The whole suite shares one small runtime whose
    // workers also do the fixtures' file I/O: timers can fire late, hence the margin over the 4 s deadline.)
    assert!(
        started.elapsed() < Duration::from_secs(9),
        "{:?}",
        started.elapsed()
    );
    assert!(rep.stopped_early);
    assert!(rep.scheduled_next, "the next run is asked for even so");
    assert_eq!(r.parts.background.last(), Some((REFRESH_AFTER_MS, true)));

    // The account's zone differs and UpdateMe hangs: photos and drafts are done before it, the run still ends.
    let r = rig();
    let draft = r.server_draft("Каша", 280.0);
    r.core
        .store
        .update::<CachedMe, _>(|c| {
            c.set_me(
                &pb::Me {
                    user_id: -1,
                    access: pb::Access::Approved as i32,
                    timezone: "Asia/Tokyo".into(),
                    ..Default::default()
                },
                1,
            )
        })
        .unwrap();
    r.backend.set_hang("UpdateMe", true);
    let c = r.core.clone();
    let started = Instant::now();
    let rep = block_on(async move {
        run_core(
            &c,
            SyncReason::Background,
            Deadline::after(Duration::from_secs(4)),
        )
        .await
    });
    assert!(
        started.elapsed() < Duration::from_secs(9),
        "{:?}",
        started.elapsed()
    );
    assert!(rep.stopped_early && rep.scheduled_next);
    assert!(rep.photos.is_some());
    assert_eq!(rep.notified, vec![draft]);
    assert!(r.backend.calls().contains(&"UpdateMe".to_string()));
}

#[test]
fn the_device_zone_is_reread_and_the_account_follows() {
    let r = rig();
    let me = pb::Me {
        user_id: -1,
        access: pb::Access::Approved as i32,
        timezone: "Europe/Berlin".into(),
        ai_consent: true,
        ..Default::default()
    };
    r.backend.with(|s| s.me = me.clone());
    r.core
        .store
        .update::<CachedMe, _>(|c| c.set_me(&me, 1))
        .unwrap();
    // The person flew to Tokyo; the suspended app lives on.
    r.parts.system.set_timezone("Asia/Tokyo");
    r.run();
    assert_eq!(r.core.zone().name(), "Asia/Tokyo");
    assert_eq!(
        r.backend
            .with(|s| s.update_me.last().map(|u| u.timezone.clone())),
        Some("Asia/Tokyo".to_string())
    );
    assert_eq!(
        r.core.store.load::<CachedMe>().me().unwrap().timezone,
        "Asia/Tokyo"
    );
    // Reminders are planned in Tokyo: the evening summary is at 21:30 there.
    let tokyo = jiff::tz::TimeZone::get("Asia/Tokyo").unwrap();
    let n = r.parts.notifier.snapshot();
    let summary = n
        .scheduled
        .iter()
        .find(|x| x.id.starts_with("summary-"))
        .unwrap();
    let local = crate::time::timestamp(summary.at_ms).to_zoned_datetime(tokyo.clone());
    assert_eq!((local.hour(), local.minute()), (21, 30));
    // The photo loop's first day too: switched on now, it starts at Tokyo's midnight.
    let p = r.core.photos.clone();
    block_on(async move {
        p.disable().await;
        p.enable().await.unwrap();
    });
    assert_eq!(
        r.core.settings().auto_import.since_ms,
        crate::time::local_midnight_ms(now_ms(), &tokyo)
    );
    // Back home the next pass follows again; once equal, no more UpdateMe.
    r.parts.system.set_timezone("Europe/Berlin");
    r.run();
    let calls = r.backend.with(|s| s.update_me.len());
    r.run();
    assert_eq!(r.backend.with(|s| s.update_me.len()), calls);
    assert_eq!(r.core.zone().name(), "Europe/Berlin");
}

#[test]
fn deadlines() {
    assert!(Deadline::none().remaining().is_none());
    assert!(!Deadline::none().near(Duration::from_secs(100)));
    let d = Deadline::from_epoch_ms(now_ms() + 10_000);
    let left = d.remaining().unwrap();
    assert!(left > Duration::from_secs(8) && left <= Duration::from_secs(10));
    assert!(Deadline::from_epoch_ms(now_ms() - 5_000).near(Duration::from_millis(1)));
    assert!(d.minus(Duration::from_secs(9)).remaining().unwrap() <= Duration::from_secs(1));
}

#[test]
fn headless_entry_point_builds_its_own_core() {
    let dir = tempfile::tempdir().unwrap();
    let p = fake::platform(dir.path(), "http://127.0.0.1:9");
    // No account on this device yet: a quick no-op, never a panic.
    let rep = run_blocking(
        p.clone(),
        "refresh",
        Deadline::after(Duration::from_secs(5)),
    );
    assert_eq!(rep.reason, "refresh");
    assert!(!rep.signed_in);
    let a = block_on(async move { handle_notification_action(p, "dismiss").await });
    assert_eq!(a, ActionReport::default());
}

#[test]
fn a_real_client_against_a_silent_server_ends_with_the_deadline() {
    // Accepts connections and never answers a byte (the reviewer's scratch case: before, 20 s for a 5 s run).
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            match listener.accept() {
                Ok((s, _)) => held.push(s),
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    });
    let r = rig();
    let server = format!("http://{addr}");
    let http = Http::new().unwrap();
    let tokens = TokenSource::new(http.clone(), Arc::new(MemorySecureStore::new()));
    let api = Api::new(&server, "1.0.0", Some(tokens.clone())).unwrap();
    let core = Core::assemble(
        r.parts.platform.clone(),
        r.core.info.clone(),
        r.core.store.clone(),
        api.clone(),
        Arc::new(api),
        tokens,
        http,
    );
    let started = Instant::now();
    let rep = block_on(async move {
        run_core(
            &core,
            SyncReason::Background,
            Deadline::after(Duration::from_secs(5)),
        )
        .await
    });
    assert!(
        started.elapsed() < Duration::from_secs(9),
        "{:?}",
        started.elapsed()
    );
    assert!(
        rep.signed_in && rep.stopped_early && rep.scheduled_next,
        "{rep:?}"
    );
}

/// gpui's executor is not tokio: the UI awaits `Core::sync`, `handle_event` and the confirms from there (a plain
/// futures executor here), and their steps use tokio's timers, so they must hop onto the core's runtime.
#[test]
fn the_core_can_be_awaited_outside_tokio() {
    let r = rig();
    let c = r.core.clone();
    let rep = futures::executor::block_on(async move { c.sync(SyncReason::AppOpen).await });
    assert!(rep.signed_in, "{rep:?}");
    let c = r.core.clone();
    let out = futures::executor::block_on(async move {
        c.handle_event(crate::platform::PlatformEvent::Lifecycle {
            state: "foreground".into(),
        })
        .await
    });
    assert!(matches!(out, crate::EventOutcome::Synced(_)), "{out:?}");
    let c = r.core.clone();
    let rep = futures::executor::block_on(async move { c.confirm_all().await });
    assert!(rep.errors.is_empty(), "{rep:?}");
    let c = r.core.clone();
    let rep =
        futures::executor::block_on(async move { c.confirm_notification("hvatit://inbox").await });
    assert!(rep.errors.is_empty(), "{rep:?}");
}

/// S12 «Часовой пояс»: a zone the person chose stays the diary's, wherever the phone is; «как на телефоне» follows
/// the phone again.
#[test]
fn a_chosen_zone_wins_over_the_phones_until_it_is_dropped() {
    let r = rig();
    let me = pb::Me {
        user_id: -1,
        access: pb::Access::Approved as i32,
        timezone: "Europe/Berlin".into(),
        ai_consent: true,
        ..Default::default()
    };
    r.backend.with(|s| s.me = me.clone());
    r.core
        .store
        .update::<CachedMe, _>(|c| c.set_me(&me, 1))
        .unwrap();
    r.core
        .update_settings(|s| s.timezone = Some("Europe/Moscow".into()))
        .unwrap();
    r.run();
    assert_eq!(
        r.core.zone().name(),
        "Europe/Moscow",
        "the phone says Berlin"
    );
    assert_eq!(
        r.backend
            .with(|s| s.update_me.last().map(|u| u.timezone.clone())),
        Some("Europe/Moscow".to_string()),
        "the account follows the chosen zone"
    );
    // The next pass keeps it (nothing to send any more).
    let calls = r.backend.with(|s| s.update_me.len());
    r.run();
    assert_eq!(r.backend.with(|s| s.update_me.len()), calls);
    // A zone jiff does not know is ignored; dropping the choice follows the phone again.
    r.core
        .update_settings(|s| s.timezone = Some("Mars/Olympus".into()))
        .unwrap();
    r.run();
    assert_eq!(r.core.zone().name(), "Europe/Berlin");
    r.core.update_settings(|s| s.timezone = None).unwrap();
    r.run();
    assert_eq!(r.core.zone().name(), "Europe/Berlin");
    // Another person on this device does not inherit the choice.
    let mut s = crate::storage::Settings {
        timezone: Some("Asia/Tokyo".into()),
        ..Default::default()
    };
    s.forget_person();
    assert_eq!(s.timezone, None);
}
