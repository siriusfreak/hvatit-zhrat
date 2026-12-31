use std::sync::{Arc, Mutex};

use super::*;

fn pbc(id: i64, name: &str, ml: i32, sort: i32, default: bool) -> pb::WaterContainer {
    pb::WaterContainer {
        id,
        name: name.into(),
        volume_ml: ml,
        kind: pb::ContainerKind::Bottle as i32,
        sort,
        is_default: default,
        change_seq: id * 10,
        ..Default::default()
    }
}

fn fields(name: &str, ml: i32) -> Fields {
    Fields {
        name: Some(name.into()),
        volume_ml: Some(ml),
        kind: Some(Kind::Glass),
        features: Some(String::new()),
        ..Default::default()
    }
}

fn names(v: &[Container]) -> Vec<String> {
    v.iter()
        .map(|c| format!("{}{}", c.name, if c.is_default { "*" } else { "" }))
        .collect()
}

#[test]
fn a_pour_is_the_containers_share_within_the_bounds() {
    assert_eq!(pour_ml(750, 1.), 750);
    assert_eq!(pour_ml(750, 0.5), 375);
    assert_eq!(pour_ml(750, 2.), 1500);
    assert_eq!(pour_ml(330, 1. / 3.), 110);
    assert_eq!(pour_ml(750, 0.), 750, "unknown = a full one");
    assert_eq!(pour_ml(30, 0.05), 10, "never below AddWater's 10 ml");
    assert_eq!(pour_ml(3000, 5.), 5000);
    assert_eq!(fraction_of(375, 750), 0.5);
    assert_eq!(fraction_of(250, 750), 0.333);
    assert_eq!(fraction_of(250, 0), 0.);
    assert_eq!(
        fraction_of(30, 750),
        0.,
        "0.04 of a bottle: no share, the ml still go"
    );
    assert_eq!(fraction_of(200, 30), 0., "past five of a 30 ml cup");
    assert_eq!(fraction_of(150, 30), 5.);
}

#[test]
fn fields_are_checked_as_the_server_does() {
    crate::i18n::with_locale(crate::i18n::Locale::Ru, || {
        assert_eq!(
            check_name("  Зелёная бутылка "),
            Ok("Зелёная бутылка".into())
        );
        assert_eq!(check_name("   "), Err("Назови ёмкость"));
        assert!(check_name(&"я".repeat(41)).is_err());
        assert!(check_name(&"я".repeat(40)).is_ok());
        assert_eq!(check_volume(29), Err("Объём — от 30 до 5000 мл"));
        assert_eq!(check_volume(3000), Ok(3000));
        assert_eq!(check_volume(5000), Ok(5000), "a 5 l jug");
        assert!(check_features(&"x".repeat(401)).is_err());
    });
    crate::i18n::with_locale(crate::i18n::Locale::En, || {
        assert_eq!(check_name(""), Err("Give the container a name"));
        assert_eq!(check_volume(5001), Err("Volume: 30 to 5000 ml"));
    });
    assert_eq!(
        clip_name("Очень длинное название зелёной бутылки для воды из спортзала"),
        "Очень длинное название зелёной бутылки"
    );
}

#[test]
fn crops_travel_in_photo_keys() {
    let c = Crop {
        x: 0.31,
        y: 0.08,
        w: 0.36,
        h: 0.86,
    };
    assert!(c.valid());
    let key = format!("u/1/abc.jpg{}", c.key_suffix());
    assert_eq!(key, "u/1/abc.jpg#crop=0.310,0.080,0.360,0.860");
    let (k, back) = Crop::split_key(&key);
    assert_eq!(k, "u/1/abc.jpg");
    assert!((back.unwrap().w - 0.36).abs() < 1e-6);
    assert_eq!(Crop::split_key("u/1/abc.jpg"), ("u/1/abc.jpg", None));
    let out = Crop {
        x: 0.8,
        y: 0.,
        w: 0.5,
        h: 1.,
    };
    assert!(!out.valid());
    assert_eq!(Crop::from_pb(Some(&out.to_pb())), None);
    assert_eq!(
        Crop::from_pb(Some(&pb::NormRect::default())),
        None,
        "zeros = whole photo"
    );
}

