use super::*;
use crate::{
    fake,
    platform::{DailyActivity, WeightSample, Workout},
    rt::block_on,
    testing::{FakeBackend, err},
    time::HOUR_MS,
};

struct Rig {
    _dir: tempfile::TempDir,
    parts: fake::FakeParts,
    store: Store,
    backend: FakeBackend,
    sync: HealthSync,
}

fn rig(platform: &str) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let parts = fake::parts(dir.path(), "http://127.0.0.1:1");
    let store = Store::open(dir.path()).unwrap();
    let backend = FakeBackend::new();
    let info = AppInfo {
        platform: platform.into(),
        ..Default::default()
    };
    let sync = HealthSync::new(
        parts.platform.clone(),
        store.clone(),
        Arc::new(backend.clone()),
        &info,
    );
    store
        .update::<Settings, _>(|s| s.health = HealthSettings::all())
        .unwrap();
    Rig {
        _dir: dir,
        parts,
        store,
        backend,
        sync,
    }
}

impl Rig {
    fn run(&self) -> HealthReport {
        let s = self.sync.clone();
        block_on(async move { s.run(None).await })
    }
}

fn meal(id: i64, seq: i64, hours_ago: i64, kcal: f64) -> pb::Meal {
    pb::Meal {
        id,
        change_seq: seq,
        eaten_at: Some(to_proto(now_ms() - hours_ago * HOUR_MS)),
        description: format!("Блюдо {id}"),
        totals: Some(pb::Macros {
            kcal,
            protein_g: 10.0,
            fat_g: 5.0,
            carbs_g: 20.0,
            fiber_g: 2.0,
        }),
        meal_type: pb::MealType::Lunch as i32,
        ..Default::default()
    }
}

fn water(id: i64, seq: i64, ml: i32, source: pb::DataSource) -> pb::WaterEntry {
    pb::WaterEntry {
        id,
        change_seq: seq,
        ml,
        drunk_at: Some(to_proto(now_ms() - HOUR_MS)),
        source: source as i32,
        ..Default::default()
    }
}

fn up(m: pb::Meal) -> pb::MealChange {
    pb::MealChange {
        seq: m.change_seq,
        meal_id: m.id,
        deleted: false,
        meal: Some(m),
    }
}

#[test]
fn the_feed_is_mirrored_page_by_page() {
    let r = rig("ios");
    r.backend.with(|s| {
        s.changes.push_back(pb::ListChangesResponse {
            meals: vec![up(meal(1, 10, 2, 640.0)), up(meal(2, 11, 3, 300.0))],
            water: vec![pb::WaterChange {
                seq: 12,
                water_id: 9,
                deleted: false,
                entry: Some(water(9, 12, 250, pb::DataSource::Manual)),
            }],
            next_seq: 12,
            has_more: true,
        });
        s.changes.push_back(pb::ListChangesResponse {
            meals: vec![
                up(meal(1, 13, 2, 700.0)),
                pb::MealChange {
                    seq: 14,
                    meal_id: 2,
                    deleted: true,
                    meal: None,
                },
            ],
            water: vec![
                pb::WaterChange {
                    seq: 15,
                    water_id: 9,
                    deleted: true,
                    entry: None,
                },
                // Water that came from a health store is never written back.
                pb::WaterChange {
                    seq: 16,
                    water_id: 10,
                    deleted: false,
                    entry: Some(water(10, 16, 300, pb::DataSource::AppleHealth)),
                },
            ],
            next_seq: 16,
            has_more: false,
        });
    });
    let rep = r.run();
    assert_eq!(rep.errors, Vec::<String>::new());
    assert_eq!(
        (
            rep.meals_written,
            rep.meals_deleted,
            rep.water_written,
            rep.water_deleted
        ),
        (3, 1, 1, 1)
    );
    assert_eq!(rep.after_seq, 16);
    let mem = r.parts.health.snapshot();
    assert_eq!(mem.meals.len(), 1);
    let m = &mem.meals["hvatit:meal:1"];
    assert_eq!(
        (m.version, m.kcal, m.meal_type.as_str(), m.name.as_str()),
        (13, 700.0, "lunch", "Блюдо 1")
    );
    assert!(mem.water.is_empty());
    assert!(
        mem.deleted.contains(&"hvatit:meal:2".to_string())
            && mem.deleted.contains(&"hvatit:water:9".to_string())
    );
    let reqs = r.backend.with(|s| s.change_requests.clone());
    assert_eq!(
        reqs.iter().map(|q| q.after_seq).collect::<Vec<_>>(),
        vec![0, 12]
    );
    // Resumes from the cursor; nothing new.
    let rep = r.run();
    assert_eq!(rep.meals_written, 0);
    assert_eq!(
        r.backend
            .with(|s| s.change_requests.last().unwrap().after_seq),
        16
    );
    assert_eq!(
        r.store.load::<HealthSyncState>().written["hvatit:meal:1"].version,
        13
    );
}

