//! The server the app talks to (ADR-0002 O2, O3, O5). One server is one instance with its own people and data,
//! and the app connects to any compatible one: a build with `HZ_SERVER` (the official app) starts on that one,
//! the person picks another on the login screen («Свой сервер») or a join link brings it.
//!
//! - [`ServerAddr`]: an address as a person types or pastes it (`hvatit.example.org`, `https://…/join#code=…`,
//!   `192.168.1.10:9090`, `хватит.рф`), normalised to the origin `scheme://host[:port]`. `https://` everywhere;
//!   `http://` only for the home network (the one list of it is above [`home_name`]), with a warning
//!   ([`ServerAddr::insecure`]). Without a scheme a home address gets `http://` (a LAN server has no public
//!   certificate the app could trust), any other `https://`. The same rule holds for every URL of the login
//!   ([`url_safety`]): the OIDC issuer and its endpoints.
//! - [`probe`]: `AuthService.GetServerInfo` + `GetAuthConfig` with a short timeout, as a typed [`ServerProbe`]
//!   (a «Хватит жрать» server, its API revision compatible with this app, how one signs in there, its name, AI
//!   provider, operator and contact) or a [`ProbeError`] the login screen says in plain Russian: it does not
//!   answer, it is not a «Хватит жрать» server, the app must be updated, its certificate is not trusted, its login
//!   goes over the internet unencrypted, it is a development server out on the internet.
//! - [`ServerInfo`]: what a server says about itself, read with the fallbacks of servers older than ADR-0002 and
//!   cleaned for the screen ([`clean_text`]: no control or bidi characters, one line, a bounded length).
//! - Invite codes `XXXX-XXXX-XXXX` ([`normalize_invite`], [`code_in_text`] for a pasted message) and join links
//!   ([`parse_join`], [`server_in_text`]): `ru.siriusfrk.hvatit:/join?server=<url>&code=<code>` and
//!   `https://<server>/join#code=<code>`.
//!
//! Switching the server (`Core::switch_server`) is allowed only while signed out and wipes what this device holds
//! of the previous one; app-wide settings (the theme, the reminders' times) stay.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tonic::{Code, Status};

use crate::{api::Api, pb, rt::on_rt};

/// How long the login screen's «Проверить» waits for a server (both calls together).
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(8);
/// How long the probe waits for a TCP connection when the server answered something that is not gRPC.
const TCP_CHECK_TIMEOUT: Duration = Duration::from_secs(3);
/// What a server without a name of its own is called (servers before ADR-0002 send none).
pub const DEFAULT_INSTANCE_NAME: &str = "Хватит жрать";

// ---------------------------------------------------------------------------------------------------------------
// Addresses
// ---------------------------------------------------------------------------------------------------------------

/// A server address: the origin `https://host[:port]` (or `http://` on the home network), nothing else.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ServerAddr {
    https: bool,
    /// ASCII (punycode) host, lower case, IPv6 without brackets.
    host: String,
    /// The port when it is not the scheme's default.
    port: Option<u16>,
    ipv6: bool,
}

/// Why a typed address is not one the app connects to.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AddrError {
    #[error("{}", t!(
        "Впиши адрес сервера — например, hvatit.example.org.",
        "Enter the server address — for example, hvatit.example.org."
    ))]
    Empty,
    #[error("{}", t!(
        "Это не похоже на адрес сервера. Нужно так: hvatit.example.org или https://hvatit.example.org.",
        "That doesn't look like a server address. It should be like hvatit.example.org or https://hvatit.example.org."
    ))]
    Malformed,
    #[error("{}", t!(
        "Адрес сервера начинается с https:// (или с http:// — только для домашней сети).",
        "A server address starts with https:// (or http://, for a home network only)."
    ))]
    Scheme,
    #[error("{}", t!(
        "Незащищённое соединение (http://) — только для домашней сети. Для сервера в интернете нужен https://.",
        "An unencrypted connection (http://) is for a home network only. A server on the internet needs https://."
    ))]
    Insecure,
}

