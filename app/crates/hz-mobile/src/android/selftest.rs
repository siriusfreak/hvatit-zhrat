//! The debug self-test: `adb shell am start -n ru.siriusfrk.hvatit/.MainActivity --ez hz_selftest true` makes
//! `MainActivity` send `{"type": "selftest", "mode": "basic"}`; this runs the native ops that need no person at
//! the screen and writes one logcat line per result (`adb logcat -s hvatit | grep HZSELFTEST`):
//!
//! `HZSELFTEST {"op": …, "ok": …, "ms": …, "result" | "error": …}`, checks as `{"check": …, "ok": …}`, then a
//! summary line. The same format as the iOS self-test.
//!
//! `--es hz_selftest_mode <mode>` runs the steps that open system UI instead (someone, or uiautomator, answers it):
//! `health` (permission screen, then write, read and delete test records), `auth` (a Custom Tab; the redirect is
//! sent with `am start -a android.intent.action.VIEW -d 'ru.siriusfrk.hvatit:/oauth2/callback?code=…'`), `pick`
//! (Photo Picker), `camera` (the camera app), `audio` (two seconds of microphone), `system` (haptics, a Custom Tab,
//! the share sheet, the app's settings, Health Connect, the permission prompts again, then the cancel ops).
//!
//! Two modes check what only shows over time: `scan` pages `photos.scan` to its end, waits [`SCAN_WAIT`] (publish or
//! add pictures meanwhile, e.g. with `adb shell content update`) and scans again from the cursor it got; `health_read`
//! runs only the three Health reads, for a run with the screen off (Health Connect's background rule).
//!
//! `health_meals` reads back what the diary sync wrote: the app's own `NutritionRecord`s of the last
//! [`HEALTH_MEALS_DAYS`] days through the debug-only op `health.read_meals`, one `{"health_meal": …}` line each.
//!
//! Only the channel is used. The secure item has its own key (`hz-selftest`): the real tokens are never touched.
//! `notify.schedule` replaces the reminder plan with one test notification a minute later, `notify.show` posts a
//! drafts notification (when notifications are allowed) and `bg.schedule` arms the background work: debug builds
//! only (`MainActivity` ignores the extras otherwise).
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use hz_core::native::NativeChannel;
use serde_json::{Value, json};

use super::channel;

const KEY: &str = "hz-selftest";
const STEP_TIMEOUT: Duration = Duration::from_secs(30);
/// `scan` mode: the pause between the two scans.
const SCAN_WAIT: Duration = Duration::from_secs(45);
/// `health_read` mode: `am start` brings the Activity to the front for a moment even behind a sleeping screen; the
/// reads wait until it has stopped again.
const HEALTH_READ_PAUSE: Duration = Duration::from_secs(5);
/// Steps that wait for a person (or uiautomator) at a system screen.
const UI_TIMEOUT: Duration = Duration::from_secs(180);
/// `health_meals` mode: how far back the app's own meals are read.
const HEALTH_MEALS_DAYS: i64 = 3;

static RUNNING: AtomicBool = AtomicBool::new(false);

pub(crate) fn spawn(mode: String) {
    if RUNNING.swap(true, Ordering::AcqRel) {
        log::warn!("HZSELFTEST already running");
        return;
    }
    hz_core::rt::spawn(async move {
        run(&mode).await;
        RUNNING.store(false, Ordering::Release);
    });
}

struct Run {
    ok: u32,
    failed: Vec<String>,
    skipped: Vec<String>,
}

impl Run {
    async fn step(&mut self, op: &str, args: Value) -> Option<Value> {
        self.step_with(op, args, STEP_TIMEOUT, |v| v.clone()).await
    }

    /// One op. `shown` is what the log line carries of the result (auth redirects hide their query).
    async fn step_with(
        &mut self,
        op: &str,
        args: Value,
        timeout: Duration,
        shown: impl Fn(&Value) -> Value,
    ) -> Option<Value> {
        let started = Instant::now();
        let outcome = tokio::time::timeout(timeout, channel::shared().call(op, args)).await;
        let ms = started.elapsed().as_millis() as u64;
        let (line, value) = match outcome {
            Ok(Ok(result)) => (
                json!({ "op": op, "ok": true, "ms": ms, "result": shown(&result) }),
                Some(result),
            ),
            Ok(Err(e)) => (
                json!({ "op": op, "ok": false, "ms": ms, "error": { "code": e.code.to_string(), "message": e.message } }),
                None,
            ),
            Err(_) => (
                json!({ "op": op, "ok": false, "ms": ms, "error": { "code": "timeout", "message": format!("no answer in {} s", timeout.as_secs()) } }),
                None,
            ),
        };
        if value.is_some() {
            self.ok += 1;
        } else {
            self.failed.push(op.to_owned());
        }
        emit(&line);
        value
    }

