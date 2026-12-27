//! Every op against BRIDGE.md: name, argument shape, result decoding, errors.
use std::{
    collections::{HashMap, VecDeque},
    sync::Mutex,
};

use super::*;
use crate::rt::block_on;

#[derive(Default)]
struct FakeChannel {
    calls: Mutex<Vec<(String, Value)>>,
    replies: Mutex<HashMap<String, VecDeque<Result<Value, PlatformError>>>>,
}

impl FakeChannel {
    fn reply(&self, op: &str, v: Value) {
        self.replies
            .lock()
            .unwrap()
            .entry(op.into())
            .or_default()
            .push_back(Ok(v));
    }

    fn fail(&self, op: &str, code: ErrorCode, msg: &str) {
        self.replies
            .lock()
            .unwrap()
            .entry(op.into())
            .or_default()
            .push_back(Err(PlatformError::new(code, msg)));
    }

    /// The arguments of the last call of `op` (panics when there was none).
    fn args(&self, op: &str) -> Value {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(o, _)| o == op)
            .map(|(_, a)| a.clone())
            .unwrap_or_else(|| panic!("{op} not called"))
    }

    fn ops(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|(o, _)| o.clone())
            .collect()
    }
}

impl NativeChannel for Arc<FakeChannel> {
    fn call(&self, op: &str, args: Value) -> BoxFuture<'static, Result<Value, PlatformError>> {
        self.calls.lock().unwrap().push((op.to_string(), args));
        let r = self
            .replies
            .lock()
            .unwrap()
            .get_mut(op)
            .and_then(|q| q.pop_front())
            .unwrap_or(Ok(json!({})));
        Box::pin(futures::future::ready(r))
    }
}

fn setup() -> (Arc<FakeChannel>, Arc<NativePlatform>, Platform) {
    let ch = Arc::new(FakeChannel::default());
    let np = NativePlatform::new(Arc::new(ch.clone()));
    let p = np.platform("https://hvatit.siriusfrk.me");
    (ch, np, p)
}

