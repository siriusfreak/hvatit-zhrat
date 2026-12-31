//! The authenticated gRPC client of `hvatit.v1` (tonic over rustls/aws-lc with the webpki roots).
//!
//! - One lazily connecting [`Channel`] per [`Api`]; HTTP/2 PINGs every 45 s only while a stream is open,
//!   connect timeout 10 s. After a resume or a network change call [`Api::rebuild`] (also done by itself after
//!   transport failures and a stalled stream): a fresh connection beats waiting for a dead one's PING timeout.
//! - Calls go through [`Api::unary`] / [`Api::upload`] / [`Api::call`]: the bearer comes from the
//!   [`TokenSource`] (refreshed when it expires within 30 s), the request gets a deadline (20 s unary, 120 s
//!   uploads, none on streams), and an UNAUTHENTICATED answer is retried once after a forced refresh. Every
//!   error is an [`ApiError`] with the gRPC code, the `hz-reason` trailer and a message in the person's language.
//! - [`Api::clients`] / [`Api::capture`] … give the raw clients of all 12 services for anything else.
//! - [`Api::watch_drafts`] is the `WatchDrafts` subscription as a `Stream` that outlives disconnects.
//! - [`Backend`] is the subset of RPCs the automation (photos, health, background) uses, as a trait, so those
//!   loops are tested without a server.
//! - One [`Api`] talks to one server at a time; [`Api::set_server`] points it (and every clone) at another one
//!   (`Core::switch_server`, only while signed out). An `Api` without a server (a build without `HZ_SERVER` before
//!   the person chose one) answers every call with [`ApiError::no_server`].
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Once, PoisonError, RwLock,
        atomic::{AtomicI64, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use futures::{SinkExt as _, Stream, channel::mpsc, future::BoxFuture};
/// The gRPC status code of an [`ApiError`] (for callers that do not depend on tonic themselves).
pub use tonic::{Code, Status};
use tonic::{
    metadata::{Ascii, MetadataValue},
    service::{Interceptor, interceptor::InterceptedService},
    transport::{Channel, ClientTlsConfig, Endpoint},
};

use crate::{
    auth::{AuthError, TokenSource},
    pb,
    rt::{AbortOnDrop, on_rt, rt},
    time::now_ms,
};

pub const UNARY_TIMEOUT: Duration = Duration::from_secs(20);
pub const UPLOAD_TIMEOUT: Duration = Duration::from_secs(120);
/// A call the server answers with its reasoning model (`SuggestRecipe`: the server gives the model 2 min, as the
/// bot does): the 20 s of [`UNARY_TIMEOUT`] would cut every recipe off.
pub const AI_TIMEOUT: Duration = Duration::from_secs(150);
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(45);
/// No message (not even a heartbeat, the server sends one every 30 s) for this long → reconnect.
pub const WATCHDOG: Duration = Duration::from_secs(90);
/// Photos come back from GetPhoto at up to the original size.
pub const MAX_MESSAGE: usize = 32 << 20;
/// Extra time over the deadline before the client gives up by itself (the server enforces `grpc-timeout`).
const CLIENT_GRACE: Duration = Duration::from_secs(3);
const STREAM_OPEN_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// Installs the aws-lc rustls provider as the process default, once. tonic and reqwest (built without a
/// provider of their own) both use it.
pub fn install_crypto() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}

/// An RPC failure: the gRPC code, the machine reason (`hz-reason` trailer) and a message to show.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct ApiError {
    pub code: Code,
    pub reason: pb::Reason,
    /// Presentable, in the person's language: the server's own text, or ours for transport failures.
    pub message: String,
    /// The original status message (logs, diagnostics).
    pub detail: String,
    /// The typed details of the status (`grpc-status-details-bin`, a `google.rpc.Status`): the server sends the
    /// `LinkPreview` of a Telegram key with `NEEDS_CONFIRM` this way ([`ApiError::link_preview`]).
    pub details: Vec<prost_types::Any>,
    /// `detail` is words for a person (the server's own message, or a text the core made), not a transport's or a
    /// library's: a server marks its messages with the `hz-lang` trailer (older ones wrote only Russian, so Cyrillic
    /// counts too).
    pub human: bool,
}

/// Whether a status carries a message of our server for a person: the `hz-lang` trailer, or Cyrillic (servers
/// before ADR-0003 answered only in Russian and sent no trailer).
pub fn is_human_status(s: &Status) -> bool {
    s.metadata().contains_key("hz-lang") || has_cyrillic(s.message())
}

/// `google.rpc.Status`, as far as the details go (prost-types has no copy of it).
#[derive(Clone, PartialEq, prost::Message)]
struct RpcStatus {
    #[prost(int32, tag = "1")]
    code: i32,
    #[prost(string, tag = "2")]
    message: String,
    #[prost(message, repeated, tag = "3")]
    details: Vec<prost_types::Any>,
}

/// The `Any` details of a status's `grpc-status-details-bin` (empty when there are none or they do not parse).
fn status_details(bytes: &[u8]) -> Vec<prost_types::Any> {
    if bytes.is_empty() {
        return Vec::new();
    }
    match <RpcStatus as prost::Message>::decode(bytes) {
        Ok(s) => s.details,
        Err(e) => {
            log::debug!("api: status details do not parse: {e}");
            Vec::new()
        }
    }
}

pub(crate) fn has_cyrillic(s: &str) -> bool {
    s.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
}

/// How tonic reports the request's own deadline (`grpc-timeout`, our 20 s / 120 s): CANCELLED with this text
/// (`tonic::TimeoutExpired`), although no one cancelled anything — the server did not answer in time.
const TONIC_TIMEOUT: &str = "Timeout expired";
/// Our own guard when even tonic's deadline did not fire (see [`Api::call`]).
const CLIENT_DEADLINE: &str = "client-side deadline";

/// Our text for a code when the server sent none of its own (in the current language).
pub fn default_message(code: Code) -> &'static str {
    match code {
        Code::Ok => "",
        Code::Cancelled => t!("Запрос отменён.", "Request cancelled."),
        Code::Unknown | Code::Unavailable => t!(
            "Нет связи с сервером. Проверь интернет — я попробую ещё раз.",
            "Can't reach the server. Check your connection — I'll try again."
        ),
        Code::DeadlineExceeded => t!(
            "Сервер не ответил вовремя. Попробуй ещё раз чуть позже.",
            "The server took too long to answer. Try again in a bit."
        ),
        Code::InvalidArgument | Code::OutOfRange => {
            t!("Сервер не принял данные.", "The server didn't accept that.")
        }
        Code::NotFound => t!(
            "Не нашлось: возможно, это уже удалили.",
            "Not found: it may have been deleted already."
        ),
        Code::AlreadyExists => t!("Такое уже есть.", "That already exists."),
        Code::PermissionDenied => t!("Нет доступа.", "No access."),
        Code::ResourceExhausted => t!(
            "Слишком много за раз. Попробуй позже.",
            "Too much at once. Try again later."
        ),
        Code::FailedPrecondition | Code::Aborted => {
            t!(
                "Сейчас это сделать нельзя.",
                "That can't be done right now."
            )
        }
        Code::Unimplemented => t!(
            "Сервер этого пока не умеет: нужно обновить приложение или сервер.",
            "The server can't do this yet: the app or the server needs an update."
        ),
        Code::Internal | Code::DataLoss => t!(
            "Ошибка сервера, попробуй ещё раз.",
            "Server error, please try again."
        ),
        Code::Unauthenticated => t!("Нужно войти заново.", "Please sign in again."),
    }
}