    fn check(&mut self, what: &str, passed: bool) {
        emit(&json!({ "check": what, "ok": passed }));
        if passed {
            self.ok += 1;
        } else {
            self.failed.push(what.to_owned());
        }
    }

    fn skip(&mut self, what: &str, why: &str) {
        emit(&json!({ "skip": what, "why": why }));
        self.skipped.push(what.to_owned());
    }
}

fn emit(line: &Value) {
    log::info!("HZSELFTEST {line}");
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn u64_of(v: &Value, key: &str) -> Option<u64> {
    v.get(key).and_then(Value::as_u64)
}

fn is_jpeg(path: &str) -> bool {
    std::fs::read(path)
        .map(|b| b.starts_with(&[0xFF, 0xD8, 0xFF]))
        .unwrap_or(false)
}

async fn run(mode: &str) {
    emit(
        &json!({ "start": true, "shell": "android", "mode": mode, "version": env!("CARGO_PKG_VERSION") }),
    );
    let mut r = Run {
        ok: 0,
        failed: vec![],
        skipped: vec![],
    };
    match mode {
        "health" => health(&mut r).await,
        "auth" => auth(&mut r).await,
        "pick" => pick(&mut r).await,
        "camera" => camera(&mut r).await,
        "audio" => audio(&mut r).await,
        "system" => system(&mut r).await,
        "scan" => scan(&mut r).await,
        "health_read" => health_read(&mut r).await,
        "health_meals" => health_meals(&mut r).await,
        _ => basic(&mut r).await,
    }
    emit(
        &json!({ "summary": true, "mode": mode, "ok": r.ok, "failed": r.failed, "skipped": r.skipped }),
    );
}

async fn basic(r: &mut Run) {
    if let Some(info) = r.step("app.info", json!({})).await {
        r.check(
            "app.info platform is android",
            str_of(&info, "platform") == "android",
        );
        r.check(
            "app.info has a flavor",
            matches!(str_of(&info, "flavor"), "auto" | "play"),
        );
        r.check(
            "app.info has an installation id",
            str_of(&info, "installation_id").len() >= 32,
        );
        r.check(
            "app.info data_dir exists",
            std::path::Path::new(str_of(&info, "data_dir")).is_dir(),
        );
    }

    // Keystore round trip with a value the JNI string conversion must keep (Cyrillic, an emoji, quotes).
    let value = format!("Хватит жрать ✓ 🍕 \"{}\"", now_ms());
    r.step("secure.set", json!({ "key": KEY, "value": value }))
        .await;
    let got = r.step("secure.get", json!({ "key": KEY })).await;
    r.check(
        "secure.get returns what secure.set stored",
        got.and_then(|v| v.get("value").cloned()) == Some(json!(value)),
    );
    r.step("secure.delete", json!({ "key": KEY })).await;
    let gone = r.step("secure.get", json!({ "key": KEY })).await;
    r.check(
        "secure.get after delete is null",
        gone.and_then(|v| v.get("value").cloned()) == Some(Value::Null),
    );

    let photos = r.step("photos.status", json!({})).await.unwrap_or_default();
    let auto = photos
        .get("auto_supported")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if auto && matches!(str_of(&photos, "status"), "authorized" | "limited") {
        if let Some(page) = r
            .step(
                "photos.scan",
                json!({ "since_ms": 0, "limit": 50, "cursor": "" }),
            )
            .await
        {
            let assets = page
                .get("assets")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let kinds: Vec<String> = assets
                .iter()
                .map(|a| format!("{}:{}", str_of(a, "id"), str_of(a, "kind")))
                .collect();
            emit(
                &json!({ "scan": { "assets": assets.len(), "kinds": kinds, "more": page.get("more") } }),
            );
            r.check(
                "photos.scan returns a cursor",
                !str_of(&page, "cursor").is_empty(),
            );
            let first = assets
                .iter()
                .find(|a| str_of(a, "kind") == "food")
                .or(assets.first());
            match first.map(|a| str_of(a, "id").to_owned()) {
                Some(id) => {
                    if let Some(out) = r
                        .step(
                            "photos.export",
                            json!({ "id": id, "max_edge": 1024, "quality": 0.8 }),
                        )
                        .await
                    {
                        let path = str_of(&out, "path").to_owned();
                        r.check("photos.export wrote a JPEG", is_jpeg(&path));
                        let (w, h) = (
                            u64_of(&out, "width").unwrap_or(0),
                            u64_of(&out, "height").unwrap_or(0),
                        );
                        r.check(
                            "photos.export fits max_edge",
                            w > 0 && h > 0 && w.max(h) <= 1024,
                        );
                        let _ = std::fs::remove_file(path);
                    }
                }
                None => r.skip("photos.export", "the scan returned no assets"),
            }
        }
    } else {
        r.skip(
            "photos.scan",
            if auto {
                "no photo access granted"
            } else {
                "this flavor has no library scan"
            },
        );
    }

    r.step("health.status", json!({})).await;
    let notify = r.step("notify.status", json!({})).await.unwrap_or_default();
    if str_of(&notify, "status") == "authorized" {
        // A drafts notification now, with its «Подтвердить все» action (→ ConfirmAllWorker → a `confirm_all` run
        // with this payload: logcat says how many drafts it names). The ids do not exist: nothing gets confirmed.
        r.step(
            "notify.show",
            json!({ "item": {
                "id": "selftest-drafts",
                "at_ms": now_ms(),
                "title": "Нашёл 2 приёма пищи",
                "body": "Борщ и пицца, судя по фото. Подтвердите — или поправьте, если это был не борщ.",
                "category": "drafts",
                "payload": "hvatit://inbox?drafts=900001:1,900002:3",
                "thread": "drafts",
            } }),
        )
        .await;
    } else {
        r.skip("notify.show", "notifications are not allowed");
    }
    // The hourly SyncWorker and, with photo access in the `auto` flavor, the MediaStore job.
    r.step(
        "bg.schedule",
        json!({ "refresh_after_ms": 1_800_000, "processing": true }),
    )
    .await;

    let id = format!("selftest-{}", now_ms());
    let scheduled = r
        .step(
            "notify.schedule",
            json!({ "items": [{
                "id": id,
                "at_ms": now_ms() + 60_000,
                "title": "Самопроверка «Хватит жрать»",
                "body": "Если вы это читаете — напоминания работают. Можно идти есть.",
                "category": "reminder",
                "payload": "hvatit://today",
                "thread": "selftest",
            }] }),
        )
        .await;
    r.check(
        "notify.schedule armed one item",
        scheduled.and_then(|v| u64_of(&v, "scheduled")) == Some(1),
    );
}

/// Health Connect end to end: the permission screen, an upsert, reads, deletes (test records, removed again).
async fn health(r: &mut Run) {
    let status = r.step("health.status", json!({})).await.unwrap_or_default();
    if status.get("available").and_then(Value::as_bool) != Some(true) {
        r.skip("health", "Health Connect is not available");
        return;
    }
    let scopes = json!({ "write": ["nutrition", "water"], "read": ["weight", "workouts", "steps", "active_energy"] });
    let Some(grant) = r
        .step_with("health.request", scopes, UI_TIMEOUT, |v| v.clone())
        .await
    else {
        return;
    };
    let granted = |k: &str, s: &str| {
        grant
            .get(k)
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(s)))
    };
    r.check(
        "nutrition write granted",
        granted("granted_write", "nutrition"),
    );
    r.check("water write granted", granted("granted_write", "water"));

    let stamp = now_ms();
    let meal_id = format!("hvatit:meal:selftest-{stamp}");
    let water_id = format!("hvatit:water:selftest-{stamp}");
    let meal = |version: i64, kcal: f64| {
        json!({ "meals": [{
            "sync_id": meal_id, "version": version, "at_ms": stamp - 30 * 60_000,
            "name": "Самопроверка: борщ, хлеб", "meal_type": "lunch",
            "kcal": kcal, "protein_g": 32.1, "fat_g": 20.0, "carbs_g": 80.5, "fiber_g": 9.0,
        }] })
    };
    let written = r.step("health.write_meals", meal(1, 640.0)).await;
    r.check(
        "health.write_meals wrote one",
        written.and_then(|v| u64_of(&v, "written")) == Some(1),
    );
    // The same sync id with a higher version replaces the record.
    let upsert = r.step("health.write_meals", meal(2, 700.0)).await;
    r.check(
        "health.write_meals upserts",
        upsert.and_then(|v| u64_of(&v, "written")) == Some(1),
    );
    let water = r
        .step(
            "health.write_water",
            json!({ "items": [{ "sync_id": water_id, "version": 1, "at_ms": stamp - 20 * 60_000, "ml": 250 }] }),
        )
        .await;
    r.check(
        "health.write_water wrote one",
        water.and_then(|v| u64_of(&v, "written")) == Some(1),
    );

    if let Some(daily) = r.step("health.read_daily", json!({ "days": 3 })).await {
        let days = daily
            .get("days")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        r.check("health.read_daily has 3 days", days.len() == 3);
    }
    let month_ago = stamp - 30 * 24 * 3_600_000;
    r.step("health.read_weights", json!({ "since_ms": month_ago }))
        .await;
    r.step("health.read_workouts", json!({ "since_ms": month_ago }))
        .await;

    let deleted = r
        .step("health.delete_meals", json!({ "sync_ids": [meal_id] }))
        .await;
    r.check(
        "health.delete_meals deleted one",
        deleted.and_then(|v| u64_of(&v, "deleted")) == Some(1),
    );
    let deleted = r
        .step("health.delete_water", json!({ "sync_ids": [water_id] }))
        .await;
    r.check(
        "health.delete_water deleted one",
        deleted.and_then(|v| u64_of(&v, "deleted")) == Some(1),
    );
}

