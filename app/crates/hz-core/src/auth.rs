//! Login (ADR A5, ADR-0002 O3): authorization code + PKCE S256 (RFC 7636) with the server's public OIDC client in
//! the system browser session, or (a server in local mode) a one-time invite traded for a device session token
//! (`AuthService.RedeemInvite`); tokens in the platform's secure store, OIDC refresh on demand, revocation on
//! logout, and the [`Session`] state machine the UI gates on.
//!
//! Both kinds of login are one `tokens` record ([`Tokens::kind`]): an OIDC access + refresh token pair, or a
//! session token that is its own Bearer, never refreshed — the server answering UNAUTHENTICATED to it means the
//! session was closed (revoked by an administrator, the account deleted), which signs the person out.
//!
//! Ported from ll's `ll-core/src/auth.rs` onto reqwest (rustls + webpki roots, crypto provider = the aws-lc
//! default installed by [`crate::api::install_crypto`]). Differences: the in-flight [`Login`] is persisted
//! (`pending_login`), so a process killed while the browser is open can still redeem the redirect; refreshes
//! are serialized process-wide and adopt a newer copy another instance stored (refresh-token rotation never
//! races); a refused refresh is a typed [`AuthError::Rejected`] that signs the person out.
use std::{
    sync::{
        Arc, Mutex, OnceLock, PoisonError, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::Engine as _;
use futures::lock::Mutex as AsyncMutex;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest as _, Sha256};

use crate::{
    api::{ApiError, Backend},
    events::Observable,
    pb,
    platform::{AppInfo, ErrorCode, Platform, SecureStore},
    rt::on_rt,
    server::{AuthMode, SwitchError},
    storage::{CachedMe, KnownServer, Store},
    time::{DeviceZone, now_ms},
};

/// SecureStore keys.
pub const KEY_TOKENS: &str = "tokens";
pub const KEY_PENDING_LOGIN: &str = "pending_login";
/// A login left in the browser longer than this is not redeemed (Keycloak's codes live a minute anyway).
const PENDING_TTL_S: u64 = 15 * 60;
/// An access token is refreshed when it expires within this.
const EXPIRY_MARGIN_S: u64 = 30;
const REVOKE_TIMEOUT: Duration = Duration::from_secs(5);
/// A login whose browser step has not come back after this may be started again.
const LOGIN_STALE: Duration = Duration::from_secs(10 * 60);

/// What the server tells the app about its login (`AuthService.GetAuthConfig`).
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default)]
pub struct AuthConfig {
    pub enabled: bool,
    pub issuer: String,
    pub client_id: String,
    pub scopes: Vec<String>,
    /// How people sign in there (an older server sends no mode: OIDC when `enabled`).
    pub mode: AuthMode,
}

impl From<pb::GetAuthConfigResponse> for AuthConfig {
    fn from(r: pb::GetAuthConfigResponse) -> Self {
        Self {
            mode: AuthMode::from_pb(r.mode, r.enabled),
            enabled: r.enabled,
            issuer: r.issuer,
            client_id: r.client_id,
            scopes: r.scopes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    Network(String),
    /// The identity provider refused the grant (expired or revoked session): sign in again.
    Rejected(String),
    Cancelled,
    StateMismatch,
    Protocol(String),
    Storage(String),
    /// The server no longer knows this device's session (local mode): signed out, ended by the operator, the person
    /// blocked, or the account gone. There is nothing to refresh: the way back is a code of a new login into this
    /// account (an administrator makes their own; anyone else's is the server operator's).
    SessionClosed,
}

/// The person's words for each error, in the current language.
impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AuthError::Network(e) => f.write_str(&tf!(
                "нет связи с сервером входа: {e}",
                "can't reach the sign-in server: {e}"
            )),
            AuthError::Rejected(_) => f.write_str(t!(
                "сессия истекла: войди снова",
                "your session expired: please sign in again"
            )),
            AuthError::Cancelled => f.write_str(t!("вход отменён", "sign-in cancelled")),
            AuthError::StateMismatch => f.write_str(t!(
                "ответ пришёл не от этого входа: попробуй войти ещё раз",
                "that answer didn't come from this sign-in: please try again"
            )),
            AuthError::Protocol(e) => f.write_str(e),
            AuthError::Storage(e) => f.write_str(&tf!(
                "не удалось сохранить вход: {e}",
                "couldn't save the sign-in: {e}"
            )),
            AuthError::SessionClosed => f.write_str(t!(
                "вход на этом устройстве закрыт — нужен код нового входа в твой аккаунт от того, кто ведёт сервер",
                "sign-in on this device has ended — ask whoever runs the server for a new sign-in code to your account"
            )),
        }
    }
}

impl std::error::Error for AuthError {}

/// The language the server keeps for this person (`Me.locale`, "" = Russian).
fn server_locale(me: &pb::Me) -> &str {
    if me.locale.is_empty() {
        "ru"
    } else {
        &me.locale
    }
}

/// The login's URLs (the issuer, its endpoints) follow the rule of the server's own address: `https://`, or plain
/// `http://` only to the home network — codes, the PKCE verifier and tokens never cross the internet in the clear.
fn check_login_url(url: &str) -> Result<(), AuthError> {
    match crate::server::url_safety(url) {
        Ok(_) => Ok(()),
        Err(crate::server::AddrError::Insecure) => Err(AuthError::Protocol(
            t!(
                "вход на этом сервере идёт без шифрования (http:// через интернет) — приложение так не входит",
                "this server's sign-in isn't encrypted (http:// over the internet) — the app won't sign in like that"
            )
            .into(),
        )),
        Err(_) => Err(AuthError::Protocol(
            t!(
                "сервис входа прислал неправильный адрес",
                "the sign-in service sent an invalid address"
            )
            .into(),
        )),
    }
}

/// Issuers as written, forgiving one trailing slash on either side (as the server compares them).
pub(crate) fn same_issuer(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let s = s.trim();
        s.strip_suffix('/').unwrap_or(s).to_string()
    };
    !a.trim().is_empty() && norm(a) == norm(b)
}

impl AuthError {
    /// The login is over: the person has to sign in again.
    pub fn is_rejected(&self) -> bool {
        matches!(self, AuthError::Rejected(_) | AuthError::SessionClosed)
    }
}

/// What a `tokens` record holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenKind {
    /// An OIDC access token with its refresh token (records of older app versions are this).
    #[default]
    Oidc,
    /// A device session token of a server in local mode (`RedeemInvite`): the Bearer itself, never refreshed.
    Session,
}

/// Saved tokens (`secure.set("tokens")`). Debug never prints the secrets.
#[derive(Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Tokens {
    pub kind: TokenKind,
    pub access: String,
    pub refresh: String,
    /// Unix seconds when `access` expires.
    pub expires_at: u64,
    /// Unix seconds when `refresh` expires; 0 = not said (offline tokens).
    pub refresh_expires_at: u64,
    pub issuer: String,
    pub client_id: String,
    pub token_endpoint: String,
    pub revocation_endpoint: String,
    /// Unix seconds of the token response (newer copies win).
    pub obtained_at: u64,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tokens")
            .field("kind", &self.kind)
            .field("access", &redact(&self.access))
            .field("refresh", &redact(&self.refresh))
            .field("expires_at", &self.expires_at)
            .field("issuer", &self.issuer)
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