impl ServerAddr {
    /// Reads an address as typed or pasted: spaces around it, any case, with or without the scheme, a trailing
    /// slash or a whole link (its path, query and fragment are dropped: the server is the origin).
    pub fn parse(input: &str) -> Result<Self, AddrError> {
        let s = input.trim();
        if s.is_empty() {
            return Err(AddrError::Empty);
        }
        if s.chars().any(char::is_whitespace) {
            return Err(AddrError::Malformed);
        }
        let has_scheme = s.contains("://");
        let candidate = if has_scheme {
            s.to_string()
        } else {
            format!("https://{s}")
        };
        let url = url::Url::parse(&candidate).map_err(|_| AddrError::Malformed)?;
        let https = match url.scheme() {
            "https" => true,
            "http" => false,
            _ => return Err(AddrError::Scheme),
        };
        if !url.username().is_empty() || url.password().is_some() {
            return Err(AddrError::Malformed);
        }
        let (host, ipv6, home) = match url.host() {
            Some(url::Host::Domain(d)) => {
                let d = d.trim_end_matches('.').to_ascii_lowercase();
                if d.is_empty() || d.split('.').any(str::is_empty) {
                    return Err(AddrError::Malformed);
                }
                let home = home_name(&d);
                (d, false, home)
            }
            Some(url::Host::Ipv4(a)) => (a.to_string(), false, home_ip(IpAddr::V4(a))),
            Some(url::Host::Ipv6(a)) => (a.to_string(), true, home_ip(IpAddr::V6(a))),
            None => return Err(AddrError::Malformed),
        };
        // Without a scheme a home address is plain HTTP: no public certificate exists for it.
        let https = if has_scheme { https } else { !home };
        if !https && !home {
            return Err(AddrError::Insecure);
        }
        // `Url::port` is None for no port and for the parsed scheme's default; a typed port that is the default of
        // the scheme chosen here is dropped too («nas:80» is http://nas).
        let default_port = if https { 443 } else { 80 };
        let port = url.port().filter(|p| *p != default_port);
        Ok(Self {
            https,
            host,
            port,
            ipv6,
        })
    }

    /// `https://hvatit.siriusfrk.me`, `http://192.168.1.10:9090`, `http://[fd00::1]:9090`.
    pub fn url(&self) -> String {
        format!(
            "{}://{}",
            if self.https { "https" } else { "http" },
            self.authority()
        )
    }

    fn authority(&self) -> String {
        let host = if self.ipv6 {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        match self.port {
            Some(p) => format!("{host}:{p}"),
            None => host,
        }
    }

    /// The address as people read it: `hvatit.siriusfrk.me`, `хватит.рф`, `192.168.1.10:9090`; a domain that could
    /// pass for another one by its letters stays punycode ([`display_domain`]).
    pub fn host(&self) -> String {
        let host = if self.ipv6 {
            format!("[{}]", self.host)
        } else {
            display_domain(&self.host)
        };
        match self.port {
            Some(p) => format!("{host}:{p}"),
            None => host,
        }
    }

    /// Plain HTTP (allowed only on the home network): the login screen warns about it.
    pub fn insecure(&self) -> bool {
        !self.https
    }

    /// A short stable name of this server (8 hex digits of the SHA-256 of its URL): the Health sync ids of a
    /// server other than the build's own carry it, so two servers' meal ids never overwrite each other there.
    pub fn key(&self) -> String {
        key_of(&self.url())
    }

    /// Host and port for a TCP connection.
    fn socket(&self) -> (String, u16) {
        (
            self.host.clone(),
            self.port.unwrap_or(if self.https { 443 } else { 80 }),
        )
    }

    /// The home network (where `http://` is allowed with a warning).
    pub fn is_home(&self) -> bool {
        if self.ipv6 || self.host.parse::<Ipv4Addr>().is_ok() {
            return self.host.parse::<IpAddr>().is_ok_and(home_ip);
        }
        home_name(&self.host)
    }
}

impl std::fmt::Display for ServerAddr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.url())
    }
}

/// The short name of a server URL (see [`ServerAddr::key`]); a URL that does not parse is hashed as it is.
pub fn key_of(url: &str) -> String {
    let normal = ServerAddr::parse(url)
        .map(|a| a.url())
        .unwrap_or_else(|_| url.trim().trim_end_matches('/').to_string());
    let digest = Sha256::digest(normal.as_bytes());
    digest[..4].iter().map(|b| format!("{b:02x}")).collect()
}

/// Two server URLs name the same server (after normalisation).
pub fn same_server(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        ServerAddr::parse(s)
            .map(|a| a.url())
            .unwrap_or_else(|_| s.trim().trim_end_matches('/').to_ascii_lowercase())
    };
    norm(a) == norm(b)
}

// ---------------------------------------------------------------------------------------------------------------
// The home network: where plain `http://` is allowed (with a warning). The one list of it:
//
// - loopback: 127.0.0.0/8, ::1, `localhost` and `*.localhost` (RFC 6761);
// - private ranges: 10/8, 172.16/12, 192.168/16 (RFC 1918), IPv6 unique-local fc00::/7 (RFC 4193), and the
//   IPv4-mapped IPv6 forms of the IPv4 ones;
// - link-local: 169.254/16, fe80::/10;
// - names that never leave the home network: mDNS `*.local` (RFC 6762), `*.home.arpa` (RFC 8375), ICANN's
//   private-use `*.internal`, the routers' `*.lan`, and a name without a dot (`nas`, `homeserver`).
//
// Not the carrier-grade NAT range 100.64/10 (RFC 6598): it is the internet provider's network, plain HTTP there
// crosses it (Tailscale's addresses are in it too, but the app cannot tell the two apart).
// ---------------------------------------------------------------------------------------------------------------

