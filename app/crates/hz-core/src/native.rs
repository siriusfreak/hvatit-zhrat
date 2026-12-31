//! The JSON bridge of `app/mobile/BRIDGE.md`: [`NativeChannel`] is the transport (hz-mobile: C ABI on iOS, JNI
//! on Android); [`NativePlatform`] implements every `platform` trait on it, so the op names and JSON shapes
//! below are the whole contract with Swift and Kotlin.
//!
//! For the transport, [`parse_result`] decodes what `hz_native_result` / `nativeResult` deliver (an object or
//! `{"error": {"code", "message"}}`) and [`NativePlatform::deliver_event`] takes what `hz_native_event` /
//! `nativeEvent` deliver.
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

use futures::future::BoxFuture;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{
    events::EventBus,
    platform::*,
    rt::{rt, spawn},
};

pub trait NativeChannel: Send + Sync + 'static {
    /// Calls `op` with `args`; resolves with the result object or the decoded `{"error": …}`.
    fn call(&self, op: &str, args: Value) -> BoxFuture<'static, Result<Value, PlatformError>>;
}

fn code_of(s: &str) -> ErrorCode {
    match s {
        "unavailable" => ErrorCode::Unavailable,
        "denied" => ErrorCode::Denied,
        "cancelled" | "canceled" => ErrorCode::Cancelled,
        "not_found" => ErrorCode::NotFound,
        "invalid_args" => ErrorCode::InvalidArgs,
        _ => ErrorCode::Internal,
    }
}

/// The error inside `{"error": {"code": "denied", "message": "…"}}` (unknown codes are `internal`).
pub fn decode_error(e: &Value) -> PlatformError {
    let code = e
        .get("code")
        .and_then(Value::as_str)
        .map(code_of)
        .unwrap_or(ErrorCode::Internal);
    let message = e
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    PlatformError::new(code, message)
}

/// A result object: errors come out as `Err`, success never has a top-level `error` key.
pub fn check_result(v: Value) -> Result<Value, PlatformError> {
    match &v {
        Value::Object(m) => match m.get("error") {
            Some(e) if !e.is_null() => Err(decode_error(e)),
            _ => Ok(v),
        },
        other => Err(PlatformError::internal(format!(
            "result is not an object: {other}"
        ))),
    }
}

/// Parses the JSON of `hz_native_result` / `nativeResult`.
pub fn parse_result(json: &str) -> Result<Value, PlatformError> {
    let v: Value = serde_json::from_str(json)
        .map_err(|e| PlatformError::internal(format!("bad result JSON: {e}")))?;
    check_result(v)
}

/// Parses the JSON of `hz_native_event` / `nativeEvent`.
pub fn parse_event(json: &str) -> Result<PlatformEvent, PlatformError> {
    serde_json::from_str(json)
        .map_err(|e| PlatformError::new(ErrorCode::InvalidArgs, format!("bad event: {e}")))
}

/// Every platform trait over the bridge.
pub struct NativePlatform {
    channel: Arc<dyn NativeChannel>,
    events: EventBus,
    level: Arc<AtomicU32>,
    recording: Arc<AtomicBool>,
}

#[derive(Deserialize)]
struct Languages {
    #[serde(default)]
    languages: Vec<String>,
}

#[derive(Deserialize)]
struct Opened {
    #[serde(default = "yes")]
    opened: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct Redirect {
    redirect_url: String,
}

#[derive(Deserialize)]
struct SecureValue {
    #[serde(default)]
    value: Option<String>,
}

#[derive(Deserialize)]
struct Items {
    #[serde(default)]
    items: Vec<ExportedImage>,
}

#[derive(Deserialize)]
struct Written {
    #[serde(default)]
    written: u32,
}

#[derive(Deserialize)]
struct Deleted {
    #[serde(default)]
    deleted: u32,
}

#[derive(Deserialize)]
struct Scheduled {
    #[serde(default)]
    scheduled: u32,
}

#[derive(Deserialize)]
struct Samples {
    #[serde(default)]
    samples: Vec<WeightSample>,
}

#[derive(Deserialize)]
struct Workouts {
    #[serde(default)]
    workouts: Vec<Workout>,
}

#[derive(Deserialize)]
struct Days {
    #[serde(default)]
    days: Vec<DailyActivity>,
}

#[derive(Deserialize)]
struct NotifyStatus {
    status: NotifyAccess,
}

#[derive(Deserialize)]
struct Level {
    #[serde(default)]
    level: f32,
}

#[derive(Deserialize)]
struct Ignored {}

impl NativePlatform {
    pub fn new(channel: Arc<dyn NativeChannel>) -> Arc<Self> {
        Arc::new(Self {
            channel,
            events: EventBus::new(),
            level: Arc::new(AtomicU32::new(0)),
            recording: Arc::new(AtomicBool::new(false)),
        })
    }

