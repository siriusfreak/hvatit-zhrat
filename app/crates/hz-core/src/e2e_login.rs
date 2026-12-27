//! **e2e runs only** (cargo feature `e2e-login`: off by default, refused in release builds): an [`AuthBrowser`]
//! that signs a test account in to Keycloak without a browser.
//!
//! The core builds the authorization URL as for any login (its own PKCE verifier and `state`, `Login::start`);
//! this "browser" opens it with a cookie store, finds Keycloak's login form, sends it back the way a browser
//! would (every field of the form, the username and password of `HZ_E2E_USER` / `HZ_E2E_PASS`), follows
//! Keycloak's redirects and stops at the one to the app's redirect URI, which it returns: `Login::finish`
//! checks its `state` and redeems the code with the verifier as after a real browser. An SSO session that
//! already exists goes straight back the same way. A page that is not the redirect (a wrong password, a required
//! action, a second factor) is an error that names what Keycloak wanted, never the credentials.
//!
//! The credentials are read from the environment when a login starts, kept only for that request and never
//! logged or stored (the port of the review scripts' `login.py`).

use std::time::Duration;

use futures::future::BoxFuture;
use reqwest::{StatusCode, Url, header::LOCATION, redirect::Policy};

use crate::platform::{AuthBrowser, ErrorCode, PResult, PlatformError};

#[cfg(not(debug_assertions))]
compile_error!(
    "hz-core's `e2e-login` signs in with a password from the environment: it exists for the e2e runs of debug \
     builds and is never part of a release build"
);

/// The test account's Keycloak username.
pub const USER_VAR: &str = "HZ_E2E_USER";
/// Its password.
pub const PASS_VAR: &str = "HZ_E2E_PASS";
/// Keycloak's own redirects between the authorization URL, the form and the way back.
const MAX_HOPS: usize = 10;
const TIMEOUT: Duration = Duration::from_secs(30);

/// Answers `auth.start` by submitting Keycloak's login form with the credentials of the environment.
pub struct FormLoginBrowser {
    redirect_uri: String,
}

impl FormLoginBrowser {
    /// `redirect_uri` is the one registered for this shell (the desktop's loopback, the phones' scheme): the
    /// login stops at Keycloak's redirect to it instead of following it.
    pub fn new(redirect_uri: impl Into<String>) -> Self {
        Self {
            redirect_uri: redirect_uri.into(),
        }
    }

    /// Both variables are set (the shell picks this browser only then).
    pub fn credentials_present() -> bool {
        Credentials::from_env().is_ok()
    }
}

impl AuthBrowser for FormLoginBrowser {
    fn redirect_uri(&self) -> String {
        self.redirect_uri.clone()
    }

    fn start(&self, url: String) -> BoxFuture<'static, PResult<String>> {
        let redirect_uri = self.redirect_uri.clone();
        Box::pin(crate::rt::on_rt(async move {
            let creds = Credentials::from_env()?;
            submit_login(&url, &redirect_uri, &creds).await
        }))
    }
}