#[test]
fn the_view_applies_the_queue_on_the_servers_list() {
    let mut s = ContainerState::default();
    s.set_list(
        &[
            pbc(2, "Синий стакан", 300, 1, false),
            pbc(1, "Зелёная бутылка", 750, 0, true),
            pb::WaterContainer {
                deleted: true,
                ..pbc(3, "Старая", 500, 2, false)
            },
        ],
        30,
        1,
    );
    assert_eq!(names(&s.view()), ["Зелёная бутылка*", "Синий стакан"]);
    s.enqueue(Op::Create {
        client_id: "c-1".into(),
        fields: Fields {
            is_default: Some(true),
            ..fields("Кружка", 350)
        },
    });
    let v = s.view();
    assert_eq!(names(&v), ["Зелёная бутылка", "Синий стакан", "Кружка*"]);
    assert!(v[2].pending && v[2].id == 0 && v[2].sort == 2);
    s.enqueue(Op::Update {
        target: Ref::Id(2),
        fields: Fields {
            name: Some("Стакан".into()),
            ..Default::default()
        },
        expected_seq: 20,
    });
    s.enqueue(Op::Reorder {
        order: vec![Ref::Client("c-1".into()), Ref::Id(1)],
    });
    assert_eq!(names(&s.view()), ["Кружка*", "Зелёная бутылка", "Стакан"]);
    // A newer order replaces the queued one.
    s.enqueue(Op::Reorder {
        order: vec![Ref::Id(2)],
    });
    assert_eq!(
        s.outbox
            .iter()
            .filter(|q| matches!(q.op, Op::Reorder { .. }))
            .count(),
        1
    );
    assert_eq!(names(&s.view()), ["Стакан", "Зелёная бутылка", "Кружка*"]);
    // Deleting the default passes the flag on.
    assert!(
        s.enqueue(Op::Delete {
            target: Ref::Client("c-1".into()),
        })
        .is_empty()
    );
    assert_eq!(names(&s.view()), ["Стакан", "Зелёная бутылка*"]);
    assert!(
        !s.outbox.iter().any(|q| matches!(&q.op, Op::Create { .. })),
        "a container never sent is just dropped"
    );
    assert_eq!(s.default_container().unwrap().id, 1);
}

#[test]
fn the_first_container_is_the_default_one() {
    let mut s = ContainerState::default();
    s.enqueue(Op::Create {
        client_id: "a".into(),
        fields: fields("Стакан", 250),
    });
    assert_eq!(names(&s.view()), ["Стакан*"]);
    s.enqueue(Op::Update {
        target: Ref::Client("a".into()),
        fields: Fields {
            is_default: Some(false),
            ..Default::default()
        },
        expected_seq: 0,
    });
    assert_eq!(names(&s.view()), ["Стакан"], "turned off on purpose");
}

/// The server of the tests: a list in memory, every call recorded; `offline` fails the calls.
#[derive(Default)]
struct Fake {
    list: Mutex<Vec<pb::WaterContainer>>,
    calls: Mutex<Vec<String>>,
    offline: Mutex<bool>,
    refuse_update: Mutex<Option<ApiError>>,
}

impl Fake {
    fn call(&self, what: String) -> Result<(), ApiError> {
        if *self.offline.lock().unwrap() {
            return Err(ApiError::new(Code::Unavailable, "offline"));
        }
        self.calls.lock().unwrap().push(what);
        Ok(())
    }
    fn answer(&self) -> (Vec<pb::WaterContainer>, i64) {
        let l = self.list.lock().unwrap().clone();
        let seq = l.iter().map(|c| c.change_seq).max().unwrap_or(0);
        (l, seq)
    }
}