fn redact(s: &str) -> &'static str {
    if s.is_empty() { "" } else { "<redacted>" }
}

fn now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn random(n: usize) -> String {
    let mut buf = vec![0u8; n];
    getrandom::getrandom(&mut buf).expect("system randomness");
    b64(&buf)
}

/// The S256 code challenge of a verifier.
pub fn pkce_challenge(verifier: &str) -> String {
    b64(&Sha256::digest(verifier.as_bytes()))
}

#[derive(Deserialize)]
struct Discovery {
    /// Must be the issuer asked for (OpenID Connect Discovery §4.3).
    #[serde(default)]
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    #[serde(default)]
    revocation_endpoint: String,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: String,
    #[serde(default)]
    expires_in: u64,
    #[serde(default)]
    refresh_expires_in: u64,
}

#[derive(Deserialize, Default)]
struct OAuthError {
    #[serde(default)]
    error: String,
    #[serde(default)]
    error_description: String,
}

/// HTTPS to the OpenID Connect provider (discovery, token, revocation); plain HTTP only to the home network
/// ([`check_login_url`]).
#[derive(Clone)]
pub struct Http {
    client: reqwest::Client,
}

impl Http {
    pub fn new() -> Result<Self, AuthError> {
        crate::api::install_crypto();
        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .user_agent(format!("hvatit-app/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| {
                AuthError::Protocol(tf!(
                    "HTTP-клиент не создаётся: {e}",
                    "can't create the HTTP client: {e}"
                ))
            })?;
        Ok(Self { client })
    }

    async fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T, AuthError> {
        check_login_url(url)?;
        let resp = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| AuthError::Network(e.to_string()))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(if status.is_server_error() {
                AuthError::Network(tf!(
                    "сервис входа ответил {status}",
                    "the sign-in service answered {status}"
                ))
            } else {
                AuthError::Protocol(tf!(
                    "сервис входа ответил {status}",
                    "the sign-in service answered {status}"
                ))
            });
        }
        resp.json().await.map_err(|e| {
            AuthError::Protocol(tf!(
                "сервис входа прислал непонятное: {e}",
                "the sign-in service sent something unreadable: {e}"
            ))
        })
    }

    async fn token(
        &self,
        endpoint: &str,
        form: &[(&str, &str)],
    ) -> Result<TokenResponse, AuthError> {
        check_login_url(endpoint)?;
        let resp = self
            .client
            .post(endpoint)
            .form(form)
            .send()
            .await
            .map_err(|e| AuthError::Network(e.to_string()))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if status.is_success() {
            return serde_json::from_str(&text).map_err(|e| {
                AuthError::Protocol(tf!(
                    "сервис входа прислал непонятное: {e}",
                    "the sign-in service sent something unreadable: {e}"
                ))
            });
        }
        let err: OAuthError = serde_json::from_str(&text).unwrap_or_default();
        let what = format!(
            "{} {} {}",
            status.as_u16(),
            err.error,
            err.error_description
        )
        .trim()
        .to_string();
        if status.is_server_error() {
            return Err(AuthError::Network(what));
        }
        match err.error.as_str() {
            "invalid_grant" | "invalid_client" | "unauthorized_client" | "invalid_token" => {
                Err(AuthError::Rejected(what))
            }
            _ if status.as_u16() == 401 => Err(AuthError::Rejected(what)),
            _ => Err(AuthError::Protocol(tf!(
                "сервис входа: {what}",
                "sign-in service: {what}"
            ))),
        }
    }

    /// RFC 7009; failures do not matter (logout goes on locally). A refresh token never goes over plain HTTP to
    /// the internet.
    async fn revoke(&self, endpoint: &str, form: &[(&str, &str)]) -> bool {
        if check_login_url(endpoint).is_err() {
            return false;
        }
        let fut = self
            .client
            .post(endpoint)
            .form(form)
            .timeout(REVOKE_TIMEOUT)
            .send();
        matches!(tokio::time::timeout(REVOKE_TIMEOUT, fut).await, Ok(Ok(r)) if r.status().is_success())
    }

    /// The provider's discovery document: only from an issuer the rule allows, only when it names that issuer
    /// (OpenID Connect Discovery §4.3: whoever answers for another issuer is not this server's provider), only with
    /// endpoints the rule allows.
    async fn discover(&self, issuer: &str) -> Result<Discovery, AuthError> {
        check_login_url(issuer)?;
        let d: Discovery = self
            .get_json(&format!(
                "{}/.well-known/openid-configuration",
                issuer.trim().trim_end_matches('/')
            ))
            .await?;
        if !same_issuer(&d.issuer, issuer) {
            log::warn!(
                "auth: the discovery document of {issuer} names the issuer {:?}",
                d.issuer
            );
            return Err(AuthError::Protocol(
                t!(
                    "сервис входа назвался не тем адресом, что дал сервер — вход отменён",
                    "the sign-in service gave a different address than the server did — sign-in cancelled"
                )
                .into(),
            ));
        }
        check_login_url(&d.authorization_endpoint)?;
        check_login_url(&d.token_endpoint)?;
        if !d.revocation_endpoint.is_empty() {
            check_login_url(&d.revocation_endpoint)?;
        }
        Ok(d)
    }
}

/// One login in progress: open `url` in the system browser, then hand the redirect to [`Login::finish`].
/// Serializable: persisted as `pending_login` while the browser is open.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Login {
    pub url: String,
    pub redirect_uri: String,
    verifier: String,
    state: String,
    token_endpoint: String,
    #[serde(default)]
    revocation_endpoint: String,
    cfg: AuthConfig,
    #[serde(default)]
    created_at: u64,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login")
            .field("redirect_uri", &self.redirect_uri)
            .field("created_at", &self.created_at)
            .finish_non_exhaustive()
    }
}

impl Login {
    pub async fn start(
        http: &Http,
        cfg: &AuthConfig,
        redirect_uri: &str,
    ) -> Result<Self, AuthError> {
        if cfg.issuer.is_empty() || cfg.client_id.is_empty() {
            return Err(AuthError::Protocol(
                t!(
                    "сервер не сообщил настройки входа",
                    "the server didn't send its sign-in settings"
                )
                .into(),
            ));
        }
        let d = http.discover(&cfg.issuer).await?;
        let verifier = random(48);
        let challenge = pkce_challenge(&verifier);
        let state = random(16);
        let scope = if cfg.scopes.is_empty() {
            "openid".to_string()
        } else {
            cfg.scopes.join(" ")
        };
        let sep = if d.authorization_endpoint.contains('?') {
            '&'
        } else {
            '?'
        };
        let url = format!(
            "{}{sep}response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256",
            d.authorization_endpoint,
            enc(&cfg.client_id),
            enc(redirect_uri),
            enc(&scope),
            state,
            challenge
        );
        Ok(Self {
            url,
            redirect_uri: redirect_uri.to_string(),
            verifier,
            state,
            token_endpoint: d.token_endpoint,
            revocation_endpoint: d.revocation_endpoint,
            cfg: cfg.clone(),
            created_at: now_s(),
        })
    }

    pub fn is_stale(&self) -> bool {
        now_s().saturating_sub(self.created_at) > PENDING_TTL_S
    }

