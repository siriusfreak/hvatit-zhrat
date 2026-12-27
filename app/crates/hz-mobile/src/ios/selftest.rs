//! The bridge selftest. Every result is one line `HZSELFTEST {"op": …, "ok": …, "ms": …, "result" | "error": …}`
//! on stdout (`xcrun simctl launch --console-pty`) and in os_log (`log stream --predicate 'subsystem ==
//! "ru.siriusfrk.hvatit"'`), then a summary line `{"done": true, "ok": n, "failed": […]}`.
//!
//! - `-hz-selftest` / `HZ_SELFTEST=1`: the ops that need no UI: app.info, secure.set/get/delete, photos.status
//!   (+ scan and export when access is granted), health.status, notify.status, notify.schedule.
//! - `-hz-selftest-full` / `HZ_SELFTEST=full`: also the ops that prompt or present system UI (notifications,
//!   Health, microphone, picker, login, share sheet, …). Somebody has to answer the dialogs: in the simulator the
//!   UI test `HvatitUITests/testTapSystemDialogs` does (app/mobile/ios/README.md).
//!
//! Only the channel is used, never `hz_core::native`, so the test does not depend on the core package.
//!
//! What it changes: its keychain item, Health samples and notifications have their own ids (`hz-selftest…`,
//! `hvatit:*:selftest-…`). `notify.schedule` and `notify.cancel_all` replace or drop the app's whole reminder plan
//! and `bg.cancel` its background requests, so the Swift side keeps a copy first (`selftest.snapshot`, a private
//! op registered only in selftest launches) and puts it back at the end (`selftest.restore`), unless the app
//! planned anew meanwhile. Not restorable, full mode only: notifications already delivered (cancel_all removes
//! them) and the badge (left at 0); the app sets both again at its next sync. The basic test's own reminder
//! («Самопроверка») stays and fires a minute later.
use std::sync::Arc;
use std::time::{Duration, Instant};

use hz_core::native::NativeChannel;
use serde_json::{Value, json};

use super::{IosChannel, sys};

const KEY: &str = "hz-selftest";
const STEP_TIMEOUT: Duration = Duration::from_secs(45);
/// The first calls into healthd and usernotificationsd (`selftest.snapshot`, `health.status`, `notify.status`):
/// on a simulator created a minute ago they answer only after their first-boot migration, about two minutes
/// after the first boot, and right after any boot it still takes tens of seconds.
const DAEMON_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Basic,
    Full,
}

pub fn requested() -> Option<Mode> {
    let args: Vec<String> = std::env::args().collect();
    let env = std::env::var("HZ_SELFTEST").unwrap_or_default();
    if args.iter().any(|a| a == "-hz-selftest-full") || env == "full" {
        Some(Mode::Full)
    } else if args.iter().any(|a| a == "-hz-selftest") || env == "1" {
        Some(Mode::Basic)
    } else {
        None
    }
}

/// `HZ_SELFTEST_ONLY=notify,health,…`: only these sections of the full selftest (notify, health, bg, app, audio,
/// camera, sheets, links); all of them by default.
fn wanted(section: &str) -> bool {
    match std::env::var("HZ_SELFTEST_ONLY") {
        Ok(only) if !only.trim().is_empty() => only.split(',').any(|s| s.trim() == section),
        _ => true,
    }
}

struct Run {
    channel: Arc<IosChannel>,
    ok: u32,
    failed: Vec<String>,
}

/// What a step should end with: a result, one of some errors (`camera.capture` is `unavailable` without a
/// camera and `cancelled` when the UI test closes it), or either.
enum Expect {
    Ok,
    Error(&'static str),
    OneOf(&'static [&'static str]),
    OkOr(&'static [&'static str]),
}