#[test]
fn an_interrupted_page_is_not_written_twice() {
    let r = rig("ios");
    let page = pb::ListChangesResponse {
        meals: vec![up(meal(1, 10, 2, 640.0))],
        next_seq: 10,
        has_more: false,
        ..Default::default()
    };
    r.backend.with(|s| s.changes.push_back(page.clone()));
    // The device is locked: HealthKit refuses (not a permission problem), the cursor stays.
    r.parts.health.with(|h| h.available = true);
    r.backend.fail_next(
        "ListChanges",
        err(
            tonic::Code::Unavailable,
            pb::Reason::Unspecified,
            "Нет связи",
        ),
    );
    let rep = r.run();
    assert!(rep.stopped.is_some());
    assert_eq!(rep.after_seq, 0);
    let rep = r.run();
    assert_eq!((rep.meals_written, rep.after_seq), (1, 10));
    // The same page again (e.g. a lost save): the version is known, nothing is rewritten.
    r.store
        .update::<HealthSyncState, _>(|s| s.after_seq = 0)
        .unwrap();
    r.backend.with(|s| s.changes.push_back(page));
    let calls = r.parts.health.snapshot().write_calls;
    let rep = r.run();
    assert_eq!(rep.meals_written, 0);
    assert_eq!(r.parts.health.snapshot().write_calls, calls);
}

#[test]
fn refused_scopes_are_skipped_and_remembered() {
    let r = rig("android");
    r.parts.health.with(|h| {
        h.denied.insert("nutrition".into());
    });
    r.backend.with(|s| {
        s.changes.push_back(pb::ListChangesResponse {
            meals: vec![up(meal(1, 10, 2, 640.0))],
            water: vec![pb::WaterChange {
                seq: 11,
                water_id: 3,
                deleted: false,
                entry: Some(water(3, 11, 200, pb::DataSource::Telegram)),
            }],
            next_seq: 11,
            has_more: false,
        })
    });
    let rep = r.run();
    assert_eq!(
        (rep.meals_written, rep.water_written, rep.after_seq),
        (0, 1, 11)
    );
    let st = r.store.load::<HealthSyncState>();
    assert!(st.denied.contains(&"nutrition".to_string()));
    // Next time meals are not even tried.
    r.backend.with(|s| {
        s.changes.push_back(pb::ListChangesResponse {
            meals: vec![up(meal(2, 12, 1, 100.0))],
            next_seq: 12,
            ..Default::default()
        })
    });
    let rep = r.run();
    assert!(rep.errors.is_empty(), "{:?}", rep.errors);
    // Granting it again (the settings screen) re-reads the feed with a backfill.
    r.parts.health.with(|h| h.denied.clear());
    let grant = block_on({
        let s = r.sync.clone();
        async move { s.apply_settings(HealthSettings::all()).await }
    })
    .unwrap();
    assert!(grant.granted_write.contains(&"nutrition".to_string()));
    let st = r.store.load::<HealthSyncState>();
    assert!(st.denied.is_empty());
    assert_eq!(
        st.after_seq, 12,
        "writing was already on: no reset just for a grant"
    );
}