impl Remote for Arc<Fake> {
    fn upload(&self, req: pb::UploadPhotoRequest) -> BoxFuture<'static, Result<String, ApiError>> {
        let r = self
            .call(format!("upload {}", req.hint))
            .map(|_| "u/7/photo.jpg".to_string());
        Box::pin(async move { r })
    }
    fn list(
        &self,
        req: pb::ListContainersRequest,
    ) -> BoxFuture<'static, Result<pb::ListContainersResponse, ApiError>> {
        let r = self.call("list".into()).map(|_| {
            let (containers, seq) = self.answer();
            if req.after_seq == seq {
                pb::ListContainersResponse {
                    containers: vec![],
                    seq,
                    unchanged: true,
                }
            } else {
                pb::ListContainersResponse {
                    containers,
                    seq,
                    unchanged: false,
                }
            }
        });
        Box::pin(async move { r })
    }
    fn create(
        &self,
        req: pb::CreateContainerRequest,
    ) -> BoxFuture<'static, Result<pb::CreateContainerResponse, ApiError>> {
        let r = self
            .call(format!("create {} {}", req.name, req.photo_key))
            .map(|_| {
                let mut l = self.list.lock().unwrap();
                let id = 100 + l.len() as i64;
                let c = pb::WaterContainer {
                    id,
                    name: req.name.clone(),
                    volume_ml: req.volume_ml,
                    sort: l.len() as i32,
                    is_default: l.is_empty() || req.make_default,
                    change_seq: 1000 + id,
                    photo: (!req.photo_key.is_empty()).then(|| pb::Photo {
                        key: req.photo_key.clone(),
                        ..Default::default()
                    }),
                    ..Default::default()
                };
                l.push(c.clone());
                drop(l);
                let (containers, seq) = self.answer();
                pb::CreateContainerResponse {
                    container: Some(c),
                    duplicate: false,
                    containers,
                    seq,
                }
            });
        Box::pin(async move { r })
    }
    fn update(
        &self,
        req: pb::UpdateContainerRequest,
    ) -> BoxFuture<'static, Result<pb::UpdateContainerResponse, ApiError>> {
        if let Some(e) = self.refuse_update.lock().unwrap().clone() {
            return Box::pin(async move { Err(e) });
        }
        // The server's check of the version the person edited (STALE_VERSION).
        if req.expected_seq != 0
            && let Some(c) = self
                .list
                .lock()
                .unwrap()
                .iter()
                .find(|c| c.id == req.container_id)
            && c.change_seq != req.expected_seq
        {
            let e = ApiError {
                reason: pb::Reason::StaleVersion,
                ..ApiError::new(
                    Code::FailedPrecondition,
                    "Ёмкость поменяли на другом устройстве",
                )
            };
            return Box::pin(async move { Err(e) });
        }
        let r = self.call(format!("update {}", req.container_id)).map(|_| {
            let mut l = self.list.lock().unwrap();
            if req.is_default == Some(true) {
                // The old default loses its flag: a change of that row too.
                for c in l.iter_mut() {
                    if c.is_default && c.id != req.container_id {
                        c.is_default = false;
                        c.change_seq += 1;
                    }
                }
            }
            if let Some(c) = l.iter_mut().find(|c| c.id == req.container_id) {
                if let Some(n) = &req.name {
                    c.name = n.clone();
                }
                if let Some(d) = req.is_default {
                    c.is_default = d;
                }
                c.change_seq += 1;
            }
            drop(l);
            let (containers, seq) = self.answer();
            pb::UpdateContainerResponse {
                container: None,
                containers,
                seq,
            }
        });
        Box::pin(async move { r })
    }
    fn delete(
        &self,
        req: pb::DeleteContainerRequest,
    ) -> BoxFuture<'static, Result<pb::DeleteContainerResponse, ApiError>> {
        let r = self.call(format!("delete {}", req.container_id)).map(|_| {
            self.list
                .lock()
                .unwrap()
                .retain(|c| c.id != req.container_id);
            let (containers, seq) = self.answer();
            pb::DeleteContainerResponse { containers, seq }
        });
        Box::pin(async move { r })
    }
    fn reorder(
        &self,
        req: pb::ReorderContainersRequest,
    ) -> BoxFuture<'static, Result<pb::ReorderContainersResponse, ApiError>> {
        let r = self
            .call(format!("reorder {:?}", req.container_ids))
            .map(|_| {
                let (containers, seq) = self.answer();
                pb::ReorderContainersResponse { containers, seq }
            });
        Box::pin(async move { r })
    }
}