/// The name suffixes of the home network (see the list above).
const HOME_SUFFIXES: [&str; 5] = [".localhost", ".local", ".lan", ".home.arpa", ".internal"];

/// A name of the home network (see the list above).
fn home_name(host: &str) -> bool {
    let h = host.trim_end_matches('.');
    !h.contains('.') || h == "localhost" || HOME_SUFFIXES.iter().any(|s| h.ends_with(s))
}

/// An address of the home network (see the list above).
fn home_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => home_v4(a),
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4_mapped() {
                return home_v4(v4);
            }
            let seg = a.segments();
            a == Ipv6Addr::LOCALHOST || (seg[0] & 0xfe00) == 0xfc00 || (seg[0] & 0xffc0) == 0xfe80
        }
    }
}

fn home_v4(a: Ipv4Addr) -> bool {
    a.is_loopback() || a.is_private() || a.is_link_local()
}

/// How a URL may be used (the login's issuer and endpoints, a page the server links to).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrlSafety {
    /// `https://`.
    Secure,
    /// Plain `http://` to the home network: allowed, with a warning.
    Home,
}

/// `https://` anywhere, `http://` only to the home network; [`AddrError::Insecure`] for plain HTTP to the internet,
/// [`AddrError::Scheme`] for any other scheme, [`AddrError::Malformed`] for what is not a URL with a host.
pub fn url_safety(raw: &str) -> Result<UrlSafety, AddrError> {
    let u = url::Url::parse(raw.trim()).map_err(|_| AddrError::Malformed)?;
    let home = match u.host() {
        Some(url::Host::Domain(d)) => home_name(&d.to_ascii_lowercase()),
        Some(url::Host::Ipv4(a)) => home_ip(IpAddr::V4(a)),
        Some(url::Host::Ipv6(a)) => home_ip(IpAddr::V6(a)),
        None => return Err(AddrError::Malformed),
    };
    match u.scheme() {
        "https" => Ok(UrlSafety::Secure),
        "http" if home => Ok(UrlSafety::Home),
        "http" => Err(AddrError::Insecure),
        _ => Err(AddrError::Scheme),
    }
}

/// A development server (`AUTH_MODE_OFF`: no login, every call is its one development user, whose diary everyone
/// shares) is used only on the home network — or by a debug build anywhere (a developer's test server).
pub fn dev_server_allowed(url: &str) -> bool {
    dev_allowed(url, cfg!(debug_assertions))
}

fn dev_allowed(url: &str, debug: bool) -> bool {
    debug || ServerAddr::parse(url).is_ok_and(|a| a.is_home())
}

/// What the login screen says when a development server is refused.
pub fn dev_server_refused() -> &'static str {
    t!(
        "Это сервер для разработки: на нём нет входа, и все, кто к нему подключится, \
         пишут в один общий дневник. Приложение подключается к такому серверу только в домашней сети.",
        "This is a development server: it has no sign-in, and everyone who connects to it \
         writes to one shared diary. The app connects to such a server only on a home network."
    )
}

// ---------------------------------------------------------------------------------------------------------------
// How a domain reads
// ---------------------------------------------------------------------------------------------------------------

/// Cyrillic letters that pass for Latin ones in a domain (the whole-script confusables browsers check for).
const LATIN_LOOKALIKES: &str = "асԁеһіјӏорԛѕԝхуъьҽпгѵѡ";

fn is_cyrillic(c: char) -> bool {
    ('\u{0400}'..='\u{052F}').contains(&c)
}

/// An ASCII (punycode) domain as people read it: its Unicode form only when every label is one a person can trust by
/// eye — Latin (ASCII) or Cyrillic letters with digits and hyphens, never both alphabets in one label, nothing of
/// another script; and a label all of Cyrillic letters that look Latin («аррӏе») only under a Cyrillic top-level
/// domain (`.рф`, `.рус`). Anything else stays punycode (`xn--…`), as browsers show it.
pub fn display_domain(ascii: &str) -> String {
    if !ascii.split('.').any(|l| l.starts_with("xn--")) {
        return ascii.to_string();
    }
    let (unicode, res) = idna::domain_to_unicode(ascii);
    if res.is_err() {
        return ascii.to_string();
    }
    let labels: Vec<&str> = unicode.split('.').collect();
    let cyrillic_tld = labels.last().is_some_and(|t| t.chars().any(is_cyrillic));
    let trusted = |label: &str| {
        let (mut latin, mut cyrillic) = (false, false);
        for c in label.chars() {
            if c.is_ascii_alphabetic() {
                latin = true;
            } else if is_cyrillic(c) {
                cyrillic = true;
            } else if !(c.is_ascii_digit() || c == '-') {
                return false;
            }
        }
        let looks_latin = cyrillic
            && label
                .chars()
                .all(|c| LATIN_LOOKALIKES.contains(c) || c.is_ascii_digit() || c == '-');
        !(latin && cyrillic) && !(looks_latin && !cyrillic_tld)
    };
    if labels.iter().all(|l| trusted(l)) {
        unicode
    } else {
        ascii.to_string()
    }
}