/// `photos.scan` from the start to its end, a pause, then from the cursor it returned: what was published or added
/// during the pause must come back (`HZSELFTEST {"rescan": …}` lists it).
async fn scan(r: &mut Run) {
    let status = r.step("photos.status", json!({})).await.unwrap_or_default();
    if !matches!(str_of(&status, "status"), "authorized" | "limited") {
        r.skip("scan", "no photo access granted (or the play flavor)");
        return;
    }
    let Some((first, cursor)) = scan_to_end(r, String::new()).await else {
        return;
    };
    emit(&json!({ "scanned": { "assets": first, "cursor": cursor } }));
    emit(&json!({ "waiting_s": SCAN_WAIT.as_secs() }));
    tokio::time::sleep(SCAN_WAIT).await;
    if let Some((again, cursor)) = scan_to_end(r, cursor).await {
        emit(&json!({ "rescan": { "assets": again, "cursor": cursor } }));
    }
}

/// Pages `photos.scan` until `more` is false: the ids returned and the last cursor.
async fn scan_to_end(r: &mut Run, mut cursor: String) -> Option<(Vec<String>, String)> {
    let mut ids = Vec::new();
    for _ in 0..50 {
        let page = r
            .step(
                "photos.scan",
                json!({ "since_ms": 0, "limit": 20, "cursor": cursor }),
            )
            .await?;
        if let Some(assets) = page.get("assets").and_then(Value::as_array) {
            ids.extend(assets.iter().map(|a| str_of(a, "id").to_owned()));
        }
        cursor = str_of(&page, "cursor").to_owned();
        if page.get("more").and_then(Value::as_bool) != Some(true) {
            return Some((ids, cursor));
        }
    }
    r.check("photos.scan reached its end in 50 pages", false);
    None
}