#[test]
fn switching_writing_on_backfills_thirty_days() {
    let r = rig("ios");
    r.store
        .update::<Settings, _>(|s| s.health = HealthSettings::default())
        .unwrap();
    r.store
        .update::<HealthSyncState, _>(|s| s.after_seq = 500)
        .unwrap();
    block_on({
        let s = r.sync.clone();
        async move {
            s.apply_settings(HealthSettings {
                write_meals: true,
                ..Default::default()
            })
            .await
        }
    })
    .unwrap();
    let st = r.store.load::<HealthSyncState>();
    assert_eq!(st.after_seq, 0);
    assert!(st.backfill_from_ms > now_ms() - 31 * DAY_MS);
    assert_eq!(
        r.parts.health.snapshot().requests.last().unwrap().write,
        vec!["nutrition"]
    );
    r.backend.with(|s| {
        s.changes.push_back(pb::ListChangesResponse {
            meals: vec![up(meal(1, 3, 40 * 24, 500.0)), up(meal(2, 4, 24, 600.0))],
            next_seq: 4,
            ..Default::default()
        })
    });
    let rep = r.run();
    assert_eq!(
        rep.meals_written, 1,
        "the 40-day-old meal is outside the backfill"
    );
    assert!(
        r.parts
            .health
            .snapshot()
            .meals
            .contains_key("hvatit:meal:2")
    );
}

#[test]
fn readings_go_to_the_server_with_the_platform_source() {
    let r = rig("android");
    let now = now_ms();
    r.parts.health.with(|h| {
        h.weights = vec![
            WeightSample {
                id: "w1".into(),
                at_ms: now - 2 * DAY_MS,
                kg: 81.2,
            },
            WeightSample {
                id: "w2".into(),
                at_ms: now - HOUR_MS,
                kg: 80.9,
            },
            WeightSample {
                id: "bad".into(),
                at_ms: now - HOUR_MS,
                kg: 3.0,
            },
        ];
        h.workouts = vec![Workout {
            id: "run-1".into(),
            start_ms: now - 3 * HOUR_MS,
            end_ms: now - 2 * HOUR_MS,
            kind: "running".into(),
            title: String::new(),
            active_kcal: 312.5,
            distance_km: 5.1,
        }];
        h.daily = vec![
            DailyActivity {
                date: "2026-12-25".into(),
                steps: 8123,
                active_kcal: 410,
            },
            DailyActivity {
                date: "not-a-date".into(),
                steps: 1,
                active_kcal: 1,
            },
            DailyActivity {
                date: "2026-12-26".into(),
                steps: 2000,
                active_kcal: 90,
            },
        ];
    });
    let rep = r.run();
    assert_eq!(
        (rep.weights_sent, rep.workouts_sent, rep.days_sent),
        (2, 1, 2)
    );
    let (w, wo, d) = r
        .backend
        .with(|s| (s.weights.clone(), s.workouts.clone(), s.daily.clone()));
    assert!(
        w[0].samples
            .iter()
            .all(|s| s.source == pb::DataSource::HealthConnect as i32)
    );
    assert_eq!(
        w[0].samples
            .iter()
            .map(|s| s.external_id.as_str())
            .collect::<Vec<_>>(),
        vec!["w1", "w2"]
    );
    let wk = &wo[0].workouts[0];
    assert_eq!(
        (
            wk.external_id.as_str(),
            wk.activity_type.as_str(),
            wk.active_kcal
        ),
        ("run-1", "running", 312.5)
    );
    assert_eq!(
        d[0].days[0].date,
        Some(pb::LocalDate {
            year: 2026,
            month: 12,
            day: 25
        })
    );
    let st = r.store.load::<HealthSyncState>();
    assert_eq!(st.last_weight_ms, Some(now - HOUR_MS));
    assert_eq!(st.weights_since_ms, now - HOUR_MS);
    // iOS reports Apple Health.
    let ios = rig("ios");
    ios.parts.health.with(|h| {
        h.weights = vec![WeightSample {
            id: "x".into(),
            at_ms: now,
            kg: 70.0,
        }]
    });
    ios.run();
    assert_eq!(
        ios.backend.with(|s| s.weights[0].samples[0].source),
        pb::DataSource::AppleHealth as i32
    );
}

#[test]
fn nothing_runs_when_switched_off_or_unavailable() {
    let r = rig("ios");
    r.store
        .update::<Settings, _>(|s| s.health = HealthSettings::default())
        .unwrap();
    assert!(r.run().skipped);
    r.store
        .update::<Settings, _>(|s| s.health = HealthSettings::all())
        .unwrap();
    r.parts.health.with(|h| h.available = false);
    let rep = r.run();
    assert!(rep.skipped);
    assert!(r.backend.calls().is_empty());
}