/// Bidi controls, zero-width and other invisible formatting characters.
fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{17B4}'
            | '\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFFB}'
    )
}

/// A text a server says about itself, made safe for the screen: control, bidi and other invisible characters
/// dropped, line breaks and runs of spaces as one space, at most `max` characters (the rest as «…»).
pub fn clean_text(s: &str, max: usize) -> String {
    let mut out = String::with_capacity(s.len().min(max * 4));
    let mut gap = false;
    for c in s.chars() {
        if c.is_whitespace() {
            gap = !out.is_empty();
        } else if !(c.is_control() || invisible(c)) {
            if gap {
                out.push(' ');
                gap = false;
            }
            out.push(c);
        }
    }
    if out.chars().count() <= max {
        return out;
    }
    let cut: String = out.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

// ---------------------------------------------------------------------------------------------------------------
// What a server says about itself
// ---------------------------------------------------------------------------------------------------------------

/// How a server identifies people (`AuthMode`; `UNSPECIFIED` from an older server means OIDC when its login is
/// enabled, and a development server without login otherwise).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    /// An OpenID Connect provider (Keycloak, Authentik, Zitadel…): authorization code + PKCE in the browser.
    #[default]
    Oidc,
    /// The server's own one-time invites and device sessions.
    Local,
    /// A development server: every call is its development user.
    Off,
}

impl AuthMode {
    /// From the proto's `AuthMode` and `GetAuthConfig.enabled`.
    pub fn from_pb(mode: i32, enabled: bool) -> Self {
        match pb::AuthMode::try_from(mode).unwrap_or(pb::AuthMode::Unspecified) {
            pb::AuthMode::Oidc => AuthMode::Oidc,
            pb::AuthMode::Local => AuthMode::Local,
            pb::AuthMode::Off => AuthMode::Off,
            pb::AuthMode::Unspecified if enabled => AuthMode::Oidc,
            pb::AuthMode::Unspecified => AuthMode::Off,
        }
    }

    /// «по приглашению», for «Вход: …».
    pub fn words(self) -> &'static str {
        match self {
            AuthMode::Oidc => t!(
                "через страницу входа в браузере",
                "through a sign-in page in the browser"
            ),
            AuthMode::Local => t!("по приглашению", "by invite"),
            AuthMode::Off => t!(
                "без входа — сервер для разработки",
                "no sign-in — a development server"
            ),
        }
    }
}

/// `GetServerInfo` as the app reads it: empty strings mean «not said» (older servers say nothing of it).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServerInfo {
    pub version: String,
    pub api_revision: i32,
    pub min_app_revision: i32,
    /// «Семейный дневник Ивановых»; "" = the server gave none.
    pub instance_name: String,
    /// «Anthropic (Claude)»: who recognises photos and texts (the consent screen names it).
    pub ai_provider: String,
    /// Who runs this server: the data controller of its privacy policy.
    pub operator_name: String,
    /// An e-mail or a URL; "" = none published.
    pub contact: String,
    pub privacy_url: String,
    pub support_url: String,
    pub telegram_bot: String,
    pub voice: bool,
    pub web_search: bool,
    /// WaterService's containers are there (ADR-0005); false = an older server, the app hides them.
    pub water_containers: bool,
    /// FeedbackService is there (ADR-0006); false = an older server: «Сообщить о проблеме» opens the support
    /// contact, no shake, no «Отзывы» for the admin.
    pub feedback: bool,
}

/// How long what a server says about itself may be on the screen (characters).
pub const MAX_NAME: usize = 60;
pub const MAX_PHRASE: usize = 120;

impl From<&pb::GetServerInfoResponse> for ServerInfo {
    fn from(r: &pb::GetServerInfoResponse) -> Self {
        let t = |s: &str| s.trim().to_string();
        Self {
            version: clean_text(&r.server_version, 40),
            api_revision: r.api_revision,
            min_app_revision: r.min_app_revision,
            instance_name: clean_text(&r.instance_name, MAX_NAME),
            ai_provider: clean_text(&r.ai_provider, MAX_PHRASE),
            operator_name: clean_text(&r.operator_name, MAX_PHRASE),
            contact: clean_text(&r.contact, MAX_PHRASE),
            privacy_url: t(&r.privacy_url),
            support_url: t(&r.support_url),
            telegram_bot: clean_text(&r.telegram_bot, MAX_NAME),
            voice: r.voice,
            web_search: r.web_search,
            water_containers: r.water_containers,
            feedback: r.feedback,
        }
    }
}

impl ServerInfo {
    /// The server no longer serves this app's protocol revision: the person must update the app.
    pub fn update_required(&self) -> bool {
        self.min_app_revision > crate::API_REVISION
    }