#[test]
fn app_ops() {
    let (ch, _np, p) = setup();
    ch.reply(
        "app.info",
        json!({"platform": "ios", "os_version": "27.2", "app_version": "1.0.0", "build": "42", "device_model": "iPhone17,1",
               "flavor": "", "locale": "ru_RU", "timezone": "Europe/Berlin", "data_dir": "/data", "cache_dir": "/cache",
               "installation_id": "uuid-1"}),
    );
    let info = block_on(p.system.info()).unwrap();
    assert_eq!(info.platform, "ios");
    assert_eq!(info.data_dir, std::path::PathBuf::from("/data"));
    assert_eq!(info.installation_id, "uuid-1");
    assert_eq!(ch.args("app.info"), json!({}));

    ch.reply("app.open_url", json!({"opened": true}));
    block_on(
        p.system
            .open_url("https://hvatit.siriusfrk.me/privacy".into()),
    )
    .unwrap();
    assert_eq!(
        ch.args("app.open_url"),
        json!({"url": "https://hvatit.siriusfrk.me/privacy"})
    );
    ch.reply("app.open_url", json!({"opened": false}));
    assert_eq!(
        block_on(p.system.open_url("x".into())).unwrap_err().code,
        ErrorCode::Unavailable
    );

    block_on(p.system.share_text("Мой день".into())).unwrap();
    assert_eq!(ch.args("app.share_text"), json!({"text": "Мой день"}));
    block_on(p.system.open_settings()).unwrap();
    assert_eq!(ch.args("app.open_settings"), json!({}));

    // Fire and forget: the call goes out on the runtime.
    p.system.haptic(Haptic::Success);
    p.system.keyboard(true, KeyboardKind::Decimal);
    for _ in 0..100 {
        if ch.ops().iter().any(|o| o == "app.keyboard")
            && ch.ops().iter().any(|o| o == "app.haptic")
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(ch.args("app.haptic"), json!({"kind": "success"}));
    assert_eq!(
        ch.args("app.keyboard"),
        json!({"show": true, "kind": "decimal"})
    );
}

#[test]
fn auth_and_secure_ops() {
    let (ch, _np, p) = setup();
    assert_eq!(
        p.auth.redirect_uri(),
        "ru.siriusfrk.hvatit:/oauth2/callback"
    );
    ch.reply(
        "auth.start",
        json!({"redirect_url": "ru.siriusfrk.hvatit:/oauth2/callback?code=c&state=s"}),
    );
    let url = block_on(p.auth.start("https://kc/auth?x=1".into())).unwrap();
    assert_eq!(url, "ru.siriusfrk.hvatit:/oauth2/callback?code=c&state=s");
    assert_eq!(
        ch.args("auth.start"),
        json!({"url": "https://kc/auth?x=1", "callback_scheme": "ru.siriusfrk.hvatit", "ephemeral": false})
    );
    ch.fail("auth.start", ErrorCode::Cancelled, "closed");
    assert_eq!(
        block_on(p.auth.start("u".into())).unwrap_err().code,
        ErrorCode::Cancelled
    );

    ch.reply("secure.get", json!({"value": null}));
    assert_eq!(block_on(p.secure.get("tokens".into())).unwrap(), None);
    ch.reply("secure.get", json!({"value": "{\"access\":\"a\"}"}));
    assert_eq!(
        block_on(p.secure.get("tokens".into())).unwrap().as_deref(),
        Some("{\"access\":\"a\"}")
    );
    assert_eq!(ch.args("secure.get"), json!({"key": "tokens"}));
    block_on(p.secure.set("tokens".into(), "v".into())).unwrap();
    assert_eq!(
        ch.args("secure.set"),
        json!({"key": "tokens", "value": "v"})
    );
    block_on(p.secure.delete("pending_login".into())).unwrap();
    assert_eq!(ch.args("secure.delete"), json!({"key": "pending_login"}));
}

#[test]
fn photo_ops() {
    let (ch, _np, p) = setup();
    ch.reply(
        "photos.status",
        json!({"status": "limited", "auto_supported": true}),
    );
    let st = block_on(p.photos.status()).unwrap();
    assert_eq!(
        st,
        PhotoStatus {
            status: PhotoAccess::Limited,
            auto_supported: true
        }
    );
    ch.reply(
        "photos.request",
        json!({"status": "authorized", "auto_supported": false}),
    );
    assert!(!block_on(p.photos.request()).unwrap().auto_supported);
    block_on(p.photos.manage_limited()).unwrap();
    assert!(ch.ops().contains(&"photos.manage_limited".to_string()));

    ch.reply(
        "photos.scan",
        json!({"assets": [
            {"id": "A1", "taken_ms": 1735123456000i64, "width": 4032, "height": 3024, "kind": "food", "score": 0.91,
             "labels": [["food", 0.91], ["salad", 0.62]], "screenshot": false, "burst": ""},
            {"id": "A2", "taken_ms": 1735123457000i64, "kind": "other"}
        ], "cursor": "c2", "more": true}),
    );
    let page = block_on(p.photos.scan(1_735_000_000_000, 200, "c1".into())).unwrap();
    assert_eq!(
        ch.args("photos.scan"),
        json!({"since_ms": 1735000000000i64, "limit": 200, "cursor": "c1"})
    );
    assert_eq!(page.cursor, "c2");
    assert!(page.more);
    assert_eq!(
        page.assets[0].labels,
        vec![("food".to_string(), 0.91), ("salad".to_string(), 0.62)]
    );
    assert_eq!(page.assets[0].kind, AssetKind::Food);
    assert_eq!(page.assets[1].kind, AssetKind::Other);
    assert_eq!((page.assets[1].width, page.assets[1].score), (0, 0.0));

    ch.reply(
        "photos.export",
        json!({"path": "/cache/x.jpg", "width": 2048, "height": 1536, "bytes": 812345}),
    );
    let e = block_on(p.photos.export("A1".into(), 2048, 0.85)).unwrap();
    assert_eq!(
        ch.args("photos.export"),
        json!({"id": "A1", "max_edge": 2048, "quality": 0.85})
    );
    assert_eq!(
        (e.width, e.height, e.bytes, e.taken_ms),
        (2048, 1536, 812345, None)
    );
    ch.fail("photos.export", ErrorCode::NotFound, "deleted");
    assert_eq!(
        block_on(p.photos.export("gone".into(), 2048, 0.85))
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );

    ch.reply(
        "photos.pick",
        json!({"items": [{"path": "/cache/p1.jpg", "taken_ms": 1735, "width": 10, "height": 20}, {"path": "/cache/p2.jpg", "taken_ms": null, "width": 1, "height": 1}]}),
    );
    let items = block_on(p.photos.pick(10)).unwrap();
    assert_eq!(ch.args("photos.pick"), json!({"max": 10}));
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].taken_ms, Some(1735));
    assert_eq!(items[1].taken_ms, None);

    ch.reply(
        "camera.capture",
        json!({"path": "/cache/c.jpg", "width": 3, "height": 4}),
    );
    let c = block_on(p.photos.capture()).unwrap();
    assert_eq!(c.path, std::path::PathBuf::from("/cache/c.jpg"));
    assert_eq!(ch.args("camera.capture"), json!({}));
}

