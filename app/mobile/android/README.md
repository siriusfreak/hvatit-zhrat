# Android shell

The Rust app (`crates/hz-mobile` → `libhvatit_mobile.so`, gpui + gpui-mobile) in a NativeActivity, plus the
Kotlin side of [`../BRIDGE.md`](../BRIDGE.md). AGP 9.5.3 (built-in Kotlin), Gradle 9.9.4, compileSdk/targetSdk 36,
minSdk 26, JDK 17+.

```bash
app/mobile/build-android.sh                    # auto flavor, debug: cargo ndk → gradle → install → start → screenshot
app/mobile/build-android.sh --flavor play      # Photo Picker / camera / share only (Google Play)
app/mobile/build-android.sh --release --bundle --no-run   # R8, APK + AAB, native-debug-symbols.zip for Play Console
app/mobile/build-android.sh --abi arm64-v8a --abi x86_64  # + x86_64 for CI emulators
```

No device connected: the script boots the AVD `hz36` headless (`--avd`, `--gpu`). It checks that every LOAD segment
of the `.so` is 16 KB aligned. Cargo profiles (`app/.cargo/config.toml`): debug builds use `android-dev` (wgpu's
Vulkan debug labels crash the emulator's driver), release builds `android-release`, which keeps the symbol table:
AGP extracts it into `app/build/outputs/native-debug-symbols/` (upload it with the AAB) and strips the APK's copy.

| Flavor | Photos | Extra |
|---|---|---|
| `auto` | `READ_MEDIA_IMAGES`, MediaStore scan (`DCIM/`, `Pictures/Camera/`), ML Kit labels on 512 px thumbnails, a content-URI job on new pictures | Google Play once the photo permission is approved (`docs/app/store/play-auto.md`), sideload |
| `play` | none: Photo Picker, `ACTION_IMAGE_CAPTURE`, share target; `photos.status` is `restricted` | Google Play |

Release signing: `HZ_UPLOAD_KEYSTORE`, `HZ_UPLOAD_KEYSTORE_PASSWORD`, `HZ_UPLOAD_KEY_ALIAS`, `HZ_UPLOAD_KEY_PASSWORD`;
without them the release APK/AAB is unsigned. Version: `-Phz.versionName=… -Phz.versionCode=…`.

## Self-test (debug builds)

```bash
adb shell am start -n ru.siriusfrk.hvatit/.MainActivity --ez hz_selftest true        # no UI needed
adb shell am start -n ru.siriusfrk.hvatit/.MainActivity --es hz_selftest_mode health # health|auth|pick|camera|audio|system
adb shell am start -n ru.siriusfrk.hvatit/.MainActivity --es hz_selftest_mode scan   # scan, 45 s pause, rescan
adb shell am start -n ru.siriusfrk.hvatit/.MainActivity --es hz_selftest_mode health_meals  # what the sync wrote
adb logcat -s hvatit:I | grep HZSELFTEST
```

`auth` opens a Custom Tab; finish it with
`adb shell am start -a android.intent.action.VIEW -d 'ru.siriusfrk.hvatit:/oauth2/callback?code=X&state=Y'`
(or Back: `cancelled`). Library scan: `adb push x.jpg /sdcard/DCIM/Camera/`, then
`adb shell pm grant ru.siriusfrk.hvatit android.permission.READ_MEDIA_IMAGES` and a restart of the app.
Background work: `adb shell cmd jobscheduler run -f ru.siriusfrk.hvatit 7401` (MediaStore job, `auto`; the two ids
7401 and 7403 take turns, `dumpsys jobscheduler | grep 740` shows which one waits). A pending picture:
`adb shell content insert --uri content://media/external/images/media --bind _display_name:s:x.jpg --bind
relative_path:s:DCIM/Camera/ --bind mime_type:s:image/jpeg --bind is_pending:i:1`, then `content update … is_pending:i:0`
during the `scan` mode's pause. Health reads in the background: `adb shell input keyevent KEYCODE_SLEEP`, then
`--es hz_selftest_mode health_read` (`unavailable` without READ_HEALTH_DATA_IN_BACKGROUND, data with it).
`health_meals` reads back the app's own `NutritionRecord`s of the last 3 days (debug op `health.read_meals`; Health
Connect lets an app read what it wrote without a read permission). The periodic `SyncWorker` is WorkManager's job
in the namespace `androidx.work.systemjobscheduler` (`dumpsys jobscheduler | grep u0a…/1000`); WorkManager refuses a
forced run before its schedule ("being executed before schedule"), so move the clock past it first
(`adb shell cmd alarm set-time <ms>`, and back afterwards: each jump is also a `time_changed` run of the worker).