/// `hz-reason: PENDING_APPROVAL` → `Reason::PendingApproval` (the full enum name is accepted too).
pub fn parse_reason(v: &str) -> pb::Reason {
    let v = v.trim();
    pb::Reason::from_str_name(&format!("REASON_{v}"))
        .or_else(|| pb::Reason::from_str_name(v))
        .unwrap_or(pb::Reason::Unspecified)
}

impl ApiError {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            code,
            reason: pb::Reason::Unspecified,
            detail: message.clone(),
            message,
            details: Vec::new(),
            human: true,
        }
    }

    /// No server is chosen yet (a build without `HZ_SERVER`): the login screen asks for one.
    pub fn no_server() -> Self {
        Self::new(
            Code::FailedPrecondition,
            t!(
                "Сервер не выбран: укажи его на экране входа.",
                "No server chosen: pick one on the sign-in screen."
            ),
        )
    }

    pub fn is_no_server(&self) -> bool {
        use crate::i18n::{Locale, with_locale};
        self.code == Code::FailedPrecondition
            && Locale::ALL
                .iter()
                .any(|&l| with_locale(l, || self.detail == Self::no_server().detail))
    }

    /// The error's own words — the server's status message (it knows its limits and windows better than the
    /// app does), or the text of an error the core made itself. None when the message is only the app's default
    /// for the code (a transport failure, a server that said nothing for a person).
    pub fn server_message(&self) -> Option<&str> {
        let m = self.message.trim();
        (!m.is_empty() && m == self.detail.trim() && self.human).then_some(m)
    }

    /// The same error with a machine reason (tests, errors made on the client).
    pub fn with_reason(mut self, reason: pb::Reason) -> Self {
        self.reason = reason;
        self
    }

    /// The first detail of type `type_name` (e.g. `hvatit.v1.LinkPreview`), decoded.
    pub fn detail_of<M: prost::Message + Default>(&self, type_name: &str) -> Option<M> {
        self.details
            .iter()
            .find(|a| {
                a.type_url == type_name
                    || a.type_url
                        .rsplit_once('/')
                        .is_some_and(|(_, t)| t == type_name)
            })
            .and_then(|a| M::decode(a.value.as_slice()).ok())
    }

    /// The preview that comes with `NEEDS_CONFIRM` of `AccountService.LinkTelegram`: whose diary the key opens and
    /// what of this account moves there.
    pub fn link_preview(&self) -> Option<pb::LinkPreview> {
        self.detail_of("hvatit.v1.LinkPreview")
    }

    pub fn from_status(s: &Status) -> Self {
        let detail = s.message().to_string();
        let reason = s
            .metadata()
            .get("hz-reason")
            .and_then(|v| v.to_str().ok())
            .map(parse_reason)
            .unwrap_or_default();
        let from_server = is_human_status(s);
        let mut code = s.code();
        // tonic reports a failed connection as UNKNOWN ("Service was not ready: transport error", h2 errors);
        // our server never answers UNKNOWN on purpose.
        if code == Code::Unknown && !from_server {
            code = Code::Unavailable;
        }
        // tonic's own deadline: no answer in time (offline-like, retried later as is, never a failed attempt). Any
        // other CANCELLED of ours is a connection that died under the call (hyper's «operation was canceled»: the
        // network went away, a proxy reset it): nobody cancelled anything — a call the app gives up on is dropped,
        // never answered — so it is a transport failure, retried later as is and the channel rebuilt.
        if code == Code::Cancelled && !from_server {
            code = if detail == TONIC_TIMEOUT {
                Code::DeadlineExceeded
            } else {
                Code::Unavailable
            };
        }
        let message = if from_server {
            detail.clone()
        } else {
            default_message(code).to_string()
        };
        Self {
            code,
            reason,
            message,
            detail,
            details: status_details(s.details()),
            human: from_server,
        }
    }

    /// A failed token refresh. Only a refused grant (Keycloak said the session is over) is UNAUTHENTICATED,
    /// which signs the person out; anything else (no network, a proxy's 403/429, a captive portal's HTML, the
    /// secure store busy) keeps the tokens and is UNAVAILABLE: retried later, like being offline.
    pub fn from_auth(e: &AuthError) -> Self {
        let (code, message) = match e {
            AuthError::Rejected(_) | AuthError::SessionClosed => (
                Code::Unauthenticated,
                crate::format::capitalize(&e.to_string()),
            ),
            AuthError::Network(_) => (
                Code::Unavailable,
                t!(
                    "Нет связи с сервером входа. Проверь интернет.",
                    "Can't reach the sign-in server. Check your connection."
                )
                .to_string(),
            ),
            AuthError::Storage(_) => (
                Code::Unavailable,
                t!(
                    "Не получилось прочитать вход на этом устройстве — попробую ещё раз чуть позже.",
                    "Couldn't read the sign-in on this device — I'll try again in a bit."
                )
                .to_string(),
            ),
            AuthError::Protocol(_) | AuthError::Cancelled | AuthError::StateMismatch => (
                Code::Unavailable,
                t!(
                    "Сервер входа ответил что-то странное — попробую ещё раз чуть позже.",
                    "The sign-in server answered something odd — I'll try again in a bit."
                )
                .to_string(),
            ),
        };
        Self {
            code,
            reason: pb::Reason::Unspecified,
            message,
            human: has_cyrillic(&format!("{e:?}")),
            detail: format!("{e:?}"),
            details: Vec::new(),
        }
    }

    pub fn is_unauthenticated(&self) -> bool {
        self.code == Code::Unauthenticated
    }

    /// No answer in time (our deadline or the server's).
    pub fn is_timeout(&self) -> bool {
        self.code == Code::DeadlineExceeded
    }

    /// The channel should be rebuilt: the connection failed, or a call got no answer in time (on a phone that is
    /// usually a connection that died silently, e.g. after a network change, not a slow server).
    pub fn needs_new_channel(&self) -> bool {
        self.is_transport() || (self.is_timeout() && !self.human)
    }

    /// No connection, a broken connection or no answer in time: worth retrying later as is.
    pub fn is_offline(&self) -> bool {
        matches!(self.code, Code::Unavailable | Code::DeadlineExceeded)
            && self.reason != pb::Reason::StorageUnavailable
    }

    /// The connection itself failed (not an answer of the server): the channel should be rebuilt.
    pub fn is_transport(&self) -> bool {
        self.code == Code::Unavailable && !self.human
    }

    pub fn has_reason(&self, r: pb::Reason) -> bool {
        self.reason == r
    }

    /// Transient: offline, storage down, rate limited for a moment, aborted.
    pub fn is_retryable(&self) -> bool {
        self.is_offline()
            || self.reason == pb::Reason::StorageUnavailable
            || matches!(self.code, Code::Aborted | Code::Internal | Code::Unknown)
    }
}

/// Puts `authorization: Bearer <access token>` on every request, and `hz-locale: ru|en` (the language the server
/// answers in, ADR-0003). The slot is refreshed by [`Api`] before each call; clients taken from [`Api::clients`]
/// use the latest token it has seen.
#[derive(Clone, Default)]
pub struct Bearer {
    slot: Arc<RwLock<Option<MetadataValue<Ascii>>>>,
}

impl Bearer {
    pub fn set(&self, access_token: Option<&str>) {
        let v = access_token.and_then(|t| MetadataValue::try_from(format!("Bearer {t}")).ok());
        *self.slot.write().unwrap_or_else(PoisonError::into_inner) = v;
    }

    pub fn is_set(&self) -> bool {
        self.slot
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }
}