#[test]
fn health_ops() {
    let (ch, _np, p) = setup();
    ch.reply(
        "health.status",
        json!({"available": true, "needs_install": false, "requested": true}),
    );
    assert!(block_on(p.health.status()).unwrap().available);
    ch.reply(
        "health.request",
        json!({"granted_write": ["nutrition"], "granted_read": ["weight", "steps"]}),
    );
    let g = block_on(p.health.request(HealthScopes {
        write: vec!["nutrition".into(), "water".into()],
        read: vec!["weight".into(), "steps".into()],
    }))
    .unwrap();
    assert_eq!(
        ch.args("health.request"),
        json!({"write": ["nutrition", "water"], "read": ["weight", "steps"]})
    );
    assert_eq!(g.granted_write, vec!["nutrition"]);

    let meal = HealthMeal {
        sync_id: "hvatit:meal:123".into(),
        version: 4711,
        at_ms: 1735,
        name: "Борщ, хлеб".into(),
        meal_type: "lunch".into(),
        kcal: 640.0,
        protein_g: 32.1,
        fat_g: 20.0,
        carbs_g: 80.5,
        fiber_g: 9.0,
    };
    ch.reply("health.write_meals", json!({"written": 1}));
    assert_eq!(block_on(p.health.write_meals(vec![meal])).unwrap(), 1);
    assert_eq!(
        ch.args("health.write_meals"),
        json!({"meals": [{"sync_id": "hvatit:meal:123", "version": 4711, "at_ms": 1735, "name": "Борщ, хлеб", "meal_type": "lunch",
                          "kcal": 640.0, "protein_g": 32.1, "fat_g": 20.0, "carbs_g": 80.5, "fiber_g": 9.0}]})
    );
    ch.reply("health.delete_meals", json!({"deleted": 2}));
    assert_eq!(
        block_on(
            p.health
                .delete_meals(vec!["hvatit:meal:1".into(), "hvatit:meal:2".into()])
        )
        .unwrap(),
        2
    );
    assert_eq!(
        ch.args("health.delete_meals"),
        json!({"sync_ids": ["hvatit:meal:1", "hvatit:meal:2"]})
    );
    ch.reply("health.write_water", json!({"written": 1}));
    block_on(p.health.write_water(vec![HealthWater {
        sync_id: "hvatit:water:9".into(),
        version: 77,
        at_ms: 5,
        ml: 250,
    }]))
    .unwrap();
    assert_eq!(
        ch.args("health.write_water"),
        json!({"items": [{"sync_id": "hvatit:water:9", "version": 77, "at_ms": 5, "ml": 250}]})
    );
    block_on(p.health.delete_water(vec!["hvatit:water:9".into()])).unwrap();
    assert_eq!(
        ch.args("health.delete_water"),
        json!({"sync_ids": ["hvatit:water:9"]})
    );

    ch.reply(
        "health.read_weights",
        json!({"samples": [{"id": "u1", "at_ms": 10, "kg": 81.2}]}),
    );
    let w = block_on(p.health.read_weights(7)).unwrap();
    assert_eq!(ch.args("health.read_weights"), json!({"since_ms": 7}));
    assert_eq!(
        w,
        vec![WeightSample {
            id: "u1".into(),
            at_ms: 10,
            kg: 81.2
        }]
    );
    ch.reply(
        "health.read_workouts",
        json!({"workouts": [{"id": "u2", "start_ms": 1, "end_ms": 2, "type": "running", "title": "", "active_kcal": 312.5, "distance_km": 5.1}]}),
    );
    let wo = block_on(p.health.read_workouts(8)).unwrap();
    assert_eq!(ch.args("health.read_workouts"), json!({"since_ms": 8}));
    assert_eq!(wo[0].kind, "running");
    ch.reply(
        "health.read_daily",
        json!({"days": [{"date": "2026-12-26", "steps": 8123, "active_kcal": 410}]}),
    );
    let d = block_on(p.health.read_daily(7)).unwrap();
    assert_eq!(ch.args("health.read_daily"), json!({"days": 7}));
    assert_eq!(d[0].steps, 8123);
    block_on(p.health.open()).unwrap();
    ch.fail("health.write_meals", ErrorCode::Denied, "no");
    assert_eq!(
        block_on(p.health.write_meals(vec![])).unwrap_err().code,
        ErrorCode::Denied
    );
}