/// The Health reads alone (no permission screen): with the screen off they show Health Connect's background rule,
/// `unavailable` without READ_HEALTH_DATA_IN_BACKGROUND, data with it, and never `denied` for a granted scope.
async fn health_read(r: &mut Run) {
    tokio::time::sleep(HEALTH_READ_PAUSE).await;
    r.step("health.status", json!({})).await;
    let month_ago = now_ms() - 30 * 24 * 3_600_000;
    r.step("health.read_daily", json!({ "days": 3 })).await;
    r.step("health.read_weights", json!({ "since_ms": month_ago }))
        .await;
    r.step("health.read_workouts", json!({ "since_ms": month_ago }))
        .await;
}

/// The meals the diary sync wrote into Health Connect, as Health Connect keeps them (sync id, version, time, name,
/// nutrients): an e2e run compares them with the server's diary.
async fn health_meals(r: &mut Run) {
    let since = now_ms() - HEALTH_MEALS_DAYS * 24 * 3_600_000;
    let Some(out) = r
        .step_with(
            "health.read_meals",
            json!({ "since_ms": since }),
            STEP_TIMEOUT,
            |v| json!({ "meals": v.get("meals").and_then(Value::as_array).map_or(0, Vec::len) }),
        )
        .await
    else {
        return;
    };
    let meals = out
        .get("meals")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for m in &meals {
        emit(&json!({ "health_meal": m }));
    }
    r.check(
        "every record carries a diary sync id and version",
        meals.iter().all(|m| {
            str_of(m, "sync_id").starts_with(hz_core::health::MEAL_PREFIX)
                && m.get("version")
                    .and_then(Value::as_i64)
                    .is_some_and(|v| v > 0)
        }),
    );
}