impl Expect {
    /// Whether a step that answered (`answered`) or failed with `code` (`timeout` included) met this.
    fn met(&self, answered: bool, code: Option<&str>) -> bool {
        match self {
            Expect::Ok => answered,
            Expect::Error(want) => code == Some(*want),
            Expect::OneOf(wanted) => code.is_some_and(|c| wanted.contains(&c)),
            Expect::OkOr(wanted) => answered || code.is_some_and(|c| wanted.contains(&c)),
        }
    }
}

impl Run {
    async fn step(&mut self, op: &str, args: Value) -> Option<Value> {
        self.expect(op, args, Expect::Ok).await
    }

    async fn expect(&mut self, op: &str, args: Value, expect: Expect) -> Option<Value> {
        self.expect_within(STEP_TIMEOUT, op, args, expect).await
    }

    async fn expect_within(
        &mut self,
        timeout: Duration,
        op: &str,
        args: Value,
        expect: Expect,
    ) -> Option<Value> {
        let started = Instant::now();
        let outcome = tokio::time::timeout(timeout, self.channel.call(op, args)).await;
        let ms = started.elapsed().as_millis() as u64;
        let (mut line, value, code) = match outcome {
            Ok(Ok(result)) => (
                json!({ "op": op, "ok": true, "ms": ms, "result": result }),
                Some(result),
                None,
            ),
            Ok(Err(e)) => {
                let code = e.code.to_string();
                (
                    json!({ "op": op, "ok": false, "ms": ms, "error": { "code": code, "message": e.message } }),
                    None,
                    Some(code),
                )
            }
            Err(_) => (
                json!({ "op": op, "ok": false, "ms": ms,
                        "error": { "code": "timeout", "message": format!("no answer in {} s", timeout.as_secs()) } }),
                None,
                Some("timeout".to_string()),
            ),
        };
        let passed = expect.met(value.is_some(), code.as_deref());
        match expect {
            Expect::Ok => {}
            Expect::Error(want) => line["expected_error"] = json!(want),
            Expect::OneOf(wanted) | Expect::OkOr(wanted) => line["expected_error"] = json!(wanted),
        }
        if !matches!(expect, Expect::Ok) {
            line["ok"] = json!(passed);
        }
        if passed {
            self.ok += 1;
        } else {
            self.failed.push(op.to_string());
        }
        emit(&line);
        value
    }

    fn check(&mut self, what: &str, passed: bool) {
        emit(&json!({ "check": what, "ok": passed }));
        if passed {
            self.ok += 1;
        } else {
            self.failed.push(what.to_string());
        }
    }
}

fn emit(line: &Value) {
    let line = format!("HZSELFTEST {line}");
    println!("{line}");
    sys::os_log(2, &line);
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

fn field<'a>(v: &'a Option<Value>, key: &str) -> Option<&'a Value> {
    v.as_ref().and_then(|v| v.get(key))
}

fn notification(id: &str, at_ms: i64, title: &str, body: &str, category: &str) -> Value {
    json!({ "id": id, "at_ms": at_ms, "title": title, "body": body, "category": category,
            "payload": "hvatit://inbox", "thread": "selftest" })
}

pub async fn run(mode: Mode, channel: Arc<IosChannel>) {
    let mut run = Run {
        channel,
        ok: 0,
        failed: Vec::new(),
    };
    emit(&json!({ "start": now_ms(), "mode": format!("{mode:?}").to_lowercase() }));
    // The app's reminder plan and background requests, which the notify and bg steps replace (module docs).
    // Its first call also waits for usernotificationsd (DAEMON_TIMEOUT).
    let saved = run
        .expect_within(DAEMON_TIMEOUT, "selftest.snapshot", json!({}), Expect::Ok)
        .await
        .is_some();
    basic(&mut run).await;
    if mode == Mode::Full {
        full(&mut run).await;
    }
    if saved {
        let restored = run.step("selftest.restore", json!({})).await;
        let count = |key: &str| field(&restored, key).and_then(Value::as_u64);
        run.check(
            "selftest.restore put the saved plan back",
            count("notifications_failed") == Some(0) && count("tasks_failed") == Some(0),
        );
    }
    if mode == Mode::Full && wanted("links") && super::in_foreground() {
        // Last, because it leaves the app: the app's page in Settings.
        run.step("app.open_settings", json!({})).await;
    }
    emit(&json!({ "done": true, "ok": run.ok, "failed": run.failed }));
}

