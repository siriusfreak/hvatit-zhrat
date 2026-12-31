// C functions the Rust staticlib (hz-mobile + gpui-mobile) exports to the Swift host.
// The ones Swift implements for Rust (hz_native_call, hz_ios_bg_done, hz_ios_log, hz_ios_set_chrome,
// hz_ios_reload_keyboard) are @_cdecl functions in Swift and deliberately NOT declared here.
#ifndef HVATIT_H
#define HVATIT_H

#include <stdbool.h>
#include <stdint.h>

// ── hz-mobile (app/crates/hz-mobile/src/ios.rs, app/mobile/BRIDGE.md) ───────────────────────────────────────

/// AppDelegate, first thing in didFinishLaunching: logging, paths, runtime. Also on background launches.
void hz_ios_will_finish_launching(void);
/// The first scene: starts gpui in embedded mode and opens the main window (main thread). Do not call
/// gpui_ios_run_demo(): it would start a second application without the app's assets.
void hz_ios_register_app(void);
/// The result of hz_native_call, from any thread, exactly once per token.
void hz_native_result(uint64_t token, const char *json);
/// An unsolicited event (deeplink, notification, lifecycle, …), from any thread.
void hz_native_event(const char *json);
/// A BGTask launch: Rust answers with hz_ios_bg_done(token, ok). deadline_ms is ms since the epoch.
void hz_ios_bg_run(const char *task_id, int64_t deadline_ms, uint64_t token);
/// A notification action while no scene is in front («Записать все» on the lock screen): Rust confirms the
/// drafts the notification named and answers with hz_ios_bg_done(token, ok).
void hz_ios_notification_action(const char *action, const char *payload, uint64_t token);
/// app.keyboard on the main thread: gpui-mobile's hidden text view. kind: default | number | decimal | email.
void hz_ios_keyboard(bool show, const char *kind);
/// The part of the gpui view that is not covered, in device pixels from its top and bottom edge (safe area, keyboard).
void hz_ios_insets(int32_t top, int32_t bottom);
/// The system's dark theme and «Reduce Motion».
void hz_ios_system(bool dark, bool reduce_motion);
/// Return of the software keyboard (ReturnKey), on the main thread: true when the focused field has one line and took it as Enter.
bool hz_ios_return(void);
/// e2e builds only (`build-ios.sh --e2e`, Bridge/E2E.swift): the host asked where the e2e marks are. The gpui view's
/// frame in the window and the screen scale; Rust draws a frame and writes Caches/hz-e2e/marks.json. Main thread.
void hz_ios_e2e_marks(double x, double y, double width, double height, double scale);

// ── gpui-mobile 7548ebc (src/ios/ffi.rs), embedded mode ──────────────────────────────────────────────────────

void *gpui_ios_get_window(void);
void *gpui_ios_view_controller(void *window);
void gpui_ios_layout_view(void *window);
bool gpui_ios_request_frame(void *window);
void gpui_ios_set_frame_waker(void *window, void (*waker)(void *context), void *context);
void gpui_ios_will_enter_foreground(void *app);
void gpui_ios_did_become_active(void *app);
void gpui_ios_will_resign_active(void *app);
void gpui_ios_did_enter_background(void *app);
void gpui_ios_will_terminate(void *app);
// Not declared on purpose: gpui_ios_handle_open_url logs the whole URL (import and authorization codes) at info
// level; links go to Rust as `deeplink` / `auth_redirect` events (SceneDelegate.swift, DeepLinks).

#endif