    /// The bus native events go to (the same one the returned [`Platform`] carries).
    pub fn events(&self) -> &EventBus {
        &self.events
    }

    /// An event JSON from native (`hz_native_event` / `nativeEvent`) onto the bus; unknown ones are logged.
    pub fn deliver_event(&self, json: &str) {
        match parse_event(json) {
            Ok(ev) => self.events.publish(ev),
            // Not the JSON itself: a deep link in it may carry a Telegram key.
            Err(e) => log::warn!("native: event dropped: {e} ({} bytes)", json.len()),
        }
    }

    /// The whole platform for the core and the UI.
    pub fn platform(self: &Arc<Self>, server: impl Into<String>) -> Platform {
        Platform {
            system: self.clone(),
            auth: self.clone(),
            secure: self.clone(),
            photos: self.clone(),
            health: self.clone(),
            notifier: self.clone(),
            background: self.clone(),
            audio: self.clone(),
            events: self.events.clone(),
            server: server.into(),
        }
    }

    fn op<R: DeserializeOwned + Send + 'static>(
        &self,
        op: &'static str,
        args: Value,
    ) -> BoxFuture<'static, PResult<R>> {
        let fut = self.channel.call(op, args);
        Box::pin(async move {
            let v = check_result(fut.await?)?;
            serde_json::from_value(v)
                .map_err(|e| PlatformError::internal(format!("{op}: unexpected result: {e}")))
        })
    }

    fn unit(&self, op: &'static str, args: Value) -> BoxFuture<'static, PResult<()>> {
        let fut = self.op::<Ignored>(op, args);
        Box::pin(async move { fut.await.map(drop) })
    }

    /// Fire and forget (haptics, keyboard): failures are only logged.
    fn fire(&self, op: &'static str, args: Value) {
        let fut = self.channel.call(op, args);
        spawn(async move {
            if let Err(e) = fut.await.and_then(check_result) {
                log::debug!("native: {op} failed: {e}");
            }
        });
    }
}

impl System for NativePlatform {
    fn info(&self) -> BoxFuture<'static, PResult<AppInfo>> {
        self.op("app.info", json!({}))
    }

    /// `app.languages`; a native side without the op (an older build) answers with an error: the locale of
    /// `app.info` then.
    fn languages(&self) -> BoxFuture<'static, PResult<Vec<String>>> {
        let fut = self.op::<Languages>("app.languages", json!({}));
        let info = self.info();
        Box::pin(async move {
            match fut.await {
                Ok(l) if !l.languages.is_empty() => Ok(l.languages),
                _ => Ok(vec![info.await?.locale]),
            }
        })
    }

    /// `app.set_language`; an older native side answers `unavailable`, which is only logged.
    fn set_language(&self, choice: crate::i18n::LanguageChoice, locale: crate::i18n::Locale) {
        self.fire(
            "app.set_language",
            json!({ "choice": choice, "locale": locale.code() }),
        );
    }

    fn open_settings(&self) -> BoxFuture<'static, PResult<()>> {
        self.unit("app.open_settings", json!({}))
    }

    fn open_url(&self, url: String) -> BoxFuture<'static, PResult<()>> {
        let fut = self.op::<Opened>("app.open_url", json!({ "url": url }));
        Box::pin(async move {
            match fut.await? {
                Opened { opened: true } => Ok(()),
                Opened { opened: false } => Err(PlatformError::unavailable(t!(
                    "ссылку нечем открыть",
                    "nothing here can open the link"
                ))),
            }
        })
    }

    fn share_text(&self, text: String) -> BoxFuture<'static, PResult<()>> {
        self.unit("app.share_text", json!({ "text": text }))
    }

    fn haptic(&self, kind: Haptic) {
        self.fire("app.haptic", json!({ "kind": kind }));
    }

    fn keyboard(&self, show: bool, kind: KeyboardKind) {
        self.fire("app.keyboard", json!({ "show": show, "kind": kind }));
    }

    fn status_bar(&self, light: bool) {
        self.fire("app.status_bar", json!({ "light": light }));
    }

    fn to_background(&self) {
        self.fire("app.move_to_back", json!({}));
    }

    /// `app.shake`; a native side without the op (`not_found`, `invalid_args`) or without a sensor
    /// (`unavailable`) has no shake.
    fn set_shake(&self, enabled: bool) -> BoxFuture<'static, PResult<bool>> {
        let fut = self.op::<Shake>("app.shake", json!({ "enabled": enabled }));
        Box::pin(async move {
            match fut.await {
                Ok(s) => Ok(s.supported),
                Err(e)
                    if matches!(
                        e.code,
                        ErrorCode::NotFound | ErrorCode::InvalidArgs | ErrorCode::Unavailable
                    ) =>
                {
                    Ok(false)
                }
                Err(e) => Err(e),
            }
        })
    }

    fn screenshot(&self, max_edge: u32, quality: f32) -> BoxFuture<'static, PResult<Screenshot>> {
        self.op(
            "app.screenshot",
            json!({ "max_edge": max_edge, "quality": quality }),
        )
    }
}

