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
// The host view controller: what of the full-screen gpui view is covered at its top and bottom (safe area, keyboard),
// in pixels; the system's dark theme and «Reduce Motion»:
void hz_ios_insets(int32_t top, int32_t bottom);
void hz_ios_system(bool dark, bool reduce_motion);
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
    // The system's animations are off (animator duration scale 0): hz-ui moves nothing. Sent on every onResume.
    @JvmStatic external fun nativeSystem(reduceMotion: Boolean)
    // The IME event after it is the keyboard's Return, not Back (gpui-mobile has one key for both):
    @JvmStatic external fun nativeReturn()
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
| `app.languages` | `{}` | `{"languages": ["en-US", "ru-RU"]}` — the person's preferred languages, most wanted first (BCP 47): iOS `Locale.preferredLanguages`, Android `LocaleList.getDefault()`. The interface is Russian when the first is `ru*`, English otherwise, unless the person chose in Settings (ADR-0003). A native side without this op answers `invalid_args`/`not_found`: the core falls back to `app.info.locale` |
| `app.set_language` | `{"choice": "system"\|"ru"\|"en", "locale": "ru"\|"en"}` | `{}` — the person's choice in Settings «Язык / Language» and the locale it resolves to; the core sends it whenever it sets its language (start, a change). The native side keeps the choice (iOS `UserDefaults` `hz.language`, Android preferences `hz_l10n`) and writes its own texts in that language from then on, also on the next cold start before Rust runs: its error messages, the iOS «Log all» action, the Android notification channels. `system` follows the device (ru* → Russian). Fire and forget: an older native side answers `unavailable`, and its texts follow the device |
| `app.open_settings` | `{}` | `{}` — the app's page in system settings |
| `app.open_url` | `{"url": "https://…"}` | `{"opened": true}` (iOS `openURL:options:completionHandler:`) |
| `app.share_text` | `{"text": "…"}` | `{}` |
| `app.haptic` | `{"kind": "light"\|"medium"\|"success"\|"warning"\|"error"\|"selection"}` | `{}` |
| `app.keyboard` | `{"show": true, "kind": "default"\|"number"\|"decimal"\|"email"}` | `{}` — both phones do it in Rust, in the order asked (`hz-mobile/src/keyboard.rs`): a show at once, a hide after 80 ms unless a show takes it back. On iOS only a call from off the main thread goes through Swift |
| `app.status_bar` | `{"light": bool}` | `{}` — light glyphs of the status bar (over a photo, in the dark theme) or dark ones; the core sends it when the page under the clock changes. An older native side answers an error: the glyphs follow the system's theme |
| `app.move_to_back` | `{}` | `{}` — Android only: Back on «Сегодня» puts the task behind the Home screen, the app keeps running. iOS has no such button: `unavailable` |
| `app.shake` | `{"enabled": bool}` | `{"supported": bool}` — shake detection for «Сообщить о проблеме» (ADR-0006 §5) on or off; the core sends it at start, whenever the setting «Встряхнуть, чтобы сообщить» or the server's `feedback` changes. iOS: the system shake gesture reaching `HZWindow` (every iPhone: `supported: true`; the person's «Shake to Undo» in Accessibility can switch it off unseen). Android: `TYPE_ACCELEROMETER` at `SENSOR_DELAY_UI` while `MainActivity` is resumed, never in the background (Square seismic: 13 m/s², 0.5 s window, ≥ 4 samples over ≥ 0.25 s, ¾ accelerating, 3 s quiet); no sensor: `unavailable`. An older native side answers `not_found`/`invalid_args`: no shake, the switch is hidden |
| `app.screenshot` | `{"max_edge": 2048, "quality": 0.8}` | `{"path": "<cache>/screenshots/<uuid>.jpg", "width": …, "height": …}` — the system's picture of the app's window (ADR-0006 §4.2), the fallback when the app cannot draw itself offscreen: iOS `drawHierarchy(afterScreenUpdates: false)` of the key window, Android `PixelCopy` of the Activity's window (API 26+). One colour everywhere (gpui's surface was not captured) or no window: `unavailable`. Rust reads the file and deletes it |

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
| `photos.status` | `{}` | `{"status": "not_determined"\|"denied"\|"restricted"\|"limited"\|"authorized", "auto_supported": bool, "delete_supported": bool}` — `auto_supported` = this build can scan the library without a picker (iOS: always; Android: `auto` flavor); `delete_supported` = `photos.delete` works here (iOS: always; Android: `auto` flavor on Android 11+; missing = false) |
| `photos.request` | `{}` | same as `photos.status` after the prompt |
| `photos.manage_limited` | `{}` | `{}` — iOS limited-library picker; Android: re-request selection |
| `photos.scan` | `{"since_ms": 1735000000000, "limit": 200, "cursor": "<opaque or empty>"}` | `{"assets": [Asset], "cursor": "<opaque>", "more": bool}` |
| `photos.export` | `{"id": "<asset id>", "max_edge": 2048, "quality": 0.85}` | `{"path": "<cache file .jpg>", "width": 2048, "height": 1536, "bytes": 812345}` |
| `photos.pick` | `{"max": 10}` | `{"items": [{"path": "<cache .jpg>", "taken_ms": 1735…\|null, "width": …, "height": …}]}` — system picker (iOS PHPicker, Android Photo Picker), already converted to JPEG ≤ 2048 px |
| `camera.capture` | `{}` | `{"path": "<cache .jpg>", "width": …, "height": …}` or error `cancelled` |
| `photos.delete` | `{"ids": ["<asset id>", …], "taken_ms": [<the scan's taken_ms of each>, …]}` | `{"deleted": [ids], "missing": [ids], "kept": [ids], "failed": [ids], "not_shown": false}` — ONE system confirmation for the whole batch, then the photos are in Recently Deleted (iOS) / the trash (Android) for 30 days; `not_shown: true` = no window on screen, nothing asked; error `cancelled` = the person refused, `unavailable` = not on this device (Android 8–10), `denied` = no library access; every other error comes before any dialog |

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

