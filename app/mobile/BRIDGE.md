# Native bridge contract (Rust ⇄ Swift / Kotlin)

The app's logic and UI are Rust. Operating-system APIs that are awkward or impossible from Rust (HealthKit,
PhotoKit + Vision, ASWebAuthenticationSession, Keychain, UNUserNotificationCenter, BGTaskScheduler; Health Connect,
MediaStore + ML Kit, Custom Tabs, Keystore, AlarmManager, WorkManager) sit behind ONE asynchronous call:

```
call(op: string, args: JSON object) -> JSON object      // resolves exactly once
```

and ONE event stream from native to Rust:

```
event(json: JSON object)                                 // {"type": "...", ...}
```

Rust side: `hz_core::native::NativeChannel` (trait) is implemented by `hz-mobile` (iOS: C ABI, Android: JNI);
`hz_core::native::NativePlatform` implements every platform trait of `hz_core::platform` on top of it, so the
JSON shapes below are the whole contract. Desktop uses fakes and never goes through this file.

## Transport

### iOS (Swift, `app/mobile/ios/Bridge/*.swift`)

```c
// Rust → Swift (implemented in Swift with @_cdecl). `args` is UTF-8 JSON, NUL-terminated, valid only during
// the call. Swift calls `hz_native_result(token, json)` exactly once, from any thread, possibly later.
void hz_native_call(const char *op, const char *args, uint64_t token);

// Swift → Rust (exported by hz-mobile).
void hz_native_result(uint64_t token, const char *json);   // the result of hz_native_call
void hz_native_event(const char *json);                    // unsolicited events (below)
// Lifecycle and background, called by AppDelegate / SceneDelegate:
void hz_ios_will_finish_launching(void);                   // init logging, paths, runtime (no gpui)
void hz_ios_register_app(void);                            // gpui launch callback (opens the main window)
void hz_ios_bg_run(const char *task_id, int64_t deadline_ms, uint64_t token); // headless sync; result via
                                                           // hz_native_result-like callback: Rust calls
                                                           // hz_ios_bg_done(token, ok) implemented in Swift
void hz_ios_bg_done(uint64_t token, bool ok);              // Swift side (@_cdecl)
```

### Android (Kotlin, `app/mobile/android/app/src/main/kotlin/ru/siriusfrk/hvatit/NativeBridge.kt`)

```kotlin
object NativeBridge {
    // Rust → Kotlin. Runs `op` off the UI thread unless it needs an Activity; calls nativeResult once.
    @JvmStatic fun call(op: String, args: String, token: Long)
    // Kotlin → Rust (implemented in hz-mobile with #[jni_mangle] / Java_ru_siriusfrk_hvatit_NativeBridge_*):
    @JvmStatic external fun nativeResult(token: Long, json: String)
    @JvmStatic external fun nativeEvent(json: String)
    // MainActivity's window: the free part of it in pixels (system bars, cutout, keyboard), which hz-ui lays out in
    // (gpui draws edge to edge), and the return of the window focus (gpui-mobile can miss the reactivation):
    @JvmStatic external fun nativeInsets(left: Int, top: Int, right: Int, bottom: Int)
    @JvmStatic external fun nativeWindowFocused()
    // Headless run from a Worker / JobService / BroadcastReceiver (blocking, on that worker thread):
    @JvmStatic external fun nativeBackgroundRun(ctx: android.content.Context, reason: String, deadlineMs: Long): String
}
```

The Kotlin side keeps the application `Context` (set in `Application.onCreate` and in every Worker) so ops
work without an Activity; ops that need one (auth, permission prompts, pickers) start a transparent helper
Activity like gpui-mobile's `GpuiPermissionActivity`.

## Results and errors

Every result is a JSON object. Failure: `{"error": {"code": "<code>", "message": "<human text>"}}` with codes
`unavailable` (feature missing on this device/OS), `denied` (permission refused), `cancelled` (user closed the
sheet), `not_found`, `invalid_args`, `internal`. Success never contains a top-level `error` key.