fn temp_store(name: &str) -> Store {
    let dir = std::env::temp_dir().join(format!("hz-containers-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    Store::open(dir).unwrap()
}

#[test]
fn an_offline_container_goes_out_with_its_photo_once_the_network_is_back() {
    let store = temp_store("offline");
    let fake = Arc::new(Fake::default());
    *fake.offline.lock().unwrap() = true;
    let shot = store.dir().join("shot.jpg");
    std::fs::write(&shot, b"\xff\xd8\xff\xe0photo").unwrap();
    let kept = keep_photo(&store, &shot).unwrap();
    assert!(kept.starts_with(photo_dir(&store)));
    store
        .update::<ContainerState, _>(|s| {
            s.enqueue(Op::Create {
                client_id: "c-1".into(),
                fields: Fields {
                    photo: Some(PhotoRef::Local(kept.clone())),
                    ..fields("Зелёная бутылка", 750)
                },
            });
            // Renamed before it was ever sent: the edit waits for the create.
            s.enqueue(Op::Update {
                target: Ref::Client("c-1".into()),
                fields: Fields {
                    name: Some("Бутылка".into()),
                    ..Default::default()
                },
                expected_seq: 0,
            });
        })
        .unwrap();
    let r = futures::executor::block_on(flush(&fake, &store, 5));
    assert!(r.stopped.as_ref().is_some_and(|e| e.is_offline()));
    assert_eq!(r.sent, 0);
    let s: ContainerState = store.load();
    assert_eq!(s.outbox.len(), 2, "nothing is lost offline");
    assert_eq!(s.outbox[0].attempts, 0, "offline is not the write's fault");
    assert_eq!(names(&s.view()), ["Бутылка*"]);

    *fake.offline.lock().unwrap() = false;
    let r = futures::executor::block_on(flush(&fake, &store, 6));
    assert_eq!(r.stopped, None);
    assert_eq!(r.sent, 2);
    assert_eq!(r.created, vec![("c-1".to_string(), 100)]);
    assert_eq!(
        *fake.calls.lock().unwrap(),
        [
            format!("upload {}", pb::PhotoHint::Container as i32),
            "create Зелёная бутылка u/7/photo.jpg".to_string(),
            "update 100".to_string()
        ]
    );
    let s: ContainerState = store.load();
    assert!(s.outbox.is_empty());
    assert_eq!(names(&s.view()), ["Бутылка*"]);
    assert_eq!(s.list[0].photo, PhotoRef::Key("u/7/photo.jpg".into()));
    assert!(!kept.exists(), "the uploaded file is removed");
    let _ = std::fs::remove_dir_all(store.dir());
}

#[test]
fn a_refused_write_leaves_the_queue_with_the_servers_words() {
    let store = temp_store("refused");
    let fake = Arc::new(Fake::default());
    fake.list
        .lock()
        .unwrap()
        .push(pbc(1, "Зелёная бутылка", 750, 0, true));
    *fake.refuse_update.lock().unwrap() = Some(ApiError {
        reason: pb::Reason::StaleVersion,
        ..ApiError::new(
            Code::FailedPrecondition,
            "Ёмкость поменяли на другом устройстве",
        )
    });
    store
        .update::<ContainerState, _>(|s| {
            s.enqueue(Op::Update {
                target: Ref::Id(1),
                fields: Fields {
                    name: Some("Моя".into()),
                    ..Default::default()
                },
                expected_seq: 9,
            });
            s.enqueue(Op::Delete { target: Ref::Id(1) });
        })
        .unwrap();
    let r = futures::executor::block_on(flush(&fake, &store, 1));
    assert!(r.stale);
    assert_eq!(r.refused, ["Ёмкость поменяли на другом устройстве"]);
    assert_eq!(r.sent, 1, "the delete after it still goes");
    let s: ContainerState = store.load();
    assert!(s.outbox.is_empty() && s.list.is_empty());
    let _ = std::fs::remove_dir_all(store.dir());
}

#[test]
fn this_devices_own_writes_do_not_make_its_later_edits_stale() {
    let store = temp_store("rebase");
    let fake = Arc::new(Fake::default());
    {
        let mut l = fake.list.lock().unwrap();
        l.push(pbc(1, "Зелёная бутылка", 750, 0, false));
        l.push(pbc(2, "Синий стакан", 250, 1, true));
        l.push(pbc(3, "Кружка", 300, 2, false));
    }
    let (list, seq) = fake.answer();
    store
        .update::<ContainerState, _>(|s| {
            s.set_list(&list, seq, 1);
            // Offline: the green bottle becomes the default (the glass loses its flag on the server), then the
            // glass, edited on the version this device had, is renamed.
            s.enqueue(Op::Update {
                target: Ref::Id(1),
                fields: Fields {
                    is_default: Some(true),
                    ..Default::default()
                },
                expected_seq: 10,
            });
            s.enqueue(Op::Update {
                target: Ref::Id(2),
                fields: Fields {
                    name: Some("Стакан Икеа".into()),
                    ..Default::default()
                },
                expected_seq: 20,
            });
        })
        .unwrap();
    // Meanwhile another device renamed the mug: an edit of its old version stays refused.
    fake.list.lock().unwrap()[2].change_seq = 31;
    store
        .update::<ContainerState, _>(|s| {
            s.enqueue(Op::Update {
                target: Ref::Id(3),
                fields: Fields {
                    name: Some("Моя кружка".into()),
                    ..Default::default()
                },
                expected_seq: 30,
            });
        })
        .unwrap();
    let r = futures::executor::block_on(flush(&fake, &store, 2));
    assert_eq!(r.sent, 2, "{r:?}");
    assert_eq!(r.refused, ["Ёмкость поменяли на другом устройстве"]);
    assert!(r.stale);
    let s: ContainerState = store.load();
    assert!(s.outbox.is_empty());
    assert_eq!(
        names(&s.view()),
        ["Зелёная бутылка*", "Стакан Икеа", "Кружка"]
    );
    let _ = std::fs::remove_dir_all(store.dir());
}

#[test]
fn the_list_is_read_again_only_when_it_changed() {
    let store = temp_store("refresh");
    let fake = Arc::new(Fake::default());
    fake.list
        .lock()
        .unwrap()
        .push(pbc(1, "Зелёная бутылка", 750, 0, true));
    assert_eq!(
        futures::executor::block_on(refresh(&fake, &store, 1)),
        Ok(true)
    );
    assert_eq!(
        futures::executor::block_on(refresh(&fake, &store, 2)),
        Ok(false)
    );
    let s: ContainerState = store.load();
    assert!(s.loaded);
    assert_eq!(s.seq, 10);
    assert_eq!(names(&s.view()), ["Зелёная бутылка*"]);
    // Signing out forgets them and their photos.
    std::fs::create_dir_all(photo_dir(&store)).unwrap();
    store.wipe_user_data().unwrap();
    let s: ContainerState = store.load();
    assert!(!s.loaded && s.list.is_empty());
    assert!(!photo_dir(&store).exists());
    let _ = std::fs::remove_dir_all(store.dir());
}

#[test]
fn a_batch_queues_its_writes_then_flushes_and_reads_once() {
    let store = temp_store("batch");
    let fake = Arc::new(Fake::default());
    fake.list
        .lock()
        .unwrap()
        .push(pbc(1, "Зелёная бутылка", 750, 0, true));
    let out = futures::executor::block_on(run(
        &fake,
        &store,
        vec![
            Job::Write(
                4,
                Op::Create {
                    client_id: "x".into(),
                    fields: fields("Стакан", 250),
                },
            ),
            Job::Write(
                5,
                Op::Reorder {
                    order: vec![Ref::Client("x".into()), Ref::Id(1)],
                },
            ),
            Job::Refresh,
        ],
        3,
    ));
    assert_eq!(out.persisted, 5);
    assert_eq!(out.report.sent, 2);
    assert_eq!(out.error, None);
    assert!(out.state.outbox.is_empty());
    assert_eq!(
        *fake.calls.lock().unwrap(),
        ["create Стакан ", "reorder [101, 1]", "list"],
        "the reorder names the new id"
    );
    let _ = std::fs::remove_dir_all(store.dir());
}

#[test]
fn a_write_made_before_the_creations_answer_finds_the_new_container() {
    let mut s = ContainerState::default();
    s.enqueue(Op::Create {
        client_id: "n".into(),
        fields: fields("Стакан", 250),
    });
    // The create went through: its answer is in the file.
    s.outbox.clear();
    s.resolved("n", 101);
    s.set_list(&[pbc(101, "Стакан", 250, 0, true)], 5, 1);
    // A rename the screens queued while it was on its way names the client id.
    let mut copy = s.clone();
    let _ = copy.enqueue(Op::Update {
        target: Ref::Client("n".into()),
        fields: Fields {
            name: Some("Мой стакан".into()),
            ..Default::default()
        },
        expected_seq: 0,
    });
    assert_eq!(names(&copy.view()), ["Мой стакан*"]);
    assert!(matches!(
        copy.outbox[0].op,
        Op::Update {
            target: Ref::Id(101),
            ..
        }
    ));
}
