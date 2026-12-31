//! `IosChannel`: `hz_core::native::NativeChannel` over the C ABI. Every call gets a token; Swift answers it with
//! `hz_native_result(token, json)` from any thread, and the waiting future resolves.
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use futures::channel::oneshot;
use futures::future::BoxFuture;
use hz_core::native::NativeChannel;
use hz_core::platform::PlatformError;
use serde_json::Value;

use super::sys;

/// How a call reaches the native side: `hz_native_call(op, args, token)` in the app, a stand-in in unit tests.
type Transport = Box<dyn Fn(&str, &str, u64) + Send + Sync>;

pub struct IosChannel {
    next: AtomicU64,
    pending: Mutex<HashMap<u64, oneshot::Sender<String>>>,
    transport: Transport,
}

static GLOBAL: OnceLock<Arc<IosChannel>> = OnceLock::new();

impl IosChannel {
    fn new(transport: Transport) -> Self {
        Self {
            next: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            transport,
        }
    }

    /// The one channel of the process: `hz_native_result` has no other way to find the waiting call.
    pub fn global() -> &'static Arc<IosChannel> {
        GLOBAL.get_or_init(|| Arc::new(IosChannel::new(Box::new(sys::native_call))))
    }

    /// Sends `op` now (not when the future is first polled) and returns the receiver of its raw result.
    fn start(&self, op: &str, args: &Value) -> oneshot::Receiver<String> {
        let token = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        // Registered before the call: Swift may answer synchronously, from inside `hz_native_call`.
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(token, tx);
        (self.transport)(op, &args.to_string(), token);
        rx
    }

    /// Delivers a result; false when no call waits for `token` (already answered, or never sent).
    pub fn complete(&self, token: u64, json: String) -> bool {
        let tx = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&token);
        match tx {
            // A dropped receiver (the caller gave up) is not an error of the bridge.
            Some(tx) => {
                let _ = tx.send(json);
                true
            }
            None => false,
        }
    }

    /// Calls in flight (for the log when something seems stuck).
    pub fn in_flight(&self) -> usize {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

impl NativeChannel for IosChannel {
    fn call(&self, op: &str, args: Value) -> BoxFuture<'static, Result<Value, PlatformError>> {
        // Swift answers every call in a task of its own, and two requests of one frame could change places there.
        if op == "app.keyboard" && sys::on_main() {
            super::launch::set_keyboard(crate::keyboard::request(&args));
            return Box::pin(std::future::ready(Ok(serde_json::json!({}))));
        }
        let rx = self.start(op, &args);
        let op = op.to_string();
        Box::pin(async move {
            let json = rx.await.map_err(|_| {
                PlatformError::internal(format!("{op}: the native side dropped the call"))
            })?;
            decode(&op, &json)
        })
    }
}