/// The test account; Debug never shows the password.
struct Credentials {
    user: String,
    pass: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

impl Credentials {
    fn from_env() -> PResult<Self> {
        let get = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        match (get(USER_VAR), get(PASS_VAR)) {
            (Some(user), Some(pass)) => Ok(Self { user, pass }),
            _ => Err(PlatformError::new(
                ErrorCode::Unavailable,
                format!("для входа без браузера нужны {USER_VAR} и {PASS_VAR}"),
            )),
        }
    }
}

fn net(e: reqwest::Error) -> PlatformError {
    // reqwest's errors name the URL; it carries no secret (the form goes in the body).
    PlatformError::new(ErrorCode::Unavailable, format!("нет связи с Keycloak: {e}"))
}

/// Where one request ended up.
#[derive(Debug, PartialEq)]
enum Hop {
    /// Keycloak sent the browser back to the app: this URL carries `code` and `state` (or `error`).
    Back(String),
    /// A page to read.
    Page { url: Url, html: String },
}

/// The login itself: the authorization URL, its form, the redirect back.
async fn submit_login(url: &str, redirect_uri: &str, creds: &Credentials) -> PResult<String> {
    crate::api::install_crypto();
    let client = reqwest::Client::builder()
        .use_rustls_tls()
        .cookie_store(true)
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(TIMEOUT)
        .user_agent(format!("hvatit-e2e/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| PlatformError::internal(format!("HTTP-клиент не создаётся: {e}")))?;
    let start = Url::parse(url)
        .map_err(|e| PlatformError::new(ErrorCode::InvalidArgs, format!("адрес входа: {e}")))?;
    let (page_url, html) = match follow(&client, client.get(start), redirect_uri).await? {
        // An SSO session of this cookie jar already: straight back.
        Hop::Back(to) => return Ok(to),
        Hop::Page { url, html } => (url, html),
    };
    let Some(mut form) = LoginForm::find(&html, &page_url) else {
        return Err(PlatformError::new(
            ErrorCode::Internal,
            format!(
                "на странице Keycloak нет формы входа ({})",
                page_title(&html).unwrap_or_default()
            ),
        ));
    };
    form.set("username", &creds.user);
    form.set("password", &creds.pass);
    let req = client.post(form.action.clone()).form(&form.fields);
    match follow(&client, req, redirect_uri).await? {
        Hop::Back(to) => Ok(to),
        Hop::Page { url, html } => {
            let feedback = feedback(&html);
            let what = if LoginForm::find(&html, &url).is_some() {
                "Keycloak не принял логин или пароль"
            } else {
                "Keycloak просит ещё шаг (обязательное действие или второй фактор)"
            };
            Err(PlatformError::new(
                ErrorCode::Denied,
                match feedback {
                    Some(f) => format!("{what}: {f}"),
                    None => what.to_string(),
                },
            ))
        }
    }
}

/// Sends `first`, then follows Keycloak's redirects (GET) until a page or the redirect to the app.
async fn follow(
    client: &reqwest::Client,
    first: reqwest::RequestBuilder,
    redirect_uri: &str,
) -> PResult<Hop> {
    let mut resp = first.send().await.map_err(net)?;
    for _ in 0..MAX_HOPS {
        let status = resp.status();
        if status.is_redirection() {
            let location = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
                .ok_or_else(|| {
                    PlatformError::internal(format!("Keycloak ответил {status} без адреса"))
                })?;
            if returns_to(&location, redirect_uri) {
                return Ok(Hop::Back(location));
            }
            let next = resp.url().join(&location).map_err(|e| {
                PlatformError::internal(format!("Keycloak прислал непонятный адрес: {e}"))
            })?;
            if returns_to(next.as_str(), redirect_uri) {
                return Ok(Hop::Back(next.to_string()));
            }
            resp = client.get(next).send().await.map_err(net)?;
            continue;
        }
        if status != StatusCode::OK {
            let code = if status.is_server_error() {
                ErrorCode::Unavailable
            } else {
                ErrorCode::Internal
            };
            return Err(PlatformError::new(
                code,
                format!("Keycloak ответил {status}"),
            ));
        }
        let url = resp.url().clone();
        let html = resp.text().await.map_err(net)?;
        return Ok(Hop::Page { url, html });
    }
    Err(PlatformError::internal(
        "Keycloak водит по кругу: слишком много перенаправлений",
    ))
}

/// `location` is the redirect URI itself, with a query or a fragment.
fn returns_to(location: &str, redirect_uri: &str) -> bool {
    location
        .strip_prefix(redirect_uri)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('?') || rest.starts_with('#'))
}

// ---------------------------------------------------------------------------------------------------------------
// The page
// ---------------------------------------------------------------------------------------------------------------

/// Keycloak's login form: where it goes and what a browser would send.
#[derive(Debug, PartialEq)]
struct LoginForm {
    action: Url,
    /// In document order; a browser sends every named field it has.
    fields: Vec<(String, String)>,
}

impl LoginForm {
    /// The form `kc-form-login` (else the first form that posts to `login-actions`), with its fields.
    fn find(html: &str, page: &Url) -> Option<Self> {
        let tags = tags(html);
        let is_login = |t: &Tag| {
            t.name == "form"
                && (t.attr("id") == Some("kc-form-login")
                    || t.attr("action")
                        .is_some_and(|a| a.contains("login-actions")))
        };
        let start = tags
            .iter()
            .position(|t| t.name == "form" && t.attr("id") == Some("kc-form-login"))
            .or_else(|| tags.iter().position(is_login))?;
        let action = page.join(tags[start].attr("action")?).ok()?;
        let mut fields = Vec::new();
        for t in &tags[start + 1..] {
            match t.name.as_str() {
                "/form" | "form" => break,
                "input" => {
                    let Some(name) = t.attr("name").filter(|n| !n.is_empty()) else {
                        continue;
                    };
                    let kind = t.attr("type").unwrap_or("text").to_ascii_lowercase();
                    // A browser sends checkboxes and radios only when checked, and a button only when it was the
                    // one pressed (none here: the form goes as the submit of Enter would send it).
                    let skipped = match kind.as_str() {
                        "checkbox" | "radio" => t.attr("checked").is_none(),
                        "submit" | "button" | "image" | "reset" | "file" => true,
                        _ => false,
                    };
                    if !skipped {
                        fields.push((name.to_string(), t.attr("value").unwrap_or("").to_string()));
                    }
                }
                _ => {}
            }
        }
        Some(Self { action, fields })
    }

    /// Fills `name` (added when the page had no such field).
    fn set(&mut self, name: &str, value: &str) {
        match self.fields.iter_mut().find(|(n, _)| n == name) {
            Some((_, v)) => *v = value.to_string(),
            None => self.fields.push((name.to_string(), value.to_string())),
        }
    }
}

/// One start (or end, `/form`) tag and its attributes, values unescaped.
#[derive(Debug, PartialEq)]
struct Tag {
    name: String,
    attrs: Vec<(String, Option<String>)>,
}

impl Tag {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_deref().unwrap_or(""))
    }
}