    /// The import from the Telegram bot exists here: the server names its bot, or it is older than ADR-0002 (API
    /// revision 1, which says nothing of a bot: every such server has one). A newer server without a bot (ADR-0002
    /// O8: the bot is optional) has no import key to give.
    pub fn telegram_import(&self) -> bool {
        self.api_revision < 2 || !self.telegram_bot.is_empty()
    }

    /// The name to show: the server's own, else the app's name («Хватит жрать» / «Stop Overeating»).
    pub fn display_name(&self) -> &str {
        if self.instance_name.is_empty() {
            crate::i18n::app_name()
        } else {
            &self.instance_name
        }
    }
}

/// What «Проверить» found: a compatible «Хватит жрать» server.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerProbe {
    pub addr: ServerAddr,
    pub info: ServerInfo,
    pub mode: AuthMode,
    /// OIDC: the provider's host («keycloak.example.org»), for «вход через …»; "" otherwise.
    pub issuer_host: String,
    /// OIDC over plain HTTP on the home network (allowed with the warning, as the server's own address).
    pub login_insecure: bool,
}

/// Why «Проверить» found no server the app can use, in words for the login screen.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProbeError {
    #[error("{0}")]
    Address(#[from] AddrError),
    /// No connection, or no answer in time.
    #[error("{}", if *home {
        t!(
            "Сервер не отвечает. Проверь адрес и что телефон в той же сети, что и сервер.",
            "The server isn't answering. Check the address and that your phone is on the same network as the server."
        )
    } else {
        t!(
            "Сервер не отвечает. Проверь адрес и интернет.",
            "The server isn't answering. Check the address and your connection."
        )
    })]
    Unreachable { home: bool },
    /// Something answered, but not a «Хватит жрать» server (another site, a proxy without HTTP/2 for gRPC).
    #[error("{}", t!(
        "Это не сервер «Хватит жрать»: по этому адресу отвечает что-то другое. Проверь адрес — или прокси, если он \
         не пропускает gRPC (HTTP/2).",
        "This isn't a Stop Overeating server: something else answers at this address. Check the address — or the \
         proxy, if it doesn't pass gRPC (HTTP/2)."
    ))]
    NotHvatit,
    /// TLS: a self-signed, expired or foreign certificate.
    #[error("{}", t!(
        "Сертификат сервера не прошёл проверку. Приложение доверяет только публичным центрам сертификации — \
         например, Let's Encrypt.",
        "The server's certificate didn't pass the check. The app trusts only public certificate authorities — \
         Let's Encrypt, for example."
    ))]
    Certificate,
    #[error("{}", t!(
        "Нужно обновить приложение: этот сервер его версию уже не обслуживает.",
        "Please update the app: this server no longer supports this version."
    ))]
    UpdateRequired,
    /// Its OIDC login goes over plain HTTP to the internet: codes and tokens would cross it in the clear.
    #[error("{}", t!(
        "Вход на этом сервере идёт без шифрования: сервис входа работает по http:// через интернет. Приложение к \
         такому серверу не подключается — нужен https://.",
        "This server's sign-in isn't encrypted: its sign-in service runs over http:// across the internet. The \
         app won't connect to such a server — it needs https://."
    ))]
    InsecureLogin,
    /// A development server (no login) out on the internet, in a release build ([`dev_server_allowed`]).
    #[error("{}", dev_server_refused())]
    DevServer,
    /// A «Хватит жрать» server answered with an error of its own (its Russian text).
    #[error("{0}")]
    Server(String),
}

/// One answer of the probe, sorted by what it says about the server.
#[derive(Debug, PartialEq)]
enum Seen {
    /// It is not the gRPC service of this app (an HTTP answer without grpc-status, another gRPC service).
    Foreign,
    Certificate,
    /// No answer in time.
    Timeout,
    /// The connection failed (refused, reset, no route, a protocol error before any HTTP answer).
    Transport,
    /// The server's own error, in its words.
    Server(String),
}

/// What a failed call of the probe means.
fn seen(st: &Status) -> Seen {
    let text = chain_text(st).to_lowercase();
    if st.code() == Code::Unimplemented
        || text.contains("grpc-status header missing")
        || text.contains("missing grpc-status")
        || text.contains("invalid content-type")
        || text.contains("unexpected content-type")
    {
        return Seen::Foreign;
    }
    if text.contains("certificate")
        || text.contains("unknownissuer")
        || text.contains("invalid peer")
    {
        return Seen::Certificate;
    }
    if st.code() == Code::DeadlineExceeded
        || (st.code() == Code::Cancelled && st.message() == "Timeout expired")
    {
        return Seen::Timeout;
    }
    if crate::api::is_human_status(st) {
        return Seen::Server(st.message().to_string());
    }
    Seen::Transport
}

/// The status's message and every error under it, for the classification above.
fn chain_text(st: &Status) -> String {
    let mut out = st.message().to_string();
    let mut src: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(st);
    let mut depth = 0;
    while let Some(e) = src {
        out.push_str(" | ");
        out.push_str(&e.to_string());
        src = e.source();
        depth += 1;
        if depth > 12 {
            break;
        }
    }
    out
}