async fn basic(run: &mut Run) {
    run.step("app.info", json!({})).await;

    let marker = format!("Хватит жрать: проверка связки ключей {}", now_ms());
    run.step("secure.set", json!({ "key": KEY, "value": marker }))
        .await;
    let stored = run.step("secure.get", json!({ "key": KEY })).await;
    run.check(
        "secure.get returns the value secure.set stored",
        field(&stored, "value").and_then(Value::as_str) == Some(marker.as_str()),
    );
    run.step("secure.delete", json!({ "key": KEY })).await;
    let gone = run.step("secure.get", json!({ "key": KEY })).await;
    run.check(
        "secure.get after secure.delete is null",
        field(&gone, "value").is_some_and(Value::is_null),
    );

    let photos = run.step("photos.status", json!({})).await;
    if matches!(
        field(&photos, "status").and_then(Value::as_str),
        Some("authorized" | "limited")
    ) {
        scan_photos(run).await;
    }

    let health = run
        .expect_within(DAEMON_TIMEOUT, "health.status", json!({}), Expect::Ok)
        .await;
    if field(&health, "requested").and_then(Value::as_bool) == Some(true) {
        run.step("health.read_daily", json!({ "days": 3 })).await;
    }

    let status = run
        .expect_within(DAEMON_TIMEOUT, "notify.status", json!({}), Expect::Ok)
        .await;
    let items = json!({ "items": [notification(
        "hz-selftest",
        now_ms() + 60_000,
        "Самопроверка",
        "Напоминания работают. Можно возвращаться к еде — в меру 🙂",
        "reminder",
    )] });
    let scheduled = match field(&status, "status").and_then(Value::as_str) {
        Some("authorized") => run.step("notify.schedule", items).await,
        // Quiet (provisional) permission: a phone schedules; the iOS 27.3 simulator refuses every request of such
        // an app (UNErrorDomain 2003), which the bridge answers as `denied` without touching the plan.
        Some("provisional") => {
            run.expect("notify.schedule", items, Expect::OkOr(&["denied"]))
                .await
        }
        // Not asked yet or switched off: the contract answer is `denied`, not a system error.
        _ => {
            run.expect("notify.schedule", items, Expect::Error("denied"))
                .await;
            return;
        }
    };
    if scheduled.is_some() {
        run.check(
            "notify.schedule scheduled one item",
            field(&scheduled, "scheduled").and_then(Value::as_u64) == Some(1),
        );
    }
}