#[test]
fn notify_bg_and_audio_ops() {
    let (ch, _np, p) = setup();
    ch.reply("notify.status", json!({"status": "provisional"}));
    assert_eq!(
        block_on(p.notifier.status()).unwrap(),
        NotifyAccess::Provisional
    );
    ch.reply("notify.request", json!({"status": "denied"}));
    assert_eq!(
        block_on(p.notifier.request()).unwrap(),
        NotifyAccess::Denied
    );
    let n = LocalNotification {
        id: "meal-20261226-1330".into(),
        at_ms: 1,
        title: "Обед?".into(),
        body: "…".into(),
        category: NotifyCategory::Reminder,
        payload: "hvatit://add".into(),
        thread: "reminders".into(),
    };
    ch.reply("notify.schedule", json!({"scheduled": 1}));
    assert_eq!(block_on(p.notifier.schedule(vec![n.clone()])).unwrap(), 1);
    assert_eq!(
        ch.args("notify.schedule"),
        json!({"items": [{"id": "meal-20261226-1330", "at_ms": 1, "title": "Обед?", "body": "…", "category": "reminder",
                          "payload": "hvatit://add", "thread": "reminders"}]})
    );
    let mut d = n.clone();
    d.category = NotifyCategory::Drafts;
    block_on(p.notifier.show(d)).unwrap();
    assert_eq!(ch.args("notify.show")["item"]["category"], json!("drafts"));
    block_on(p.notifier.badge(3)).unwrap();
    assert_eq!(ch.args("notify.badge"), json!({"count": 3}));
    block_on(p.notifier.cancel_all()).unwrap();
    assert_eq!(ch.args("notify.cancel_all"), json!({}));

    block_on(p.background.schedule(1_800_000, true)).unwrap();
    assert_eq!(
        ch.args("bg.schedule"),
        json!({"refresh_after_ms": 1800000, "processing": true})
    );
    block_on(p.background.cancel()).unwrap();
    assert!(ch.ops().contains(&"bg.cancel".to_string()));

    ch.fail("audio.start", ErrorCode::Denied, "mic");
    assert_eq!(
        block_on(p.audio.start()).unwrap_err().code,
        ErrorCode::Denied
    );
    for _ in 0..50 {
        ch.reply("audio.level", json!({"level": 0.5}));
    }
    block_on(p.audio.start()).unwrap();
    for _ in 0..200 {
        if p.audio.level() > 0.0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(p.audio.level(), 0.5);
    ch.reply(
        "audio.stop",
        json!({"path": "/cache/v.m4a", "mime": "audio/mp4", "duration_ms": 5400}),
    );
    let rec = block_on(p.audio.stop()).unwrap();
    assert_eq!((rec.mime.as_str(), rec.duration_ms), ("audio/mp4", 5400));
    block_on(p.audio.cancel()).unwrap();
}

#[test]
fn results_and_errors_from_the_transport() {
    assert_eq!(
        parse_result(r#"{"value": 1}"#).unwrap(),
        json!({"value": 1})
    );
    let e = parse_result(r#"{"error": {"code": "denied", "message": "Нет доступа"}}"#).unwrap_err();
    assert_eq!(
        (e.code, e.message.as_str()),
        (ErrorCode::Denied, "Нет доступа")
    );
    assert_eq!(
        parse_result(r#"{"error": {"code": "something_new"}}"#)
            .unwrap_err()
            .code,
        ErrorCode::Internal
    );
    assert_eq!(
        parse_result("not json").unwrap_err().code,
        ErrorCode::Internal
    );
    assert_eq!(
        parse_result("[1, 2]").unwrap_err().code,
        ErrorCode::Internal
    );
    assert!(parse_result(r#"{"error": null, "ok": true}"#).is_ok());
    // A transport that passes the raw error object through as a success is still caught.
    let (ch, _np, p) = setup();
    ch.reply(
        "photos.status",
        json!({"error": {"code": "unavailable", "message": "no"}}),
    );
    assert_eq!(
        block_on(p.photos.status()).unwrap_err().code,
        ErrorCode::Unavailable
    );
    // A malformed success is an internal error, never a panic.
    ch.reply("photos.status", json!({"status": "sideways"}));
    assert_eq!(
        block_on(p.photos.status()).unwrap_err().code,
        ErrorCode::Internal
    );
}

#[test]
fn events_from_native() {
    let (_ch, np, p) = setup();
    let mut rx = p.events.subscribe();
    np.deliver_event(r#"{"type": "deeplink", "url": "ru.siriusfrk.hvatit:/link?code=HZ7K-3MQ9"}"#);
    np.deliver_event(r#"{"type": "notification", "id": "drafts-ready-5", "payload": "hvatit://inbox", "action": "confirm_all"}"#);
    np.deliver_event(r#"{"type": "photos_changed"}"#);
    np.deliver_event(r#"{"type": "lifecycle", "state": "foreground"}"#);
    np.deliver_event(r#"{"type": "share", "paths": ["/cache/s1.jpg"]}"#);
    np.deliver_event(
        r#"{"type": "auth_redirect", "url": "ru.siriusfrk.hvatit:/oauth2/callback?code=x"}"#,
    );
    np.deliver_event(r#"{"type": "from_the_future"}"#);
    np.deliver_event("garbage");
    let got: Vec<PlatformEvent> = (0..6).map(|_| rx.try_recv().unwrap()).collect();
    assert_eq!(
        got[0],
        PlatformEvent::Deeplink {
            url: "ru.siriusfrk.hvatit:/link?code=HZ7K-3MQ9".into()
        }
    );
    assert_eq!(
        got[1],
        PlatformEvent::Notification {
            id: "drafts-ready-5".into(),
            payload: "hvatit://inbox".into(),
            action: "confirm_all".into()
        }
    );
    assert_eq!(got[2], PlatformEvent::PhotosChanged);
    assert_eq!(
        got[3],
        PlatformEvent::Lifecycle {
            state: "foreground".into()
        }
    );
    assert_eq!(
        got[4],
        PlatformEvent::Share {
            paths: vec!["/cache/s1.jpg".into()]
        }
    );
    assert!(matches!(got[5], PlatformEvent::AuthRedirect { .. }));
    assert!(rx.try_recv().is_err(), "unknown events are dropped");
    assert_eq!(
        parse_event(r#"{"type": "notification", "id": "x"}"#).unwrap(),
        PlatformEvent::Notification {
            id: "x".into(),
            payload: String::new(),
            action: String::new()
        }
    );
}