#[derive(Deserialize)]
struct Shake {
    #[serde(default)]
    supported: bool,
}

impl AuthBrowser for NativePlatform {
    fn redirect_uri(&self) -> String {
        crate::MOBILE_REDIRECT_URI.to_string()
    }

    fn start(&self, url: String) -> BoxFuture<'static, PResult<String>> {
        let fut = self.op::<Redirect>(
            "auth.start",
            json!({ "url": url, "callback_scheme": crate::URL_SCHEME, "ephemeral": false }),
        );
        Box::pin(async move { fut.await.map(|r| r.redirect_url) })
    }
}

impl SecureStore for NativePlatform {
    fn get(&self, key: String) -> BoxFuture<'static, PResult<Option<String>>> {
        let fut = self.op::<SecureValue>("secure.get", json!({ "key": key }));
        Box::pin(async move { fut.await.map(|v| v.value) })
    }

    fn set(&self, key: String, value: String) -> BoxFuture<'static, PResult<()>> {
        self.unit("secure.set", json!({ "key": key, "value": value }))
    }

    fn delete(&self, key: String) -> BoxFuture<'static, PResult<()>> {
        self.unit("secure.delete", json!({ "key": key }))
    }
}

impl PhotoLibrary for NativePlatform {
    fn status(&self) -> BoxFuture<'static, PResult<PhotoStatus>> {
        self.op("photos.status", json!({}))
    }

    fn request(&self) -> BoxFuture<'static, PResult<PhotoStatus>> {
        self.op("photos.request", json!({}))
    }

    fn manage_limited(&self) -> BoxFuture<'static, PResult<()>> {
        self.unit("photos.manage_limited", json!({}))
    }

    fn scan(
        &self,
        since_ms: i64,
        limit: u32,
        cursor: String,
    ) -> BoxFuture<'static, PResult<ScanPage>> {
        self.op(
            "photos.scan",
            json!({ "since_ms": since_ms, "limit": limit, "cursor": cursor }),
        )
    }

    fn export(
        &self,
        id: String,
        max_edge: u32,
        quality: f32,
    ) -> BoxFuture<'static, PResult<ExportedImage>> {
        // Through f64 with three decimals: 0.85f32 would otherwise travel as 0.8500000238418579.
        let q = (f64::from(quality) * 1000.0).round() / 1000.0;
        self.op(
            "photos.export",
            json!({ "id": id, "max_edge": max_edge, "quality": q }),
        )
    }

    fn pick(&self, max: u32) -> BoxFuture<'static, PResult<Vec<ExportedImage>>> {
        let fut = self.op::<Items>("photos.pick", json!({ "max": max }));
        Box::pin(async move { fut.await.map(|i| i.items) })
    }

    fn capture(&self) -> BoxFuture<'static, PResult<ExportedImage>> {
        self.op("camera.capture", json!({}))
    }

    fn delete(&self, assets: Vec<DeleteAsset>) -> BoxFuture<'static, PResult<DeleteOutcome>> {
        let ids: Vec<&str> = assets.iter().map(|a| a.id.as_str()).collect();
        let taken: Vec<i64> = assets.iter().map(|a| a.taken_ms).collect();
        self.op("photos.delete", json!({ "ids": ids, "taken_ms": taken }))
    }
}