    /// Exchanges the code of the redirect (`…/callback?code=…&state=…`) for tokens.
    pub async fn finish(&self, http: &Http, redirected_to: &str) -> Result<Tokens, AuthError> {
        let query = redirected_to
            .split_once('?')
            .map(|(_, q)| q)
            .unwrap_or(redirected_to);
        let query = query.split('#').next().unwrap_or(query);
        let get = |k: &str| {
            query.split('&').find_map(|kv| {
                kv.split_once('=')
                    .filter(|(a, _)| *a == k)
                    .map(|(_, v)| dec(v))
            })
        };
        if let Some(e) = get("error") {
            if e == "access_denied" {
                return Err(AuthError::Cancelled);
            }
            return Err(AuthError::Protocol(
                tf!(
                    "вход не удался: {e} {}",
                    "sign-in failed: {e} {}",
                    get("error_description").unwrap_or_default()
                )
                .trim()
                .to_string(),
            ));
        }
        if get("state").as_deref() != Some(self.state.as_str()) {
            return Err(AuthError::StateMismatch);
        }
        let code = get("code").ok_or_else(|| {
            AuthError::Protocol(
                t!(
                    "в ответе нет кода авторизации",
                    "the answer has no authorization code"
                )
                .into(),
            )
        })?;
        let form = [
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", self.redirect_uri.as_str()),
            ("client_id", self.cfg.client_id.as_str()),
            ("code_verifier", self.verifier.as_str()),
        ];
        let t = http.token(&self.token_endpoint, &form).await?;
        let now = now_s();
        Ok(Tokens {
            kind: TokenKind::Oidc,
            access: t.access_token,
            refresh: t.refresh_token,
            expires_at: now + if t.expires_in == 0 { 300 } else { t.expires_in },
            refresh_expires_at: if t.refresh_expires_in == 0 {
                0
            } else {
                now + t.refresh_expires_in
            },
            issuer: self.cfg.issuer.clone(),
            client_id: self.cfg.client_id.clone(),
            token_endpoint: self.token_endpoint.clone(),
            revocation_endpoint: self.revocation_endpoint.clone(),
            obtained_at: now,
        })
    }
}

fn refresh_lock() -> &'static AsyncMutex<()> {
    static LOCK: OnceLock<AsyncMutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| AsyncMutex::new(()))
}

fn store_err(e: crate::platform::PlatformError) -> AuthError {
    AuthError::Storage(e.to_string())
}

/// The tokens of the signed-in person, refreshed when they are about to expire, persisted in `secure.*`.
pub struct TokenSource {
    http: Http,
    secure: Arc<dyn SecureStore>,
    tokens: AsyncMutex<Option<Tokens>>,
    has: AtomicBool,
}

impl TokenSource {
    pub fn new(http: Http, secure: Arc<dyn SecureStore>) -> Arc<Self> {
        Arc::new(Self {
            http,
            secure,
            tokens: AsyncMutex::new(None),
            has: AtomicBool::new(false),
        })
    }

    async fn read_stored(&self) -> Result<Option<Tokens>, AuthError> {
        let raw = self
            .secure
            .get(KEY_TOKENS.into())
            .await
            .map_err(store_err)?;
        Ok(raw.filter(|s| !s.trim().is_empty()).and_then(|s| {
            match serde_json::from_str::<Tokens>(&s) {
                Ok(t) if !t.access.is_empty() => Some(t),
                Ok(_) => None,
                Err(e) => {
                    log::warn!("auth: stored tokens do not parse: {e}");
                    None
                }
            }
        }))
    }

    async fn persist(&self, t: &Tokens) -> Result<(), AuthError> {
        let json = serde_json::to_string(t).map_err(|e| AuthError::Storage(e.to_string()))?;
        self.secure
            .set(KEY_TOKENS.into(), json)
            .await
            .map_err(store_err)
    }

    /// Loads the stored tokens; true when there are some.
    pub async fn load(&self) -> Result<bool, AuthError> {
        let stored = self.read_stored().await?;
        let has = stored.is_some();
        *self.tokens.lock().await = stored;
        self.has.store(has, Ordering::SeqCst);
        Ok(has)
    }