/// BRIDGE.md: a result is a JSON object; `{"error": {"code", "message"}}` is a failure (hz-core's rules, shared with
/// Android). An error without a message gets the op's name.
pub fn decode(op: &str, json: &str) -> Result<Value, PlatformError> {
    hz_core::native::parse_result(json).map_err(|mut e| {
        if e.message.is_empty() {
            e.message = format!("{op} failed");
        }
        e
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hz_core::platform::ErrorCode;
    use serde_json::json;
    use std::ffi::{CStr, c_char};
    use std::sync::Weak;

    /// What the stand-in native side answers: `echo`/`sync` their args, `fail` an error, `odd` an error without
    /// a message, anything else a non-JSON reply.
    fn answer(op: &str, args: &str) -> String {
        match op {
            "echo" | "sync" => args.to_string(),
            "fail" => r#"{"error":{"code":"denied","message":"нет доступа"}}"#.to_string(),
            "odd" => r#"{"error":{"code":"no_such_code"}}"#.to_string(),
            _ => "not json".to_string(),
        }
    }

    /// A channel of its own per test (the global one is shared by tests running in parallel), answered on
    /// another thread like the real dispatcher; `sync` answers before the call returns.
    fn channel() -> Arc<IosChannel> {
        Arc::new_cyclic(|me: &Weak<IosChannel>| {
            let me = me.clone();
            IosChannel::new(Box::new(move |op, args, token| {
                let result = answer(op, args);
                let me = me.clone();
                let deliver = move || {
                    if let Some(channel) = me.upgrade() {
                        channel.complete(token, result);
                    }
                };
                if op == "sync" {
                    deliver();
                } else {
                    std::thread::spawn(deliver);
                }
            }))
        })
    }

    // Stand-ins for the Swift side of the global channel (the test executable has no Swift): the same answers,
    // through `hz_native_result`'s path.
    #[unsafe(no_mangle)]
    extern "C" fn hz_native_call(op: *const c_char, args: *const c_char, token: u64) {
        // SAFETY: the channel passes valid C strings.
        let (op, args) = unsafe {
            (
                CStr::from_ptr(op).to_string_lossy().into_owned(),
                CStr::from_ptr(args).to_string_lossy().into_owned(),
            )
        };
        let result = answer(&op, &args);
        if op == "sync" {
            IosChannel::global().complete(token, result);
        } else {
            std::thread::spawn(move || IosChannel::global().complete(token, result));
        }
    }

    #[unsafe(no_mangle)]
    extern "C" fn hz_ios_bg_done(_token: u64, _ok: bool) {}

    #[unsafe(no_mangle)]
    extern "C" fn hz_ios_log(_level: i32, _message: *const c_char) {}

    #[unsafe(no_mangle)]
    extern "C" fn hz_ios_set_chrome(_rgb: u32) {}

    #[unsafe(no_mangle)]
    extern "C" fn hz_ios_reload_keyboard() {}

    fn call(channel: &IosChannel, op: &str, args: Value) -> Result<Value, PlatformError> {
        futures::executor::block_on(channel.call(op, args))
    }

    #[test]
    fn result_round_trip() {
        let ch = channel();
        let args = json!({"key": "tokens", "value": "Хватит жрать"});
        assert_eq!(call(&ch, "echo", args.clone()).unwrap(), args);
        assert_eq!(call(&ch, "sync", json!({"n": 1})).unwrap(), json!({"n": 1}));
        assert_eq!(ch.in_flight(), 0);
    }

    /// The app's path: `hz_native_call`, then `hz_native_result` finding the call on the global channel.
    #[test]
    fn the_global_channel_goes_through_the_c_abi() {
        let global = IosChannel::global();
        assert_eq!(
            call(global, "echo", json!({"via": "hz_native_call"})).unwrap(),
            json!({"via": "hz_native_call"})
        );
        assert_eq!(
            call(global, "sync", json!({"n": 2})).unwrap(),
            json!({"n": 2})
        );
        assert_eq!(
            call(global, "fail", json!({})).unwrap_err().code,
            ErrorCode::Denied
        );
    }

    #[test]
    fn errors_are_decoded() {
        let ch = channel();
        let e = call(&ch, "fail", json!({})).unwrap_err();
        assert_eq!(e.code, ErrorCode::Denied);
        assert_eq!(e.message, "нет доступа");
        let e = call(&ch, "odd", json!({})).unwrap_err();
        assert_eq!(e.code, ErrorCode::Internal);
        assert_eq!(e.message, "odd failed");
        let e = call(&ch, "garbage", json!({})).unwrap_err();
        assert_eq!(e.code, ErrorCode::Internal);
    }

    #[test]
    fn many_concurrent_calls_resolve_once_each() {
        let ch = channel();
        let futures: Vec<_> = (0..200)
            .map(|i| ch.call("echo", json!({ "i": i })))
            .collect();
        let results = futures::executor::block_on(futures::future::join_all(futures));
        for (i, r) in results.into_iter().enumerate() {
            assert_eq!(r.unwrap(), json!({ "i": i }));
        }
        assert_eq!(ch.in_flight(), 0);
    }

    #[test]
    fn unknown_or_repeated_tokens_are_refused() {
        let ch = channel();
        assert!(!ch.complete(u64::MAX, "{}".into()));
        // `sync` was answered inside the call: its token is gone, a second answer finds nothing.
        call(&ch, "sync", json!({})).unwrap();
        assert!(!ch.complete(1, "{}".into()));
    }

    /// A caller that gave up (its future dropped) still has its token cleared by the late answer.
    #[test]
    fn an_abandoned_call_is_cleared_by_its_late_answer() {
        let ch = channel();
        drop(ch.call("echo", json!({ "late": true })));
        let started = std::time::Instant::now();
        while ch.in_flight() > 0 {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(5),
                "the late answer never arrived"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn decode_rules() {
        assert!(decode("x", r#"{"error":null,"ok":1}"#).is_ok());
        assert!(decode("x", "[]").is_err());
        assert_eq!(
            decode("x", r#"{"value":null}"#).unwrap(),
            json!({"value": null})
        );
    }
}