#[test]
fn a_deadline_stops_cleanly() {
    let r = rig("ios");
    r.backend.with(|s| {
        s.changes.push_back(pb::ListChangesResponse {
            meals: vec![up(meal(1, 1, 1, 1.0))],
            next_seq: 1,
            ..Default::default()
        })
    });
    let s = r.sync.clone();
    let rep = block_on(async move { s.run(Some(Instant::now())).await });
    assert_eq!(rep.stopped.as_deref(), Some("deadline"));
    assert_eq!(rep.after_seq, 0);
}

#[test]
fn conversions() {
    let mut m = meal(5, 7, 1, 100.0);
    m.description = "  ".into();
    m.items = vec![
        pb::MealItem {
            name: "Борщ".into(),
            ..Default::default()
        },
        pb::MealItem {
            name: "хлеб".into(),
            ..Default::default()
        },
    ];
    m.meal_type = pb::MealType::Unspecified as i32;
    let h = health_meal(&m).unwrap();
    assert_eq!(
        (h.name.as_str(), h.meal_type.as_str(), h.sync_id.as_str()),
        ("Борщ, хлеб", "unknown", "hvatit:meal:5")
    );
    m.items.clear();
    assert_eq!(health_meal(&m).unwrap().name, "Приём пищи");
    m.eaten_at = None;
    assert!(health_meal(&m).is_none());
    assert_eq!(source_for("android"), pb::DataSource::HealthConnect);
    assert_eq!(source_for("desktop"), pb::DataSource::AppleHealth);
    assert!(health_water(&water(1, 1, 0, pb::DataSource::Manual)).is_none());
}

fn cache_me(store: &Store, user_id: i64) {
    store
        .update::<CachedMe, _>(|c| {
            c.set_me(
                &pb::Me {
                    user_id,
                    sub: "kc-sub-1".into(),
                    access: pb::Access::Approved as i32,
                    ..Default::default()
                },
                1,
            )
        })
        .unwrap();
}

#[test]
fn a_telegram_link_restarts_the_feed_for_the_new_diary() {
    let r = rig("ios");
    cache_me(&r.store, -5);
    r.store
        .update::<HealthSyncState, _>(|s| s.backfill_from_ms = now_ms() - 90 * DAY_MS)
        .unwrap();
    r.backend.with(|s| {
        s.changes.push_back(pb::ListChangesResponse {
            meals: vec![up(meal(1, 900, 2, 640.0))],
            next_seq: 900,
            ..Default::default()
        })
    });
    let rep = r.run();
    assert_eq!((rep.meals_written, rep.after_seq), (1, 900));
    assert_eq!(r.store.load::<HealthSyncState>().feed_user_id, -5);

    // LinkTelegram: the same login now reads Telegram user 4242's diary. Its old meals have sequence numbers below
    // 900, and the app's meal (moved by the merge) got a new one.
    cache_me(&r.store, 4242);
    r.backend.with(|s| {
        s.changes.push_back(pb::ListChangesResponse {
            meals: vec![up(meal(50, 12, 24 * 20, 500.0)), up(meal(1, 950, 2, 640.0))],
            next_seq: 950,
            ..Default::default()
        })
    });
    let rep = r.run();
    let asked = r
        .backend
        .with(|s| s.change_requests.last().unwrap().after_seq);
    assert_eq!(asked, 0, "read from the start");
    assert_eq!((rep.meals_written, rep.after_seq), (2, 950));
    let st = r.store.load::<HealthSyncState>();
    assert_eq!(st.feed_user_id, 4242);
    // Writing has been on for 90 days: that bound stays (the Telegram diary of that time goes to Health too).
    assert!(st.backfill_from_ms < now_ms() - 80 * DAY_MS);
    // Meal 1 was rewritten under the same sync id (an upsert by version), next to the Telegram meal.
    let health = r.parts.health.snapshot();
    assert_eq!(
        health.meals.keys().cloned().collect::<Vec<_>>(),
        vec!["hvatit:meal:1".to_string(), "hvatit:meal:50".to_string()]
    );
    assert_eq!(health.meals["hvatit:meal:1"].version, 950);
    // The same account again: no restart.
    let rep = r.run();
    assert_eq!(rep.after_seq, 950);
    assert_eq!(
        r.backend
            .with(|s| s.change_requests.last().unwrap().after_seq),
        950
    );
}

