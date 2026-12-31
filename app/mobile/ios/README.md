# iOS shell of «Хватит жрать»

The iPhone/iPad app: a Swift host (UIScene life cycle) that embeds the gpui window of `app/crates/hz-ui` and
implements every native operation of [`../BRIDGE.md`](../BRIDGE.md). Logic and UI are Rust (`hz-core`, `hz-ui`);
`app/crates/hz-mobile/src/ios*` is the Rust side: the C ABI, `IosChannel` (hz-core's `NativeChannel`; the platform
traits are hz-core's `NativePlatform` on top of it), the gpui launch path, background runs, logging, the selftest.

```
project.yml              XcodeGen spec (Hvatit.xcodeproj is generated, not in git)
Info.plist               Russian purpose strings, scene manifest, background modes, URL scheme
Hvatit.entitlements      HealthKit (+ background delivery)
PrivacyInfo.xcprivacy    required-reason APIs and collected data (App Store)
Assets.xcassets          AppIcon (placeholder from icon/icon.svg), LaunchBackground (the design's `bg`: E6ECF2 / 0E1422)
App/                     AppDelegate, SceneDelegate (+ deep links), GPUIRuntime (gpui view, display link, chrome)
Bridge/                  hz_native_call dispatcher and one file per op family (app, auth, secure, photos, picker,
                         health, notify, bg, audio), PhotoClassifier (Vision), logging
UITests/                 SystemDialogsUITests: answers system dialogs for the selftest in the simulator;
                         E2EDriverUITests: the hands of an end-to-end run (taps, typing, dialogs)
e2e/                     the host side of an end-to-end run: drive.py (marks, driver commands), run.py (the scenario)
scripts/build-rust.sh    Xcode pre-build phase: cargo for the SDK being built
tools/classify/          the photo classifier on the Mac's Vision (the simulator cannot classify)
```

## Build and run

Requirements: Xcode 27.3 (iOS 27.3 SDK and simulator runtime), XcodeGen (`brew install xcodegen`), rustup (the
toolchain and both iOS targets come from `app/rust-toolchain.toml`).

```bash
app/mobile/build-ios.sh sim                        # debug, iOS 27.3 simulator «Hvatit iPhone»: install, launch, screenshot
app/mobile/build-ios.sh sim release
app/mobile/build-ios.sh sim -- -hz-selftest        # launch with the bridge selftest (below); both arguments optional
HZ_CONSOLE=1 app/mobile/build-ios.sh sim           # attached to the app's stdout/stderr
HZ_NO_LAUNCH=1 app/mobile/build-ios.sh sim --e2e   # the e2e build and its UI driver ("End-to-end" below)
DEVELOPMENT_TEAM=XXXXXXXXXX app/mobile/build-ios.sh device release
```

The script builds the Rust staticlib (`cargo rustc -p hz-mobile --lib --crate-type staticlib --target …`: the
crate's `[lib]` also lists `cdylib` for Android, which cannot link without the Swift side), runs XcodeGen and
xcodebuild, and for the simulator creates/boots the device, installs and launches. Its header lists the variables
(`CARGO_TARGET_DIR`, `HZ_SIM_*`, `HZ_SCREENSHOT`, `HZ_SERVER`, …). Opening `Hvatit.xcodeproj` in Xcode works too:
the pre-build phase runs cargo itself (in a clean environment, because Xcode's iOS `SDKROOT` breaks cargo's host
builds).

**Signing.** `DEVELOPMENT_TEAM` is empty in project.yml until the Apple Developer account exists. Simulator builds
sign ad hoc (`CODE_SIGN_IDENTITY=-`), which still embeds the entitlements, so HealthKit works in the simulator.
Device builds need the team id (Xcode → Settings → Accounts, or developer.apple.com → Membership);
`-allowProvisioningUpdates` creates the App ID with the HealthKit capability. Universal links
(`https://hvatit.siriusfrk.me/link?code=…`) additionally need the Associated Domains entitlement
(`applinks:hvatit.siriusfrk.me`) and the server's `apple-app-site-association` (`APPLE_TEAM_ID`); the scene
delegate already handles them.

**Export compliance.** `ITSAppUsesNonExemptEncryption = NO`: the app encrypts only to authenticate and protect its
own HTTPS/gRPC traffic. That TLS is rustls (aws-lc), not Apple's: an "industry standard algorithm not provided within
the Apple operating system", which App Store Connect treats as exempt everywhere except for distribution in France
(that needs the French encryption declaration). Revisit when publishing there.

## How it starts

1. `AppDelegate.didFinishLaunching` (every launch, also background ones: a BGTask, a notification action) →
   `hz_ios_will_finish_launching()` (logger to os_log, panic hook, paths, tokio runtime, channel, event bus), then
   BGTaskScheduler launch handlers for `ru.siriusfrk.hvatit.refresh` / `.scan` and the notification delegate with
   the categories (`drafts` carries «Записать все», id `confirm_all`).
2. `SceneDelegate.scene(_:willConnectTo:)` → `UIWindow(windowScene:)` with `HostViewController`;
   `GPUIRuntime.start()` calls `hz_ios_register_app()`, which builds gpui's `Application` itself (embedded mode,
   with the app's `AssetSource`: gpui-mobile's `run_app()` has no `with_assets`) and opens the main window with
   `hz_ui::build_root`. Swift takes the window (`gpui_ios_get_window`) and its controller, adds it as a child.
3. Frames: a `CADisplayLink` calls `gpui_ios_request_frame`; when gpui has nothing to draw the link pauses, and gpui's
   frame waker resumes it. No GPU work in the background: the link is invalidated in `sceneDidEnterBackground`.
4. Safe areas: the gpui view fills the screen, as the design draws the pages (a photo under the clock, the tab bar down
   to the edge). What the status bar, the home indicator and the keyboard (`keyboardLayoutGuide`) cover goes to Rust
   as insets (`hz_ios_insets` → `hz_ui::platform::set_insets`), and the screens keep their content inside them. The
   colour under the view is the gpui theme's (`hz_ios_set_chrome`); the status bar's glyphs follow the page
   (`app.status_bar`). gpui-mobile follows neither the system's dark theme nor «Reduce Motion»: `hz_ios_system`.
5. Scene life cycle → gpui (`gpui_ios_will_enter_foreground`, `…did_become_active`, `…will_resign_active`,
   `…did_enter_background`, `…will_terminate`) and → Rust as `lifecycle` events (`foreground` on
   willEnterForeground, `background` on didEnterBackground: no event for system sheets that only resign active).
6. Links: `scene(_:openURLContexts:)`, the cold-start `connectionOptions.urlContexts` and universal links go to
   Rust as `deeplink`; `…:/oauth2/callback` completes a pending `auth.start` when it carries that login's `state`
   (another one is ignored: any app can open the callback), or becomes `auth_redirect` when no login waits. They
   do not go to gpui-mobile's `gpui_ios_handle_open_url`: it logs the whole URL (import and authorization codes)
   and nothing reads its deeplink store. iOS may hand the scheme over as `ru.siriusfrk.hvatit:///link?…`: parse
   links as URLs.

## The bridge

`hz_native_call(op, args, token)` copies its strings, parses the arguments and runs the op as a Swift task; UIKit
work hops to the main actor, blocking framework calls (PhotoKit synchronous requests, Vision, ImageIO) run on a
private queue. Every call answers exactly once through `hz_native_result` (a reply that is never answered sends
`internal` when released). Unknown ops answer `unavailable`. Error codes are BRIDGE.md's; framework errors are mapped
per family (HealthKit authorization → `denied`, a locked database → `unavailable`, ASWebAuthenticationSession cancel
→ `cancelled`, …). Messages are Russian: they can reach the person.

Private helpers between the two sides of this package (not part of BRIDGE.md): `hz_ios_log` (Rust's log → os_log),
`hz_ios_set_chrome`, `hz_ios_insets`, `hz_ios_system`, `hz_ios_keyboard` (`app.keyboard` from off the main thread → gpui-mobile's text view),
`hz_ios_reload_keyboard` (another layout for a keyboard that is up: letters ↔ digits), `hz_ios_return` (Return, below), `hz_ios_bg_done`,
`hz_ios_notification_action` (headless «Записать все»), and the selftest's ops `selftest.snapshot` /
`selftest.restore`, registered only in selftest launches.

Logs: Rust's lines reach os_log as public text, so the logger lets only warnings and errors through from crates
that log content at info level: gpui-mobile logs every typed text (`Text input: "…"`), key and opened link there.
A link is logged without its query (`event: deeplink ru.siriusfrk.hvatit:///link?…`); an event that does not parse
is logged by its type and field names only.

Return: gpui-mobile's hidden text view passes it on as a line break, which a field of one line drops. `ReturnKey`
(App/GPUIRuntime.swift) puts itself before that view's `insertText:` and asks `hz_ios_return()` first: Enter for a field of
one line or a composer (`hz_ui::keyboard::press_return`), otherwise the line break goes on as before.

Notes per family:

- **app.\*** — `installation_id` is a file in Application Support (a reinstall is a new device); `share_text` answers
  `{"completed": bool}` in addition to the contract's `{}`.
- **auth.start** — `ASWebAuthenticationSession` (iOS 17.4+ `callback: .customScheme`), anchored to the key window.
  A new login cancels a pending one (`cancelled`, «Начат новый вход») and starts only once the old sheet has left
  the screen: UIKit refuses to present from a controller that is being dismissed, and the new session would neither
  appear nor answer. An ephemeral session whose sheet is not up after 8 s answers `unavailable`. A shared-cookie
  session (hz-core's) first asks «“Hvatit” Wants to Use … to Sign In» in another process, which the app cannot
  see, so it has no such watchdog; its own sheet follows «Continue». A redirect that arrives through the scene
  completes the login only with the login's `state`, and closes the sheet it bypassed.
- **secure.\*** — generic passwords, service `ru.siriusfrk.hvatit`, `AfterFirstUnlockThisDeviceOnly`.
- **photos.\*** — read-write authorization (limited included); the scan fetches images of the user library after
  `since_ms` or the cursor (creation time as exact Double bits plus the ids seen at that instant, so equal
  timestamps are neither lost nor repeated), skips screenshots, stops after 20 s (`more`), classifies on the device.
  Export: original bytes (downloads from iCloud) → ImageIO thumbnail ≤ `max_edge`, orientation applied, no metadata
  (no GPS) → JPEG in `Caches/export`. The library observer posts `photos_changed` (coalesced, 2 s).
- **Classification** (`Bridge/PhotoClassifier.swift`): BRIDGE.md's rules with two additions. An observation also
  needs confidence ≥ 0.03, because Vision's high-recall filter passes some labels at 0.000 (`seafood` on a black
  frame). And food does not count when a vegetation label (plant, grass, foliage, …) is at least twice as
  confident: a weak food label among greenery is a fruit tree or a garden (an orange tree gave `poultry` 0.04 next
  to `grass` 0.96, the simulator's lemon-tree sample `fruit` 0.27 next to `plant` 0.90), while no meal photo tried
  had any vegetation label at all; food from 0.5 up is never vetoed. Left as food: fruit that fills the frame on its
  plant (strawberries, blueberries at 0.87–0.99). Vision gets `input(from:)`: at most 512 px, from ImageIO's plain
  thumbnail only when that is 512 px (a camera JPEG's EXIF thumbnail is 160 px, an iPhone HEIC's 320 px, at which
  borscht and receipts come out as `other`), else from the photo itself.
  **Vision does not work in the iOS 27.3 simulator** (default/GPU: "Failed to create espresso context"; CPU: the
  labels of a black frame for every image), so there every photo is `other`. `HZ_SIM_PHOTO_KINDS=1` (simulator
  builds only) takes the kind from the file name for end-to-end runs; `tools/classify/classify.sh` runs the
  unchanged classifier, with the app's own input decode, on the Mac's Vision to tune rules (`HZ_CLASSIFY_EDGE=160`
  shows what a smaller input does). Checked on 26 real photos (Wikimedia Commons: 14 meals and fruit, a receipt,
  plants, trees, a cat), the simulator's 6 sample photos and 11 illustrations, as JPEG and HEIC.
- **photos.pick / camera.capture** — PHPicker (no permission needed; EXIF capture time, else the asset's) and
  UIImagePickerController; JPEGs ≤ 2048 px in Caches. An empty pick is `{"items": []}`, a closed camera `cancelled`.
- **health.\*** — food correlations with `HKMetadataKeySyncIdentifier`/`SyncVersion` (`hvatit:meal:<id>`, samples
  `<id>:kcal|protein|fat|carbs|fiber`; energy always, other nutrients when > 0, a nutrient that dropped to zero is
  deleted by its sync id), water samples, deletes by sync id, reads excluding the app's own source, daily sums by
  local day. iOS 27's permission sheet lists the types, then asks how much history to share ("Past 30 Days" or "All
  Recorded Data"): reads before that window come back empty.
- **notify.\*** — `schedule` validates all items and checks permission (`denied` instead of UN's undocumented 2003;
  provisional counts as allowed), then adds ≤ 60 future ones as `UNCalendarNotificationTrigger` with the time zone
  before it removes the previous plan's other ids (an equal id replaces its request in place), so a failure never
  leaves the app without reminders: a failed add puts the previous plan back and answers the error. Only when both
  plans together pass iOS's 64 do the stale ones go first. Banners also while the app is open; taps and actions →
  `notification` events (`open`, `confirm_all` with a scene in front, `dismiss`).
- **bg.\*** — refresh after `refresh_after_ms` (≥ 60 s) and the processing task with network. Each launch handler
  re-submits a 3-hour refresh, then `hz_ios_bg_run` runs `hz_core::background::run` with the task's deadline
  (refresh 25 s, processing 4 min) and answers `hz_ios_bg_done(token, report.ok())`; expiration completes the task
  with `false`. The simulator never runs BG tasks: `bg.schedule` there is `unavailable`.
- **«Записать все»** — the `drafts` category's action runs without opening the app (`authenticationRequired`),
  and in exactly one place. With a scene in front: the `notification` event, for the UI (hz-core
  `Core::handle_event`). Without one: the delegate hands the action to `hz_ios_notification_action`
  (`hz_core::background::handle_notification`: exactly the drafts the notification named) and posts no event, since
  the UI's first subscription receives the events that waited for it and would confirm the same drafts again. iOS
  keeps the process alive until the delegate's completion, which comes after `hz_ios_bg_done` (≤ 25 s) and on the
  main queue (UIKit updates the app's snapshot in it and asserts the main thread).
- **audio.\*** — AAC 22.05 kHz mono `.m4a` in `Caches/audio`, metering for `level`; a watchdog answers
  `unavailable` after 8 s if the audio system hangs (it does in this Mac's simulator: `AVAudioRecorder.prepareToRecord`
  never returns without host microphone access).

## Selftest

`-hz-selftest` (or `SIMCTL_CHILD_HZ_SELFTEST=1`) runs the UI-free ops from Rust (`hz-mobile/src/ios/selftest.rs`) and
prints one `HZSELFTEST {json}` line per result, then `{"done": true, "ok": n, "failed": […]}`. `notify.schedule`
expects `{"scheduled": 1}` with permission, `denied` without it, and either with provisional permission (the iOS 27.3
simulator refuses adds from a provisional app with UNErrorDomain 2003).

What it changes: its own keychain item, Health samples and notifications (`hz-selftest…`). The reminder plan and the
background requests it replaces are saved first (`selftest.snapshot`, whose result lists the pending ids) and put
back at the end (`selftest.restore`), unless the app planned anew meanwhile; the basic test's own reminder fires a
minute later. The full test also removes delivered notifications (`notify.cancel_all`) and leaves the badge at 0:
the app sets both again at its next sync.

On a simulator created minutes ago healthd and usernotificationsd answer only after their first-boot migration
(about 2 minutes, tens of seconds after any boot): the snapshot and the status steps wait up to 3 minutes for them.

```bash
UDID=$(xcrun simctl list devices | sed -n 's/.*Hvatit iPhone (\([^)]*\)).*/\1/p' | head -1)
xcrun simctl launch --terminate-running-process --stdout=/tmp/hz.txt "$UDID" ru.siriusfrk.hvatit -hz-selftest
grep HZSELFTEST /tmp/hz.txt
xcrun simctl spawn "$UDID" log stream --predicate 'subsystem == "ru.siriusfrk.hvatit"'   # Swift and Rust logs
```

os_log truncates long lines (a scan page with many photos): the stdout capture has them whole.

Photo access and test photos for the scan: `xcrun simctl addmedia "$UDID" *.jpg` and
`xcrun simctl privacy "$UDID" grant photos ru.siriusfrk.hvatit` (also `microphone`). Notifications and Health cannot be
granted with simctl. `-hz-selftest-full` adds every op that prompts or presents UI (notifications, Health writes /
reads / deletes, picker, camera, login, share sheet, keyboard, audio, links, settings); the UI test answers the
dialogs:

```bash
cd app/mobile/ios && xcodebuild build-for-testing -project Hvatit.xcodeproj -scheme Hvatit -destination "id=$UDID" \
  -derivedDataPath build/DerivedData HZ_CARGO_TARGET_DIR="$CARGO_TARGET_DIR" CODE_SIGN_IDENTITY=-
TEST_RUNNER_HZ_LAUNCH=selftest-full TEST_RUNNER_HZ_TAP_SECONDS=200 TEST_RUNNER_HZ_SIM_PHOTO_KINDS=1 \
  xcodebuild test-without-building -project Hvatit.xcodeproj -scheme Hvatit -destination "id=$UDID" \
  -derivedDataPath build/DerivedData -only-testing:HvatitUITests/SystemDialogsUITests/testTapSystemDialogs
```

`TEST_RUNNER_HZ_SELFTEST_ONLY=notify,health,bg,app,audio,camera,sheets,links` runs only those sections of the full
selftest. `testDumpAccessibilityTree` prints the labels of whatever dialog is up (iOS versions rename them: iOS 27's
Health sheet says "Select All 15 Topics", "Continue", "All Recorded Data and Future Data"); `TEST_RUNNER_HZ_TRACE=1`
with `TEST_RUNNER_HZ_TRACE_TEXT=…` prints matching elements on every pass. Known gap of the tapper: the login sheet
(SafariViewService) reports its close button in sheet-relative coordinates and XCUITest rarely sees that process in
front, so `auth.start` → `cancelled` passes only some runs; a manual tap on ✕ does the same.

`testNotificationAction` taps «Записать все» on a pushed `drafts` banner (long press, then the action), with the
app sent home (`TEST_RUNNER_HZ_ACTION_SCENE=background`: the headless path) or open (the event path). It waits for a
banner containing `TEST_RUNNER_HZ_TAP_TEXT`; push one once the test prints `HZTAP ready`:

```bash
TEST_RUNNER_HZ_TAP_TEXT=HZ-ACTION TEST_RUNNER_HZ_ACTION_SCENE=background \
  xcodebuild test-without-building -project Hvatit.xcodeproj -scheme Hvatit -destination "id=$UDID" \
  -derivedDataPath build/DerivedData -only-testing:HvatitUITests/SystemDialogsUITests/testNotificationAction &
# after "HZTAP ready": aps.category "drafts", the body with the marker, "id" and "payload" next to "aps"
xcrun simctl push "$UDID" ru.siriusfrk.hvatit drafts.json
```

## End-to-end

A whole run of the real app in the simulator, against a real server and Keycloak, with nobody at the keyboard:
`e2e/run.py` signs a test account in, goes through the onboarding (the Health sheet and the notification prompt
answered), lets the photo loop find food in the library, corrects the AI draft by text, confirms it, finds the meal
on «Сегодня» and in Apple Health, reads the reminder plan iOS holds, sends a meal as text and confirms it, and opens
the AI consent screen. Every step leaves a screenshot, every check a line of `report.json`.

The app signs in to its own server, so the e2e build names the test account's one (`HZ_SERVER`; without it the
app has no server of its own and starts with the choice of one; `make ios-sim ARGS=--e2e` takes it from
`private/local.mk`):

```bash
HZ_SERVER=https://<server> HZ_NO_LAUNCH=1 app/mobile/build-ios.sh sim --e2e   # debug only; HZ_SIM_NAME picks the simulator
HZ_E2E_USER=<test account> HZ_E2E_PASS=<its password> python3 -I app/mobile/ios/e2e/run.py \
  --udid <udid> --shots /tmp/e2e --photos borscht.jpg cat.jpg pelmeni-meal.jpg sunflower.jpg
```

The photos' EXIF capture time is when they were taken: the loop takes today's (`photos.json` → `AutoImport`), and a
meal is submitted 20 minutes after its last photo, so date them 30–60 minutes back and a few minutes apart (the
food two in one meal, the others between them). Vision does not run in the simulator, so the e2e build classifies by
file name (`HZ_SIM_PHOTO_KINDS=1`, "Classification" above): `cat`, `sunflower` stay on the phone.

The pieces, all absent from other builds (`--e2e` = hz-mobile's cargo feature `e2e` and Swift's `HZ_E2E`):

- **Login.** hz-core's `e2e_login::FormLoginBrowser` instead of `ASWebAuthenticationSession` while the launch
  environment has `HZ_E2E_USER` / `HZ_E2E_PASS` (`SIMCTL_CHILD_*` of `xcrun simctl launch`): it fills Keycloak's login
  form; the code exchange, `state` check and `GetMe` are the app's own. Without them the login is the normal one.
- **Where to tap.** gpui draws everything, so XCUITest sees no buttons. `xcrun simctl spawn <udid> notifyutil -p
  ru.siriusfrk.hvatit.e2e.marks` makes the app draw a frame and write the bounds of hz-ui's e2e marks (the names the
  desktop e2e clicks) to `Library/Caches/hz-e2e/marks.json` of its data container, in the window's points
  (`hz-mobile/src/ios/e2e.rs`, `Bridge/E2E.swift`). Nothing runs between requests. `focused-field` is the field the
  keyboard is up for.
- **What the app left in the system.** `…notifyutil -p ru.siriusfrk.hvatit.e2e.inspect` writes
  `Library/Caches/hz-e2e/inspect.json`: the app's own food correlations and water in HealthKit (sync id, version,
  nutrients) and the pending and delivered notifications as UNUserNotificationCenter holds them.
- **The hands.** `HvatitUITests/E2EDriverUITests/testDrive` reads commands from `TEST_RUNNER_HZ_DRIVE_DIR` (tap,
  long press, drag, type, keyboard, dialogs, dump; the protocol is in its header). Touches go through SpringBoard's
  coordinate space, so XCUITest does not wait for the app to idle; `type` goes through the real keyboard into
  gpui-mobile's text view (Cyrillic too). `dialogs` answers system UI with `SystemDialogsUITests`' labels: the iOS
  27.3 simulator shows the Health sheet in `com.apple.HealthPrivacyService`, not in the app's tree.
- **`e2e/drive.py`** wraps both for a script or one command per call (`drive.py --udid … --dir … tap login`); it
  scrolls a mark into view first and keeps taps off the tab bar and the dock.

`run.py` starts the driver itself (the account is never in the driver's environment), and stops it at the end.
Against a shared test account it confirms with «Записать все» only when every open draft is its own.

Simulator traps seen in iOS 27.3:

- **Notifications after `xcrun simctl erase`.** Until SpringBoard restarts, it drops every request of an app installed
  on the freshly erased device ("Dropping records because local client does not exist" in the UserNotifications
  log): the app sees `authorized` and its adds fail with `denied`. Erase, boot, install, then reboot once
  (`xcrun simctl shutdown` + `boot`) before the run. A simulator created with `simctl create` did not need it.
- **Health after an erase.** healthd answers only after its first-boot migration; the scenario taps «Подключить
  Здоровье» again when the sheet does not come up.
- **Same pixels, other EXIF.** The export drops metadata, so two runs with the same pictures upload the same bytes:
  the server answers with the first upload (content hash) and its capture time. Change the pixels, not only the
  date (`sips -c` a few pixels off), for a new meal at a new time.

## Privacy manifest

Required-reason APIs found in the linked binary (`nm -u -j Hvatit.app/Hvatit`, `strings`): `stat`/`fstat`/`fstatat`/
`lstat` (file timestamps, C617.1), `mach_absolute_time` (35F9.1), `fstatfs`/`fstatvfs` (disk space, E174.1),
`NSUserDefaults` (gpui-mobile, CA92.1). Re-check after dependency updates:

```bash
nm -u -j Hvatit.app/Hvatit | grep -E '^_(f?stat(at)?|lstat|f?getattrlist|mach_absolute_time|f?statv?fs)$'
strings -a Hvatit.app/Hvatit | grep -E '^(NSUserDefaults|systemUptime|volumeAvailableCapacity.*)$'
```

Collected data (linked to the person, no tracking, app functionality only): health, fitness, photos, audio (voice
input), other user content (meal texts), name, email, user id, device id (`installation_id`). Keep it in step with
the App Privacy answers in App Store Connect.