/// A first page of the library, the export of its first food photo and a second page from the cursor.
async fn scan_photos(run: &mut Run) {
    let Some(page) = run
        .step(
            "photos.scan",
            json!({ "since_ms": 0, "limit": 50, "cursor": "" }),
        )
        .await
    else {
        return;
    };
    let assets = page
        .get("assets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let kinds: Vec<&str> = assets
        .iter()
        .filter_map(|a| a.get("kind").and_then(Value::as_str))
        .collect();
    let count = |k: &str| kinds.iter().filter(|x| **x == k).count();
    run.check(
        &format!(
            "photos.scan classified {} photo(s): {} food, {} receipt, {} scale, {} other",
            assets.len(),
            count("food"),
            count("receipt"),
            count("scale"),
            count("other")
        ),
        !assets.is_empty(),
    );
    let pick = assets
        .iter()
        .find(|a| a.get("kind").and_then(Value::as_str) == Some("food"))
        .or_else(|| assets.first());
    if let Some(id) = pick.and_then(|a| a.get("id")).and_then(Value::as_str) {
        let out = run
            .step(
                "photos.export",
                json!({ "id": id, "max_edge": 1024, "quality": 0.85 }),
            )
            .await;
        let path = field(&out, "path").and_then(Value::as_str).unwrap_or("");
        let edge = field(&out, "width")
            .and_then(Value::as_u64)
            .max(field(&out, "height").and_then(Value::as_u64));
        run.check(
            "photos.export wrote a JPEG ≤ 1024 px that Rust can read",
            is_jpeg(path) && edge <= Some(1024),
        );
    }
    run.expect(
        "photos.export",
        json!({ "id": "no-such-asset/L0/001" }),
        Expect::Error("not_found"),
    )
    .await;
    if let Some(cursor) = page.get("cursor").and_then(Value::as_str) {
        let next = run
            .step(
                "photos.scan",
                json!({ "since_ms": 0, "limit": 50, "cursor": cursor }),
            )
            .await;
        let repeated = field(&next, "assets")
            .and_then(Value::as_array)
            .map(|later| {
                later
                    .iter()
                    .filter(|a| assets.iter().any(|b| b.get("id") == a.get("id")))
                    .count()
            });
        run.check(
            "the second page repeats no photo of the first",
            repeated == Some(0),
        );
    }
    run.expect(
        "photos.scan",
        json!({ "cursor": "not a cursor" }),
        Expect::Error("invalid_args"),
    )
    .await;
}

/// Waits until the scene is in the foreground (sheets need a window), at most 20 s.
async fn foreground() -> bool {
    for _ in 0..200 {
        if super::in_foreground() {
            // The window becomes key a moment after the scene enters the foreground.
            tokio::time::sleep(Duration::from_millis(800)).await;
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

async fn full(run: &mut Run) {
    if !foreground().await {
        run.check("the scene came to the foreground", false);
        return;
    }

    // Notifications: the permission prompt, a schedule, an immediate one, the badge.
    if wanted("notify") {
        let status = run.step("notify.request", json!({})).await;
        run.check(
            "notify.request granted",
            field(&status, "status").and_then(Value::as_str) == Some("authorized"),
        );
        let soon = now_ms();
        let scheduled = run
            .step(
                "notify.schedule",
                json!({ "items": [
                    notification("hz-selftest-1", soon + 60_000, "Обед?", "Если уже поели — сфотографируйте тарелку.", "reminder"),
                    notification("hz-selftest-2", soon + 120_000, "Черновики ждут", "2 приёма пищи ждут подтверждения.", "drafts"),
                    notification("hz-selftest-past", soon - 60_000, "Прошлое", "Не должно запланироваться.", "reminder"),
                ] }),
            )
            .await;
        run.check(
            "notify.schedule skipped the past item",
            field(&scheduled, "scheduled").and_then(Value::as_u64) == Some(2),
        );
        run.step(
            "notify.show",
            json!({ "item": notification("hz-selftest-now", 0, "Хватит жрать", "Самопроверка: так выглядит уведомление.", "drafts") }),
        )
        .await;
        // Time to tap the banner: the tap comes back as a `notification` event (logged as "event: notification …").
        tokio::time::sleep(Duration::from_secs(4)).await;
        run.step("notify.badge", json!({ "count": 3 })).await;
        run.step("notify.badge", json!({ "count": 0 })).await;
        run.step("notify.cancel_all", json!({})).await;
        run.expect(
            "notify.schedule",
            json!({ "items": [{ "id": "x" }] }),
            Expect::Error("invalid_args"),
        )
        .await;
    }

    // Apple Health: the permission sheet, then writes, an upsert, reads and deletes of the test's own samples.
    if wanted("health") {
        let at = now_ms() - 3_600_000;
        let grant = run
            .step(
                "health.request",
                json!({ "write": ["nutrition", "water"], "read": ["weight", "workouts", "steps", "active_energy"] }),
            )
            .await;
        let granted: Vec<&str> = field(&grant, "granted_write")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        run.check(
            "health.request granted nutrition and water",
            granted == ["nutrition", "water"],
        );
        let meal = |id: &str, version: i64, kcal: f64, fiber: f64| {
            json!({ "sync_id": id, "version": version, "at_ms": at, "name": "Борщ, хлеб (самопроверка)",
                    "meal_type": "lunch", "kcal": kcal, "protein_g": 32.1, "fat_g": 20.0, "carbs_g": 80.5, "fiber_g": fiber })
        };
        let written = run
            .step(
                "health.write_meals",
                json!({ "meals": [meal("hvatit:meal:selftest-1", 1, 640.0, 9.0), meal("hvatit:meal:selftest-2", 1, 210.0, 0.0)] }),
            )
            .await;
        run.check(
            "health.write_meals wrote 2",
            field(&written, "written").and_then(Value::as_u64) == Some(2),
        );
        let upsert = run
            .step(
                "health.write_meals",
                json!({ "meals": [meal("hvatit:meal:selftest-1", 2, 700.0, 0.0)] }),
            )
            .await;
        run.check(
            "health.write_meals upserted version 2",
            field(&upsert, "written").and_then(Value::as_u64) == Some(1),
        );
        let water = run
            .step(
                "health.write_water",
                json!({ "items": [{ "sync_id": "hvatit:water:selftest-1", "version": 1, "at_ms": at, "ml": 250 }] }),
            )
            .await;
        run.check(
            "health.write_water wrote 1",
            field(&water, "written").and_then(Value::as_u64) == Some(1),
        );
        run.step("health.status", json!({})).await;
        run.step("health.read_daily", json!({ "days": 3 })).await;
        run.step(
            "health.read_weights",
            json!({ "since_ms": now_ms() - 30 * 86_400_000 }),
        )
        .await;
        run.step(
            "health.read_workouts",
            json!({ "since_ms": now_ms() - 30 * 86_400_000 }),
        )
        .await;
        let deleted = run
            .step(
                "health.delete_meals",
                json!({ "sync_ids": ["hvatit:meal:selftest-1", "hvatit:meal:selftest-2"] }),
            )
            .await;
        run.check(
            "health.delete_meals deleted 2",
            field(&deleted, "deleted").and_then(Value::as_u64) == Some(2),
        );
        let deleted = run
            .step(
                "health.delete_water",
                json!({ "sync_ids": ["hvatit:water:selftest-1"] }),
            )
            .await;
        run.check(
            "health.delete_water deleted 1",
            field(&deleted, "deleted").and_then(Value::as_u64) == Some(1),
        );
        run.expect(
            "health.request",
            json!({ "write": ["vitamins"] }),
            Expect::Error("invalid_args"),
        )
        .await;
    }

    // Background tasks: the simulator never schedules them; a phone answers {}.
    if wanted("bg") {
        run.expect(
            "bg.schedule",
            json!({ "refresh_after_ms": 1_800_000, "processing": true }),
            Expect::Error("unavailable"),
        )
        .await;
        run.step("bg.cancel", json!({})).await;
    }

    // Small things of `app.*`.
    if wanted("app") {
        run.step("app.haptic", json!({ "kind": "success" })).await;
        run.expect(
            "app.haptic",
            json!({ "kind": "boom" }),
            Expect::Error("invalid_args"),
        )
        .await;
        run.step("app.keyboard", json!({ "show": true, "kind": "decimal" }))
            .await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        run.step("app.keyboard", json!({ "show": false })).await;
    }

    // Voice: a short recording (microphone permission: granted with simctl or tapped by the UI test).
    // When audio.start fails, the recorder's queue may still be stuck in the audio system (the simulator without a
    // Mac microphone): further audio calls would only time out the same way, so they are skipped.
    if wanted("audio") && run.step("audio.start", json!({})).await.is_some() {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let level = run.step("audio.level", json!({})).await;
        run.check(
            "audio.level is within 0…1",
            field(&level, "level")
                .and_then(Value::as_f64)
                .is_some_and(|l| (0.0..=1.0).contains(&l)),
        );
        let rec = run.step("audio.stop", json!({})).await;
        let path = field(&rec, "path").and_then(Value::as_str).unwrap_or("");
        let duration = field(&rec, "duration_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        run.check(
            "audio.stop returned an m4a of about 1.5 s",
            path.ends_with(".m4a")
                && std::fs::metadata(path).is_ok_and(|m| m.len() > 0)
                && duration >= 1000,
        );
        run.expect("audio.stop", json!({}), Expect::Error("not_found"))
            .await;
        run.step("audio.cancel", json!({})).await;
    }

    // Camera: closed by the UI test (the iOS 27 simulator has one), or none at all.
    if wanted("camera") {
        run.expect(
            "camera.capture",
            json!({}),
            Expect::OneOf(&["cancelled", "unavailable"]),
        )
        .await;
    }

    // System sheets, closed by the UI test: the picker (Cancel → no items), the login consent (Cancel →
    // cancelled), the share sheet (Close).
    if wanted("sheets") {
        let picked = run.step("photos.pick", json!({ "max": 3 })).await;
        run.check(
            "photos.pick returned a list",
            field(&picked, "items").is_some_and(Value::is_array),
        );
        let login = "https://login.example.org/auth/realms/master/protocol/openid-connect/auth?client_id=hvatit\
                     &response_type=code&redirect_uri=ru.siriusfrk.hvatit%3A%2Foauth2%2Fcallback&scope=openid\
                     &state=selftest&code_challenge=selftest&code_challenge_method=S256";
        run.expect(
            "auth.start",
            json!({ "url": login, "callback_scheme": "ru.siriusfrk.hvatit", "ephemeral": true }),
            Expect::Error("cancelled"),
        )
        .await;
        run.expect(
            "auth.start",
            json!({ "url": "not a url" }),
            Expect::Error("invalid_args"),
        )
        .await;
        run.step(
            "app.share_text",
            json!({ "text": "Хватит жрать: сегодня 1 840 ккал из 2 100" }),
        )
        .await;
        run.expect(
            "photos.manage_limited",
            json!({}),
            Expect::Error("unavailable"),
        )
        .await;
        run.expect("no.such_op", json!({}), Expect::Error("unavailable"))
            .await;
    }

    // Links: the app opens its own scheme (no prompt for the app itself) and gets a `deeplink` event.
    // `app.open_settings` comes after the restore (`run`): it leaves the app.
    if wanted("links") {
        let opened = run
            .step(
                "app.open_url",
                json!({ "url": "ru.siriusfrk.hvatit:/link?code=SELF-TEST" }),
            )
            .await;
        run.check(
            "app.open_url opened the app's own link",
            field(&opened, "opened").and_then(Value::as_bool) == Some(true),
        );
        run.expect(
            "app.open_url",
            json!({ "url": "" }),
            Expect::Error("invalid_args"),
        )
        .await;
    }
}

fn is_jpeg(path: &str) -> bool {
    use std::io::Read;
    let mut head = [0u8; 3];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok()
        && head == [0xFF, 0xD8, 0xFF]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expectations() {
        assert!(Expect::Ok.met(true, None));
        assert!(!Expect::Ok.met(false, Some("denied")));
        assert!(Expect::Error("denied").met(false, Some("denied")));
        assert!(!Expect::Error("denied").met(true, None));
        assert!(!Expect::Error("denied").met(false, Some("timeout")));
        let camera = Expect::OneOf(&["cancelled", "unavailable"]);
        assert!(camera.met(false, Some("unavailable")));
        assert!(!camera.met(true, None));
        // Provisional permission: a schedule or `denied`, but never a timeout or another error.
        let provisional = Expect::OkOr(&["denied"]);
        assert!(provisional.met(true, None));
        assert!(provisional.met(false, Some("denied")));
        assert!(!provisional.met(false, Some("timeout")));
        assert!(!provisional.met(false, Some("internal")));
    }
}