/// The probe's verdict on two answers; `Ok(None)` = only a transport failure, decided by a TCP check. `debug`: a
/// debug build, which may use a development server anywhere ([`dev_server_allowed`]).
fn judge(
    addr: &ServerAddr,
    info: Result<pb::GetServerInfoResponse, Status>,
    auth: Result<pb::GetAuthConfigResponse, Status>,
    debug: bool,
) -> Result<Option<ServerProbe>, ProbeError> {
    match (info, auth) {
        (Ok(info), Ok(auth)) => {
            let typed = ServerInfo::from(&info);
            if typed.update_required() {
                return Err(ProbeError::UpdateRequired);
            }
            let from_config = AuthMode::from_pb(auth.mode, auth.enabled);
            // The config is what the login acts on; the info's copy only fills in for a server that sends no mode
            // in the config.
            let mode = if auth.mode != pb::AuthMode::Unspecified as i32 {
                from_config
            } else if info.auth_mode != pb::AuthMode::Unspecified as i32 {
                AuthMode::from_pb(info.auth_mode, auth.enabled)
            } else {
                from_config
            };
            let (mut issuer_host, mut login_insecure) = (String::new(), false);
            match mode {
                AuthMode::Oidc => {
                    // The login must be as safe as the server's own address: codes and tokens go there.
                    match url_safety(&auth.issuer) {
                        Ok(s) => login_insecure = s == UrlSafety::Home,
                        Err(AddrError::Insecure) => return Err(ProbeError::InsecureLogin),
                        Err(_) => {
                            return Err(ProbeError::Server(
                                t!(
                                    "Сервер не сообщил, где входить: у него не настроен сервис входа (OIDC_ISSUER).",
                                    "The server didn't say where to sign in: its sign-in service isn't set up (OIDC_ISSUER)."
                                )
                                .into(),
                            ));
                        }
                    }
                    issuer_host = url::Url::parse(auth.issuer.trim())
                        .ok()
                        .and_then(|u| u.host_str().map(display_domain))
                        .unwrap_or_default();
                }
                AuthMode::Off if !dev_allowed(&addr.url(), debug) => {
                    return Err(ProbeError::DevServer);
                }
                AuthMode::Off | AuthMode::Local => {}
            }
            Ok(Some(ServerProbe {
                addr: addr.clone(),
                info: typed,
                mode,
                issuer_host,
                login_insecure,
            }))
        }
        (info, auth) => {
            let one_answered = info.is_ok() || auth.is_ok();
            let failures: Vec<Seen> = [info.err(), auth.err()]
                .iter()
                .flatten()
                .map(seen)
                .collect();
            // An answer that is not ours wins over everything: something else lives at this address.
            if failures.contains(&Seen::Foreign) {
                return Err(ProbeError::NotHvatit);
            }
            if failures.contains(&Seen::Certificate) {
                return Err(ProbeError::Certificate);
            }
            if let Some(Seen::Server(m)) = failures.iter().find(|f| matches!(f, Seen::Server(_))) {
                return Err(ProbeError::Server(m.clone()));
            }
            // No answer in time, or the connection broke under one call while the other went through.
            if failures.contains(&Seen::Timeout) || one_answered {
                return Err(ProbeError::Unreachable {
                    home: addr.is_home(),
                });
            }
            Ok(None)
        }
    }
}

/// Asks the server at `addr` who it is (`GetServerInfo` + `GetAuthConfig`, without a token) within `timeout`.
/// `app_version` goes with GetServerInfo as in every session start («1.0.0 (42) ios»).
pub async fn probe(
    addr: &ServerAddr,
    app_version: &str,
    timeout: Duration,
) -> Result<ServerProbe, ProbeError> {
    let (addr, app_version) = (addr.clone(), app_version.to_string());
    on_rt(async move {
        let api = Api::new(&addr.url(), &app_version, None)
            .map_err(|_| ProbeError::Address(AddrError::Malformed))?;
        let info_req = pb::GetServerInfoRequest {
            app_version: app_version.clone(),
        };
        let (info, auth) = futures::join!(
            api.probe_call(timeout, info_req, |c, r| async move {
                c.auth().get_server_info(r).await
            }),
            api.probe_call(timeout, pb::GetAuthConfigRequest {}, |c, r| async move {
                c.auth().get_auth_config(r).await
            })
        );
        if let Err(st) = &info {
            log::info!(
                "server: probe of {}: GetServerInfo {:?} ({})",
                addr.host(),
                st.code(),
                chain_text(st)
            );
        }
        match judge(&addr, info, auth, cfg!(debug_assertions))? {
            Some(found) => Ok(found),
            None => {
                // The connection failed before any HTTP answer: a server that does not take TCP is down or not
                // there; one that does speaks something else than gRPC over HTTP/2.
                let (host, port) = addr.socket();
                let tcp = tokio::time::timeout(
                    TCP_CHECK_TIMEOUT,
                    tokio::net::TcpStream::connect((host.as_str(), port)),
                )
                .await;
                match tcp {
                    Ok(Ok(_)) => Err(ProbeError::NotHvatit),
                    _ => Err(ProbeError::Unreachable {
                        home: addr.is_home(),
                    }),
                }
            }
        }
    })
    .await
}