impl Interceptor for Bearer {
    fn call(&mut self, mut req: tonic::Request<()>) -> Result<tonic::Request<()>, Status> {
        if let Some(v) = self
            .slot
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            req.metadata_mut().insert("authorization", v);
        }
        req.metadata_mut().insert(
            "hz-locale",
            MetadataValue::from_static(crate::i18n::current().code()),
        );
        // The protocol this app speaks: a server sends what an older app cannot apply (ADR-0005 `set_water`) in
        // a form it can, when this is missing or lower.
        req.metadata_mut()
            .insert("hz-api", MetadataValue::from_static(API_REVISION_STR));
        Ok(req)
    }
}

/// [`crate::API_REVISION`] as the `hz-api` metadata value.
const API_REVISION_STR: &str = "4";
const _: () = assert!(
    crate::API_REVISION == 4,
    "API_REVISION_STR follows API_REVISION"
);

/// The channel type of every client.
pub type Svc = InterceptedService<Channel, Bearer>;

/// Clients of all 13 services over one channel and one bearer (cheap to create, cheap to clone).
#[derive(Clone)]
pub struct Clients {
    channel: Channel,
    bearer: Bearer,
}

impl Clients {
    /// The `authorization` value these clients send (tests).
    #[cfg(test)]
    pub(crate) fn bearer_value(&self) -> Option<String> {
        self.bearer
            .slot
            .read()
            .unwrap()
            .as_ref()
            .and_then(|v| v.to_str().ok().map(str::to_string))
    }
}

macro_rules! clients {
    ($($name:ident: $module:ident::$ty:ident),* $(,)?) => {
        impl Clients {
            $(
                pub fn $name(&self) -> pb::$module::$ty<Svc> {
                    pb::$module::$ty::with_interceptor(self.channel.clone(), self.bearer.clone())
                        .max_decoding_message_size(MAX_MESSAGE)
                }
            )*
        }
        impl Api {
            $(
                pub fn $name(&self) -> pb::$module::$ty<Svc> {
                    self.clients().$name()
                }
            )*
        }
    };
}

clients! {
    auth: auth_service_client::AuthServiceClient,
    account: account_service_client::AccountServiceClient,
    profile: profile_service_client::ProfileServiceClient,
    diary: diary_service_client::DiaryServiceClient,
    capture: capture_service_client::CaptureServiceClient,
    water: water_service_client::WaterServiceClient,
    activity: activity_service_client::ActivityServiceClient,
    bank: bank_service_client::BankServiceClient,
    progress: progress_service_client::ProgressServiceClient,
    receipts: receipt_service_client::ReceiptServiceClient,
    recipe: recipe_service_client::RecipeServiceClient,
    admin: admin_service_client::AdminServiceClient,
    feedback: feedback_service_client::FeedbackServiceClient,
}

type AuthLostHook = Arc<dyn Fn() + Send + Sync>;

/// The API of one server. Clone freely: clones share the channel and the tokens.
#[derive(Clone)]
pub struct Api {
    inner: Arc<ApiInner>,
}

/// The server an [`Api`] talks to now.
struct Target {
    /// "" = none chosen.
    server: String,
    endpoint: Option<Endpoint>,
    channel: Channel,
}

struct ApiInner {
    target: RwLock<Target>,
    user_agent: String,
    bearer: Bearer,
    /// Always empty: AuthService is called without a token.
    public: Bearer,
    tokens: Option<Arc<TokenSource>>,
    on_auth_lost: RwLock<Option<AuthLostHook>>,
    last_rebuild_ms: AtomicI64,
}

/// The endpoint of `server` (TLS with the webpki roots for `https://`, h2c for `http://`); None for "".
fn endpoint_of(server: &str, user_agent: &str) -> Result<Option<Endpoint>, ApiError> {
    if server.is_empty() {
        return Ok(None);
    }
    let bad = |e: &dyn std::fmt::Display| {
        ApiError::new(
            Code::InvalidArgument,
            tf!(
                "Неверный адрес сервера {server}: {e}",
                "Invalid server address {server}: {e}"
            ),
        )
    };
    let mut endpoint = Endpoint::from_shared(server.to_string())
        .map_err(|e| bad(&e))?
        .user_agent(user_agent.to_string())
        .map_err(|e| bad(&e))?
        .connect_timeout(CONNECT_TIMEOUT)
        .tcp_keepalive(Some(Duration::from_secs(60)))
        .http2_keep_alive_interval(KEEPALIVE_INTERVAL)
        .keep_alive_timeout(Duration::from_secs(20))
        .keep_alive_while_idle(false);
    if server.starts_with("https://") {
        endpoint = endpoint
            .tls_config(ClientTlsConfig::new().with_webpki_roots())
            .map_err(|e| bad(&e))?;
    } else if !server.starts_with("http://") {
        return Err(bad(&t!(
            "нужен http:// или https://",
            "needs http:// or https://"
        )));
    }
    Ok(Some(endpoint))
}

/// A lazily connecting channel: to `endpoint`, or (no server) to a closed local port, never used because every
/// call checks [`Api::has_server`] first.
fn channel_of(endpoint: Option<&Endpoint>) -> Channel {
    // connect_lazy spawns the channel's worker with tokio::spawn.
    let _g = rt().enter();
    match endpoint {
        Some(e) => e.connect_lazy(),
        None => Endpoint::from_static("http://127.0.0.1:9").connect_lazy(),
    }
}

fn normal_server(server: &str) -> String {
    server.trim().trim_end_matches('/').to_string()
}

impl Api {
    /// `server` like `https://hvatit.siriusfrk.me` (TLS) or `http://127.0.0.1:9090` (local dev, h2c); "" = none
    /// chosen yet (every call answers [`ApiError::no_server`] until [`Api::set_server`]).
    /// `tokens`: None = never send a token (a dev server with HZ_AUTH=off works either way).
    pub fn new(
        server: &str,
        app_version: &str,
        tokens: Option<Arc<TokenSource>>,
    ) -> Result<Self, ApiError> {
        install_crypto();
        let server = normal_server(server);
        let user_agent = format!("hvatit-app/{app_version}");
        let endpoint = endpoint_of(&server, &user_agent)?;
        let channel = channel_of(endpoint.as_ref());
        Ok(Self {
            inner: Arc::new(ApiInner {
                target: RwLock::new(Target {
                    server,
                    endpoint,
                    channel,
                }),
                user_agent,
                bearer: Bearer::default(),
                public: Bearer::default(),
                tokens,
                on_auth_lost: RwLock::new(None),
                last_rebuild_ms: AtomicI64::new(0),
            }),
        })
    }

    /// The server's URL now ("" = none chosen).
    pub fn server(&self) -> String {
        self.inner
            .target
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .server
            .clone()
    }

    pub fn has_server(&self) -> bool {
        !self
            .inner
            .target
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .server
            .is_empty()
    }

    /// Points this `Api` and all its clones at another server (a new connection, the bearer forgotten). The same
    /// server again changes nothing. Only while signed out: the tokens belong to the server that issued them.
    pub fn set_server(&self, server: &str) -> Result<(), ApiError> {
        let server = normal_server(server);
        if server == self.server() {
            return Ok(());
        }
        let endpoint = endpoint_of(&server, &self.inner.user_agent)?;
        let channel = channel_of(endpoint.as_ref());
        *self
            .inner
            .target
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Target {
            server: server.clone(),
            endpoint,
            channel,
        };
        self.inner.bearer.set(None);
        log::info!(
            "api: server {}",
            if server.is_empty() { "<none>" } else { &server }
        );
        Ok(())
    }