/// The tags of a page in order. Comments are skipped, and so is what scripts and styles hold (their text is not
/// markup).
fn tags(html: &str) -> Vec<Tag> {
    let b = html.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(off) = html[i..].find('<') {
        i += off;
        if html[i..].starts_with("<!--") {
            i = html[i..].find("-->").map_or(b.len(), |e| i + e + 3);
            continue;
        }
        let close = b.get(i + 1) == Some(&b'/');
        let name_at = i + 1 + usize::from(close);
        let name_len = html[name_at..]
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == b'-')
            .count();
        if name_len == 0 {
            i += 1;
            continue;
        }
        let name = html[name_at..name_at + name_len].to_ascii_lowercase();
        let (attrs, end) = attributes(html, name_at + name_len);
        i = end;
        if close {
            out.push(Tag {
                name: format!("/{name}"),
                attrs: vec![],
            });
            continue;
        }
        if name == "script" || name == "style" {
            let lower = html[i..].to_ascii_lowercase();
            i = lower.find(&format!("</{name}")).map_or(b.len(), |e| i + e);
        }
        out.push(Tag { name, attrs });
    }
    out
}

/// The attributes from `i` to the tag's `>`; returns them and the index after the `>`.
fn attributes(html: &str, mut i: usize) -> (Vec<(String, Option<String>)>, usize) {
    let b = html.as_bytes();
    let mut attrs = Vec::new();
    loop {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        if i >= b.len() {
            return (attrs, b.len());
        }
        if b[i] == b'>' {
            return (attrs, i + 1);
        }
        let start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        let name = html[start..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if b.get(i) != Some(&b'=') {
            if !name.is_empty() {
                attrs.push((name, None));
            } else {
                i += 1;
            }
            continue;
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = match b.get(i) {
            Some(&q) if q == b'"' || q == b'\'' => {
                let from = i + 1;
                let to = html[from..].find(q as char).map_or(b.len(), |e| from + e);
                i = (to + 1).min(b.len());
                &html[from..to]
            }
            _ => {
                let from = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1;
                }
                &html[from..i]
            }
        };
        attrs.push((name, Some(unescape(value))));
    }
}

/// HTML character references (the named ones Keycloak's templates write, and numeric ones).
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(semi) = rest[1..].find(';').map(|e| e + 1).filter(|e| *e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..semi];
        let ch = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The page's `<title>` text, for an error that says where the login stopped.
fn page_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let open = lower.find("<title")?;
    let from = open + lower[open..].find('>')? + 1;
    let to = from + lower[from..].find("</title")?;
    let t = text_of(&html[from..to]);
    (!t.is_empty()).then_some(t)
}