/// Why the server cannot be switched now (`Core::switch_server`).
#[derive(Debug, thiserror::Error)]
pub enum SwitchError {
    #[error("{}", t!(
        "Сначала выйди: сервер меняется только без входа.",
        "Sign out first: the server can only be changed while signed out."
    ))]
    SignedIn,
    #[error("{0}")]
    Api(#[from] crate::api::ApiError),
    #[error("{}", not_saved(.0))]
    Storage(#[from] std::io::Error),
}

// ---------------------------------------------------------------------------------------------------------------
// Invites and join links
// ---------------------------------------------------------------------------------------------------------------

/// Symbols of an invite code (Crockford base32: 60 bits).
pub const INVITE_SYMBOLS: usize = 12;

/// An invite code as typed: upper case, Crockford's aliases folded (O→0, I/L→1), spaces, dashes and anything
/// outside the alphabet dropped, a dash after every four symbols; at most 12 symbols (`K7QM-3XPV-9DNA`).
pub fn normalize_invite(raw: &str) -> String {
    let mut out = String::with_capacity(INVITE_SYMBOLS + 2);
    let mut n = 0;
    for c in raw.chars() {
        let c = match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        let ok = c.is_ascii_digit() || (c.is_ascii_uppercase() && c != 'U');
        if !ok || n == INVITE_SYMBOLS {
            continue;
        }
        if n > 0 && n % 4 == 0 {
            out.push('-');
        }
        out.push(c);
        n += 1;
    }
    out
}

/// A complete invite code: twelve symbols.
pub fn invite_complete(normalized: &str) -> bool {
    normalized.chars().filter(|c| *c != '-').count() == INVITE_SYMBOLS
}

/// A symbol of the codes (Crockford base32 with its aliases O, I, L; any case).
fn code_symbol(c: char) -> bool {
    c.is_ascii_alphanumeric() && !c.eq_ignore_ascii_case(&'u')
}

/// The code of `symbols` symbols (12: an invite, 8: the bot's import key) in a text as pasted or typed in one go:
///
/// 1. the `code=` of a link anywhere in it — a join link, the bot's `…/link?code=`, the app's own message with
///    the link (`Приглашение в «…»: https://…/join#code=…`);
/// 2. a code written as on the screens, groups of four joined by dashes (`K7QM-3XPV-9DNA`), inside a message;
/// 3. the whole text, when it is nothing but such symbols (at most `symbols` of them) with spaces and dashes.
///
/// None: no code in it — another link, a sentence, a longer string of symbols. Look-alike letters of another
/// alphabet are the caller's to fold first.
pub fn code_in_text(text: &str, symbols: usize) -> Option<String> {
    let count = |s: &str| s.chars().filter(|c| code_symbol(*c)).count();
    // 1. `code=` of a link.
    let mut rest = text;
    while let Some(i) = rest.find("code=") {
        let starts_param = i == 0 || rest[..i].ends_with(['?', '#', '&']);
        let after = &rest[i + "code=".len()..];
        if starts_param {
            let end = after
                .find(|c: char| c.is_whitespace() || !c.is_ascii() || "&#\"'<>()[]".contains(c))
                .unwrap_or(after.len());
            let value = crate::auth::dec(&after[..end]);
            let value = value
                .trim()
                .trim_end_matches(['.', ',', ';', ':', '!', '?']);
            if count(value) == symbols
                && value
                    .chars()
                    .all(|c| code_symbol(c) || c == '-' || c == ' ')
            {
                return Some(value.to_string());
            }
        }
        rest = after;
    }
    // 2. Groups of four with dashes, standing alone in the text.
    let groups = symbols / 4;
    let chars: Vec<char> = text.chars().collect();
    let width = groups * 5 - 1;
    if groups > 0 && symbols.is_multiple_of(4) && chars.len() >= width {
        for start in 0..=chars.len() - width {
            let window = &chars[start..start + width];
            let shaped = window.iter().enumerate().all(|(k, c)| {
                if k % 5 == 4 {
                    *c == '-'
                } else {
                    code_symbol(*c)
                }
            });
            let alone = |c: Option<&char>| c.is_none_or(|c| !(c.is_alphanumeric() || *c == '-'));
            if shaped
                && alone(start.checked_sub(1).and_then(|i| chars.get(i)))
                && alone(chars.get(start + width))
            {
                return Some(window.iter().collect());
            }
        }
    }
    // 3. The whole text is a code (or the start of one).
    let t = text.trim();
    let only_code = !t.is_empty()
        && t.chars()
            .all(|c| code_symbol(c) || c == '-' || c.is_whitespace());
    (only_code && count(t) <= symbols).then(|| t.to_string())
}

/// A join link: the server to connect to and the invite code to type in (never redeemed by itself).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JoinLink {
    /// The server as the link names it (the URL of `server=`, or the origin of an `https://…/join` link); the
    /// login screen validates and probes it.
    pub server: String,
    /// The code, normalised; "" when the link has none.
    pub code: String,
}