impl HealthStore for NativePlatform {
    fn status(&self) -> BoxFuture<'static, PResult<HealthStatus>> {
        self.op("health.status", json!({}))
    }

    fn request(&self, scopes: HealthScopes) -> BoxFuture<'static, PResult<HealthGrant>> {
        self.op(
            "health.request",
            json!({ "write": scopes.write, "read": scopes.read }),
        )
    }

    fn write_meals(&self, meals: Vec<HealthMeal>) -> BoxFuture<'static, PResult<u32>> {
        let fut = self.op::<Written>("health.write_meals", json!({ "meals": meals }));
        Box::pin(async move { fut.await.map(|w| w.written) })
    }

    fn delete_meals(&self, sync_ids: Vec<String>) -> BoxFuture<'static, PResult<u32>> {
        let fut = self.op::<Deleted>("health.delete_meals", json!({ "sync_ids": sync_ids }));
        Box::pin(async move { fut.await.map(|d| d.deleted) })
    }

    fn write_water(&self, items: Vec<HealthWater>) -> BoxFuture<'static, PResult<u32>> {
        let fut = self.op::<Written>("health.write_water", json!({ "items": items }));
        Box::pin(async move { fut.await.map(|w| w.written) })
    }

    fn delete_water(&self, sync_ids: Vec<String>) -> BoxFuture<'static, PResult<u32>> {
        let fut = self.op::<Deleted>("health.delete_water", json!({ "sync_ids": sync_ids }));
        Box::pin(async move { fut.await.map(|d| d.deleted) })
    }

    fn read_weights(&self, since_ms: i64) -> BoxFuture<'static, PResult<Vec<WeightSample>>> {
        let fut = self.op::<Samples>("health.read_weights", json!({ "since_ms": since_ms }));
        Box::pin(async move { fut.await.map(|s| s.samples) })
    }

    fn read_workouts(&self, since_ms: i64) -> BoxFuture<'static, PResult<Vec<Workout>>> {
        let fut = self.op::<Workouts>("health.read_workouts", json!({ "since_ms": since_ms }));
        Box::pin(async move { fut.await.map(|w| w.workouts) })
    }

    fn read_daily(&self, days: u32) -> BoxFuture<'static, PResult<Vec<DailyActivity>>> {
        let fut = self.op::<Days>("health.read_daily", json!({ "days": days }));
        Box::pin(async move { fut.await.map(|d| d.days) })
    }

    fn open(&self) -> BoxFuture<'static, PResult<()>> {
        self.unit("health.open", json!({}))
    }
}

impl Notifier for NativePlatform {
    fn status(&self) -> BoxFuture<'static, PResult<NotifyAccess>> {
        let fut = self.op::<NotifyStatus>("notify.status", json!({}));
        Box::pin(async move { fut.await.map(|s| s.status) })
    }

    fn request(&self) -> BoxFuture<'static, PResult<NotifyAccess>> {
        let fut = self.op::<NotifyStatus>("notify.request", json!({}));
        Box::pin(async move { fut.await.map(|s| s.status) })
    }

    fn schedule(&self, items: Vec<LocalNotification>) -> BoxFuture<'static, PResult<u32>> {
        let fut = self.op::<Scheduled>("notify.schedule", json!({ "items": items }));
        Box::pin(async move { fut.await.map(|s| s.scheduled) })
    }

    fn show(&self, item: LocalNotification) -> BoxFuture<'static, PResult<()>> {
        self.unit("notify.show", json!({ "item": item }))
    }

    fn cancel_all(&self) -> BoxFuture<'static, PResult<()>> {
        self.unit("notify.cancel_all", json!({}))
    }

    fn badge(&self, count: u32) -> BoxFuture<'static, PResult<()>> {
        self.unit("notify.badge", json!({ "count": count }))
    }
}

impl BackgroundScheduler for NativePlatform {
    fn schedule(&self, refresh_after_ms: i64, processing: bool) -> BoxFuture<'static, PResult<()>> {
        self.unit(
            "bg.schedule",
            json!({ "refresh_after_ms": refresh_after_ms, "processing": processing }),
        )
    }

    fn cancel(&self) -> BoxFuture<'static, PResult<()>> {
        self.unit("bg.cancel", json!({}))
    }
}

/// While recording, `audio.level` is polled every 100 ms so the synchronous [`AudioRecorder::level`] can
/// answer at once.
impl AudioRecorder for NativePlatform {
    fn start(&self) -> BoxFuture<'static, PResult<()>> {
        let fut = self.unit("audio.start", json!({}));
        let (channel, level, recording) = (
            self.channel.clone(),
            self.level.clone(),
            self.recording.clone(),
        );
        Box::pin(async move {
            fut.await?;
            if !recording.swap(true, Ordering::SeqCst) {
                drop(rt().spawn(async move {
                    while recording.load(Ordering::SeqCst) {
                        if let Ok(v) = channel
                            .call("audio.level", json!({}))
                            .await
                            .and_then(check_result)
                            && let Ok(l) = serde_json::from_value::<Level>(v)
                        {
                            level.store(l.level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    }
                    level.store(0, Ordering::Relaxed);
                }));
            }
            Ok(())
        })
    }

    fn stop(&self) -> BoxFuture<'static, PResult<Recording>> {
        self.recording.store(false, Ordering::SeqCst);
        self.op("audio.stop", json!({}))
    }

    fn cancel(&self) -> BoxFuture<'static, PResult<()>> {
        self.recording.store(false, Ordering::SeqCst);
        self.unit("audio.cancel", json!({}))
    }

    fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests;