    /// New tokens after a login: kept in memory and persisted.
    pub async fn set(&self, t: Tokens) -> Result<(), AuthError> {
        let mut g = self.tokens.lock().await;
        self.persist(&t).await?;
        *g = Some(t);
        self.has.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Forgets the tokens here and in the store.
    pub async fn clear(&self) -> Result<(), AuthError> {
        let mut g = self.tokens.lock().await;
        *g = None;
        self.has.store(false, Ordering::SeqCst);
        self.secure
            .delete(KEY_TOKENS.into())
            .await
            .map_err(store_err)
    }

    /// The server refused the login held here (UNAUTHENTICATED): forgotten here, and in the store unless another
    /// instance in this process (the UI after a new invite or login, next to a background run still holding the
    /// refused one) stored a different login meanwhile — that one is kept for it.
    pub async fn forget_refused(&self) -> Result<(), AuthError> {
        let mut g = self.tokens.lock().await;
        let held = g.take();
        self.has.store(false, Ordering::SeqCst);
        let _one_at_a_time = refresh_lock().lock().await;
        self.forget_stored_if(held.as_ref()).await
    }

    /// Deletes the stored login when it is `held` (or there is nothing to compare: nothing held, unreadable).
    async fn forget_stored_if(&self, held: Option<&Tokens>) -> Result<(), AuthError> {
        if let (Some(held), Ok(Some(stored))) = (held, self.read_stored().await)
            && stored.access != held.access
        {
            log::info!("auth: a newer login is stored, keeping it");
            return Ok(());
        }
        self.secure
            .delete(KEY_TOKENS.into())
            .await
            .map_err(store_err)
    }

    pub fn has_tokens(&self) -> bool {
        self.has.load(Ordering::SeqCst)
    }

    pub async fn snapshot(&self) -> Option<Tokens> {
        self.tokens.lock().await.clone()
    }

    /// The kind of the tokens held now (None: signed out).
    pub async fn kind(&self) -> Option<TokenKind> {
        self.tokens.lock().await.as_ref().map(|t| t.kind)
    }

    /// A valid access token (refreshed if it expires within 30 s); None when signed out.
    pub async fn bearer(&self) -> Result<Option<String>, AuthError> {
        self.get(false).await
    }

    /// Refreshes even if the token looks valid (the server said UNAUTHENTICATED).
    pub async fn force_refresh(&self) -> Result<Option<String>, AuthError> {
        self.get(true).await
    }

    async fn get(&self, force: bool) -> Result<Option<String>, AuthError> {
        let mut g = self.tokens.lock().await;
        let Some(current) = g.clone() else {
            return Ok(None);
        };
        if current.kind == TokenKind::Session {
            if !force {
                return Ok(Some(current.access));
            }
            // The server refused this device's session: no refresh exists for it. Another instance in this process
            // may have stored a new login meanwhile (the UI redeemed a new invite while a background run held the
            // refused session): that one is adopted, never deleted.
            let _one_at_a_time = refresh_lock().lock().await;
            match self.read_stored().await {
                Ok(Some(stored)) if stored.access != current.access => {
                    log::info!("auth: the device session was refused, a newer login is stored");
                    let access = stored.access.clone();
                    *g = Some(stored);
                    return Ok(Some(access));
                }
                Ok(_) => {
                    log::info!("auth: the device session was refused, signing out");
                    *g = None;
                    self.has.store(false, Ordering::SeqCst);
                    let _ = self.secure.delete(KEY_TOKENS.into()).await;
                }
                // Unreadable: forgotten here only; the next start asks the server about the stored one.
                Err(e) => {
                    log::warn!("auth: the device session was refused, the store unreadable: {e}");
                    *g = None;
                    self.has.store(false, Ordering::SeqCst);
                }
            }
            return Err(AuthError::SessionClosed);
        }
        if !force && current.expires_at > now_s() + EXPIRY_MARGIN_S {
            return Ok(Some(current.access));
        }
        let _one_at_a_time = refresh_lock().lock().await;
        // Another instance in this process (a background run next to the UI) may have refreshed meanwhile and
        // rotated the refresh token: adopt its copy instead of spending the old refresh token.
        let mut current = current;
        match self.read_stored().await {
            Ok(Some(stored))
                if stored.refresh != current.refresh
                    && stored.obtained_at >= current.obtained_at =>
            {
                let fresh = stored.expires_at > now_s() + EXPIRY_MARGIN_S
                    && stored.access != current.access;
                *g = Some(stored.clone());
                if fresh {
                    return Ok(Some(stored.access));
                }
                current = stored;
            }
            Ok(_) => {}
            Err(e) => log::warn!("auth: cannot read stored tokens before refresh: {e}"),
        }
        if current.refresh.is_empty() || current.token_endpoint.is_empty() {
            *g = None;
            self.has.store(false, Ordering::SeqCst);
            let _ = self.secure.delete(KEY_TOKENS.into()).await;
            return Err(AuthError::Rejected("no refresh token".into()));
        }
        // A login stored before the rule of `check_login_url` (a token endpoint over plain HTTP to the internet):
        // its refresh token is not sent there; the person signs in again, through a checked login.
        if check_login_url(&current.token_endpoint).is_err() {
            log::warn!("auth: the stored token endpoint is not allowed, signing out");
            *g = None;
            self.has.store(false, Ordering::SeqCst);
            let _ = self.secure.delete(KEY_TOKENS.into()).await;
            return Err(AuthError::Rejected("token endpoint without TLS".into()));
        }
        let form = [
            ("grant_type", "refresh_token"),
            ("refresh_token", current.refresh.as_str()),
            ("client_id", current.client_id.as_str()),
        ];
        match self.http.token(&current.token_endpoint, &form).await {
            Ok(r) => {
                let now = now_s();
                let next = Tokens {
                    access: r.access_token,
                    // Rotation-safe: keep the old refresh token when none comes back.
                    refresh: if r.refresh_token.is_empty() {
                        current.refresh.clone()
                    } else {
                        r.refresh_token
                    },
                    expires_at: now + if r.expires_in == 0 { 300 } else { r.expires_in },
                    refresh_expires_at: if r.refresh_expires_in == 0 {
                        current.refresh_expires_at
                    } else {
                        now + r.refresh_expires_in
                    },
                    obtained_at: now,
                    ..current
                };
                if let Err(e) = self.persist(&next).await {
                    log::warn!("auth: refreshed tokens not persisted: {e}");
                }
                let access = next.access.clone();
                *g = Some(next);
                Ok(Some(access))
            }
            Err(e @ AuthError::Rejected(_)) => {
                log::info!("auth: refresh refused, signing out");
                *g = None;
                self.has.store(false, Ordering::SeqCst);
                let _ = self.secure.delete(KEY_TOKENS.into()).await;
                Err(e)
            }
            Err(e) => Err(e),
        }
    }
}

/// Where the person is.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum SessionState {
    /// Not restored yet.
    #[default]
    Unknown,
    SignedOut,
    /// The login page is open in the browser.
    SigningIn,
    /// Signed in, waiting for an administrator (or a Telegram link).
    Pending {
        me: pb::Me,
    },
    Blocked {
        me: pb::Me,
    },
    SignedIn {
        me: pb::Me,
    },
}

impl SessionState {
    pub fn me(&self) -> Option<&pb::Me> {
        match self {
            SessionState::Pending { me }
            | SessionState::Blocked { me }
            | SessionState::SignedIn { me } => Some(me),
            _ => None,
        }
    }

    pub fn is_signed_in(&self) -> bool {
        matches!(self, SessionState::SignedIn { .. })
    }

    fn from_me(me: pb::Me) -> Self {
        match pb::Access::try_from(me.access).unwrap_or(pb::Access::Unspecified) {
            pb::Access::Approved => SessionState::SignedIn { me },
            pb::Access::Blocked => SessionState::Blocked { me },
            // An unknown access is treated as pending: the server decides on every call anyway.
            _ => SessionState::Pending { me },
        }
    }
}

/// The session as the UI shows it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct SessionView {
    pub state: SessionState,
    /// Russian, presentable: why the last step failed; None when all is well.
    pub error: Option<String>,
    /// The state comes from the cache: the server could not be reached.
    pub offline: bool,
    /// false: a development server without login (HZ_AUTH=off).
    pub auth_enabled: bool,
    /// How this server identifies people (S01 offers the browser login or the invite entry by it).
    pub auth_mode: AuthMode,
    /// The server no longer serves this app's protocol revision: the person must update.
    pub update_required: bool,
    /// `GetServerInfo` (live, or as last seen when offline).
    pub server_info: Option<pb::GetServerInfoResponse>,
    /// The server's URL; "" = none chosen yet (a build without `HZ_SERVER`): the login screen asks for one.
    pub server: String,
}

/// Login state machine: Unknown → SignedOut / SigningIn → Pending / Blocked / SignedIn, driven by
/// `AuthService.GetAuthConfig` and `AccountService.GetMe`. Every method runs on the hz runtime.
#[derive(Clone)]
pub struct Session {
    inner: Arc<SessionInner>,
}

/// A non-owning handle (hooks of the Api must not keep the session alive).
#[derive(Clone)]
pub struct WeakSession(Weak<SessionInner>);

impl WeakSession {
    pub fn upgrade(&self) -> Option<Session> {
        self.0.upgrade().map(|inner| Session { inner })
    }
}

struct SessionInner {
    platform: Platform,
    info: AppInfo,
    /// The device zone the server's account is kept in (shared with the rest of the core).
    zone: DeviceZone,
    store: Store,
    backend: Arc<dyn Backend>,
    tokens: Arc<TokenSource>,
    http: Http,
    view: Observable<SessionView>,
    config: Mutex<Option<AuthConfig>>,
    busy: AsyncMutex<()>,
    /// When the browser step of the current login started (a login that never returns is replaced later).
    login_started: Mutex<Option<std::time::Instant>>,
    /// The language an `UpdateMe` sent and the server's answer still did not keep (a server from before
    /// ADR-0003 knows no `locale`): not sent again for it until the app's language changes or the app restarts.
    locale_ignored: Mutex<Option<&'static str>>,
}

impl Session {
    pub fn new(
        platform: Platform,
        info: AppInfo,
        store: Store,
        backend: Arc<dyn Backend>,
        tokens: Arc<TokenSource>,
        http: Http,
    ) -> Self {
        let zone = DeviceZone::new(&info.timezone);
        Self::with_zone(platform, info, zone, store, backend, tokens, http)
    }