Times are milliseconds since the Unix epoch (`*_ms`), sizes in pixels, energy kcal, mass grams (body mass kg),
volume millilitres.

## Operations

### app

| op | args | result |
|---|---|---|
| `app.info` | `{}` | `{"platform": "ios"\|"android", "os_version": "27.2", "app_version": "1.0.0", "build": "42", "device_model": "iPhone17,1", "flavor": "auto"\|"play"\|"", "locale": "ru_RU", "timezone": "Europe/Berlin", "data_dir": "/…", "cache_dir": "/…", "installation_id": "uuid"}` |
| `app.open_settings` | `{}` | `{}` — the app's page in system settings |
| `app.open_url` | `{"url": "https://…"}` | `{"opened": true}` (iOS `openURL:options:completionHandler:`) |
| `app.share_text` | `{"text": "…"}` | `{}` |
| `app.haptic` | `{"kind": "light"\|"medium"\|"success"\|"warning"\|"error"\|"selection"}` | `{}` |
| `app.keyboard` | `{"show": true, "kind": "default"\|"number"\|"decimal"\|"email"}` | `{}` |

### auth (Keycloak login in the system browser session)

| op | args | result |
|---|---|---|
| `auth.start` | `{"url": "<authorization URL>", "callback_scheme": "ru.siriusfrk.hvatit", "ephemeral": false}` | `{"redirect_url": "ru.siriusfrk.hvatit:/oauth2/callback?code=…&state=…"}` or error `cancelled` |

iOS: `ASWebAuthenticationSession(url:callbackURLScheme:completionHandler:)` with a presentation anchor = the key
window. Android: Custom Tabs (`androidx.browser`) or the default browser; the redirect arrives at
`AuthRedirectActivity` (intent filter for the scheme, path `/oauth2/callback`), which completes the pending call.
If no call is pending (process was killed), the redirect is delivered as an `auth_redirect` event.

### secure (tokens)

| op | args | result |
|---|---|---|
| `secure.get` | `{"key": "tokens"}` | `{"value": "…"}` or `{"value": null}` |
| `secure.set` | `{"key": "tokens", "value": "…"}` | `{}` |
| `secure.delete` | `{"key": "tokens"}` | `{}` |

iOS Keychain `kSecClassGenericPassword`, service `ru.siriusfrk.hvatit`, accessible
`kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` (background tasks must read it). Android: AES-GCM key in
`AndroidKeyStore`, ciphertext in private SharedPreferences.

### photos (library access, on-device classification, export)

| op | args | result |
|---|---|---|
| `photos.status` | `{}` | `{"status": "not_determined"\|"denied"\|"restricted"\|"limited"\|"authorized", "auto_supported": bool}` — `auto_supported` = this build can scan the library without a picker (iOS: always; Android: `auto` flavor) |
| `photos.request` | `{}` | same as `photos.status` after the prompt |
| `photos.manage_limited` | `{}` | `{}` — iOS limited-library picker; Android: re-request selection |
| `photos.scan` | `{"since_ms": 1735000000000, "limit": 200, "cursor": "<opaque or empty>"}` | `{"assets": [Asset], "cursor": "<opaque>", "more": bool}` |
| `photos.export` | `{"id": "<asset id>", "max_edge": 2048, "quality": 0.85}` | `{"path": "<cache file .jpg>", "width": 2048, "height": 1536, "bytes": 812345}` |
| `photos.pick` | `{"max": 10}` | `{"items": [{"path": "<cache .jpg>", "taken_ms": 1735…\|null, "width": …, "height": …}]}` — system picker (iOS PHPicker, Android Photo Picker), already converted to JPEG ≤ 2048 px |
| `camera.capture` | `{}` | `{"path": "<cache .jpg>", "width": …, "height": …}` or error `cancelled` |

`Asset`:

```json
{
  "id": "<PHAsset.localIdentifier | MediaStore _ID as string>",
  "taken_ms": 1735123456000,
  "width": 4032, "height": 3024,
  "kind": "food" | "receipt" | "scale" | "other",
  "score": 0.91,                                   // confidence of `kind`
  "labels": [["food", 0.91], ["salad", 0.62]],     // top on-device labels, ≤ 8
  "screenshot": false,
  "burst": "<burst id or empty>"
}
```

`photos.scan` returns assets created after `since_ms` (or after the cursor) in ascending capture time, skips
screenshots, videos and other apps' saved images where the platform tells (Android: `RELATIVE_PATH` outside
`DCIM/`, `Pictures/` camera folders), and classifies every returned asset on the device:
iOS Vision `VNClassifyImageRequest` (food = any of `food, drink, dessert, fruit, vegetable, baked_goods, meat,
seafood, …` or a dish label ≥ 0.3 with `hasMinimumPrecision(0.1, forRecall: 0.8)`; receipt = `receipt` or
`document` + text detected; scale = `weight_scale`), Android ML Kit image labeling (food = labels Food, Meal,
Cuisine, Lunch, Supper, Fast food, Dish names ≥ 0.6, or Tableware/Cutlery/Cup ≥ 0.75; receipt = text-heavy page via
ML Kit is out of scope v1: `other`). `other` assets are still returned (so the cursor moves) but never exported.

### health (Apple Health / Health Connect)

