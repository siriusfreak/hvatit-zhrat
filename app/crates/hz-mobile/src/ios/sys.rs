//! The functions the Swift host implements (`@_cdecl` in `app/mobile/ios/Bridge`), and C string helpers.
//!
//! A staticlib may leave these undefined: the app's final link resolves them against the Swift objects. The unit
//! tests link a test executable instead, so `tests` (in `channel.rs`) defines stand-ins with the same names.
use std::ffi::{CStr, CString, c_char, c_void};
use std::time::Duration;

unsafe extern "C" {
    /// BRIDGE.md: Swift copies `op` and `args` before returning and answers once via `hz_native_result`.
    fn hz_native_call(op: *const c_char, args: *const c_char, token: u64);
    /// Completes the BGTask behind `token` (see `hz_ios_bg_run`).
    fn hz_ios_bg_done(token: u64, ok: bool);
    /// os_log (`Logger`, subsystem `ru.siriusfrk.hvatit`, category `rust`). Levels as in `logging::level_code`.
    fn hz_ios_log(level: i32, message: *const c_char);
    /// The colour UIKit paints around the gpui view (the safe-area margins), `0xRRGGBB`. Main thread.
    fn hz_ios_set_chrome(rgb: u32);
    /// The first responder's keyboard takes the layout set on it since it came up. Main thread.
    fn hz_ios_reload_keyboard();
}

/// A C string from Rust text: interior NULs (impossible in JSON, possible in log text) become U+FFFD.
pub fn cstring(s: &str) -> CString {
    CString::new(s.replace('\0', "\u{FFFD}")).expect("NULs were replaced")
}

/// # Safety
/// `ptr` is null or a NUL-terminated string valid for the duration of the call.
pub unsafe fn string_from_c(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: non-null and NUL-terminated per the caller's contract.
    Some(
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned(),
    )
}

pub fn native_call(op: &str, args: &str, token: u64) {
    let op = cstring(op);
    let args = cstring(args);
    // SAFETY: both strings outlive the call; Swift copies them before returning.
    unsafe { hz_native_call(op.as_ptr(), args.as_ptr(), token) }
}

pub fn bg_done(token: u64, ok: bool) {
    // SAFETY: plain values; Swift ignores unknown or already completed tokens.
    unsafe { hz_ios_bg_done(token, ok) }
}

pub fn os_log(level: i32, message: &str) {
    let message = cstring(message);
    // SAFETY: the string outlives the call; Swift copies it.
    unsafe { hz_ios_log(level, message.as_ptr()) }
}

pub fn set_chrome(rgb: u32) {
    // SAFETY: a plain value; called on the main thread (gpui's foreground executor is the main queue).
    unsafe { hz_ios_set_chrome(rgb) }
}

pub fn reload_keyboard() {
    // SAFETY: no arguments; called on the main thread (`launch::set_keyboard`).
    unsafe { hz_ios_reload_keyboard() }
}

unsafe extern "C" {
    fn pthread_main_np() -> i32;
    static _dispatch_main_q: c_void;
    fn dispatch_time(when: u64, delta: i64) -> u64;
    fn dispatch_after_f(
        when: u64,
        queue: *const c_void,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
}

/// The main thread: UIKit's and gpui's.
pub fn on_main() -> bool {
    // SAFETY: no arguments, no preconditions.
    unsafe { pthread_main_np() == 1 }
}

/// Runs `f` on the main thread after `delay`.
pub fn on_main_after(delay: Duration, f: impl FnOnce() + Send + 'static) {
    type Work = Box<dyn FnOnce() + Send>;
    extern "C" fn run(context: *mut c_void) {
        // SAFETY: the box made below; libdispatch runs the work once.
        let f = unsafe { Box::from_raw(context.cast::<Work>()) };
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err() {
            log::error!("a delayed call on the main thread panicked");
        }
    }
    let context = Box::into_raw(Box::new(Box::new(f) as Work)).cast::<c_void>();
    // SAFETY: the main queue is a static of libdispatch; `context` is owned by the one run of `run`.
    unsafe {
        let when = dispatch_time(0, delay.as_nanos() as i64);
        dispatch_after_f(when, &raw const _dispatch_main_q, context, run);
    }
}