## e2e builds (`build-android.sh --e2e`, debug only)

hz-mobile's feature `e2e`: a fresh start with the test account's credentials signs it in without the Custom Tab
(hz-core's `e2e_login` submits Keycloak's form), and every change of the screen's e2e marks goes to logcat in device
pixels, so a driver taps what the desktop e2e clicks. The account is the one of the app's own server: build with
`HZ_SERVER=https://<server> app/mobile/build-android.sh --e2e` (without `HZ_SERVER` the app starts with the choice
of a server; `make android ARGS=--e2e` takes it from `private/local.mk`):

```bash
adb shell am start -S -n ru.siriusfrk.hvatit/.MainActivity --es HZ_E2E_USER <user> --es HZ_E2E_PASS <password>
adb logcat -d -s hvatit:I | grep HZMARK   # HZMARKS begin <n> scale=… size=… insets=t,b,l,r / HZMARK <name> x y w h
```

MainActivity copies the two extras into the process environment before the native side starts and drops them from
the Intent; a running app ignores them (start it with `-S`). Feed the password through stdin of `adb shell`, not
its command line on the Mac.

Kotlin unit tests: `./gradlew :app:testAutoDebugUnitTest :app:testPlayDebugUnitTest`; Rust tests of the shell on a
device: `cargo ndk-test -t arm64-v8a -P 26 -p hz-mobile --lib --profile android-dev` (from `app/`).

## Notes

- Edge to edge: the system bars, cutout and keyboard become padding of the content view, and the same insets go to
  Rust (`NativeBridge.nativeInsets` from the insets listener → `hz_ui::platform::set_insets`): gpui draws the whole
  window, gpui-mobile's Android window reports no `Window::insets()`, and hz-ui's screens keep their content inside
  them (the keyboard moves the bottom one). Never ask gpui-mobile's platform for its window from a gpui task: it runs
  them under its platform lock (a deadlock, a black screen).
- Back reaches gpui as the `escape` key: hz-ui closes what is on top (DESIGN.md §2), and on «Сегодня» asks for
  `app.move_to_back`. The keyboard's Return comes as the same key of gpui-mobile, so `GpuiInputActivity` announces it
  first (`NativeBridge.nativeReturn`).
- The keyboards for numbers send keys, not text, and their widget filter drops the comma: `GpuiInputActivity` sets the
  raw input type and turns the keys into text.
- Health Connect on Android 14+ asks through `requestPermissions` (the contract's intent is androidx's
  `RequestMultiplePermissions`); the rationale screen and the `VIEW_PERMISSION_USAGE` alias show `/privacy`.
- MediaProvider answers a query that filters on `OWNER_PACKAGE_NAME` with the app's own files only: the scan selects
  by `RELATIVE_PATH`.
- Camera apps insert a picture pending and publish it later: the scan pages by `GENERATION_MODIFIED` (API 30+), which
  publishing moves, and before API 30 by `DATE_ADDED` settling 20 min behind the clock (`ScanCursor`, `ScanPaging`).
- Scheduling a JobScheduler id that is pending replaces the job (and cancels it at a cold start for that very job):
  nothing re-schedules a pending media job (`MediaJobs`).
- Health Connect reads only while an Activity of the app is on screen unless it holds
  `READ_HEALTH_DATA_IN_BACKGROUND` (asked for with the read scopes where Health Connect offers it); a read refused
  by that rule answers `unavailable`, never `denied`.
- Shares are read only from other apps' `content://` providers, never `file://` or the app's own providers.
- Photo Picker URIs are readable only while the Activity that received them lives: `ProxyActivity` holds on until
  the JPEGs are written.