/// `ru.siriusfrk.hvatit:/join?server=<url>&code=<code>` (also `://join`), and `https://<server>/join#code=<code>`
/// (the code in the fragment never reaches a server log; `?code=` and a trailing slash are read too). None for
/// any other link.
pub fn parse_join(url: &str) -> Option<JoinLink> {
    let u = url.trim();
    let (before, query, fragment) = split_link(u);
    let scheme_end = before.find(':')?;
    let scheme = before[..scheme_end].to_ascii_lowercase();
    let rest = &before[scheme_end + 1..];
    let param = |key: &str| {
        find_param(query, key)
            .or_else(|| find_param(fragment, key))
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    if scheme == crate::URL_SCHEME {
        let path = rest.trim_start_matches('/').trim_end_matches('/');
        if path != "join" {
            return None;
        }
        return Some(JoinLink {
            server: param("server").unwrap_or_default(),
            code: param("code")
                .map(|c| normalize_invite(&c))
                .unwrap_or_default(),
        });
    }
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let after = rest.strip_prefix("//")?;
    let (authority, path) = match after.find('/') {
        Some(i) => (&after[..i], &after[i..]),
        None => (after, ""),
    };
    if authority.is_empty() || path.trim_end_matches('/') != "/join" {
        return None;
    }
    Some(JoinLink {
        server: format!("{scheme}://{authority}"),
        code: param("code")
            .map(|c| normalize_invite(&c))
            .unwrap_or_default(),
    })
}

/// What «Вставить» of «Свой сервер» takes from a pasted text: a join link anywhere in it (its server and code; the
/// app's own message `Приглашение в «…»: https://…/join#code=…` included), else the first web address in it, else
/// the text itself (an address typed by hand).
pub fn server_in_text(text: &str) -> JoinLink {
    let tokens: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || "«»\"'<>()[]".contains(c))
        .map(|t| t.trim_end_matches(['.', ',', ';', ':', '!', '?']))
        .filter(|t| !t.is_empty())
        .collect();
    if let Some(join) = tokens.iter().find_map(|t| parse_join(t)) {
        return join;
    }
    let server = tokens
        .iter()
        .find(|t| t.contains("://"))
        .map(|t| t.to_string())
        .unwrap_or_else(|| text.trim().to_string());
    JoinLink {
        server,
        code: String::new(),
    }
}

/// The app's own form of an invite (what the server's `/join` page puts on its button):
/// `ru.siriusfrk.hvatit:/join?server=<url>&code=<code>`.
pub fn app_join_link(server: &str, code: &str) -> String {
    format!(
        "{}:/join?server={}&code={}",
        crate::URL_SCHEME,
        crate::auth::enc(server.trim()),
        crate::auth::enc(&normalize_invite(code))
    )
}

/// `(before, query, fragment)` of a link: `a?b#c` → (`a`, `b`, `c`).
fn split_link(u: &str) -> (&str, &str, &str) {
    let (main, fragment) = u.split_once('#').unwrap_or((u, ""));
    let (before, query) = main.split_once('?').unwrap_or((main, ""));
    (before, query, fragment)
}

fn find_param(part: &str, key: &str) -> Option<String> {
    part.split('&').find_map(|kv| {
        kv.split_once('=')
            .filter(|(k, _)| *k == key)
            .map(|(_, v)| crate::auth::dec(v))
    })
}

/// The name of this device in the admin's list of sessions («iPhone», «Pixel 9 · Android 16»), from `app.info`.
fn not_saved(e: &std::io::Error) -> String {
    tf!("Сервер не запомнился: {e}", "Couldn't save the server: {e}")
}

pub fn device_name(info: &crate::platform::AppInfo) -> String {
    let model = info.device_model.trim();
    let os = info.os_version.trim();
    let name = match info.platform.as_str() {
        "ios" if model.starts_with("iPad") => "iPad".to_string(),
        "ios" => "iPhone".to_string(),
        "android" if !model.is_empty() => model.to_string(),
        "android" => "Android".to_string(),
        _ => t!("Компьютер", "Computer").to_string(),
    };
    match (info.platform.as_str(), os.is_empty()) {
        (_, true) => name,
        ("ios", false) if !os.to_ascii_lowercase().contains("ios") => format!("{name} · iOS {os}"),
        ("android", false) if !os.to_ascii_lowercase().contains("android") => {
            format!("{name} · Android {os}")
        }
        _ => format!("{name} · {os}"),
    }
}

#[cfg(test)]
mod tests;