/// Keycloak's message on a page that stopped the login («Invalid username or password.»): the text of the
/// element `input-error*` or `kc-feedback-text`, when there is one.
fn feedback(html: &str) -> Option<String> {
    for marker in [
        "id=\"input-error",
        "kc-feedback-text",
        "pf-v5-c-alert__title",
    ] {
        for (at, _) in html.match_indices(marker) {
            let Some(from) = html[at..].find('>').map(|e| at + e + 1) else {
                continue;
            };
            let Some(to) = html[from..].find('<').map(|e| from + e) else {
                continue;
            };
            let t = text_of(&html[from..to]);
            if !t.is_empty() {
                return Some(t);
            }
        }
    }
    None
}

fn text_of(s: &str) -> String {
    unescape(s).split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead as _, BufReader, Read as _, Write as _},
        net::TcpListener,
        sync::{Arc, Mutex},
    };

    use super::*;

    /// The shape of Keycloak 26's login page (pf-v5 theme), trimmed.
    const PAGE: &str = r#"<!DOCTYPE html>
<html class="layout-pf"><head><title>Sign in to Keycloak</title>
<script type="module">const s = "<form id='kc-form-login' action='/evil'>";</script>
<style>.x::before { content: "<input name='evil'>"; }</style></head>
<body><!-- <form id="kc-form-login" action="/commented"> -->
<form id="kc-form-login" class="pf-v5-c-form" onsubmit="login.disabled = true; return true;"
      action="https://kc.example/auth/realms/master/login-actions/authenticate?session_code=abc&amp;execution=e1&amp;client_id=hvatit&amp;tab_id=t1" method="post" novalidate="novalidate">
  <input id="username" name="username" value="" type="text" autocomplete="username" autofocus aria-invalid=""/>
  <input id="password" name="password" value="" type="password"
         autocomplete="current-password" aria-invalid=""/>
  <button class="pf-v5-c-button" type="button" aria-label="Show password" id="password-show-password"></button>
  <input type="checkbox" id="rememberMe" name="rememberMe">
  <input type="hidden" id="id-hidden-input" name="credentialId" />
  <input type=hidden name=extra value=a&#x26;b>
  <button class="pf-v5-c-button pf-m-primary" name="login" id="kc-login" type="submit">Sign In</button>