    /// With the device zone shared by the rest of the core ([`crate::Core`] moves it when the person travels).
    pub fn with_zone(
        platform: Platform,
        info: AppInfo,
        zone: DeviceZone,
        store: Store,
        backend: Arc<dyn Backend>,
        tokens: Arc<TokenSource>,
        http: Http,
    ) -> Self {
        Self {
            inner: Arc::new(SessionInner {
                platform,
                info,
                zone,
                store,
                backend,
                tokens,
                http,
                view: Observable::new(SessionView {
                    auth_enabled: true,
                    ..Default::default()
                }),
                config: Mutex::new(None),
                busy: AsyncMutex::new(()),
                login_started: Mutex::new(None),
                locale_ignored: Mutex::new(None),
            }),
        }
    }

    pub fn downgrade(&self) -> WeakSession {
        WeakSession(Arc::downgrade(&self.inner))
    }

    pub fn view(&self) -> SessionView {
        self.inner.view.get()
    }

    pub fn state(&self) -> SessionState {
        self.inner.view.get().state
    }

    /// The current view at once, then every change.
    pub fn subscribe(&self) -> futures::channel::mpsc::UnboundedReceiver<SessionView> {
        self.inner.view.subscribe()
    }

    pub fn tokens(&self) -> &Arc<TokenSource> {
        &self.inner.tokens
    }

    pub fn auth_config(&self) -> Option<AuthConfig> {
        self.inner
            .config
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set(&self, f: impl FnOnce(&mut SessionView)) -> SessionView {
        self.inner.view.update(|v| {
            f(v);
            v.clone()
        })
    }

    /// At app start (and when the server changes): tokens from the store, the server's login settings, the
    /// account. Offline with tokens → the cached account, `offline = true`.
    pub async fn restore(&self) -> SessionView {
        let s = self.clone();
        on_rt(async move {
            let _busy = s.inner.busy.lock().await;
            s.restore_inner().await
        })
        .await
    }

    async fn restore_inner(&self) -> SessionView {
        let server = self.inner.backend.server();
        if server.is_empty() {
            // No server chosen yet (a build without HZ_SERVER): nobody to sign in to, nothing to ask.
            *self
                .inner
                .config
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
            return self.set(|v| {
                *v = SessionView {
                    state: SessionState::SignedOut,
                    auth_enabled: true,
                    ..Default::default()
                };
            });
        }
        let had_tokens = match self.inner.tokens.load().await {
            Ok(b) => b,
            Err(e) => {
                log::warn!("auth: tokens unreadable: {e}");
                false
            }
        };
        let info_req = pb::GetServerInfoRequest {
            app_version: app_version_line(&self.inner.info),
        };
        let (cfg, info) = futures::join!(
            self.inner.backend.get_auth_config(),
            self.inner.backend.get_server_info(info_req)
        );
        let known = self.inner.store.load::<KnownServer>();
        let known = (known.url.is_empty() || crate::server::same_server(&known.url, &server))
            .then_some(known);
        let live_info = info.ok();
        let update_required = live_info
            .as_ref()
            .is_some_and(|i| i.min_app_revision > crate::API_REVISION);
        let cfg = match cfg {
            Ok(c) => AuthConfig::from(c),
            Err(e) => {
                let cached = self.inner.store.load::<CachedMe>();
                let auth_enabled = cached.auth_enabled.unwrap_or(true);
                let mode = known
                    .as_ref()
                    .and_then(|k| k.auth_mode)
                    .unwrap_or(if auth_enabled {
                        AuthMode::Oidc
                    } else {
                        AuthMode::Off
                    });
                let dev_refused =
                    mode == AuthMode::Off && !crate::server::dev_server_allowed(&server);
                let state = if dev_refused {
                    SessionState::SignedOut
                } else if had_tokens || !auth_enabled {
                    cached
                        .me()
                        .map(SessionState::from_me)
                        .unwrap_or(SessionState::SignedIn {
                            me: pb::Me::default(),
                        })
                } else {
                    SessionState::SignedOut
                };
                let info = live_info.or_else(|| known.as_ref().and_then(KnownServer::info));
                let error = if dev_refused {
                    crate::server::dev_server_refused().to_string()
                } else {
                    e.message.clone()
                };
                return self.set(|v| {
                    v.state = state;
                    v.error = Some(error);
                    v.offline = true;
                    v.auth_enabled = auth_enabled;
                    v.auth_mode = mode;
                    v.update_required = update_required;
                    v.server_info = info;
                    v.server = server.clone();
                });
            }
        };
        *self
            .inner
            .config
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(cfg.clone());
        let (enabled, mode) = (cfg.enabled, cfg.mode);
        let _ = self
            .inner
            .store
            .update::<CachedMe, _>(|c| c.auth_enabled = Some(enabled));
        let now = now_ms();
        let _ = self.inner.store.update::<KnownServer, _>(|k| {
            k.url = server.clone();
            k.auth_mode = Some(mode);
            if let Some(i) = &live_info {
                k.set_info(i, now);
            }
        });
        let info = live_info.or_else(|| known.as_ref().and_then(KnownServer::info));
        self.set(|v| {
            v.auth_enabled = enabled;
            v.auth_mode = mode;
            v.update_required = update_required;
            v.server_info = info;
            v.server = server.clone();
        });
        // A development server lets everyone in as its one user: only on the home network (or a debug build).
        if mode == AuthMode::Off && !crate::server::dev_server_allowed(&server) {
            log::info!("auth: a development server outside the home network, not signing in");
            return self.set(|v| {
                v.state = SessionState::SignedOut;
                v.error = Some(crate::server::dev_server_refused().into());
                v.offline = false;
            });
        }
        // A login is used only where it was made: tokens of another kind than this server's login (the server
        // changed its mode), of another identity provider (the operator moved to another one) or of another server
        // (a session token of an address that changed hands) are never sent here. Dropped without a revocation:
        // the old provider is not this server's to call.
        if had_tokens && mode != AuthMode::Off {
            let held = self.inner.tokens.snapshot().await;
            let fits = match held.as_ref() {
                Some(t) if t.kind == TokenKind::Session => {
                    mode == AuthMode::Local
                        && (t.issuer.is_empty() || crate::server::same_server(&t.issuer, &server))
                }
                Some(t) => {
                    mode == AuthMode::Oidc
                        && (t.issuer.is_empty() || same_issuer(&t.issuer, &cfg.issuer))
                }
                None => true,
            };
            if !fits {
                log::info!(
                    "auth: the stored login was not made with this server's {mode:?} login, signing out"
                );
                let _ = self.inner.tokens.clear().await;
                return self.set(|v| {
                    v.state = SessionState::SignedOut;
                    v.error = None;
                    v.offline = false;
                });
            }
        }
        if mode != AuthMode::Off && !had_tokens {
            return self.set(|v| {
                v.state = SessionState::SignedOut;
                v.error = None;
                v.offline = false;
            });
        }
        self.resolve_me().await
    }

    /// GetMe again (after an approval, on foreground, after a Telegram link).
    pub async fn refresh(&self) -> SessionView {
        let s = self.clone();
        on_rt(async move {
            let _busy = s.inner.busy.lock().await;
            s.resolve_me().await
        })
        .await
    }

    async fn resolve_me(&self) -> SessionView {
        match self.inner.backend.get_me().await {
            Ok(resp) => {
                let me = resp.me.unwrap_or_default();
                self.adopt_me(me).await
            }
            Err(e) => self.me_failed(e).await,
        }
    }

    /// A Me from any call (GetMe, UpdateMe, SetConsent, LinkTelegram): new state, cached.
    ///
    /// Another person (another Keycloak `sub`) wipes what the previous one left on this device. The same login with
    /// a new user id is a Telegram link (LinkTelegram merged the app account into the Telegram user): settings,
    /// queues and drafts stay, the Health feed restarts by itself (`health`: `HealthSyncState.feed_user_id`).
    /// The server keeps another language for this person than the app's, and telling it can help (it did not
    /// ignore this very language before).
    fn locale_differs(&self, me: &pb::Me) -> bool {
        let lang = crate::i18n::current().code();
        server_locale(me) != lang
            && *self
                .inner
                .locale_ignored
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                != Some(lang)
    }

    pub async fn adopt_me(&self, mut me: pb::Me) -> SessionView {
        let store = &self.inner.store;
        let cached = store.load::<CachedMe>();
        if let Some(prev) = cached.me() {
            match account_change(&prev, &me) {
                AccountChange::Same => {}
                AccountChange::Linked => log::info!(
                    "auth: this login now holds the Telegram diary (user {} → {}), keeping the device state",
                    prev.user_id,
                    me.user_id
                ),
                AccountChange::Other => {
                    // Another person signed in on this device: nothing of the previous one carries over.
                    log::info!(
                        "auth: a different account signed in, wiping the previous one's state"
                    );
                    if let Err(e) = store.wipe_user_data() {
                        log::warn!("auth: wipe failed: {e}");
                    }
                }
            }
        }
        // Keep the server's zone equal to the device zone (day boundaries, meal types), and its language for this
        // person equal to the app's (status lines and texts the server writes in the background, ADR-0003).
        let tz = self.inner.zone.name();
        let lang = crate::i18n::current().code();
        let zone_moved = !tz.is_empty() && me.timezone != tz;
        // "": never set, which the server reads as Russian.
        let lang_moved = self.locale_differs(&me);
        if (zone_moved || lang_moved) && pb::Access::try_from(me.access) != Ok(pb::Access::Blocked)
        {
            match self
                .inner
                .backend
                .update_me(pb::UpdateMeRequest {
                    timezone: if zone_moved {
                        tz.clone()
                    } else {
                        String::new()
                    },
                    locale: if lang_moved {
                        lang.to_string()
                    } else {
                        String::new()
                    },
                    ..Default::default()
                })
                .await
            {
                Ok(r) => {
                    if let Some(m) = r.me {
                        me = m;
                    }
                    if lang_moved && server_locale(&me) != lang {
                        log::info!(
                            "auth: the server keeps no language ({lang} not taken), not asking again"
                        );
                        *self
                            .inner
                            .locale_ignored
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner) = Some(lang);
                    }
                }
                Err(e) => log::warn!(
                    "auth: timezone {tz} / language {lang} not saved: {}",
                    e.detail
                ),
            }
        }
        let now = now_ms();
        let _ = store.update::<CachedMe, _>(|c| c.set_me(&me, now));
        self.register_device(&me).await;
        let state = SessionState::from_me(me);
        self.set(|v| {
            v.state = state;
            v.error = None;
            v.offline = false;
        })
    }