#[test]
fn relink_backfill_keeps_the_older_bound() {
    let now = 1_000 * DAY_MS;
    assert_eq!(relink_backfill_from(0, now), now - BACKFILL_MS);
    assert_eq!(
        relink_backfill_from(now - 90 * DAY_MS, now),
        now - 90 * DAY_MS
    );
    assert_eq!(relink_backfill_from(now - DAY_MS, now), now - BACKFILL_MS);
}

#[test]
fn another_servers_meals_never_overwrite_the_build_servers_in_health() {
    let r = rig("ios");
    let ids = r.sync.sync_ids();
    assert_eq!(
        ids,
        SyncIds::classic(),
        "the build's own server: the ids of ADR A14"
    );
    assert_eq!(ids.meal(7), "hvatit:meal:7");
    // The person chose a server of their own: its meal 1 is not the build server's meal 1.
    r.store
        .update::<Settings, _>(|s| s.server = Some("https://family.example".into()))
        .unwrap();
    let ids = r.sync.sync_ids();
    let key = crate::server::key_of("https://family.example");
    assert_eq!(ids.meal(1), format!("hvatit:{key}:meal:1"));
    assert_eq!(ids.water(9), format!("hvatit:{key}:water:9"));
    r.backend.with(|s| {
        s.changes.push_back(pb::ListChangesResponse {
            meals: vec![up(meal(1, 10, 2, 640.0))],
            water: vec![pb::WaterChange {
                seq: 11,
                water_id: 9,
                deleted: false,
                entry: Some(water(9, 11, 250, pb::DataSource::Manual)),
            }],
            next_seq: 11,
            has_more: false,
        });
    });
    let rep = r.run();
    assert_eq!((rep.meals_written, rep.water_written), (1, 1), "{rep:?}");
    let written: Vec<String> = r
        .store
        .load::<HealthSyncState>()
        .written
        .keys()
        .cloned()
        .collect();
    assert_eq!(
        written,
        vec![
            format!("hvatit:{key}:meal:1"),
            format!("hvatit:{key}:water:9")
        ]
    );
    // Its deletion deletes its own record only.
    r.backend.with(|s| {
        s.changes.push_back(pb::ListChangesResponse {
            meals: vec![pb::MealChange {
                seq: 12,
                meal_id: 1,
                deleted: true,
                meal: None,
            }],
            next_seq: 12,
            has_more: false,
            ..Default::default()
        });
    });
    let rep = r.run();
    assert_eq!(rep.meals_deleted, 1, "{rep:?}");
    let health = r.parts.health.snapshot();
    assert_eq!(health.deleted, vec![format!("hvatit:{key}:meal:1")]);
    assert!(!health.meals.contains_key(&format!("hvatit:{key}:meal:1")));
    // The build's own server again (no choice remembered): the classic ids.
    r.store.update::<Settings, _>(|s| s.server = None).unwrap();
    assert_eq!(r.sync.sync_ids(), SyncIds::classic());
}

#[test]
fn meal_ids_are_read_from_both_forms() {
    assert_eq!(meal_id_of("hvatit:meal:12"), Some(12));
    assert_eq!(meal_id_of("hvatit:1a2b3c4d:meal:12"), Some(12));
    assert_eq!(meal_id_of("hvatit:water:12"), None);
    assert_eq!(meal_id_of("hvatit:1a2b3c4d:water:12"), None);
    assert_eq!(meal_id_of("hvatit:nothex!!:meal:12"), None);
    assert_eq!(meal_id_of("other:meal:12"), None);
    assert_eq!(meal_id_of("hvatit:meal:x"), None);
    // Servers without the build's own: every one names itself; an empty choice is the classic form.
    assert_eq!(SyncIds::for_server("", ""), SyncIds::classic());
    assert_ne!(
        SyncIds::for_server("https://a.example", ""),
        SyncIds::for_server("https://b.example", "")
    );
    assert_eq!(
        SyncIds::for_server("https://a.example/", "https://A.example"),
        SyncIds::classic()
    );
}