    pub fn tokens(&self) -> Option<&Arc<TokenSource>> {
        self.inner.tokens.as_ref()
    }

    /// Called (once per loss) when the refresh token was refused: the person has to sign in again.
    pub fn set_on_auth_lost(&self, f: impl Fn() + Send + Sync + 'static) {
        *self
            .inner
            .on_auth_lost
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(f));
    }

    fn fire_auth_lost(&self) {
        let hook = self
            .inner
            .on_auth_lost
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(h) = hook {
            h();
        }
    }

    /// A new connection for the next calls (after a resume, a network change, a dead stream).
    pub fn rebuild(&self) {
        // At most every 2 s: a burst of failing calls rebuilds once.
        let now = now_ms();
        let last = self.inner.last_rebuild_ms.load(Ordering::Relaxed);
        if now - last < 2_000
            || self
                .inner
                .last_rebuild_ms
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
        {
            return;
        }
        let mut target = self
            .inner
            .target
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(endpoint) = target.endpoint.clone() else {
            return;
        };
        target.channel = channel_of(Some(&endpoint));
        log::debug!("api: channel rebuilt");
    }

    fn channel(&self) -> Channel {
        self.inner
            .target
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .channel
            .clone()
    }

    /// Clients with the latest bearer seen (not refreshed: prefer [`Api::call`], or [`Api::fresh_clients`]).
    pub fn clients(&self) -> Clients {
        Clients {
            channel: self.channel(),
            bearer: self.inner.bearer.clone(),
        }
    }

    fn public_clients(&self) -> Clients {
        Clients {
            channel: self.channel(),
            bearer: self.inner.public.clone(),
        }
    }

    fn has_tokens(&self) -> bool {
        self.inner.tokens.as_ref().is_some_and(|t| t.has_tokens())
    }

    /// Clients with a bearer valid for at least 30 s (refreshing it if needed). For streams and batches.
    pub async fn fresh_clients(&self) -> Result<Clients, ApiError> {
        let api = self.clone();
        on_rt(async move { api.authed_clients(false).await }).await
    }

    async fn authed_clients(&self, force: bool) -> Result<Clients, ApiError> {
        if let Some(ts) = &self.inner.tokens {
            let res = if force {
                ts.force_refresh().await
            } else {
                ts.bearer().await
            };
            match res {
                Ok(token) => self.inner.bearer.set(token.as_deref()),
                Err(e) => {
                    if e.is_rejected() {
                        self.inner.bearer.set(None);
                        self.fire_auth_lost();
                    }
                    return Err(ApiError::from_auth(&e));
                }
            }
        }
        Ok(self.clients())
    }

    /// A unary call with the 20 s deadline: `api.unary(req, |c, r| async move { c.diary().get_day(r).await })`.
    pub async fn unary<M, T, F, Fut>(&self, req: M, f: F) -> Result<T, ApiError>
    where
        M: Clone + Send + 'static,
        T: Send + 'static,
        F: Fn(Clients, tonic::Request<M>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<tonic::Response<T>, Status>> + Send + 'static,
    {
        self.call(Some(UNARY_TIMEOUT), req, f).await
    }

    /// An upload (UploadPhoto, SubmitVoice, AddReceipt with a PDF): 120 s.
    pub async fn upload<M, T, F, Fut>(&self, req: M, f: F) -> Result<T, ApiError>
    where
        M: Clone + Send + 'static,
        T: Send + 'static,
        F: Fn(Clients, tonic::Request<M>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<tonic::Response<T>, Status>> + Send + 'static,
    {
        self.call(Some(UPLOAD_TIMEOUT), req, f).await
    }

    /// A call with an explicit deadline (None = no deadline). Runs on the hz runtime; awaitable from anywhere.
    pub async fn call<M, T, F, Fut>(
        &self,
        timeout: Option<Duration>,
        req: M,
        f: F,
    ) -> Result<T, ApiError>
    where
        M: Clone + Send + 'static,
        T: Send + 'static,
        F: Fn(Clients, tonic::Request<M>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<tonic::Response<T>, Status>> + Send + 'static,
    {
        let api = self.clone();
        on_rt(async move { api.run_call(timeout, req, f, true).await }).await
    }

    /// A call without a token (AuthService).
    pub async fn public<M, T, F, Fut>(&self, req: M, f: F) -> Result<T, ApiError>
    where
        M: Clone + Send + 'static,
        T: Send + 'static,
        F: Fn(Clients, tonic::Request<M>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<tonic::Response<T>, Status>> + Send + 'static,
    {
        let api = self.clone();
        on_rt(async move { api.run_call(Some(UNARY_TIMEOUT), req, f, false).await }).await
    }

    /// An authenticated call that is never repeated: no token refresh on UNAUTHENTICATED (`SignOut`: a session the
    /// server no longer knows is as good as signed out).
    pub async fn once<M, T, F, Fut>(&self, timeout: Duration, req: M, f: F) -> Result<T, ApiError>
    where
        M: Send + 'static,
        T: Send + 'static,
        F: FnOnce(Clients, tonic::Request<M>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<tonic::Response<T>, Status>> + Send + 'static,
    {
        let api = self.clone();
        on_rt(async move {
            if !api.has_server() {
                return Err(ApiError::no_server());
            }
            let clients = api.authed_clients(false).await?;
            let mut r = tonic::Request::new(req);
            r.set_timeout(timeout);
            match tokio::time::timeout(timeout + CLIENT_GRACE, f(clients, r)).await {
                Ok(Ok(resp)) => Ok(resp.into_inner()),
                Ok(Err(st)) => Err(ApiError::from_status(&st)),
                Err(_) => Err(ApiError::from_status(&Status::deadline_exceeded(
                    CLIENT_DEADLINE,
                ))),
            }
        })
        .await
    }

    /// A call without a token whose raw status the caller reads (the server probe tells «not a gRPC server»
    /// from «no answer» by it). `timeout` bounds the whole call, connecting included.
    pub(crate) async fn probe_call<M, T, F, Fut>(
        &self,
        timeout: Duration,
        req: M,
        f: F,
    ) -> Result<T, Status>
    where
        M: Send + 'static,
        T: Send + 'static,
        F: FnOnce(Clients, tonic::Request<M>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<tonic::Response<T>, Status>> + Send + 'static,
    {
        let clients = self.public_clients();
        let mut r = tonic::Request::new(req);
        r.set_timeout(timeout);
        match tokio::time::timeout(timeout, f(clients, r)).await {
            Ok(res) => res.map(tonic::Response::into_inner),
            Err(_) => Err(Status::deadline_exceeded(CLIENT_DEADLINE)),
        }
    }

    async fn run_call<M, T, F, Fut>(
        &self,
        timeout: Option<Duration>,
        req: M,
        f: F,
        authed: bool,
    ) -> Result<T, ApiError>
    where
        M: Clone + Send + 'static,
        T: Send + 'static,
        F: Fn(Clients, tonic::Request<M>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<tonic::Response<T>, Status>> + Send + 'static,
    {
        if !self.has_server() {
            return Err(ApiError::no_server());
        }
        let mut retried = false;
        loop {
            let clients = if authed {
                self.authed_clients(retried).await?
            } else {
                self.public_clients()
            };
            let mut r = tonic::Request::new(req.clone());
            if let Some(t) = timeout {
                r.set_timeout(t);
            }
            let fut = f(clients, r);
            let res = match timeout {
                Some(t) => tokio::time::timeout(t + CLIENT_GRACE, fut)
                    .await
                    .unwrap_or_else(|_| Err(Status::deadline_exceeded(CLIENT_DEADLINE))),
                None => fut.await,
            };
            match res {
                Ok(resp) => return Ok(resp.into_inner()),
                Err(st)
                    if authed
                        && !retried
                        && st.code() == Code::Unauthenticated
                        && self.has_tokens() =>
                {
                    log::info!(
                        "api: UNAUTHENTICATED ({}), refreshing the token once",
                        st.message()
                    );
                    retried = true;
                }
                Err(st) => {
                    let err = ApiError::from_status(&st);
                    if err.needs_new_channel() {
                        self.rebuild();
                    }
                    return Err(err);
                }
            }
        }
    }

    /// `RecipeService.GetRecipeContext`: what is left of today's norm and the week's edible purchases (20 s).
    pub async fn recipe_context(&self) -> Result<pb::GetRecipeContextResponse, ApiError> {
        self.unary(pb::GetRecipeContextRequest {}, |c, r| async move {
            c.recipe().get_recipe_context(r).await
        })
        .await
    }

    /// `RecipeService.SuggestRecipe` («Что приготовить», the bot's 🍳 Рецепт) with the AI's deadline
    /// ([`AI_TIMEOUT`]). A follow-up carries the previous answer: the service keeps no thread.
    pub async fn suggest_recipe(
        &self,
        req: pb::SuggestRecipeRequest,
    ) -> Result<pb::SuggestRecipeResponse, ApiError> {
        self.call(Some(AI_TIMEOUT), req, |c, r| async move {
            c.recipe().suggest_recipe(r).await
        })
        .await
    }

    /// `CaptureService.WatchDrafts` as a stream that survives disconnects (backoff 1, 2, 4 … 30 s with
    /// jitter), reconnects when nothing arrived for 90 s, and re-authenticates when the server ends it with
    /// UNAUTHENTICATED (the access token expired). Drop the stream to stop.
    pub fn watch_drafts(&self) -> DraftWatch {
        let (tx, rx) = mpsc::channel(64);
        let api = self.clone();
        let task = rt().spawn(async move { watch_loop(api, tx).await });
        DraftWatch {
            rx,
            _task: AbortOnDrop(task.abort_handle()),
        }
    }
}

/// What [`Api::watch_drafts`] yields.
#[derive(Clone, Debug, PartialEq)]
pub enum DraftEvent {
    /// A (re)connection is up: the server now sends every open draft, then `Synced`. Drafts shown before that
    /// do not come again until `Synced` were closed while disconnected.
    Connected,
    /// A draft was created or changed (also confirmed/rejected: drop it from the inbox then).
    Draft {
        draft: Box<pb::Draft>,
        open_count: i32,
    },
    /// The initial snapshot is complete.
    Synced {
        open_count: i32,
    },
    Heartbeat {
        open_count: i32,
    },
    /// The stream broke; the watcher reconnects by itself after `retry_in`.
    Disconnected {
        error: ApiError,
        retry_in: Duration,
    },
    /// Re-authentication failed (signed out or the session expired): the watcher stopped.
    Stopped {
        error: ApiError,
    },
}

/// The live `WatchDrafts` subscription; dropping it cancels the stream.
pub struct DraftWatch {
    rx: mpsc::Receiver<DraftEvent>,
    _task: AbortOnDrop,
}

impl Stream for DraftWatch {
    type Item = DraftEvent;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_next(cx)
    }
}

/// Retry delay after `attempt` consecutive failures: 1, 2, 4, 8, 16, 30, 30 … s, ±20 % jitter.
pub fn backoff(attempt: u32) -> Duration {
    let base = Duration::from_secs(1u64 << attempt.min(5)).min(MAX_BACKOFF);
    jitter(base)
}

/// ±20 %.
pub fn jitter(d: Duration) -> Duration {
    let mut b = [0u8; 2];
    let r = if getrandom::getrandom(&mut b).is_ok() {
        u16::from_le_bytes(b)
    } else {
        32768
    };
    let factor = 0.8 + 0.4 * (f64::from(r) / f64::from(u16::MAX));
    d.mul_f64(factor)
}

enum WatchEnd {
    ReceiverGone,
    AuthLost(ApiError),
    Reconnect {
        error: Option<ApiError>,
        immediate: bool,
    },
}

async fn watch_loop(api: Api, mut tx: mpsc::Sender<DraftEvent>) {
    let mut attempt: u32 = 0;
    loop {
        match watch_once(&api, &mut tx, &mut attempt).await {
            WatchEnd::ReceiverGone => return,
            WatchEnd::AuthLost(error) => {
                let _ = tx.send(DraftEvent::Stopped { error }).await;
                return;
            }
            WatchEnd::Reconnect { error, immediate } => {
                let delay = if immediate {
                    Duration::ZERO
                } else {
                    backoff(attempt)
                };
                if !immediate {
                    attempt = attempt.saturating_add(1);
                }
                if let Some(error) = error {
                    log::info!(
                        "api: WatchDrafts broke ({}), again in {delay:?}",
                        error.detail
                    );
                    if tx
                        .send(DraftEvent::Disconnected {
                            error,
                            retry_in: delay,
                        })
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
                tokio::time::sleep(delay).await;
            }
        }
    }
}

async fn watch_once(api: &Api, tx: &mut mpsc::Sender<DraftEvent>, attempt: &mut u32) -> WatchEnd {
    if !api.has_server() {
        return WatchEnd::AuthLost(ApiError::no_server());
    }
    let clients = match api.authed_clients(false).await {
        Ok(c) => c,
        Err(e) if e.is_unauthenticated() => return WatchEnd::AuthLost(e),
        Err(e) => {
            return WatchEnd::Reconnect {
                error: Some(e),
                immediate: false,
            };
        }
    };
    let opened = tokio::time::timeout(
        STREAM_OPEN_TIMEOUT,
        clients.capture().watch_drafts(pb::WatchDraftsRequest {}),
    )
    .await;
    let mut stream = match opened {
        Err(_) => {
            api.rebuild();
            return WatchEnd::Reconnect {
                error: Some(ApiError::new(
                    Code::DeadlineExceeded,
                    default_message(Code::DeadlineExceeded),
                )),
                immediate: false,
            };
        }
        Ok(Err(st)) => return stream_failed(api, &st, false).await,
        Ok(Ok(resp)) => resp.into_inner(),
    };
    if tx.send(DraftEvent::Connected).await.is_err() {
        return WatchEnd::ReceiverGone;
    }
    let mut lived = false;
    loop {
        match tokio::time::timeout(WATCHDOG, stream.message()).await {
            Err(_) => {
                api.rebuild();
                return WatchEnd::Reconnect {
                    error: Some(ApiError::new(
                        Code::Unavailable,
                        t!(
                            "Связь с сервером замерла — переподключаюсь.",
                            "The connection to the server stalled — reconnecting."
                        ),
                    )),
                    immediate: false,
                };
            }
            Ok(Ok(Some(msg))) => {
                lived = true;
                *attempt = 0;
                let ev = match msg.event {
                    Some(pb::watch_drafts_response::Event::Draft(draft)) => DraftEvent::Draft {
                        draft: Box::new(draft),
                        open_count: msg.open_count,
                    },
                    Some(pb::watch_drafts_response::Event::Synced(_)) => DraftEvent::Synced {
                        open_count: msg.open_count,
                    },
                    Some(pb::watch_drafts_response::Event::Heartbeat(_)) | None => {
                        DraftEvent::Heartbeat {
                            open_count: msg.open_count,
                        }
                    }
                };
                if tx.send(ev).await.is_err() {
                    return WatchEnd::ReceiverGone;
                }
            }
            // The server closed the stream cleanly (a restart, a deploy): come back after a short pause.
            Ok(Ok(None)) => {
                return WatchEnd::Reconnect {
                    error: None,
                    immediate: false,
                };
            }
            Ok(Err(st)) => return stream_failed(api, &st, lived).await,
        }
    }
}

async fn stream_failed(api: &Api, st: &Status, lived: bool) -> WatchEnd {
    if st.code() == Code::Unauthenticated {
        // The access token expired (the server ends streams at its exp): refresh and subscribe again.
        return match api.authed_clients(true).await {
            Ok(c) if c.bearer.is_set() => WatchEnd::Reconnect {
                error: None,
                immediate: lived,
            },
            // No tokens at all, and the server wants a login.
            Ok(_) => WatchEnd::AuthLost(ApiError::new(
                Code::Unauthenticated,
                default_message(Code::Unauthenticated),
            )),
            Err(e) if e.is_unauthenticated() => WatchEnd::AuthLost(e),
            Err(e) => WatchEnd::Reconnect {
                error: Some(e),
                immediate: false,
            },
        };
    }
    let e = ApiError::from_status(st);
    if e.needs_new_channel() {
        api.rebuild();
    }
    WatchEnd::Reconnect {
        error: Some(e),
        immediate: false,
    }
}

pub type ApiFuture<T> = BoxFuture<'static, Result<T, ApiError>>;

/// The RPCs the automatic loops use (photos, Health, background, session). [`Api`] implements it; tests use
/// a scripted fake.
pub trait Backend: Send + Sync + 'static {
    /// The server's URL ("" = none chosen yet).
    fn server(&self) -> String;
    /// Points the backend at another server (only while signed out).
    fn set_server(&self, server: &str) -> Result<(), ApiError>;
    fn get_auth_config(&self) -> ApiFuture<pb::GetAuthConfigResponse>;
    fn get_server_info(
        &self,
        req: pb::GetServerInfoRequest,
    ) -> ApiFuture<pb::GetServerInfoResponse>;
    /// `AuthService.RedeemInvite` (local mode): without a token.
    fn redeem_invite(&self, req: pb::RedeemInviteRequest) -> ApiFuture<pb::RedeemInviteResponse>;
    fn get_me(&self) -> ApiFuture<pb::GetMeResponse>;
    fn update_me(&self, req: pb::UpdateMeRequest) -> ApiFuture<pb::UpdateMeResponse>;
    /// `AccountService.SignOut`: once, within [`SIGN_OUT_TIMEOUT`], never with a refreshed token.
    fn sign_out(&self) -> ApiFuture<pb::SignOutResponse>;
    fn register_device(
        &self,
        req: pb::RegisterDeviceRequest,
    ) -> ApiFuture<pb::RegisterDeviceResponse>;
    fn delete_account(&self, req: pb::DeleteAccountRequest)
    -> ApiFuture<pb::DeleteAccountResponse>;
    fn get_day(&self, req: pb::GetDayRequest) -> ApiFuture<pb::GetDayResponse>;
    fn list_changes(&self, req: pb::ListChangesRequest) -> ApiFuture<pb::ListChangesResponse>;
    fn upload_photo(&self, req: pb::UploadPhotoRequest) -> ApiFuture<pb::UploadPhotoResponse>;
    fn submit_photo_group(
        &self,
        req: pb::SubmitPhotoGroupRequest,
    ) -> ApiFuture<pb::SubmitPhotoGroupResponse>;
    fn add_photos_to_draft(
        &self,
        req: pb::AddPhotosToDraftRequest,
    ) -> ApiFuture<pb::AddPhotosToDraftResponse>;
    fn list_drafts(&self, req: pb::ListDraftsRequest) -> ApiFuture<pb::ListDraftsResponse>;
    fn confirm_drafts(&self, req: pb::ConfirmDraftsRequest)
    -> ApiFuture<pb::ConfirmDraftsResponse>;
    fn report_weights(&self, req: pb::ReportWeightsRequest)
    -> ApiFuture<pb::ReportWeightsResponse>;
    fn import_workouts(
        &self,
        req: pb::ImportWorkoutsRequest,
    ) -> ApiFuture<pb::ImportWorkoutsResponse>;
    fn report_daily_activity(
        &self,
        req: pb::ReportDailyActivityRequest,
    ) -> ApiFuture<pb::ReportDailyActivityResponse>;
}

macro_rules! rpc {
    ($self:ident, $kind:ident, $req:expr, $svc:ident.$method:ident) => {{
        let api = $self.clone();
        let req = $req;
        Box::pin(async move {
            api.$kind(req, |c, r| async move { c.$svc().$method(r).await })
                .await
        })
    }};
}

/// How long a sign-out waits for `AccountService.SignOut` before it goes on locally.
pub const SIGN_OUT_TIMEOUT: Duration = Duration::from_secs(5);

impl Backend for Api {
    fn server(&self) -> String {
        Api::server(self)
    }
    fn set_server(&self, server: &str) -> Result<(), ApiError> {
        Api::set_server(self, server)
    }
    fn redeem_invite(&self, req: pb::RedeemInviteRequest) -> ApiFuture<pb::RedeemInviteResponse> {
        rpc!(self, public, req, auth.redeem_invite)
    }
    fn sign_out(&self) -> ApiFuture<pb::SignOutResponse> {
        let api = self.clone();
        Box::pin(async move {
            api.once(SIGN_OUT_TIMEOUT, pb::SignOutRequest {}, |c, r| async move {
                c.account().sign_out(r).await
            })
            .await
        })
    }
    fn get_auth_config(&self) -> ApiFuture<pb::GetAuthConfigResponse> {
        rpc!(
            self,
            public,
            pb::GetAuthConfigRequest {},
            auth.get_auth_config
        )
    }
    fn get_server_info(
        &self,
        req: pb::GetServerInfoRequest,
    ) -> ApiFuture<pb::GetServerInfoResponse> {
        rpc!(self, public, req, auth.get_server_info)
    }
    fn get_me(&self) -> ApiFuture<pb::GetMeResponse> {
        rpc!(self, unary, pb::GetMeRequest {}, account.get_me)
    }
    fn update_me(&self, req: pb::UpdateMeRequest) -> ApiFuture<pb::UpdateMeResponse> {
        rpc!(self, unary, req, account.update_me)
    }
    fn register_device(
        &self,
        req: pb::RegisterDeviceRequest,
    ) -> ApiFuture<pb::RegisterDeviceResponse> {
        rpc!(self, unary, req, account.register_device)
    }
    fn delete_account(
        &self,
        req: pb::DeleteAccountRequest,
    ) -> ApiFuture<pb::DeleteAccountResponse> {
        rpc!(self, unary, req, account.delete_account)
    }
    fn get_day(&self, req: pb::GetDayRequest) -> ApiFuture<pb::GetDayResponse> {
        rpc!(self, unary, req, diary.get_day)
    }
    fn list_changes(&self, req: pb::ListChangesRequest) -> ApiFuture<pb::ListChangesResponse> {
        rpc!(self, unary, req, diary.list_changes)
    }
    fn upload_photo(&self, req: pb::UploadPhotoRequest) -> ApiFuture<pb::UploadPhotoResponse> {
        rpc!(self, upload, req, capture.upload_photo)
    }
    fn submit_photo_group(
        &self,
        req: pb::SubmitPhotoGroupRequest,
    ) -> ApiFuture<pb::SubmitPhotoGroupResponse> {
        rpc!(self, unary, req, capture.submit_photo_group)
    }
    fn add_photos_to_draft(
        &self,
        req: pb::AddPhotosToDraftRequest,
    ) -> ApiFuture<pb::AddPhotosToDraftResponse> {
        rpc!(self, unary, req, capture.add_photos_to_draft)
    }
    fn list_drafts(&self, req: pb::ListDraftsRequest) -> ApiFuture<pb::ListDraftsResponse> {
        rpc!(self, unary, req, capture.list_drafts)
    }
    fn confirm_drafts(
        &self,
        req: pb::ConfirmDraftsRequest,
    ) -> ApiFuture<pb::ConfirmDraftsResponse> {
        rpc!(self, unary, req, capture.confirm_drafts)
    }
    fn report_weights(
        &self,
        req: pb::ReportWeightsRequest,
    ) -> ApiFuture<pb::ReportWeightsResponse> {
        rpc!(self, unary, req, progress.report_weights)
    }
    fn import_workouts(
        &self,
        req: pb::ImportWorkoutsRequest,
    ) -> ApiFuture<pb::ImportWorkoutsResponse> {
        rpc!(self, unary, req, activity.import_workouts)
    }
    fn report_daily_activity(
        &self,
        req: pb::ReportDailyActivityRequest,
    ) -> ApiFuture<pb::ReportDailyActivityResponse> {
        rpc!(self, unary, req, progress.report_daily_activity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tonic::metadata::MetadataMap;

    fn status_with_reason(code: Code, msg: &str, reason: &str) -> Status {
        let mut md = MetadataMap::new();
        md.insert("hz-reason", reason.parse().unwrap());
        Status::with_metadata(code, msg, md)
    }

    #[test]
    fn errors_carry_code_reason_and_the_servers_russian_text() {
        let e = ApiError::from_status(&status_with_reason(
            Code::PermissionDenied,
            "Заявка ещё на рассмотрении",
            "PENDING_APPROVAL",
        ));
        assert_eq!(e.code, Code::PermissionDenied);
        assert_eq!(e.reason, pb::Reason::PendingApproval);
        assert_eq!(e.message, "Заявка ещё на рассмотрении");
        assert_eq!(e.to_string(), "Заявка ещё на рассмотрении");
        let e = ApiError::from_status(&status_with_reason(
            Code::FailedPrecondition,
            "Черновик изменился",
            "STALE_VERSION",
        ));
        assert!(e.has_reason(pb::Reason::StaleVersion));
        assert_eq!(parse_reason("REASON_LIMIT"), pb::Reason::Limit);
        assert_eq!(
            parse_reason(" CONSENT_REQUIRED "),
            pb::Reason::ConsentRequired
        );
        assert_eq!(parse_reason("SOMETHING_NEW"), pb::Reason::Unspecified);
    }

    #[test]
    fn the_link_preview_of_needs_confirm_comes_from_the_status_details() {
        use prost::Message as _;
        // What grpc-go's status.WithDetails(&LinkPreview{…}) puts into grpc-status-details-bin.
        let preview = pb::LinkPreview {
            app_meals: 3,
            app_water: 2,
            telegram_meals: 412,
            telegram_name: "Саша".into(),
            ..Default::default()
        };
        let st = RpcStatus {
            code: Code::FailedPrecondition as i32,
            message: "Ключ открывает дневник Telegram «Саша».".into(),
            details: vec![prost_types::Any {
                type_url: "type.googleapis.com/hvatit.v1.LinkPreview".into(),
                value: preview.encode_to_vec(),
            }],
        };
        let mut md = MetadataMap::new();
        md.insert("hz-reason", "NEEDS_CONFIRM".parse().unwrap());
        let status = Status::with_details_and_metadata(
            Code::FailedPrecondition,
            st.message.clone(),
            st.encode_to_vec().into(),
            md,
        );
        let e = ApiError::from_status(&status);
        assert!(e.has_reason(pb::Reason::NeedsConfirm));
        assert_eq!(e.link_preview(), Some(preview));
        // Without details, or with garbage in them, there is no preview (and no panic).
        assert_eq!(
            ApiError::from_status(&Status::not_found("нет")).link_preview(),
            None
        );
        let junk = Status::with_details(Code::Internal, "x", vec![0xff, 0xff, 0xff].into());
        assert!(ApiError::from_status(&junk).details.is_empty());
        assert_eq!(
            ApiError::new(Code::NotFound, "x")
                .with_reason(pb::Reason::LinkCodeInvalid)
                .reason,
            pb::Reason::LinkCodeInvalid
        );
    }

    #[test]
    fn transport_failures_become_offline_with_our_text() {
        let e = ApiError::from_status(&Status::unknown("Service was not ready: transport error"));
        assert_eq!(e.code, Code::Unavailable);
        assert!(e.is_offline() && e.is_transport() && e.is_retryable());
        assert!(e.message.starts_with("Нет связи"));
        assert_eq!(e.detail, "Service was not ready: transport error");
        // Envoy's local replies (HTTP 503 → UNAVAILABLE) are English too.
        let e = ApiError::from_status(&Status::unavailable(
            "upstream connect error or disconnect/reset before headers",
        ));
        assert!(e.is_offline());
        // tonic's own deadline (the request's grpc-timeout) arrives as CANCELLED "Timeout expired".
        let e = ApiError::from_status(&Status::cancelled("Timeout expired"));
        assert_eq!(e.code, Code::DeadlineExceeded);
        assert!(e.is_offline() && e.is_timeout() && e.is_retryable());
        assert!(e.needs_new_channel() && !e.is_transport());
        assert!(e.message.contains("вовремя"), "{}", e.message);
        // Our guard and a server's own DEADLINE_EXCEEDED.
        let e = ApiError::from_status(&Status::deadline_exceeded(CLIENT_DEADLINE));
        assert!(e.is_offline() && e.needs_new_channel());
        let e = ApiError::from_status(&Status::deadline_exceeded("context deadline exceeded"));
        assert!(e.is_offline() && !e.is_transport());
        assert!(e.message.contains("вовремя"));
        // A connection that died under the call (seen when the network goes away mid-call): offline, not «Запрос
        // отменён», and no failed attempt of a photo upload.
        let e = ApiError::from_status(&Status::cancelled("operation was canceled"));
        assert_eq!(e.code, Code::Unavailable);
        assert!(e.is_offline() && e.is_transport() && e.needs_new_channel());
        assert!(e.message.starts_with("Нет связи"), "{}", e.message);
        assert_eq!(e.detail, "operation was canceled");
        // The server's own CANCELLED (its words) stays one.
        let e = ApiError::from_status(&Status::cancelled("Запрос отменён сервером"));
        assert_eq!(e.code, Code::Cancelled);
        assert!(!e.is_offline());
        // A Russian UNAVAILABLE is the server's own answer: not a transport failure.
        let e = ApiError::from_status(&status_with_reason(
            Code::Unavailable,
            "Хранилище фото недоступно",
            "STORAGE_UNAVAILABLE",
        ));
        assert!(!e.is_transport() && !e.is_offline() && e.is_retryable());
        // Unknown with a Russian message stays as is.
        let e = ApiError::from_status(&Status::unknown("что-то странное"));
        assert_eq!(e.code, Code::Unknown);
        let e = ApiError::from_status(&Status::internal("panic: runtime error"));
        assert_eq!(e.message, "Ошибка сервера, попробуй ещё раз.");
    }

    #[test]
    fn auth_errors_map_to_codes() {
        let e = ApiError::from_auth(&AuthError::Rejected("invalid_grant".into()));
        assert!(e.is_unauthenticated());
        assert!(e.message.starts_with("Сессия истекла"), "{}", e.message);
        let e = ApiError::from_auth(&AuthError::Network("dns".into()));
        assert!(e.is_offline());
        // Keycloak behind a proxy that said 403/429, or a captive portal's HTML: transient, never a sign-out.
        for transient in [
            AuthError::Protocol("Keycloak: 429".into()),
            AuthError::Protocol("Keycloak прислал непонятное: expected value".into()),
            AuthError::Storage("keychain busy".into()),
        ] {
            let e = ApiError::from_auth(&transient);
            assert!(!e.is_unauthenticated(), "{transient:?}");
            assert!(e.is_offline() && e.is_retryable(), "{transient:?}");
            assert!(has_cyrillic(&e.message), "{}", e.message);
        }
    }

    #[test]
    fn a_silent_server_times_out_as_deadline_exceeded_and_gets_a_new_channel() {
        // Accepts the connection and never answers a byte.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hold = std::thread::spawn(move || {
            let mut held = Vec::new();
            listener
                .set_nonblocking(true)
                .expect("nonblocking listener");
            let until = std::time::Instant::now() + Duration::from_secs(8);
            while std::time::Instant::now() < until {
                match listener.accept() {
                    Ok((s, _)) => held.push(s),
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        });
        let api = Api::new(&format!("http://{addr}"), "1.0", None).unwrap();
        let started = std::time::Instant::now();
        let a = api.clone();
        let err = crate::rt::block_on(async move {
            a.call(
                Some(Duration::from_millis(400)),
                pb::GetMeRequest {},
                |c, r| async move { c.account().get_me(r).await },
            )
            .await
        })
        .unwrap_err();
        assert_eq!(err.code, Code::DeadlineExceeded, "{err:?}");
        assert!(
            err.is_offline() && err.message.contains("вовремя"),
            "{err:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        // The dead connection is dropped: the channel was rebuilt.
        assert!(api.inner.last_rebuild_ms.load(Ordering::Relaxed) > 0);
        drop(hold);
    }

    #[test]
    fn recipes_come_from_the_recipe_service_with_the_ais_deadline() {
        use crate::testing::{FakeGrpc, Reply};
        let server = FakeGrpc::start(|path| match path {
            "/hvatit.v1.RecipeService/GetRecipeContext" => {
                Reply::message(&pb::GetRecipeContextResponse {
                    remaining: Some(pb::Macros {
                        kcal: 905.,
                        protein_g: 85.,
                        ..Default::default()
                    }),
                    purchases: vec!["Творог 5%".into()],
                    targets_set: true,
                })
            }
            "/hvatit.v1.RecipeService/SuggestRecipe" => {
                Reply::message(&pb::SuggestRecipeResponse {
                    text: "**Ужин ~19:00 — Творожная запеканка**".into(),
                    remaining: None,
                })
            }
            _ => Reply::Status(Code::Unimplemented, "нет такого метода"),
        });
        let api = Api::new(&server.url, "1.0", None).unwrap();
        let a = api.clone();
        let ctx = crate::rt::block_on(async move { a.recipe_context().await }).unwrap();
        assert!(ctx.targets_set);
        assert_eq!(ctx.remaining.unwrap().kcal, 905.);
        assert_eq!(ctx.purchases, vec!["Творог 5%".to_string()]);
        let a = api.clone();
        let got = crate::rt::block_on(async move {
            a.suggest_recipe(pb::SuggestRecipeRequest {
                pantry: "творог, яйца".into(),
                ..Default::default()
            })
            .await
        })
        .unwrap();
        assert!(got.text.contains("Творожная запеканка"));
        // The server's own refusal (the norm is used up) reaches the screen in its words.
        let refusing = FakeGrpc::start(|_| {
            Reply::Status(
                Code::FailedPrecondition,
                "Дневная норма на сегодня уже исчерпана",
            )
        });
        let api = Api::new(&refusing.url, "1.0", None).unwrap();
        let err = crate::rt::block_on(async move {
            api.suggest_recipe(pb::SuggestRecipeRequest::default())
                .await
        })
        .unwrap_err();
        assert_eq!(err.code, Code::FailedPrecondition);
        assert_eq!(err.message, "Дневная норма на сегодня уже исчерпана");
        // The model gets two minutes on the server: the app waits longer than that, not the 20 s of a unary.
        assert!(AI_TIMEOUT > Duration::from_secs(120) && AI_TIMEOUT > UNARY_TIMEOUT);
    }

    #[test]
    fn backoff_grows_to_thirty_seconds_with_jitter() {
        for (attempt, base) in [
            (0u32, 1.0f64),
            (1, 2.0),
            (2, 4.0),
            (3, 8.0),
            (4, 16.0),
            (5, 30.0),
            (9, 30.0),
        ] {
            for _ in 0..20 {
                let d = backoff(attempt).as_secs_f64();
                assert!(
                    d >= base * 0.8 - 1e-9 && d <= base * 1.2 + 1e-9,
                    "attempt {attempt}: {d}"
                );
            }
        }
    }

    #[test]
    fn bearer_interceptor_sets_the_header() {
        let mut b = Bearer::default();
        let req = b.call(tonic::Request::new(())).unwrap();
        assert!(req.metadata().get("authorization").is_none());
        b.set(Some("abc"));
        let req = b.call(tonic::Request::new(())).unwrap();
        assert_eq!(req.metadata().get("authorization").unwrap(), "Bearer abc");
        let locale = req.metadata().get("hz-locale").unwrap().to_str().unwrap();
        assert!(locale == "ru" || locale == "en", "{locale}");
        b.set(None);
        assert!(!b.is_set());
    }

    #[test]
    fn bad_servers_are_rejected() {
        assert!(Api::new("ftp://example.org", "1.0", None).is_err());
        assert!(Api::new("not a url", "1.0", None).is_err());
        let api = Api::new("https://hvatit.siriusfrk.me/", "1.0", None).unwrap();
        assert_eq!(api.server(), "https://hvatit.siriusfrk.me");
        assert!(Api::new("http://127.0.0.1:9", "1.0", None).is_ok());
    }

    #[test]
    fn an_api_without_a_server_says_so_and_can_be_pointed_at_one() {
        let api = Api::new("", "1.0", None).unwrap();
        assert!(!api.has_server());
        assert_eq!(api.server(), "");
        let err = crate::rt::block_on({
            let api = api.clone();
            async move { api.get_auth_config().await }
        })
        .unwrap_err();
        assert!(err.is_no_server(), "{err:?}");
        assert!(!err.is_offline() && !err.is_unauthenticated());
        // Every clone follows a switch (the session's backend is a clone of the core's api).
        let clone = api.clone();
        api.set_server("http://127.0.0.1:9/").unwrap();
        assert_eq!(clone.server(), "http://127.0.0.1:9");
        let err = crate::rt::block_on(async move { clone.get_auth_config().await }).unwrap_err();
        assert!(err.is_offline(), "a real (refused) connection now: {err:?}");
        assert!(api.set_server("ftp://x").is_err());
        assert_eq!(
            api.server(),
            "http://127.0.0.1:9",
            "a bad address changes nothing"
        );
        api.set_server("").unwrap();
        assert!(!api.has_server());
    }

    #[test]
    fn unreachable_server_gives_an_offline_error_quickly() {
        // Port 9 on localhost: connection refused.
        let api = Api::new("http://127.0.0.1:9", "1.0", None).unwrap();
        let started = std::time::Instant::now();
        let err = crate::rt::block_on(async move { api.get_me().await }).unwrap_err();
        assert!(err.is_offline(), "{err:?}");
        assert!(started.elapsed() < Duration::from_secs(15));
    }
}