| op | args | result |
|---|---|---|
| `health.status` | `{}` | `{"available": bool, "needs_install": bool (Android: HC app missing/outdated), "requested": bool}` |
| `health.request` | `{"write": ["nutrition", "water"], "read": ["weight", "workouts", "steps", "active_energy"]}` | `{"granted_write": [...], "granted_read": [...]}` — iOS cannot tell read grants: it returns the requested list |
| `health.write_meals` | `{"meals": [HealthMeal]}` | `{"written": n}` — upsert by `sync_id` + `version` |
| `health.delete_meals` | `{"sync_ids": ["hvatit:meal:123"]}` | `{"deleted": n}` |
| `health.write_water` | `{"items": [{"sync_id": "hvatit:water:9", "version": 77, "at_ms": …, "ml": 250}]}` | `{"written": n}` |
| `health.delete_water` | `{"sync_ids": [...]}` | `{"deleted": n}` |
| `health.read_weights` | `{"since_ms": …}` | `{"samples": [{"id": "<uuid>", "at_ms": …, "kg": 81.2}]}` — excludes the app's own writes |
| `health.read_workouts` | `{"since_ms": …}` | `{"workouts": [{"id": "<uuid>", "start_ms": …, "end_ms": …, "type": "running", "title": "", "active_kcal": 312.5, "distance_km": 5.1}]}` |
| `health.read_daily` | `{"days": 7}` | `{"days": [{"date": "2026-12-26", "steps": 8123, "active_kcal": 410}]}` — local dates, today last |
| `health.open` | `{}` | `{}` — opens Health / Health Connect settings |
| `health.read_meals` | `{"since_ms": …}` | `{"meals": [{"sync_id", "version", "at_ms", "name", "meal_type", "kcal", "protein_g", "fat_g", "carbs_g", "fiber_g"}]}` — Android debug builds only (the self-test's `health_meals` mode): what this app wrote, as Health Connect keeps it; `unavailable` elsewhere |

`HealthMeal`: `{"sync_id": "hvatit:meal:123", "version": 4711, "at_ms": …, "name": "Борщ, хлеб", "meal_type":
"breakfast"|"lunch"|"dinner"|"snack"|"unknown", "kcal": 640.0, "protein_g": 32.1, "fat_g": 20.0, "carbs_g": 80.5,
"fiber_g": 9.0}`. iOS: one `HKCorrelation` of type `food` (metadata `HKMetadataKeySyncIdentifier` = sync_id,
`HKMetadataKeySyncVersion` = version, `HKMetadataKeyFoodType` = name) holding dietaryEnergyConsumed / protein /
fatTotal / carbohydrates / fiber samples whose sync ids are `<sync_id>:<nutrient>`. Android: `NutritionRecord`
with `Metadata.manualEntry(clientRecordId = sync_id, clientRecordVersion = version)`, interval 60 s.

### notify (local notifications)

| op | args | result |
|---|---|---|
| `notify.status` | `{}` | `{"status": "not_determined"\|"denied"\|"authorized"\|"provisional"}` |
| `notify.request` | `{}` | same, after the prompt |
| `notify.schedule` | `{"items": [Notification]}` | `{"scheduled": n}` — REPLACES every pending notification this app scheduled before |
| `notify.show` | `{"item": Notification}` | `{}` — now (at_ms ignored) |
| `notify.cancel_all` | `{}` | `{}` |
| `notify.badge` | `{"count": 3}` | `{}` |

`Notification`: `{"id": "meal-20261226-1330", "at_ms": …, "title": "Обед?", "body": "…", "category": "reminder"
|"drafts"|"summary"|"water"|"weight", "payload": "hvatit://inbox", "thread": "reminders"}`. Category `drafts`
carries the action `confirm_all` («Подтвердить все»). iOS: `UNCalendarNotificationTrigger` (non-repeating, from
`at_ms`), ≤ 60 items (the system keeps 64). Android: channels `reminders`, `drafts`, `summary`; inexact
`AlarmManager.setWindow(RTC_WAKEUP, at, 10 min)` + `NotificationReceiver`, re-armed after boot, time and zone
changes from a persisted copy of the last schedule.

### bg (background scheduling)

| op | args | result |
|---|---|---|
| `bg.schedule` | `{"refresh_after_ms": 1800000, "processing": true}` | `{}` — iOS: submit `BGAppRefreshTaskRequest` `ru.siriusfrk.hvatit.refresh` (+ `BGProcessingTaskRequest` `ru.siriusfrk.hvatit.scan` with network); Android: unique periodic Work `sync` (≥ 15 min, network) + the MediaStore content-URI JobScheduler job (`auto` flavor) |
| `bg.cancel` | `{}` | `{}` |

### audio (voice input)

| op | args | result |
|---|---|---|
| `audio.start` | `{}` | `{}` — microphone permission prompt if needed (error `denied`) |
| `audio.stop` | `{}` | `{"path": "<cache .m4a>", "mime": "audio/mp4", "duration_ms": 5400}` |
| `audio.cancel` | `{}` | `{}` |
| `audio.level` | `{}` | `{"level": 0.0..1.0}` |

## Events (native → Rust, `hz_native_event` / `nativeEvent`)

| type | fields | when |
|---|---|---|
| `deeplink` | `url` | `ru.siriusfrk.hvatit:/link?code=…`, `https://hvatit.siriusfrk.me/link?code=…`, `hvatit://inbox` |
| `notification` | `id`, `payload`, `action` (`open` \| `confirm_all` \| `dismiss`) | the person tapped a notification or its action |
| `auth_redirect` | `url` | an OAuth redirect without a pending `auth.start` |
| `photos_changed` | — | the library changed while the app runs (iOS change observer, Android ContentObserver) |
| `lifecycle` | `state`: `foreground` \| `background` | scene/activity state |
| `share` | `paths`: [cache .jpg] | images shared into the app (Android `ACTION_SEND(_MULTIPLE)`, later iOS extension) |

## Background run

`hz_ios_bg_run` / `nativeBackgroundRun` call `hz_core::background::run(reason, deadline)`: load tokens
(`secure.get`), refresh if needed, scan photos, upload, submit settled groups, read drafts, post `notify.show`
for new ready drafts, sync Health (`ListChanges` → `health.write_*`; weights/workouts → server), re-plan
reminders (`notify.schedule`), schedule the next run (`bg.schedule`). It never touches gpui. It stops early
when the deadline is near and leaves the rest queued.