    async fn register_device(&self, me: &pb::Me) {
        let info = &self.inner.info;
        let marker = format!(
            "{}|{}|{}",
            me.user_id, info.app_version, info.installation_id
        );
        if me.user_id == 0 || self.inner.store.load::<CachedMe>().device_registered == marker {
            return;
        }
        let req = pb::RegisterDeviceRequest {
            platform: platform_of(info) as i32,
            push_token: String::new(),
            app_version: format!("{} ({})", info.app_version, info.build),
            device_model: info.device_model.clone(),
            installation_id: info.installation_id.clone(),
        };
        match self.inner.backend.register_device(req).await {
            Ok(_) => {
                let _ = self
                    .inner
                    .store
                    .update::<CachedMe, _>(|c| c.device_registered = marker);
            }
            Err(e) => log::info!(
                "auth: RegisterDevice failed (next start retries): {}",
                e.detail
            ),
        }
    }

    async fn me_failed(&self, e: ApiError) -> SessionView {
        let cached = self.inner.store.load::<CachedMe>().me();
        let current = self.state().me().cloned();
        let me = current.or(cached).unwrap_or_default();
        if e.is_unauthenticated() {
            let _ = self.inner.tokens.forget_refused().await;
            return self.set(|v| {
                v.state = SessionState::SignedOut;
                v.error = Some(e.message.clone());
                v.offline = false;
            });
        }
        if e.has_reason(pb::Reason::Blocked) {
            return self.set(|v| {
                v.state = SessionState::Blocked { me };
                v.error = None;
                v.offline = false;
            });
        }
        if e.has_reason(pb::Reason::PendingApproval) {
            return self.set(|v| {
                v.state = SessionState::Pending { me };
                v.error = None;
                v.offline = false;
            });
        }
        // Offline or a server hiccup: keep going with what we know.
        let offline = e.is_offline();
        let state = SessionState::from_me(me);
        self.set(|v| {
            v.state = state;
            v.error = Some(e.message.clone());
            v.offline = offline;
        })
    }

    /// The Keycloak page in the system browser, then the account. Cancelling returns to SignedOut quietly.
    pub async fn login(&self) -> SessionView {
        let s = self.clone();
        on_rt(async move { s.login_inner().await }).await
    }

    async fn login_inner(&self) -> SessionView {
        {
            // One login at a time; one whose browser never came back (the OS dropped the sheet) is replaced.
            let mut started = self
                .inner
                .login_started
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let pending = started.is_some_and(|t| t.elapsed() < LOGIN_STALE);
            if self.state() == SessionState::SigningIn && pending {
                return self.view();
            }
            *started = Some(std::time::Instant::now());
        }
        let view = self.login_steps().await;
        *self
            .inner
            .login_started
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        view
    }

