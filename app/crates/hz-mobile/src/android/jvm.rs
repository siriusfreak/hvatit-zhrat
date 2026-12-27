//! The Java side the shell talks to, captured once by `NativeBridge.nativeInit` on the Java main thread.
//!
//! JNI's `FindClass` on a native thread only sees framework classes, so the `NativeBridge` class is kept as a
//! global reference from the one call where Java hands it to us (the `jclass` of a static native method). Every
//! later call attaches the current thread (permanently: tokio workers are reused) and uses that reference.

use std::sync::OnceLock;

use jni::objects::JClass;
use jni::refs::Global;
use jni::{Env, JavaVM};

pub(crate) struct Jvm {
    pub vm: JavaVM,
    /// `ru.siriusfrk.hvatit.NativeBridge`.
    pub bridge: Global<JClass<'static>>,
}

static JVM: OnceLock<Jvm> = OnceLock::new();

/// Keeps the VM and the bridge class. Later calls (a second `nativeInit`) change nothing. Kotlin keeps the
/// application `Context` itself (`NativeBridge.context()`): every op runs there.
pub(crate) fn init(env: &mut Env<'_>, bridge: &JClass<'_>) -> jni::errors::Result<()> {
    if JVM.get().is_some() {
        return Ok(());
    }
    let vm = env.get_java_vm()?;
    let bridge = env.new_global_ref(bridge)?;
    let _ = JVM.set(Jvm { vm, bridge });
    Ok(())
}

pub(crate) fn get() -> Option<&'static Jvm> {
    JVM.get()
}

/// Runs `f` with an attached `Env`. A Java exception thrown inside is cleared by the attachment and comes back as
/// an error, so the thread is never left with a pending exception.
pub(crate) fn with_env<T>(
    f: impl FnOnce(&mut Env<'_>, &'static Jvm) -> jni::errors::Result<T>,
) -> Result<T, String> {
    let jvm = get()
        .ok_or_else(|| "the bridge is not initialised (NativeBridge.nativeInit)".to_string())?;
    jvm.vm
        .attach_current_thread(|env| -> jni::errors::Result<T> {
            let out = f(env, jvm);
            if out.is_err() && env.exception_check() {
                env.exception_describe();
                env.exception_clear();
            }
            out
        })
        .map_err(|e| e.to_string())
}
