//! `NativeChannel` over JNI: `NativeBridge.call(op, args, token)` (Kotlin, static, returns at once) and
//! `NativeBridge.nativeResult(token, json)` back, exactly once per call, from any Java thread.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use futures::future::{self, BoxFuture, FutureExt};
use hz_core::native::NativeChannel;
use hz_core::platform::{ErrorCode, PlatformError};
use jni::objects::JValue;
use jni::{jni_sig, jni_str};
use serde_json::{Value, json};

use super::jvm;

/// Calls waiting for their answer: token → the sender their future listens on.
#[derive(Default)]
pub(crate) struct Pending {
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, oneshot::Sender<String>>>,
}

impl Pending {
    /// A fresh token (never 0) and the receiver of its answer.
    pub(crate) fn register(&self) -> (u64, oneshot::Receiver<String>) {
        let token = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        self.waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(token, tx);
        (token, rx)
    }

    /// Delivers the answer of `token`. False for an unknown token, a second answer, or a caller that gave up.
    pub(crate) fn complete(&self, token: u64, json: String) -> bool {
        let tx = self
            .waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&token);
        match tx {
            Some(tx) => tx.send(json).is_ok(),
            None => false,
        }
    }

    pub(crate) fn forget(&self, token: u64) {
        self.waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&token);
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.waiting.lock().unwrap().len()
    }
}

/// The transport of BRIDGE.md on Android. One per process ([`shared`]): `nativeResult` must find the caller.
pub struct AndroidChannel {
    pending: Pending,
}

static CHANNEL: OnceLock<Arc<AndroidChannel>> = OnceLock::new();

pub fn shared() -> Arc<AndroidChannel> {
    CHANNEL
        .get_or_init(|| {
            Arc::new(AndroidChannel {
                pending: Pending::default(),
            })
        })
        .clone()
}

/// `nativeResult(token, json)`.
pub(crate) fn complete(token: u64, json: String) {
    if !shared().pending.complete(token, json) {
        log::debug!("bridge: answer {token} has no waiting call (cancelled)");
    }
}

impl AndroidChannel {
    fn send(&self, op: &str, args: &str, token: u64) -> Result<(), String> {
        jvm::with_env(|env, jvm| {
            let op = env.new_string(op)?;
            let args = env.new_string(args)?;
            env.call_static_method(
                &jvm.bridge,
                jni_str!("call"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;J)V"),
                &[
                    JValue::Object(&op),
                    JValue::Object(&args),
                    JValue::Long(token as i64),
                ],
            )?;
            Ok(())
        })
    }
}

impl NativeChannel for AndroidChannel {
    /// The Java call happens here, before the future is first polled: calls reach Kotlin in the order they are
    /// made, and a dropped future (a cancelled screen) still lets a fire-and-forget operation run.
    fn call(&self, op: &str, args: Value) -> BoxFuture<'static, Result<Value, PlatformError>> {
        if op == "app.keyboard" {
            return future::ready(keyboard(&args)).boxed();
        }
        let args = match args {
            Value::Null => "{}".to_string(),
            v @ Value::Object(_) => v.to_string(),
            _ => {
                return future::ready(Err(PlatformError::new(
                    ErrorCode::InvalidArgs,
                    format!("{op}: args must be an object"),
                )))
                .boxed();
            }
        };
        let (token, rx) = self.pending.register();
        if let Err(err) = self.send(op, &args, token) {
            self.pending.forget(token);
            log::error!("bridge: {op} not sent: {err}");
            return future::ready(Err(PlatformError::internal(format!("{op}: {err}")))).boxed();
        }
        let op = op.to_owned();
        async move {
            match rx.await {
                Ok(json) => decode(&json),
                Err(_) => Err(PlatformError::internal(format!(
                    "{op}: the answer was lost"
                ))),
            }
        }
        .boxed()
    }
}

/// Kotlin's answer: the result object, or `{"error": {"code", "message"}}` as a [`PlatformError`].
pub(crate) fn decode(json: &str) -> Result<Value, PlatformError> {
    let value: Value = serde_json::from_str(json)
        .map_err(|e| PlatformError::internal(format!("bad JSON from the bridge: {e}")))?;
    let Some(error) = value.get("error") else {
        return if value.is_object() {
            Ok(value)
        } else {
            Err(PlatformError::internal(
                "the bridge answered with a non-object",
            ))
        };
    };
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .and_then(|c| serde_json::from_value::<ErrorCode>(Value::String(c.to_owned())).ok())
        .unwrap_or(ErrorCode::Internal);
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Err(PlatformError::new(code, message))
}

/// A hide this soon after a show comes from the field that lost the focus to the one that asked for the keyboard:
/// gpui runs the focus listeners in the order the fields were made, so moving to an earlier field reports its «Focus»
/// before the later field's «Blur».
const HANDOFF: Duration = Duration::from_millis(60);
/// Any other hide waits this long: a field that takes the focus right after it asks for the keyboard and keeps it up.
const HIDE_GRACE: Duration = Duration::from_millis(80);

/// What the fields asked of the soft keyboard (`app.keyboard`), so that a focus moving between two of them never
/// leaves it down. gpui-mobile hides it by itself once no text input has the focus.
#[derive(Default)]
pub(crate) struct Keyboard {
    /// Bumped by every request: a delayed hide goes ahead only if nothing came after it.
    generation: u64,
    last_show: Option<Instant>,
}