    async fn login_steps(&self) -> SessionView {
        self.set(|v| {
            v.state = SessionState::SigningIn;
            v.error = None;
        });
        let cfg = match self.auth_config() {
            Some(c) => c,
            None => match self.inner.backend.get_auth_config().await {
                Ok(c) => {
                    let c = AuthConfig::from(c);
                    *self
                        .inner
                        .config
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) = Some(c.clone());
                    c
                }
                Err(e) => return self.signed_out(Some(e.message)),
            },
        };
        match cfg.mode {
            AuthMode::Off if !crate::server::dev_server_allowed(&self.inner.backend.server()) => {
                return self.signed_out(Some(crate::server::dev_server_refused().into()));
            }
            AuthMode::Off => {
                let _busy = self.inner.busy.lock().await;
                return self.resolve_me().await;
            }
            // The invite entry signs in there (`redeem_invite`); no browser page exists.
            AuthMode::Local => {
                return self.signed_out(Some(
                    t!(
                        "На этом сервере вход по приглашению: введи код от администратора.",
                        "This server uses invites: enter the code from your admin."
                    )
                    .into(),
                ));
            }
            AuthMode::Oidc => {}
        }
        let redirect_uri = self.inner.platform.auth.redirect_uri();
        let login = match Login::start(&self.inner.http, &cfg, &redirect_uri).await {
            Ok(l) => l,
            Err(e) => return self.signed_out(Some(crate::format::capitalize(&e.to_string()))),
        };
        if let Ok(json) = serde_json::to_string(&login)
            && let Err(e) = self
                .inner
                .platform
                .secure
                .set(KEY_PENDING_LOGIN.into(), json)
                .await
        {
            log::warn!("auth: pending login not persisted: {e}");
        }
        let redirect = self.inner.platform.auth.start(login.url.clone()).await;
        match redirect {
            Ok(url) => self.finish(login, &url).await,
            Err(e) => {
                let _ = self
                    .inner
                    .platform
                    .secure
                    .delete(KEY_PENDING_LOGIN.into())
                    .await;
                if e.code == ErrorCode::Cancelled {
                    self.signed_out(None)
                } else {
                    self.signed_out(Some(tf!(
                        "Не удалось открыть вход: {}",
                        "Couldn't open the sign-in: {}",
                        e.message
                    )))
                }
            }
        }
    }

    /// An OAuth redirect that arrived without a pending `auth.start` (the process was killed while the
    /// browser was open): redeemed with the persisted login.
    pub async fn complete_redirect(&self, url: String) -> SessionView {
        let s = self.clone();
        on_rt(async move {
            let pending = s
                .inner
                .platform
                .secure
                .get(KEY_PENDING_LOGIN.into())
                .await
                .ok()
                .flatten();
            let login = pending.and_then(|j| serde_json::from_str::<Login>(&j).ok());
            match login {
                Some(l) if !l.is_stale() => s.finish(l, &url).await,
                _ => {
                    let _ = s
                        .inner
                        .platform
                        .secure
                        .delete(KEY_PENDING_LOGIN.into())
                        .await;
                    s.signed_out(Some(
                        t!(
                            "Вход устарел — нажми «Войти» ещё раз.",
                            "That sign-in expired — tap Sign in again."
                        )
                        .into(),
                    ))
                }
            }
        })
        .await
    }

    async fn finish(&self, login: Login, url: &str) -> SessionView {
        let res = login.finish(&self.inner.http, url).await;
        let _ = self
            .inner
            .platform
            .secure
            .delete(KEY_PENDING_LOGIN.into())
            .await;
        match res {
            Ok(tokens) => {
                if let Err(e) = self.inner.tokens.set(tokens).await {
                    return self.signed_out(Some(crate::format::capitalize(&e.to_string())));
                }
                let _busy = self.inner.busy.lock().await;
                self.resolve_me().await
            }
            Err(AuthError::Cancelled) => self.signed_out(None),
            Err(e) => self.signed_out(Some(crate::format::capitalize(&e.to_string()))),
        }
    }

    fn signed_out(&self, error: Option<String>) -> SessionView {
        self.set(|v| {
            v.state = SessionState::SignedOut;
            v.error = error;
            v.offline = false;
        })
    }

    /// The login of a server in local mode: trades the invite `code` for this device's session token
    /// (`AuthService.RedeemInvite` with the installation id, the device's name and platform), keeps it like the
    /// OIDC tokens, and adopts the account it opens (approved; an admin invite makes an admin). `display_name`:
    /// how the person wants to be called, "" = the invite's name. Errors are the server's (an invalid, used or
    /// expired code, too many attempts) or the network's; the session stays signed out then. Only while nobody is
    /// signed in here (FAILED_PRECONDITION otherwise): a new login over someone's would carry their queues, Health
    /// state and drafts into another account.
    pub async fn redeem_invite(
        &self,
        code: &str,
        display_name: &str,
    ) -> Result<SessionView, ApiError> {
        let s = self.clone();
        let code = crate::server::normalize_invite(code);
        let name = display_name.trim().to_string();
        on_rt(async move {
            let _busy = s.inner.busy.lock().await;
            let in_here = matches!(
                s.state(),
                SessionState::SigningIn
                    | SessionState::Pending { .. }
                    | SessionState::Blocked { .. }
                    | SessionState::SignedIn { .. }
            );
            let stored = s.inner.tokens.has_tokens() || s.inner.tokens.load().await.unwrap_or(false);
            if in_here || stored {
                return Err(ApiError::new(
                    tonic::Code::FailedPrecondition,
                    t!(
                        "Ты уже вошёл на этом устройстве: чтобы войти по другому приглашению, сначала выйди.",
                        "You're already signed in on this device: sign out first to use another invite."
                    ),
                ));
            }
            let cfg = match s.auth_config() {
                Some(c) => c,
                None => {
                    let c = AuthConfig::from(s.inner.backend.get_auth_config().await?);
                    *s.inner
                        .config
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) = Some(c.clone());
                    c
                }
            };
            if cfg.mode != AuthMode::Local {
                return Err(ApiError::new(
                    tonic::Code::FailedPrecondition,
                    t!(
                        "На этом сервере вход не по приглашению.",
                        "This server doesn't use invites."
                    ),
                ));
            }
            let info = &s.inner.info;
            let req = pb::RedeemInviteRequest {
                code,
                display_name: name,
                installation_id: info.installation_id.clone(),
                device_name: crate::server::device_name(info),
                platform: platform_of(info) as i32,
            };
            let resp = s.inner.backend.redeem_invite(req).await?;
            let token = resp.session_token.trim().to_string();
            if token.is_empty() {
                return Err(ApiError::new(
                    tonic::Code::Internal,
                    t!(
                        "Сервер не выдал вход. Попробуй ещё раз.",
                        "The server didn't issue a sign-in. Please try again."
                    ),
                ));
            }
            let now = now_s();
            s.inner
                .tokens
                .set(Tokens {
                    kind: TokenKind::Session,
                    access: token,
                    issuer: s.inner.backend.server(),
                    obtained_at: now,
                    ..Default::default()
                })
                .await
                .map_err(|e| ApiError::from_auth(&e))?;
            Ok(match resp.me {
                Some(me) if me.user_id != 0 => s.adopt_me(me).await,
                _ => s.resolve_me().await,
            })
        })
        .await
    }

    /// Signs out: a device session (local mode) is closed on the server first (`AccountService.SignOut`, best
    /// effort: offline, the rest goes on), an OIDC refresh token revoked at the provider (best effort); then the
    /// tokens and everything of the person on this device go, their notifications and background work too.
    pub async fn logout(&self) -> SessionView {
        let s = self.clone();
        on_rt(async move {
            let _busy = s.inner.busy.lock().await;
            if s.inner.tokens.kind().await == Some(TokenKind::Session)
                && let Err(e) = s.inner.backend.sign_out().await
            {
                log::info!("auth: SignOut failed ({:?}), signing out locally", e.code);
            }
            s.local_wipe(true).await;
            s.signed_out(None)
        })
        .await
    }

    /// Leaves this server (`Core::switch_server`): only while nobody is signed in here. Everything this device
    /// holds of it goes (tokens, a pending login, the person's files and caches, notifications, background work);
    /// `apply` points the backend at the new server and records it; the session then restores against it.
    pub(crate) async fn change_server(
        &self,
        apply: impl FnOnce() -> Result<(), SwitchError> + Send + 'static,
    ) -> Result<SessionView, SwitchError> {
        let s = self.clone();
        on_rt(async move {
            let _busy = s.inner.busy.lock().await;
            let stored = s.inner.tokens.has_tokens() || s.inner.tokens.load().await.unwrap_or(true);
            let in_here = matches!(
                s.state(),
                SessionState::SigningIn
                    | SessionState::Pending { .. }
                    | SessionState::Blocked { .. }
                    | SessionState::SignedIn { .. }
            );
            if stored || in_here {
                return Err(SwitchError::SignedIn);
            }
            s.local_wipe(false).await;
            if let Err(e) = s.inner.store.wipe_server_data() {
                log::warn!("auth: the old server's state not wiped: {e}");
            }
            apply()?;
            *s.inner
                .config
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
            s.set(|v| {
                *v = SessionView {
                    auth_enabled: true,
                    server: s.inner.backend.server(),
                    ..Default::default()
                };
            });
            Ok(s.restore_inner().await)
        })
        .await
    }

    async fn local_wipe(&self, revoke: bool) {
        if revoke && let Some(t) = self.inner.tokens.snapshot().await {
            self.revoke(&t).await;
        }
        if let Err(e) = self.inner.tokens.clear().await {
            log::warn!("auth: tokens not deleted: {e}");
        }
        let p = &self.inner.platform;
        let _ = p.secure.delete(KEY_PENDING_LOGIN.into()).await;
        if let Err(e) = self.inner.store.wipe_user_data() {
            log::warn!("auth: local data not wiped: {e}");
        }
        let _ = p.notifier.cancel_all().await;
        let _ = p.notifier.badge(0).await;
        let _ = p.background.cancel().await;
    }

    async fn revoke(&self, t: &Tokens) {
        // A device session is closed with AccountService.SignOut (see `logout`), never at an OIDC provider.
        if t.kind == TokenKind::Session || t.refresh.is_empty() {
            return;
        }
        let endpoint = if t.revocation_endpoint.is_empty() {
            match self.inner.http.discover(&t.issuer).await {
                Ok(d) => d.revocation_endpoint,
                Err(_) => String::new(),
            }
        } else {
            t.revocation_endpoint.clone()
        };
        if endpoint.is_empty() {
            return;
        }
        let form = [
            ("token", t.refresh.as_str()),
            ("token_type_hint", "refresh_token"),
            ("client_id", t.client_id.as_str()),
        ];
        if !self.inner.http.revoke(&endpoint, &form).await {
            log::info!("auth: token revocation failed (ignored)");
        }
    }

    /// `AccountService.DeleteAccount`, then the same local wipe as a logout.
    pub async fn delete_account(&self) -> Result<SessionView, ApiError> {
        let s = self.clone();
        on_rt(async move {
            let _busy = s.inner.busy.lock().await;
            s.inner
                .backend
                .delete_account(pb::DeleteAccountRequest { confirm: true })
                .await?;
            s.local_wipe(true).await;
            Ok(s.signed_out(None))
        })
        .await
    }

    /// Reacts to an RPC failure anywhere in the UI: a lost session signs out, pending/blocked reasons move the
    /// state. Other errors change nothing.
    pub async fn handle_error(&self, e: &ApiError) {
        let me = self.state().me().cloned().unwrap_or_default();
        if e.is_unauthenticated() {
            let _ = self.inner.tokens.forget_refused().await;
            self.signed_out(Some(e.message.clone()));
        } else if e.has_reason(pb::Reason::PendingApproval) {
            self.set(|v| v.state = SessionState::Pending { me });
        } else if e.has_reason(pb::Reason::Blocked) {
            self.set(|v| v.state = SessionState::Blocked { me });
        }
    }

    /// The language of the app changed (Settings «Язык / Language», the device's): the account follows it with
    /// UpdateMe, as [`Session::sync_timezone`] does for the zone.
    pub async fn sync_locale(&self) -> SessionView {
        self.sync_timezone().await
    }

    /// The device zone moved (the person travelled): the account follows it with UpdateMe, so the server's day
    /// boundaries and meal types match the phone again (and the app's language, ADR-0003). A headless run (never
    /// restored) uses the cached account; nothing happens while signed out, while blocked or when both already
    /// match.
    pub async fn sync_timezone(&self) -> SessionView {
        let s = self.clone();
        on_rt(async move {
            let _busy = s.inner.busy.lock().await;
            let tz = s.inner.zone.name();
            let me = match s.state() {
                SessionState::SignedIn { me } | SessionState::Pending { me } => Some(me),
                SessionState::Unknown => s
                    .inner
                    .store
                    .load::<CachedMe>()
                    .me()
                    .filter(|m| pb::Access::try_from(m.access) == Ok(pb::Access::Approved)),
                _ => None,
            };
            match me {
                Some(me) if (!tz.is_empty() && me.timezone != tz) || s.locale_differs(&me) => {
                    s.adopt_me(me).await
                }
                _ => s.view(),
            }
        })
        .await
    }

    /// The login was refused (from the Api's hook): back to the login screen.
    pub fn auth_lost(&self) {
        if self.state() == SessionState::SigningIn {
            return;
        }
        let message = if self.view().auth_mode == AuthMode::Local {
            t!(
                "Вход на этом устройстве закрыт. Дневник никуда не делся: вернуться в аккаунт поможет код нового входа \
                 от того, кто ведёт сервер.",
                "Sign-in on this device has ended. Your diary is safe: a new sign-in code from whoever runs the server \
                 gets you back in."
            )
        } else {
            t!(
                "Сессия истекла: войди снова.",
                "Your session expired: please sign in again."
            )
        };
        self.signed_out(Some(message.into()));
    }
}