</form>
<form id="other" action="/x"><input name="later" value="1"></form>
</body></html>"#;

    fn page_url() -> Url {
        Url::parse("https://kc.example/auth/realms/master/protocol/openid-connect/auth?x=1")
            .unwrap()
    }

    #[test]
    fn the_form_of_keycloaks_page() {
        let f = LoginForm::find(PAGE, &page_url()).expect("the form");
        assert_eq!(
            f.action.as_str(),
            "https://kc.example/auth/realms/master/login-actions/authenticate?session_code=abc&execution=e1&client_id=hvatit&tab_id=t1"
        );
        let names: Vec<&str> = f.fields.iter().map(|(n, _)| n.as_str()).collect();
        // Not the script's or the style's or the comment's, no unchecked box, no button, nothing of another form.
        assert_eq!(names, ["username", "password", "credentialId", "extra"]);
        assert_eq!(f.fields[3].1, "a&b");
    }

    #[test]
    fn a_relative_action_joins_the_page() {
        let html = r#"<form action="../login-actions/authenticate?a=1&amp;b=2"><input name="username"></form>"#;
        let page = Url::parse("https://kc.example/auth/realms/master/protocol/x").unwrap();
        let f = LoginForm::find(html, &page).unwrap();
        assert_eq!(
            f.action.as_str(),
            "https://kc.example/auth/realms/master/login-actions/authenticate?a=1&b=2"
        );
    }

    #[test]
    fn no_login_form_on_other_pages() {
        let html = r#"<html><head><title>Update password</title></head><form id="kc-passwd-update-form" action="/update"><input name="password-new"></form></html>"#;
        assert_eq!(LoginForm::find(html, &page_url()), None);
        assert_eq!(page_title(html).as_deref(), Some("Update password"));
    }

    #[test]
    fn set_fills_or_adds() {
        let mut f = LoginForm::find(PAGE, &page_url()).unwrap();
        f.set("username", "review");
        f.set("password", "p&ss");
        f.set("totp", "1");
        assert_eq!(f.fields[0], ("username".into(), "review".into()));
        assert_eq!(f.fields[1], ("password".into(), "p&ss".into()));
        assert_eq!(f.fields.last().unwrap(), &("totp".into(), "1".into()));
    }

    #[test]
    fn entities() {
        assert_eq!(
            unescape("a&amp;b&lt;c&gt;&quot;&#39;&#x41;&#66;"),
            "a&b<c>\"'AB"
        );
        assert_eq!(unescape("AT&T &unknown; & x&"), "AT&T &unknown; & x&");
        assert_eq!(unescape("&#xZZ; &#;"), "&#xZZ; &#;");
    }

    #[test]
    fn the_redirect_back_is_recognised() {
        let r = "http://127.0.0.1:33420/callback";
        assert!(returns_to(
            "http://127.0.0.1:33420/callback?code=1&state=2",
            r
        ));
        assert!(returns_to("http://127.0.0.1:33420/callback", r));
        assert!(returns_to("http://127.0.0.1:33420/callback#code=1", r));
        assert!(!returns_to("http://127.0.0.1:33420/callbackx?code=1", r));
        assert!(!returns_to("https://kc.example/auth/realms/master/x", r));
        assert!(returns_to(
            "ru.siriusfrk.hvatit:/oauth2/callback?code=1",
            "ru.siriusfrk.hvatit:/oauth2/callback"
        ));
    }

    #[test]
    fn keycloaks_feedback() {
        // pf-v5: the empty container of the field comes first, its message inside.
        let html = r#"<div id="input-error-container-username">
            <span id="input-error" class="pf-v5-c-helper-text__item-text" aria-live="polite">
            Invalid username or password.</span></div>"#;
        assert_eq!(
            feedback(html).as_deref(),
            Some("Invalid username or password.")
        );
        assert_eq!(feedback("<p>nothing</p>"), None);
    }

    #[test]
    fn credentials_never_show_the_password() {
        let c = Credentials {
            user: "review".into(),
            pass: "s3cret".into(),
        };
        assert!(!format!("{c:?}").contains("s3cret"));
    }

    /// One HTTP/1.1 request as the fake Keycloak sees it.
    #[derive(Clone, Debug)]
    struct Seen {
        line: String,
        cookie: Option<String>,
        body: String,
    }

    /// A Keycloak in miniature on a local port: the authorization URL sets a session cookie and shows the form;
    /// the form's POST wants the cookie and `user`/`pass`, then redirects (once more through Keycloak) to the app.
    /// `sso`: the authorization URL redirects straight back (an existing session).
    fn fake_keycloak(sso: bool) -> (String, Arc<Mutex<Vec<Seen>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (log, base2) = (seen.clone(), base.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let (mut cookie, mut len) = (None, 0usize);
                loop {
                    let mut h = String::new();
                    reader.read_line(&mut h).unwrap();
                    let h = h.trim_end().to_string();
                    if h.is_empty() {
                        break;
                    }
                    let (k, v) = h.split_once(':').unwrap();
                    match k.to_ascii_lowercase().as_str() {
                        "cookie" => cookie = Some(v.trim().to_string()),
                        "content-length" => len = v.trim().parse().unwrap(),
                        _ => {}
                    }
                }
                let mut body = vec![0u8; len];
                reader.read_exact(&mut body).unwrap();
                let body = String::from_utf8(body).unwrap();
                log.lock().unwrap().push(Seen {
                    line: line.trim_end().to_string(),
                    cookie: cookie.clone(),
                    body: body.clone(),
                });
                let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                let resp = if path.starts_with("/auth?") && sso {
                    "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:33420/callback?state=s1&code=sso\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                } else if path.starts_with("/auth?") {
                    let page = format!(
                        r#"<form id="kc-form-login" action="{base2}/authenticate?session_code=c&amp;tab_id=t" method="post"><input name="username" value=""><input type="password" name="password"><input type="hidden" name="credentialId"></form>"#
                    );
                    format!(
                        "HTTP/1.1 200 OK\r\nSet-Cookie: AUTH_SESSION_ID=abc; Path=/\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                        page.len()
                    )
                } else if path.starts_with("/authenticate?session_code=c&tab_id=t")
                    && cookie.as_deref() == Some("AUTH_SESSION_ID=abc")
                    && body == "username=review&password=p%26ss%3D1&credentialId="
                {
                    "HTTP/1.1 302 Found\r\nLocation: /after\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
                } else if path == "/after" {
                    "HTTP/1.1 303 See Other\r\nLocation: http://127.0.0.1:33420/callback?state=s1&session_state=x&code=c0de\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
                } else {
                    let page = r#"<form id="kc-form-login" action="/authenticate"><input name="username"></form><span id="input-error">Invalid username or password.</span>"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                        page.len()
                    )
                };
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        (base, seen)
    }

    fn creds(pass: &str) -> Credentials {
        Credentials {
            user: "review".into(),
            pass: pass.into(),
        }
    }

    #[test]
    fn submits_the_form_with_the_cookie_and_stops_at_the_redirect_back() {
        let (base, seen) = fake_keycloak(false);
        let back = crate::rt::block_on(async move {
            submit_login(
                &format!("{base}/auth?client_id=hvatit&state=s1"),
                "http://127.0.0.1:33420/callback",
                &creds("p&ss=1"),
            )
            .await
        })
        .unwrap();
        assert_eq!(
            back,
            "http://127.0.0.1:33420/callback?state=s1&session_state=x&code=c0de"
        );
        let seen = seen.lock().unwrap().clone();
        let lines: Vec<&str> = seen.iter().map(|s| s.line.as_str()).collect();
        assert_eq!(
            lines,
            [
                "GET /auth?client_id=hvatit&state=s1 HTTP/1.1",
                "POST /authenticate?session_code=c&tab_id=t HTTP/1.1",
                "GET /after HTTP/1.1"
            ]
        );
        assert_eq!(seen[1].cookie.as_deref(), Some("AUTH_SESSION_ID=abc"));
        // The redirect back never reaches the (absent) loopback listener.
        assert!(seen.iter().all(|s| !s.line.contains("callback")));
        assert!(seen[0].body.is_empty());
    }

    #[test]
    fn an_sso_session_goes_straight_back() {
        let (base, seen) = fake_keycloak(true);
        let back = crate::rt::block_on(async move {
            submit_login(
                &format!("{base}/auth?state=s1"),
                "http://127.0.0.1:33420/callback",
                &creds("x"),
            )
            .await
        })
        .unwrap();
        assert_eq!(back, "http://127.0.0.1:33420/callback?state=s1&code=sso");
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_wrong_password_is_denied_with_keycloaks_words() {
        let (base, _) = fake_keycloak(false);
        let err = crate::rt::block_on(async move {
            submit_login(
                &format!("{base}/auth?state=s1"),
                "http://127.0.0.1:33420/callback",
                &creds("wrong"),
            )
            .await
        })
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::Denied);
        assert_eq!(
            err.message,
            "Keycloak не принял логин или пароль: Invalid username or password."
        );
        assert!(!err.message.contains("wrong"));
    }

    #[test]
    fn the_browser_reads_the_environment_at_start() {
        // Not set in the test environment: the login says what is missing instead of trying.
        if Credentials::from_env().is_ok() {
            return;
        }
        let b = FormLoginBrowser::new("http://127.0.0.1:33420/callback");
        assert_eq!(b.redirect_uri(), "http://127.0.0.1:33420/callback");
        let err =
            futures::executor::block_on(b.start("http://127.0.0.1:9/auth".into())).unwrap_err();
        assert_eq!(err.code, ErrorCode::Unavailable);
        assert!(err.message.contains(USER_VAR) && err.message.contains(PASS_VAR));
    }
}