impl Keyboard {
    pub(crate) fn show(&mut self, now: Instant) {
        self.generation += 1;
        self.last_show = Some(now);
    }

    /// The generation a delayed hide must still find, or None when the hide is the end of a focus hand-off.
    pub(crate) fn hide(&mut self, now: Instant) -> Option<u64> {
        if self
            .last_show
            .is_some_and(|t| now.saturating_duration_since(t) < HANDOFF)
        {
            return None;
        }
        self.generation += 1;
        Some(self.generation)
    }

    pub(crate) fn still(&self, generation: u64) -> bool {
        self.generation == generation
    }
}

static KEYBOARD: Mutex<Keyboard> = Mutex::new(Keyboard {
    generation: 0,
    last_show: None,
});

fn keyboard_state() -> std::sync::MutexGuard<'static, Keyboard> {
    KEYBOARD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `app.keyboard` never goes to Kotlin: gpui-mobile owns the IME proxy of `GpuiInputActivity`. A show is at once (it
/// comes after gpui-mobile's own default one, so the field's layout wins); a hide waits out [`HIDE_GRACE`] on the
/// core runtime (gpui-mobile's hide is thread-safe: JNI, its atomics, `ANativeActivity_hideSoftInput`).
fn keyboard(args: &Value) -> Result<Value, PlatformError> {
    use gpui_mobile::KeyboardType;
    if args.get("show").and_then(Value::as_bool).unwrap_or(true) {
        let kind = match args.get("kind").and_then(Value::as_str) {
            Some("number") => KeyboardType::NumberPad,
            Some("decimal") => KeyboardType::Decimal,
            Some("email") => KeyboardType::EmailAddress,
            _ => KeyboardType::Default,
        };
        keyboard_state().show(Instant::now());
        gpui_mobile::show_keyboard_with_type(kind);
    } else if let Some(generation) = keyboard_state().hide(Instant::now()) {
        hz_core::rt::spawn(async move {
            tokio::time::sleep(HIDE_GRACE).await;
            // Under the lock: a show that comes now waits, and its request reaches the IME after this hide.
            let k = keyboard_state();
            if k.still(generation) {
                gpui_mobile::hide_keyboard();
            }
        });
    }
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_unique_and_answers_arrive_once() {
        let p = Pending::default();
        let (a, mut rx_a) = p.register();
        let (b, _rx_b) = p.register();
        assert_ne!(a, b);
        assert_ne!(a, 0);
        assert!(p.complete(a, "{}".into()));
        assert!(!p.complete(a, "{}".into()), "second answer is dropped");
        assert_eq!(rx_a.try_recv().unwrap().as_deref(), Some("{}"));
        assert_eq!(p.len(), 1);
        p.forget(b);
        assert_eq!(p.len(), 0);
    }

    #[test]
    fn an_answer_for_a_dropped_call_is_not_delivered() {
        let p = Pending::default();
        let (t, rx) = p.register();
        drop(rx);
        assert!(!p.complete(t, "{}".into()));
        assert_eq!(p.len(), 0);
    }

    #[test]
    fn a_focus_moving_between_fields_keeps_the_keyboard() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        // A later field to an earlier one: «Focus» of the new field, then «Blur» of the old one.
        let mut k = Keyboard::default();
        k.show(ms(0));
        assert_eq!(
            k.hide(ms(1)),
            None,
            "the blur of the hand-off hides nothing"
        );
        // An earlier field to a later one: «Blur» first, then «Focus»: the delayed hide finds a newer request.
        let mut k = Keyboard::default();
        k.show(ms(0));
        let hide = k.hide(ms(5_000)).expect("a real blur hides");
        k.show(ms(5_001));
        assert!(!k.still(hide), "the show after it cancels the hide");
        // A field left for good: the hide goes ahead.
        let mut k = Keyboard::default();
        k.show(ms(0));
        let hide = k.hide(ms(2_000)).unwrap();
        assert!(k.still(hide));
        // A hide with no field ever focused (a navigation) goes ahead too.
        let mut k = Keyboard::default();
        let hide = k.hide(ms(0)).unwrap();
        assert!(k.still(hide));
    }

    #[test]
    fn decode_maps_errors_and_results() {
        assert_eq!(
            decode(r#"{"value": null}"#).unwrap(),
            json!({"value": null})
        );
        let e = decode(r#"{"error": {"code": "denied", "message": "Нет доступа"}}"#).unwrap_err();
        assert_eq!(e.code, ErrorCode::Denied);
        assert_eq!(e.message, "Нет доступа");
        let e = decode(r#"{"error": {"code": "weird"}}"#).unwrap_err();
        assert_eq!(e.code, ErrorCode::Internal);
        assert_eq!(decode("[1]").unwrap_err().code, ErrorCode::Internal);
        assert_eq!(decode("not json").unwrap_err().code, ErrorCode::Internal);
        for code in [
            "unavailable",
            "denied",
            "cancelled",
            "not_found",
            "invalid_args",
            "internal",
        ] {
            let e = decode(&format!(
                r#"{{"error": {{"code": "{code}", "message": ""}}}}"#
            ))
            .unwrap_err();
            assert_eq!(e.code.to_string(), code);
        }
    }
}