`photos.delete` is the Settings switch «Удалять фото записанных приёмов из галереи» (`hz_core::photos::cleanup`):
Rust calls it only in the foreground, only where `delete_supported`, only with ids of `photos.scan` whose meal was
confirmed, at most 100 per call, each with the `taken_ms` the scan reported (its fingerprint). The native side checks
again what only it can see, and never shows a second dialog for the same batch:
- `missing`: the library does not show the id any more (deleted by hand, already in the trash, outside a limited
  selection), or its capture time is not `taken_ms` (an Android `_ID` reassigned by a media database rebuild names
  another photo; a date edited on iOS). No `taken_ms` (0) counts as a mismatch;
- `kept`: the person kept it for something else, left alone: iOS `isFavorite`, `hasAdjustments` (edited), or in any
  album (`PHAssetCollection.fetchAssetCollectionsContaining(_, with: .album)`); Android `IS_FAVORITE`. PhotoKit has no
  public way to tell who contributed an asset to an iCloud Shared Library: such a photo is not detected;
- `failed`: an error after the dialog could have been shown (iOS: any `performChanges` error but a refusal; the ids
  still in the library are `failed`, the rest `deleted`), or a URI MediaStore refuses in `createTrashRequest` (the
  request is rebuilt from the URIs it accepts, no second dialog), or one still visible after `RESULT_OK`. Rust never
  asks about these again;
- `not_shown`: iOS `applicationState != .active`, Android: the transparent `ProxyActivity` could not start (no
  foreground Activity, or not within 10 s). Rust retries at the next foreground, not after a day;
- an id in no list was left alone (Rust counts it as refused).

iOS: `PHAsset.fetchAssets(withLocalIdentifiers:)`, the checks above, then
`PHPhotoLibrary.performChanges { PHAssetChangeRequest.deleteAssets }` (the system alert; «Не разрешать» is
`PHPhotosError.userCancelled`, or `NSCocoaErrorDomain` −1 on older systems → `cancelled`). Android 11+: a MediaStore
query of `_ID`, `DATE_TAKEN`, `DATE_ADDED`, `IS_FAVORITE` (the fingerprint is `DATE_TAKEN`, else EXIF, else
`DATE_ADDED`, the scanner's order), then `MediaStore.createTrashRequest(resolver, uris, true)` started from
`ProxyActivity` (`startIntentSenderForResult`; not `RESULT_OK` → `cancelled`); trashed items, recoverable for 30
days, rather than `createDeleteRequest`. Android 8–10: no batch request exists (a `RecoverableSecurityException`
dialog per photo on 10, a write permission the app does not hold on 8–9), so `delete_supported` is false, the op
answers `unavailable` and Settings explains «нужен Android 11 или новее». The desktop's folder library logs the batch
and deletes nothing (file names never name another photo: no fingerprint check there).

`photos.scan` returns assets created after `since_ms` (or after the cursor) in ascending capture time, skips
screenshots, videos and other apps' saved images where the platform tells (Android: `RELATIVE_PATH` outside
`DCIM/`, `Pictures/` camera folders), and classifies every returned asset on the device:
iOS Vision `VNClassifyImageRequest` (food = any of `food, drink, dessert, fruit, vegetable, baked_goods, meat,
seafood, …` or a dish label ≥ 0.3 with `hasMinimumPrecision(0.1, forRecall: 0.8)`; receipt = `receipt` or
`document` + text detected; scale = `weight_scale`), Android ML Kit image labeling (food = labels Food, Meal,
Cuisine, Lunch, Supper, Fast food, Dish names ≥ 0.6, or Tableware/Cutlery/Cup ≥ 0.75, unless a flower or plant label is surer by 0.1; receipt = text-heavy page via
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
carries the action `confirm_all` («Записать все»). iOS: `UNCalendarNotificationTrigger` (non-repeating, from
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
| `shake` | — | the phone was shaken while the app is in front and `app.shake` is on (ADR-0006 §5); the core asks «Сообщить о проблеме?» unless the person is busy |

## Background run

`hz_ios_bg_run` / `nativeBackgroundRun` call `hz_core::background::run(reason, deadline)`: load tokens
(`secure.get`), refresh if needed, scan photos, upload, submit settled groups, read drafts, post `notify.show`
for new ready drafts, sync Health (`ListChanges` → `health.write_*`; weights/workouts → server), re-plan
reminders (`notify.schedule`), schedule the next run (`bg.schedule`). It never touches gpui. It stops early
when the deadline is near and leaves the rest queued.