/// «1.0.0 (42) ios»: what `GetServerInfo.app_version` carries.
pub(crate) fn app_version_line(info: &AppInfo) -> String {
    format!("{} ({}) {}", info.app_version, info.build, info.platform)
}

/// The proto's platform of `app.info`.
fn platform_of(info: &AppInfo) -> pb::Platform {
    match info.platform.as_str() {
        "ios" => pb::Platform::Ios,
        "android" => pb::Platform::Android,
        _ => pb::Platform::Desktop,
    }
}

/// How the account behind this device changed between two `Me`s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AccountChange {
    Same,
    /// The same login (Keycloak `sub`) with another user id: LinkTelegram moved it onto the Telegram diary.
    Linked,
    /// Another person.
    Other,
}

/// Decided by the login (`Me.sub`); by the user id only when a side has no sub. A Me without a user id says
/// nothing.
pub(crate) fn account_change(prev: &pb::Me, next: &pb::Me) -> AccountChange {
    if prev.user_id == 0 || next.user_id == 0 {
        return AccountChange::Same;
    }
    if !prev.sub.is_empty() && !next.sub.is_empty() {
        return if prev.sub != next.sub {
            AccountChange::Other
        } else if prev.user_id != next.user_id {
            AccountChange::Linked
        } else {
            AccountChange::Same
        };
    }
    if prev.user_id != next.user_id {
        AccountChange::Other
    } else {
        AccountChange::Same
    }
}

pub(crate) fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub(crate) fn dec(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 3 <= b.len()
                && b[i + 1].is_ascii_hexdigit()
                && b[i + 2].is_ascii_hexdigit() =>
            {
                // Both are ASCII hex digits, so this slice is valid UTF-8 and parses.
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("00");
                out.push(u8::from_str_radix(hex, 16).unwrap_or(0));
                i += 3;
                continue;
            }
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests;