/// The login browser: a Custom Tab on a harmless page; the test sends the redirect itself (or presses Back).
async fn auth(r: &mut Run) {
    let args = json!({ "url": "https://example.com/?hz_selftest=1", "callback_scheme": hz_core::URL_SCHEME, "ephemeral": false });
    let redacted =
        |v: &Value| json!({ "redirect_url": super::events::redact(str_of(v, "redirect_url")) });
    if let Some(out) = r.step_with("auth.start", args, UI_TIMEOUT, redacted).await {
        r.check(
            "auth.start returned the app's redirect",
            str_of(&out, "redirect_url").starts_with(hz_core::MOBILE_REDIRECT_URI),
        );
    }
}

/// The system Photo Picker: pick up to three.
async fn pick(r: &mut Run) {
    if let Some(out) = r
        .step_with("photos.pick", json!({ "max": 3 }), UI_TIMEOUT, |v| {
            v.clone()
        })
        .await
    {
        let items = out
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        r.check("photos.pick returned items", !items.is_empty());
        r.check(
            "picked items are JPEGs ≤ 2048 px",
            items.iter().all(|i| {
                is_jpeg(str_of(i, "path"))
                    && u64_of(i, "width")
                        .unwrap_or(0)
                        .max(u64_of(i, "height").unwrap_or(0))
                        <= 2048
            }),
        );
    }
}

/// The camera app: one picture.
async fn camera(r: &mut Run) {
    if let Some(out) = r
        .step_with("camera.capture", json!({}), UI_TIMEOUT, |v| v.clone())
        .await
    {
        r.check("camera.capture wrote a JPEG", is_jpeg(str_of(&out, "path")));
    }
}

/// Two seconds of microphone, levels polled like the UI's meter.
async fn audio(r: &mut Run) {
    if r.step_with("audio.start", json!({}), UI_TIMEOUT, |v| v.clone())
        .await
        .is_none()
    {
        return;
    }
    let mut levels = vec![];
    for _ in 0..4 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if let Ok(v) = channel::shared().call("audio.level", json!({})).await {
            levels.push(v.get("level").and_then(Value::as_f64).unwrap_or(-1.0));
        }
    }
    r.check(
        "audio.level answers 0…1",
        levels.len() == 4 && levels.iter().all(|l| (0.0..=1.0).contains(l)),
    );
    if let Some(out) = r.step("audio.stop", json!({})).await {
        let path = str_of(&out, "path").to_owned();
        let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        r.check(
            "audio.stop wrote an m4a",
            bytes > 0 && path.ends_with(".m4a") && str_of(&out, "mime") == "audio/mp4",
        );
        r.check(
            "audio duration ≈ 2 s",
            u64_of(&out, "duration_ms").is_some_and(|d| (1_500..=5_000).contains(&d)),
        );
        let _ = std::fs::remove_file(path);
    }
}

/// The ops that only hand something to the system: each opens its screen and answers at once.
async fn system(r: &mut Run) {
    r.step("app.haptic", json!({ "kind": "success" })).await;
    r.step("app.keyboard", json!({ "show": false })).await;
    if let Some(out) = r
        .step(
            "app.open_url",
            json!({ "url": "https://hvatit.siriusfrk.me/privacy" }),
        )
        .await
    {
        r.check(
            "app.open_url opened",
            out.get("opened").and_then(Value::as_bool) == Some(true),
        );
    }
    r.step(
        "app.share_text",
        json!({ "text": "Самопроверка «Хватит жрать»: 1 840 ккал, и это был только завтрак." }),
    )
    .await;
    r.step("app.open_settings", json!({})).await;
    r.step("health.open", json!({})).await;
    // Already granted (or refused for good) answers at once; otherwise the system prompt appears.
    r.step_with("photos.request", json!({}), UI_TIMEOUT, |v| v.clone())
        .await;
    r.step_with("notify.request", json!({}), UI_TIMEOUT, |v| v.clone())
        .await;
    r.step("notify.badge", json!({ "count": 3 })).await;
    // Undo what the basic self-test armed.
    r.step("audio.cancel", json!({})).await;
    r.step("notify.cancel_all", json!({})).await;
    r.step("bg.cancel", json!({})).await;
    let unknown = channel::shared().call("nonexistent.op", json!({})).await;
    r.check(
        "an unknown op answers `unavailable`",
        matches!(unknown, Err(ref e) if e.code == hz_core::platform::ErrorCode::Unavailable),
    );
}
