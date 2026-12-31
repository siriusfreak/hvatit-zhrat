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
fn switching_writing_on_writes_the_whole_history() {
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
    assert!(st.catch_up && st.history_v == HISTORY_V, "{st:?}");
    assert_eq!(
        r.parts.health.snapshot().requests.last().unwrap().write,
        vec!["nutrition"]
    );
    r.backend.with(|s| {
        s.changes.push_back(pb::ListChangesResponse {
            meals: vec![
                up(meal(1, 3, 240 * 24, 500.0)),
                up(meal(2, 4, 24, 600.0)),
                up(meal(3, 5, 40 * 24, 700.0)),
            ],
            next_seq: 5,
            ..Default::default()
        })
    });
    let rep = r.run();
    assert_eq!(rep.meals_written, 3, "meals of any age: {rep:?}");
    assert_eq!((rep.catching_up, rep.catch_up_written), (false, 3));
    let health = r.parts.health.snapshot();
    assert_eq!(health.meals.len(), 3);
    let old = &health.meals["hvatit:meal:1"];
    assert!(
        old.at_ms < now_ms() - 239 * DAY_MS,
        "written at its own time"
    );
    assert!(!r.store.load::<HealthSyncState>().catch_up);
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
            meals: vec![
                up(meal(50, 12, 24 * 200, 500.0)),
                up(meal(1, 950, 2, 640.0)),
            ],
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
    // The Telegram diary of months ago goes to Health too.
    assert!(!st.catch_up);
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
fn a_phone_that_wrote_only_thirty_days_catches_up_once() {
    // A build before history v1: writing on for a while, the cursor past every change, only the recent meal written.
    let r = rig("ios");
    cache_me(&r.store, 4242);
    r.store
        .update::<HealthSyncState, _>(|s| {
            s.after_seq = 802;
            s.feed_user_id = 4242;
            s.written.insert(
                "hvatit:meal:2".into(),
                Written {
                    version: 800,
                    at_ms: now_ms() - DAY_MS,
                },
            );
        })
        .unwrap();
    r.parts.health.with(|h| {
        let m = health_meal(&meal(2, 800, 24, 600.0)).unwrap();
        h.meals.insert(m.sync_id.clone(), m);
    });
    r.backend.with(|s| {
        s.changes.push_back(pb::ListChangesResponse {
            meals: vec![up(meal(1, 47, 200 * 24, 500.0))],
            water: vec![pb::WaterChange {
                seq: 48,
                water_id: 7,
                deleted: false,
                entry: Some(pb::WaterEntry {
                    drunk_at: Some(to_proto(now_ms() - 100 * DAY_MS)),
                    ..water(7, 48, 300, pb::DataSource::Manual)
                }),
            }],
            next_seq: 400,
            has_more: true,
        });
        s.changes.push_back(pb::ListChangesResponse {
            meals: vec![up(meal(2, 800, 24, 600.0))],
            next_seq: 802,
            has_more: false,
            ..Default::default()
        });
    });
    let calls = r.parts.health.snapshot().write_calls;
    let rep = r.run();
    assert_eq!(rep.errors, Vec::<String>::new());
    let asked: Vec<i64> = r
        .backend
        .with(|s| s.change_requests.iter().map(|q| q.after_seq).collect());
    assert_eq!(asked, vec![0, 400], "the feed once more from the start");
    assert_eq!(
        (rep.meals_written, rep.water_written, rep.after_seq),
        (1, 1, 802),
        "the old meal and water; the recent meal is already there in this version"
    );
    assert_eq!((rep.catching_up, rep.catch_up_written), (false, 2));
    let health = r.parts.health.snapshot();
    assert_eq!(
        health.meals.len(),
        2,
        "no duplicate: one record per sync id"
    );
    assert!(health.water.contains_key("hvatit:water:7"));
    assert_eq!(health.write_calls, calls + 2);
    let st = r.store.load::<HealthSyncState>();
    assert_eq!((st.history_v, st.catch_up), (HISTORY_V, false));
    // Once: the next run goes on from the cursor.
    let rep = r.run();
    assert_eq!((rep.meals_written, rep.after_seq), (0, 802));
    assert_eq!(
        r.backend
            .with(|s| s.change_requests.last().unwrap().after_seq),
        802
    );
}

#[test]
fn a_state_that_never_wrote_only_takes_the_history_version() {
    let r = rig("ios");
    r.store
        .update::<Settings, _>(|s| {
            s.health = HealthSettings {
                read_weight: true,
                ..Default::default()
            }
        })
        .unwrap();
    r.store
        .update::<HealthSyncState, _>(|s| s.after_seq = 30)
        .unwrap();
    r.run();
    let st = r.store.load::<HealthSyncState>();
    assert_eq!(
        (st.history_v, st.after_seq, st.catch_up),
        (HISTORY_V, 30, false)
    );
}

#[test]
fn a_long_history_goes_over_several_runs_and_resumes() {
    let r = rig("android");
    // 30 pages of 4 meals a year back: more than one run reads (MAX_PAGES).
    let pages: Vec<pb::ListChangesResponse> = (0..30i64)
        .map(|p| pb::ListChangesResponse {
            meals: (0..4)
                .map(|k| {
                    let id = p * 4 + k + 1;
                    up(meal(id, id, (365 - id) * 24, 400.0))
                })
                .collect(),
            next_seq: (p + 1) * 4,
            has_more: p < 29,
            ..Default::default()
        })
        .collect();
    r.backend.with(|s| s.changes.extend(pages.iter().cloned()));
    r.store
        .update::<Settings, _>(|s| s.health = HealthSettings::default())
        .unwrap();
    block_on({
        let s = r.sync.clone();
        async move { s.apply_settings(HealthSettings::all()).await }
    })
    .unwrap();
    let rep = r.run();
    assert_eq!(rep.meals_written, (MAX_PAGES * 4) as u32);
    assert!(rep.catching_up && rep.stopped.is_none(), "{rep:?}");
    assert_eq!(rep.catch_up_written, (MAX_PAGES * 4) as u32);
    // Health Connect refuses a write (its rate limit): the run ends, the cursor stays at the last whole page.
    let before = rep.after_seq;
    r.parts
        .health
        .with(|h| h.fail_next_write = Some(ErrorCode::Internal));
    let rep = r.run();
    assert!(rep.stopped.is_some() && rep.catching_up, "{rep:?}");
    assert_eq!(rep.after_seq, before);
    // (The fake serves pages in order, not by cursor: that page again.)
    r.backend
        .with(|s| s.changes.push_front(pages[MAX_PAGES].clone()));
    // The next run goes on from there: the rest of the diary, nothing twice.
    let rep = r.run();
    assert!(!rep.catching_up, "{rep:?}");
    assert_eq!(rep.catch_up_written, 120);
    assert_eq!(rep.after_seq, 120);
    let health = r.parts.health.snapshot();
    assert_eq!(health.meals.len(), 120);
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

#[test]
fn a_catch_up_deletes_what_was_deleted_and_ends_when_writing_goes_off() {
    let r = rig("ios");
    // Written before; deleted since (its tombstone is in the feed that the catch-up reads from the start).
    r.parts.health.with(|h| {
        let m = health_meal(&meal(3, 30, 24 * 150, 400.0)).unwrap();
        h.meals.insert(m.sync_id.clone(), m);
    });
    r.store
        .update::<HealthSyncState, _>(|s| {
            s.after_seq = 60;
            s.written.insert(
                "hvatit:meal:3".into(),
                Written {
                    version: 30,
                    at_ms: now_ms() - 150 * DAY_MS,
                },
            );
        })
        .unwrap();
    r.backend.with(|s| {
        s.changes.push_back(pb::ListChangesResponse {
            meals: vec![
                up(meal(1, 20, 24 * 170, 500.0)),
                pb::MealChange {
                    seq: 31,
                    meal_id: 3,
                    deleted: true,
                    meal: None,
                },
            ],
            next_seq: 31,
            has_more: false,
            ..Default::default()
        })
    });
    let rep = r.run();
    assert_eq!((rep.meals_written, rep.meals_deleted), (1, 1), "{rep:?}");
    let health = r.parts.health.snapshot();
    assert!(
        health.meals.contains_key("hvatit:meal:1") && !health.meals.contains_key("hvatit:meal:3")
    );
    assert!(
        !r.store
            .load::<HealthSyncState>()
            .written
            .contains_key("hvatit:meal:3")
    );

    // A catch-up left unfinished, then writing switched off (reading stays on): no more runs are asked for.
    r.store
        .update::<HealthSyncState, _>(|s| s.catch_up = true)
        .unwrap();
    r.store
        .update::<Settings, _>(|s| {
            s.health.write_meals = false;
            s.health.write_water = false;
        })
        .unwrap();
    let rep = r.run();
    assert!(!rep.catching_up, "{rep:?}");
}
