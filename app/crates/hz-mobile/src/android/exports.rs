//! `ru.siriusfrk.hvatit.NativeBridge`'s `external` functions (`@JvmStatic`, so the second argument is the class).
//! Every one catches panics and logs errors instead of throwing into Kotlin (`LogErrorAndDefault`).

use jni::errors::LogErrorAndDefault;
use jni::objects::{JClass, JObject, JString};
use jni::sys::{jboolean, jint, jlong};
use jni::{EnvUnowned, jni_mangle};

use super::{active, background, channel, events, jvm, logging};
use crate::{insets, system};

/// `nativeInit(context)`, from `App.onCreate` on the main thread, before anything else in the process.
#[jni_mangle("ru.siriusfrk.hvatit.NativeBridge")]
pub fn native_init<'l>(mut env: EnvUnowned<'l>, class: JClass<'l>, _context: JObject<'l>) {
    env.with_env(|env| -> jni::errors::Result<()> {
        logging::init();
        jvm::init(env, &class)?;
        log::info!(
            "nativeInit: bridge ready (hz-mobile {})",
            env!("CARGO_PKG_VERSION")
        );
        Ok(())
    })
    .resolve::<LogErrorAndDefault>()
}

/// `nativeResult(token, json)`: the answer of `NativeBridge.call`, from any Java thread.
#[jni_mangle("ru.siriusfrk.hvatit.NativeBridge")]
pub fn native_result<'l>(
    mut env: EnvUnowned<'l>,
    _class: JClass<'l>,
    token: jlong,
    json: JString<'l>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let json = json.try_to_string(env)?;
        channel::complete(token as u64, json);
        Ok(())
    })
    .resolve::<LogErrorAndDefault>()
}

/// `nativeEvent(json)`: deep links, notification taps, shares, lifecycle (BRIDGE.md "Events").
#[jni_mangle("ru.siriusfrk.hvatit.NativeBridge")]
pub fn native_event<'l>(mut env: EnvUnowned<'l>, _class: JClass<'l>, json: JString<'l>) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let json = json.try_to_string(env)?;
        events::dispatch(&json);
        Ok(())
    })
    .resolve::<LogErrorAndDefault>()
}

/// `nativeInsets(left, top, right, bottom)`: the window's free part in pixels (system bars, cutout, keyboard), from
/// MainActivity's insets listener on the Java main thread.
#[jni_mangle("ru.siriusfrk.hvatit.NativeBridge")]
pub fn native_insets<'l>(
    _env: EnvUnowned<'l>,
    _class: JClass<'l>,
    left: jint,
    top: jint,
    right: jint,
    bottom: jint,
) {
    insets::publish(insets::Px {
        top,
        bottom,
        left,
        right,
    });
}

/// `nativeSystem(reduceMotion)`: the animator duration scale is 0, from MainActivity on every resume (Java main
/// thread). The theme comes with gpui-mobile's own configuration callback.
#[jni_mangle("ru.siriusfrk.hvatit.NativeBridge")]
pub fn native_system<'l>(_env: EnvUnowned<'l>, _class: JClass<'l>, reduce_motion: jboolean) {
    system::publish(system::System {
        dark: None,
        reduce_motion: reduce_motion != jboolean::default(),
    });
}

/// `nativeReturn()`: the keyboard's Return, just before gpui-mobile's IME event of it (Java main thread).
#[jni_mangle("ru.siriusfrk.hvatit.NativeBridge")]
pub fn native_return<'l>(_env: EnvUnowned<'l>, _class: JClass<'l>) {
    hz_ui::keyboard::return_coming();
}

/// `nativeWindowFocused()`: MainActivity has the window focus again (`onWindowFocusChanged(true)`, Java main thread).
#[jni_mangle("ru.siriusfrk.hvatit.NativeBridge")]
pub fn native_window_focused<'l>(_env: EnvUnowned<'l>, _class: JClass<'l>) {
    active::window_focused();
}

/// `nativeBackgroundRun(context, reason, deadlineMs)`: blocks the worker thread until the pass ends or the
/// deadline (epoch ms) passes; returns the JSON report (null only if Rust itself failed).
#[jni_mangle("ru.siriusfrk.hvatit.NativeBridge")]
pub fn native_background_run<'l>(
    mut env: EnvUnowned<'l>,
    class: JClass<'l>,
    _context: JObject<'l>,
    reason: JString<'l>,
    deadline_ms: jlong,
) -> JString<'l> {
    env.with_env(|env| -> jni::errors::Result<JString<'l>> {
        logging::init();
        // A worker can be the first thing a process runs; App.onCreate has called nativeInit already, but
        // this keeps the call self-sufficient.
        jvm::init(env, &class)?;
        let reason = reason.try_to_string(env)?;
        let report = background::run_blocking(&reason, deadline_ms);
        env.new_string(report)
    })
    .resolve::<LogErrorAndDefault>()
}
