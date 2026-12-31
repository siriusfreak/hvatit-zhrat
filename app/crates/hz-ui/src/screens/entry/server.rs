//! «Свой сервер» (ADR-0002 O2, O3, O5): which server the app talks to and how the person picks another one.
//!
//! - [`ServerView`]: the server as every screen names it — S01's row («Сервер: hvatit.siriusfrk.me · Сменить», or
//!   the server's own name), the AI provider and the operator of S03, S32's «Сервер» row, S35's invites (local
//!   mode only).
//! - [`ServerStore`]: the sheet's state and the invite entry's (the login of a server in local mode): the address
//!   typed, what «Проверить» found (`AuthService.GetServerInfo` + `GetAuthConfig` through the core), «Подключиться»
//!   (the core moves there, only while signed out), the invite code and the name. What needs the core goes out as
//!   `Intent::Server(`[`ServerIntent`]`)`; the wiring answers with [`ServerStore::probed`],
//!   [`ServerStore::connected`], [`ServerStore::redeemed`].
//! - [`ServerSheet`]: the sheet itself — the address field (the e-mail keyboard: «.» and no capitals; «Вставить»
//!   takes a whole join link too), «Проверить», the card of the server found (its name and version, how one signs
//!   in there, who recognises the photos, who runs it, how to reach them), the warning of plain HTTP on the home
//!   network, the errors in plain Russian, «Подключиться», and the way back to the build's own server.
//!
//! A join link (`ru.siriusfrk.hvatit:/join?server=…&code=…`, `https://<server>/join#code=…`) opens the sheet with
//! the server filled in and checked at once, and keeps its code for the invite entry: nothing is redeemed by
//! itself.

use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use hz_core::{
    platform::KeyboardKind,
    server::{AuthMode, DEFAULT_INSTANCE_NAME, ProbeError, ServerAddr},
};

use crate::{
    components::{
        Btn, BtnKind, BtnSize, col,
        field::{FieldEvent, FieldNote, TextField},
        row,
        surface::{BannerKind, banner, card},
        text,
    },
    design::{BODY, CAPTION, CAPTION_M, H3, LABEL, Look, look},
    i18n,
    icons::{Ic, icon},
    keyboard::pinned_sheet,
    marks,
    shell::{Env, routes::Sheet},
    stores::{Backend, Intent, Toasts},
};

// ---------------------------------------------------------------------------------------------------------------
// The server as the screens name it
// ---------------------------------------------------------------------------------------------------------------

/// The server the app talks to (or one «Проверить» found), as the screens say it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServerView {
    /// `https://hvatit.siriusfrk.me`; "" = none chosen yet (a build without its own server).
    pub url: String,
    /// `hvatit.siriusfrk.me`, `192.168.1.10:9090`, `хватит.рф`: the address itself, the one thing a server cannot
    /// make up about itself — every screen that names the server shows it.
    pub host: String,
    /// The server's own name; "" = it gave none.
    pub instance: String,
    pub mode: AuthMode,
    /// OIDC: the provider's host («keycloak.example.org»).
    pub issuer_host: String,
    /// OIDC over plain HTTP on the home network (the same warning as an `http://` address).
    pub login_insecure: bool,
    /// Who recognises photos and texts, as the server says it: «Anthropic (Claude)», «OpenAI-совместимая модель
    /// (openrouter.ai)», «нет — тестовый режим без ИИ»; "" = not said (a server older than ADR-0002).
    pub ai_provider: String,
    /// Who runs the server; "" = not said.
    pub operator: String,
    /// An e-mail or a URL; "" = none published.
    pub contact: String,
    pub version: String,
    /// Plain HTTP on the home network.
    pub insecure: bool,
    /// The build's own server (`HZ_SERVER`).
    pub official: bool,
    /// The server has no Telegram bot (ADR-0002 O8): no import key, no «Переезд из Telegram».
    pub without_bot: bool,
}

/// The AI of S03 when a server names no provider (and is not the build's own).
fn unnamed_provider() -> &'static str {
    t!(
        "сервер не сообщил — спроси у того, кто его ведёт",
        "the server doesn't say; ask whoever runs it"
    )
}

/// The backend's own phrases for its AI (internal/config/describe.go) are Russian; in English they are said in
/// English. Only for the eyes: the consent is recorded for the server's words, whatever the screen shows. A name
/// the operator gave (`OPENAI_PROVIDER_NAME`) passes as it is.
pub fn provider_shown(p: &str) -> String {
    if i18n::current() == i18n::Locale::Ru {
        return p.to_string();
    }
    [
        ("нет — тестовый режим без ИИ", "none: test mode without AI"),
        ("OpenAI-совместимые модели", "OpenAI-compatible models"),
        ("OpenAI-совместимая модель", "OpenAI-compatible model"),
        (" на сервере оператора", " on the operator's server"),
        ("сервер оператора", "the operator's server"),
    ]
    .iter()
    .fold(p.to_string(), |s, (ru, en)| s.replace(ru, en))
}

/// What the build's own server runs on when it does not say (ADR A16).
const OFFICIAL_PROVIDER: &str = "Claude (Anthropic)";

impl ServerView {
    /// A server is chosen (a build without its own starts with none).
    pub fn chosen(&self) -> bool {
        !self.url.is_empty()
    }

    /// The server's name: its own, else the app's («Хватит жрать», «Stop Overeating»).
    pub fn name(&self) -> &str {
        match self.own_name() {
            Some(n) => n,
            None => i18n::app_name(),
        }
    }

    /// The server's own name, when it has one other than the app's («Семейный дневник Ивановых»).
    pub fn own_name(&self) -> Option<&str> {
        (!self.instance.is_empty() && self.instance != DEFAULT_INSTANCE_NAME)
            .then_some(self.instance.as_str())
    }

    /// Who recognises photos and texts: the server's words. A server older than ADR-0002 names nobody: the build's
    /// own server is the official one, whose AI is Claude (ADR A16); any other is said as what it is, unknown.
    pub fn provider(&self) -> Option<String> {
        if !self.ai_provider.is_empty() {
            Some(self.ai_provider.clone())
        } else if self.official {
            Some(OFFICIAL_PROVIDER.into())
        } else {
            None
        }
    }

    /// The server says nothing is recognised by an AI there (the backend's test mode: «нет — тестовый режим без
    /// ИИ»).
    pub fn no_ai(&self) -> bool {
        let p = self.ai_provider.trim().to_lowercase();
        p.starts_with("нет")
            || p.contains("без ии")
            || p.starts_with("none")
            || p.contains("without ai")
    }

    /// A provider that reads as a name inside the sentence («…и в Claude (Anthropic) уходят:»): Anthropic's, as on
    /// the official server; any other phrase of a server («OpenAI-совместимая модель (…)») goes on a line of its
    /// own ([`Self::provider_line`]).
    fn named_in_lead(&self) -> Option<String> {
        self.provider().filter(|p| {
            let p = p.to_lowercase();
            p == "claude (anthropic)" || p == "anthropic (claude)"
        })
    }

    /// The lead sentence of S03: «Чтобы посчитать калории, на сервер «Хватит жрать» и в Claude (Anthropic)
    /// уходят:», or (any other provider, named on the line under the list) «…на сервер «X» и через него к ИИ
    /// уходят:», or (no AI there) «…на сервер «X» уходят:».
    pub fn consent_lead(&self) -> String {
        let name = self.name();
        if let Some(p) = self.named_in_lead() {
            tf!(
                "Чтобы посчитать калории, на сервер «{name}» и в {p} уходят:",
                "To count calories, these go to “{name}” and {p}:"
            )
        } else if self.no_ai() {
            tf!(
                "Чтобы посчитать калории, на сервер «{name}» уходят:",
                "To count calories, these go to “{name}”:"
            )
        } else {
            tf!(
                "Чтобы посчитать калории, на сервер «{name}» и через него к ИИ уходят:",
                "To count calories, these go to “{name}” and on to an AI:"
            )
        }
    }

    /// The line of S03 under the list that names the AI as the server says it («Фото и тексты распознаёт:
    /// OpenAI-совместимая модель (openrouter.ai).»); None when the lead names it already.
    pub fn provider_line(&self) -> Option<String> {
        if self.named_in_lead().is_some() {
            return None;
        }
        let p = self
            .provider()
            .map(|p| provider_shown(&p))
            .unwrap_or_else(|| unnamed_provider().into());
        let p = p.trim_end_matches('.');
        Some(tf!(
            "Фото и тексты распознаёт: {p}.",
            "Photos and texts are read by: {p}."
        ))
    }

    /// «За твои данные отвечает тот, кто ведёт сервер: Иван Иванов.»; None when the server does not say.
    pub fn operator_line(&self) -> Option<String> {
        (!self.operator.is_empty()).then(|| {
            let who = self.operator.trim_end_matches('.');
            tf!(
                "За твои данные отвечает тот, кто ведёт сервер: {who}.",
                "Whoever runs the server is responsible for your data: {who}."
            )
        })
    }

    /// How one signs in there, for the card of «Свой сервер».
    pub fn sign_in_line(&self) -> String {
        match self.mode {
            AuthMode::Local => t!(
                "по приглашению от администратора",
                "with an invite from the admin"
            )
            .into(),
            AuthMode::Oidc if !self.issuer_host.is_empty() => {
                let host = &self.issuer_host;
                let mut s = tf!("через {host}", "through {host}");
                if self.login_insecure {
                    s.push_str(t!(" — без шифрования", " — unencrypted"));
                }
                s
            }
            AuthMode::Oidc => t!(
                "через страницу входа в браузере",
                "through a sign-in page in the browser"
            )
            .into(),
            AuthMode::Off => t!(
                "без входа — сервер для разработки",
                "no sign-in: a development server"
            )
            .into(),
        }
    }

    /// S32's row: «Семейный дневник · 192.168.1.10:9090 · вход по приглашению · без шифрования».
    pub fn settings_line(&self) -> String {
        let mut parts = vec![];
        if let Some(n) = self.own_name() {
            parts.push(n.to_string());
        }
        parts.push(self.host.clone());
        if self.mode == AuthMode::Local {
            parts.push(t!("вход по приглашению", "invite only").into());
        }
        if self.insecure || self.login_insecure {
            parts.push(t!("без шифрования", "unencrypted").into());
        }
        parts.join(" · ")
    }

    /// The same server (after normalisation).
    pub fn is(&self, url: &str) -> bool {
        self.chosen() && hz_core::server::same_server(&self.url, url)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The store
// ---------------------------------------------------------------------------------------------------------------

/// What the server screens ask of the core.
#[derive(Clone, Debug, PartialEq)]
pub enum ServerIntent {
    /// «Проверить»: who answers at `url` (normalised); `generation` drops an answer to an older check.
    Probe { url: String, generation: u64 },
    /// «Подключиться»: the core moves to `url` (only while signed out).
    Connect { url: String },
    /// The invite entry's «Войти»: `AuthService.RedeemInvite`.
    Redeem { code: String, name: String },
    /// S32 «Выйти и сменить»: sign out, then «Свой сервер» over S01.
    SignOutAndChange,
}

/// Why a server is no use, by what the sheet shows with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeFail {
    Unreachable,
    NotHvatit,
    Update,
    Certificate,
    /// Its login goes over plain HTTP to the internet.
    InsecureLogin,
    /// A development server out on the internet (a release build).
    DevServer,
    /// The server's own error.
    Server,
}

impl ProbeFail {
    pub fn of(e: &ProbeError) -> Self {
        match e {
            ProbeError::Unreachable { .. } | ProbeError::Address(_) => ProbeFail::Unreachable,
            ProbeError::NotHvatit => ProbeFail::NotHvatit,
            ProbeError::UpdateRequired => ProbeFail::Update,
            ProbeError::Certificate => ProbeFail::Certificate,
            ProbeError::InsecureLogin => ProbeFail::InsecureLogin,
            ProbeError::DevServer => ProbeFail::DevServer,
            ProbeError::Server(_) => ProbeFail::Server,
        }
    }

    fn icon(self) -> Ic {
        match self {
            ProbeFail::Unreachable => Ic::WifiOff,
            ProbeFail::NotHvatit => Ic::CircleX,
            ProbeFail::Update => Ic::TriangleAlert,
            ProbeFail::Certificate | ProbeFail::InsecureLogin => Ic::Lock,
            ProbeFail::DevServer => Ic::TriangleAlert,
            ProbeFail::Server => Ic::ChefHat,
        }
    }
}

/// What «Проверить» knows.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Probe {
    #[default]
    Idle,
    Checking,
    Found(ServerView),
    /// The address itself is wrong: said under the field.
    Invalid(String),
    /// No server the app can use there: a banner under the field.
    Failed(ProbeFail, String),
}

/// The invite entry's «Войти».
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Redeem {
    #[default]
    Idle,
    Busy,
    /// Said under the code.
    Failed(String),
}

/// What the sheets act on.
#[derive(Clone, Debug, PartialEq)]
pub enum ServerEvent {
    /// The core is on this server now (or it already was).
    Connected(ServerView),
    /// The invite opened the account.
    Redeemed,
}

pub struct ServerStore {
    /// What is in the address field.
    pub input: String,
    pub probe: Probe,
    /// «Подключиться» is on its way.
    pub connecting: bool,
    /// The invite code a join link brought: the invite entry opens with it once the server is the one.
    pub join_code: Option<String>,
    /// The invite entry: the code as typed (normalised) and the name.
    pub code: String,
    pub name: String,
    pub redeem: Redeem,
    /// «Свой сервер» is to open over S01 once the login is on screen (S32 «Выйти и сменить»).
    pub want_sheet: bool,
    /// The build's own server (`HZ_SERVER`; "" = none): the sheet offers the way back to it.
    pub default_url: String,
    generation: u64,
    backend: Rc<dyn Backend>,
    _toasts: Entity<Toasts>,
}

impl EventEmitter<ServerEvent> for ServerStore {}

impl ServerStore {
    pub fn new(backend: Rc<dyn Backend>, toasts: Entity<Toasts>) -> Self {
        Self {
            input: String::new(),
            probe: Probe::Idle,
            connecting: false,
            join_code: None,
            code: String::new(),
            name: String::new(),
            redeem: Redeem::Idle,
            want_sheet: false,
            default_url: hz_core::DEFAULT_SERVER.trim().to_string(),
            generation: 0,
            backend,
            _toasts: toasts,
        }
    }

    /// «Свой сервер» opens over S01 when the login is there (the sign-out of S32 «Выйти и сменить» is on its way).
    pub fn ask_sheet(&mut self, cx: &mut Context<Self>) {
        self.reset(cx);
        self.want_sheet = true;
        cx.notify();
    }

    /// Whether the sheet was asked for (once).
    pub fn take_sheet(&mut self) -> bool {
        std::mem::take(&mut self.want_sheet)
    }

    /// A join link to the server the app is on: its code into the invite entry.
    pub fn open_code(&mut self, code: &str, cx: &mut Context<Self>) {
        self.code = code.to_string();
        self.join_code = (!code.is_empty()).then(|| code.to_string());
        self.redeem = Redeem::Idle;
        cx.notify();
    }

    /// Back to the start (a gallery screen, a sign-in).
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.input.clear();
        self.probe = Probe::Idle;
        self.connecting = false;
        self.join_code = None;
        self.code.clear();
        self.name.clear();
        self.redeem = Redeem::Idle;
        self.want_sheet = false;
        self.generation += 1;
        cx.notify();
    }

    /// A join link: its server in the field (checked at once: who the server is, read-only), its code kept for the
    /// invite entry.
    pub fn open_join(&mut self, server: &str, code: &str, cx: &mut Context<Self>) {
        self.input = server.trim().to_string();
        self.join_code = (!code.is_empty()).then(|| code.to_string());
        if !code.is_empty() {
            self.code = code.to_string();
            self.redeem = Redeem::Idle;
        }
        self.probe = Probe::Idle;
        cx.notify();
        if !self.input.is_empty() {
            self.check(cx);
        }
    }

    /// The field changed: a result found for another address no longer stands.
    pub fn set_input(&mut self, s: &str, cx: &mut Context<Self>) {
        if s == self.input {
            return;
        }
        self.input = s.to_string();
        if !matches!(self.probe, Probe::Idle) {
            self.probe = Probe::Idle;
            self.generation += 1;
        }
        cx.notify();
    }

    /// «Проверить».
    pub fn check(&mut self, cx: &mut Context<Self>) {
        match ServerAddr::parse(&self.input) {
            Err(e) => {
                self.probe = Probe::Invalid(e.to_string());
                cx.notify();
            }
            Ok(addr) => {
                self.generation += 1;
                self.probe = Probe::Checking;
                cx.notify();
                self.backend.send(
                    Intent::Server(ServerIntent::Probe {
                        url: addr.url(),
                        generation: self.generation,
                    }),
                    cx,
                );
            }
        }
    }

    /// The answer of check `generation` (an older one is dropped).
    pub fn probed(
        &mut self,
        generation: u64,
        result: Result<ServerView, (ProbeFail, String)>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation || self.probe != Probe::Checking {
            return;
        }
        self.probe = match result {
            Ok(v) => Probe::Found(v),
            Err((kind, message)) => Probe::Failed(kind, message),
        };
        cx.notify();
    }

    /// «Подключиться»: the server found becomes the app's (`current` is the one it talks to now: nothing to do
    /// when it is the same).
    pub fn connect(&mut self, current: &ServerView, cx: &mut Context<Self>) {
        let Probe::Found(found) = self.probe.clone() else {
            return;
        };
        if self.connecting {
            return;
        }
        if current.is(&found.url) {
            self.done(found, cx);
            return;
        }
        self.connecting = true;
        cx.notify();
        self.backend.send(
            Intent::Server(ServerIntent::Connect {
                url: found.url.clone(),
            }),
            cx,
        );
    }

    /// The core moved (or could not).
    pub fn connected(&mut self, result: Result<ServerView, String>, cx: &mut Context<Self>) {
        self.connecting = false;
        match result {
            Ok(v) => self.done(v, cx),
            Err(message) => {
                self.probe = Probe::Failed(ProbeFail::Server, message);
                cx.notify();
            }
        }
    }

    fn done(&mut self, v: ServerView, cx: &mut Context<Self>) {
        self.input.clear();
        self.probe = Probe::Idle;
        // A code is only of use to a server that signs in by invites.
        if v.mode != AuthMode::Local {
            self.join_code = None;
            self.code.clear();
        }
        cx.emit(ServerEvent::Connected(v));
        cx.notify();
    }

    /// The code as typed (normalised by the field).
    pub fn set_code(&mut self, code: &str, cx: &mut Context<Self>) {
        if code != self.code {
            self.code = code.to_string();
            if matches!(self.redeem, Redeem::Failed(_)) {
                self.redeem = Redeem::Idle;
            }
            cx.notify();
        }
    }

    pub fn set_name(&mut self, name: &str, cx: &mut Context<Self>) {
        if name != self.name {
            self.name = name.to_string();
            cx.notify();
        }
    }

    pub fn can_redeem(&self) -> bool {
        hz_core::server::invite_complete(&self.code) && self.redeem != Redeem::Busy
    }

    /// The invite entry's «Войти».
    pub fn redeem(&mut self, cx: &mut Context<Self>) {
        if !self.can_redeem() {
            return;
        }
        self.redeem = Redeem::Busy;
        cx.notify();
        self.backend.send(
            Intent::Server(ServerIntent::Redeem {
                code: self.code.clone(),
                name: self.name.trim().to_string(),
            }),
            cx,
        );
    }

    /// `RedeemInvite` answered: in (the session moves the gate), or why not.
    pub fn redeemed(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        match result {
            Ok(()) => {
                self.redeem = Redeem::Idle;
                self.code.clear();
                self.name.clear();
                self.join_code = None;
                cx.emit(ServerEvent::Redeemed);
            }
            Err(m) => self.redeem = Redeem::Failed(m),
        }
        cx.notify();
    }
}

/// What a refused invite says when the server gave no words of its own.
pub fn invite_refused() -> &'static str {
    t!(
        "Приглашение не подошло: код неверный, уже использован, отозван или устарел. Попроси у администратора \
         новое.",
        "That invite didn't work: the code is wrong, already used, revoked or expired. Ask the admin for a new one."
    )
}

/// What a failed `RedeemInvite` says under the code: the server's own words for a refused code and for too many
/// attempts (it knows its lifetimes and its window), else ours.
pub fn redeem_message(e: &hz_core::api::ApiError) -> String {
    use hz_core::{api::Code, pb::Reason};
    let refused = matches!(e.reason, Reason::LinkCodeInvalid) || e.code == Code::NotFound;
    let limited = matches!(e.reason, Reason::Limit) || e.code == Code::ResourceExhausted;
    match e.server_message() {
        Some(m) if refused || limited => m.to_string(),
        _ if refused => invite_refused().into(),
        _ if limited => t!(
            "Слишком много неверных кодов — подожди 15\u{00A0}минут и попробуй снова.",
            "Too many wrong codes. Wait 15\u{00A0}minutes and try again."
        )
        .into(),
        _ => e.message.clone(),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The sheet
// ---------------------------------------------------------------------------------------------------------------

/// «Свой сервер»: the address, «Проверить», the server found or why not, «Подключиться».
pub struct ServerSheet {
    env: Env,
    store: Entity<ServerStore>,
    field: Entity<TextField>,
    _subs: Vec<Subscription>,
}

impl ServerSheet {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = env.stores.server.clone();
        let (input, invalid) = {
            let s = store.read(cx);
            let invalid = match &s.probe {
                Probe::Invalid(m) => Some(m.clone()),
                _ => None,
            };
            (s.input.clone(), invalid)
        };
        let paste_store = store.clone();
        let field = cx.new(|cx| {
            let mut f = TextField::new("hvatit.example.org", KeyboardKind::Email, window, cx)
                .with_trailing(move |l, _window, cx| {
                    let store = paste_store.clone();
                    let field = cx.entity().downgrade();
                    let paste = Btn::new("server-paste", BtnKind::Tint, BtnSize::S)
                        .icon(Ic::ClipboardPaste)
                        .mark("server-paste")
                        .on_click(move |_, window, cx| {
                            let text = cx
                                .read_from_clipboard()
                                .and_then(|i| i.text())
                                .unwrap_or_default();
                            let text = text.trim().to_string();
                            if text.is_empty() {
                                return;
                            }
                            // A join link anywhere in it (the admin's message too): its server here, its code for
                            // the invite entry; else the first web address in it.
                            let j = hz_core::server::server_in_text(&text);
                            let (server, code) = (j.server, j.code);
                            let _ = field.update(cx, |f, cx| f.set_value(&server, window, cx));
                            store.update(cx, |s, cx| {
                                if code.is_empty() {
                                    s.set_input(&server, cx);
                                } else {
                                    s.open_join(&server, &code, cx);
                                }
                            });
                        });
                    if l.large_text() {
                        paste.a11y(t!("Вставить", "Paste")).into_any_element()
                    } else {
                        paste.label(t!("Вставить", "Paste")).into_any_element()
                    }
                });
            if !input.is_empty() {
                f.set_value(&input, window, cx);
            }
            // The sheet opens on what the store knows (a check refused the address already).
            if let Some(m) = invalid {
                f.set_note(FieldNote::Error(m.into()), cx);
            }
            f
        });
        let subs = vec![
            cx.observe_in(&store, window, |this, store, window, cx| {
                let (input, note) = {
                    let s = store.read(cx);
                    let note = match &s.probe {
                        Probe::Invalid(m) => FieldNote::Error(m.clone().into()),
                        _ => FieldNote::None,
                    };
                    (s.input.clone(), note)
                };
                this.field.update(cx, |f, cx| {
                    // A join link filled the store while the sheet is open.
                    if f.value(cx).trim() != input.trim() {
                        f.set_value(&input, window, cx);
                    }
                    f.set_note(note, cx);
                });
                cx.notify();
            }),
            cx.subscribe(&field, |this, _, ev: &FieldEvent, cx| match ev {
                FieldEvent::Changed(v) => this.store.update(cx, |s, cx| s.set_input(v, cx)),
                FieldEvent::Submit(_) => this.store.update(cx, |s, cx| s.check(cx)),
            }),
            // On the server: the sheet goes; an invite that came with a join link opens the invite entry.
            cx.subscribe(&store, |this, store, ev: &ServerEvent, cx| {
                if let ServerEvent::Connected(v) = ev {
                    let code = store.read(cx).join_code.is_some();
                    let next = (v.mode == AuthMode::Local && code).then_some(Sheet::Redeem);
                    this.env.nav.update(cx, |n, cx| match next {
                        Some(s) => n.open_sheet(s, cx),
                        None => n.close_sheet(cx),
                    });
                }
            }),
        ];
        Self {
            env,
            store,
            field,
            _subs: subs,
        }
    }
}

/// One line of the card: an icon, what it is, and the server's words.
fn fact(l: &Look, ic: Ic, what: &str, value: &str) -> gpui::Div {
    let p = l.p;
    row()
        .items_start()
        .gap(px(12.))
        .child(div().pt(px(2.)).child(icon(ic, 18., p.ink2)))
        .child(
            col()
                .flex_1()
                .min_w_0()
                .child(text(l, CAPTION, p.ink3, what.to_string()))
                .child(text(l, BODY, p.ink, value.to_string())),
        )
}

/// The card of a server «Проверить» found.
pub fn server_card(l: &Look, v: &ServerView) -> gpui::Stateful<gpui::Div> {
    let p = l.p;
    let mut head = vec![v.host.clone()];
    if !v.version.is_empty() {
        head.push(tf!("версия {}", "version {}", v.version));
    }
    let mut facts = col()
        .gap(px(12.))
        .child(fact(l, Ic::LogIn, t!("Вход", "Sign-in"), &v.sign_in_line()))
        .child(fact(
            l,
            Ic::ScanEye,
            t!("Фото и тексты распознаёт", "Photos and texts are read by"),
            &v.provider()
                .map(|p| provider_shown(&p))
                .unwrap_or_else(|| t!("сервер не сообщил", "the server doesn't say").into()),
        ));
    if !v.operator.is_empty() {
        facts = facts.child(fact(
            l,
            Ic::Users,
            t!("Сервер ведёт", "Run by"),
            &v.operator,
        ));
    }
    if !v.contact.is_empty() {
        facts = facts.child(fact(
            l,
            Ic::MessageCircle,
            t!("Связь", "Contact"),
            &v.contact,
        ));
    }
    card(l)
        .id("server-card")
        .relative()
        .p(px(16.))
        .gap(px(14.))
        .child(
            col()
                .gap(px(2.))
                .child(
                    row()
                        .gap(px(8.))
                        .child(icon(Ic::CircleCheck, 20., p.good_ink))
                        .child(text(l, H3, p.ink, v.name().to_string()).flex_1()),
                )
                .child(text(l, CAPTION, p.ink3, head.join(" · "))),
        )
        .child(facts)
        .child(marks::mark("server-card"))
}

/// The warning of plain HTTP (allowed on the home network only): the server's address, or (`login`) its
/// sign-in service.
pub fn insecure_banner(l: &Look, login: bool) -> gpui::Stateful<gpui::Div> {
    let (id, text) = if login {
        (
            "server-login-insecure",
            t!(
                "Только для домашней сети: сервис входа работает по http:// без шифрования, вход идёт открытым \
                 текстом.",
                "Home network only: the sign-in service runs on unencrypted http://, so the sign-in goes in plain text."
            ),
        )
    } else {
        (
            "server-insecure",
            t!(
                "Только для домашней сети: адрес http:// без шифрования, вход и фото идут открытым текстом.",
                "Home network only: an unencrypted http:// address, so the sign-in and photos go in plain text."
            ),
        )
    };
    banner(
        l,
        id,
        BannerKind::Attention,
        Ic::TriangleAlert,
        Some(t!("Незащищённое соединение", "Insecure connection")),
        text,
        None,
    )
    .relative()
    .child(marks::mark(id))
}

/// A development server (no login): what connecting to it means, before «Подключиться без входа».
pub fn dev_banner(l: &Look) -> gpui::Stateful<gpui::Div> {
    banner(
        l,
        "server-dev",
        BannerKind::Error,
        Ic::TriangleAlert,
        Some(t!("Сервер без входа", "A server without sign-in")),
        t!(
            "Это сервер для разработки: пароля нет, и все, кто к нему подключится, пишут в один общий дневник. Не \
             записывай туда ничего личного.",
            "This is a development server: no password, and everyone who connects writes into one shared diary. \
             Keep anything personal out of it."
        ),
        None,
    )
    .relative()
    .child(marks::mark("server-dev"))
}

impl Render for ServerSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let current = self.env.stores.session.read(cx).server.clone();
        let (probe, connecting) = {
            let s = self.store.read(cx);
            (s.probe.clone(), s.connecting)
        };
        let checking = probe == Probe::Checking;
        let store = self.store.clone();

        let name = i18n::app_name();
        let mut body = col().gap(px(12.)).child(text(
            &l,
            BODY,
            p.ink2,
            tf!(
                "Адрес даёт тот, кто развернул сервер «Хватит жрать»: например, hvatit.example.org — или \
                 192.168.1.10 в домашней сети.",
                "Whoever set up the {name} server gives you the address: for example hvatit.example.org, or \
                 192.168.1.10 on a home network."
            ),
        ));
        if current.chosen() {
            body = body.child(text(
                &l,
                CAPTION,
                p.ink3,
                tf!("Сейчас: {}", "Now: {}", current.host),
            ));
        }
        body = body
            .child(text(&l, LABEL, p.ink2, t!("Адрес сервера", "Server address")).mt(px(2.)))
            .child(marks::marked("server-field", self.field.clone()));

        // What to press stays in view under whatever the server said.
        let mut action = col().gap(px(8.)).pt(px(12.)).pb(px(8.));
        match &probe {
            Probe::Found(found) => {
                body = body.child(server_card(&l, found));
                if found.insecure {
                    body = body.child(insecure_banner(&l, false));
                }
                if found.login_insecure {
                    body = body.child(insecure_banner(&l, true));
                }
                let dev = found.mode == AuthMode::Off;
                if dev {
                    body = body.child(dev_banner(&l));
                }
                let same = current.is(&found.url);
                // A development server is connected to only with the words on the button: no login, one diary.
                let label = match (same, dev) {
                    (true, _) => t!("Остаться на нём", "Stay on it"),
                    (false, true) => t!("Подключиться без входа", "Connect without sign-in"),
                    (false, false) => t!("Подключиться", "Connect"),
                };
                let session = self.env.stores.session.clone();
                action = action.child(
                    Btn::new("server-connect", BtnKind::Primary, BtnSize::M)
                        .label(label)
                        .icon(Ic::LogIn)
                        .block()
                        .busy(connecting)
                        .mark("server-connect")
                        .on_click(move |_, _, cx| {
                            let current = session.read(cx).server.clone();
                            store.update(cx, |s, cx| s.connect(&current, cx));
                        }),
                );
            }
            _ => {
                if let Probe::Failed(kind, message) = &probe {
                    body = body.child(
                        banner(
                            &l,
                            "server-error",
                            BannerKind::Error,
                            kind.icon(),
                            None,
                            message,
                            None,
                        )
                        .relative()
                        .child(marks::mark("server-error")),
                    );
                }
                action = action.child(
                    Btn::new("server-check", BtnKind::Secondary, BtnSize::M)
                        .label(t!("Проверить", "Check"))
                        .block()
                        .busy(checking)
                        .mark("server-check")
                        .on_click(move |_, _, cx| store.update(cx, |s, cx| s.check(cx))),
                );
            }
        }

        // Back to the build's own server, when the app is elsewhere (and that is not what was just found).
        let default = self.store.read(cx).default_url.clone();
        let found_default = matches!(&probe, Probe::Found(f) if f.is(&default));
        if !default.is_empty()
            && !current.is(&default)
            && !found_default
            && let Ok(addr) = ServerAddr::parse(&default)
        {
            let store = self.store.clone();
            let host = addr.host();
            action = action.child(
                row().justify_center().child(
                    Btn::new("server-default", BtnKind::Tertiary, BtnSize::M)
                        .label(tf!("Вернуться на {host}", "Back to {host}"))
                        .mark("server-default")
                        .on_click(move |_, _, cx| {
                            store.update(cx, |s, cx| {
                                s.set_input(&host, cx);
                                s.check(cx);
                            })
                        }),
                ),
            );
        }
        pinned_sheet(&l, "server-body", None, body, action, window, cx)
    }
}

/// S01's row under the main button: «Сервер: hvatit.siriusfrk.me · Сменить». Always the address, never the
/// server's own name: a name is what the server says about itself (and any server can call itself anything), the
/// address is where the app really goes. The name is in the note under the row.
pub fn server_row(l: &Look, server: &ServerView, env: &Env) -> AnyElement {
    let p = l.p;
    let nav = env.nav.clone();
    let change = div()
        .id("login-server")
        .relative()
        .flex_none()
        .py(px(13.))
        .my(px(-13.))
        .cursor_pointer()
        .role(Role::Button)
        .aria_label(SharedString::from(tf!(
            "Сервер: {}. Сменить",
            "Server: {}. Change",
            server.host
        )))
        .child(text(l, CAPTION_M, p.accent_ink, t!("Сменить", "Change")))
        .child(marks::mark("login-server"))
        .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.open_sheet(Sheet::Server, cx)));
    row()
        .justify_center()
        .flex_wrap()
        .gap(px(4.))
        .px(px(12.))
        .child(
            text(
                l,
                CAPTION,
                p.ink3,
                tf!("Сервер: {}", "Server: {}", server.host),
            )
            .text_center()
            .when(server.insecure || server.login_insecure, |d| {
                d.text_color(p.warn_ink)
            }),
        )
        .child(text(l, CAPTION, p.ink3, "·").flex_none())
        .child(change)
        .into_any_element()
}

/// Copies `s` and says so (the admin's «Скопировать код»).
pub fn copy_to_clipboard(s: &str, toasts: &Entity<Toasts>, what: &str, cx: &mut gpui::App) {
    cx.write_to_clipboard(ClipboardItem::new_string(s.to_string()));
    let what = what.to_string();
    toasts.update(cx, |t, cx| {
        t.info(Ic::Copy, what, None, cx);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};

    fn official() -> ServerView {
        ServerView {
            url: "https://hvatit.siriusfrk.me".into(),
            host: "hvatit.siriusfrk.me".into(),
            official: true,
            ..Default::default()
        }
    }

    /// As the backend describes an OpenAI-compatible model (internal/config/describe.go).
    fn family() -> ServerView {
        ServerView {
            url: "http://192.168.1.10:9090".into(),
            host: "192.168.1.10:9090".into(),
            instance: "Семейный дневник Ивановых".into(),
            mode: AuthMode::Local,
            ai_provider: "OpenAI-совместимая модель (openrouter.ai)".into(),
            operator: "Иван Иванов".into(),
            insecure: true,
            ..Default::default()
        }
    }

    #[test]
    fn the_server_reads_as_its_address_and_its_name() {
        with_locale(Locale::Ru, the_server_reads_as_its_address_and_its_name_ru)
    }

    fn the_server_reads_as_its_address_and_its_name_ru() {
        assert_eq!(official().own_name(), None);
        assert_eq!(official().name(), "Хватит жрать");
        let named = ServerView {
            instance: "Хватит жрать".into(),
            ..official()
        };
        assert_eq!(named.own_name(), None, "the app's own name is no news");
        assert_eq!(family().own_name(), Some("Семейный дневник Ивановых"));
        assert_eq!(
            family().settings_line(),
            "Семейный дневник Ивановых · 192.168.1.10:9090 · вход по приглашению · без шифрования"
        );
        assert_eq!(official().settings_line(), "hvatit.siriusfrk.me");
        // A server that calls itself by another server's address still shows its own.
        let spoof = ServerView {
            instance: "hvatit.siriusfrk.me".into(),
            host: "evil.example".into(),
            url: "https://evil.example".into(),
            ..Default::default()
        };
        assert!(spoof.settings_line().contains("evil.example"));
        assert!(official().is("https://hvatit.siriusfrk.me/"));
        assert!(!ServerView::default().is(""));
        assert!(!ServerView::default().chosen());
    }

    #[test]
    fn the_consent_names_who_gets_the_photos() {
        with_locale(Locale::Ru, the_consent_names_who_gets_the_photos_ru)
    }

    fn the_consent_names_who_gets_the_photos_ru() {
        // The official server before it said its provider: Claude, as ADR A16 says, in the sentence of the board.
        assert_eq!(
            official().consent_lead(),
            "Чтобы посчитать калории, на сервер «Хватит жрать» и в Claude (Anthropic) уходят:"
        );
        assert_eq!(official().provider_line(), None);
        assert_eq!(official().operator_line(), None);
        // …and once it says it.
        let said = ServerView {
            ai_provider: "Anthropic (Claude)".into(),
            ..official()
        };
        assert_eq!(
            said.consent_lead(),
            "Чтобы посчитать калории, на сервер «Хватит жрать» и в Anthropic (Claude) уходят:"
        );
        // Every phrase the backend sends reads as Russian: the sentence names the AI, the line under it says which.
        for (provider, line) in [
            (
                "OpenAI-совместимая модель (openrouter.ai)",
                "Фото и тексты распознаёт: OpenAI-совместимая модель (openrouter.ai).",
            ),
            (
                "OpenAI-совместимые модели (api.openai.com, сервер оператора)",
                "Фото и тексты распознаёт: OpenAI-совместимые модели (api.openai.com, сервер оператора).",
            ),
            (
                "OpenAI-совместимая модель (сервер оператора)",
                "Фото и тексты распознаёт: OpenAI-совместимая модель (сервер оператора).",
            ),
        ] {
            let v = ServerView {
                ai_provider: provider.into(),
                ..family()
            };
            assert_eq!(
                v.consent_lead(),
                "Чтобы посчитать калории, на сервер «Семейный дневник Ивановых» и через него к ИИ уходят:"
            );
            assert_eq!(v.provider_line().as_deref(), Some(line));
        }
        // The backend's test mode: no AI at all.
        let fake = ServerView {
            ai_provider: "нет — тестовый режим без ИИ".into(),
            ..family()
        };
        assert!(fake.no_ai());
        assert_eq!(
            fake.consent_lead(),
            "Чтобы посчитать калории, на сервер «Семейный дневник Ивановых» уходят:"
        );
        assert_eq!(
            fake.provider_line().as_deref(),
            Some("Фото и тексты распознаёт: нет — тестовый режим без ИИ.")
        );
        assert_eq!(
            family().operator_line().unwrap(),
            "За твои данные отвечает тот, кто ведёт сервер: Иван Иванов."
        );
        // Another server that names nobody: never Claude by guess.
        let silent = ServerView {
            ai_provider: String::new(),
            ..family()
        };
        assert!(!silent.consent_lead().contains("Claude"));
        assert!(
            silent
                .provider_line()
                .unwrap()
                .contains("сервер не сообщил")
        );
    }

    #[test]
    fn how_one_signs_in_there() {
        with_locale(Locale::Ru, how_one_signs_in_there_ru)
    }

    fn how_one_signs_in_there_ru() {
        assert_eq!(family().sign_in_line(), "по приглашению от администратора");
        let kc = ServerView {
            mode: AuthMode::Oidc,
            issuer_host: "keycloak.example.org".into(),
            ..family()
        };
        assert_eq!(kc.sign_in_line(), "через keycloak.example.org");
        let lan = ServerView {
            issuer_host: "keycloak.lan".into(),
            login_insecure: true,
            insecure: false,
            ..kc
        };
        assert_eq!(lan.sign_in_line(), "через keycloak.lan — без шифрования");
        assert!(lan.settings_line().ends_with("без шифрования"));
        let dev = ServerView {
            mode: AuthMode::Off,
            ..family()
        };
        assert!(dev.sign_in_line().contains("для разработки"));
    }

    #[test]
    fn invite_errors_in_plain_words() {
        with_locale(Locale::Ru, invite_errors_in_plain_words_ru)
    }

    fn invite_errors_in_plain_words_ru() {
        use hz_core::{api::ApiError, api::Code, pb::Reason};
        // The server's own words win: it knows its lifetimes and its window.
        let theirs = "Слишком много неверных кодов. Подождите 15 минут и попробуйте снова.";
        let many = ApiError::new(Code::ResourceExhausted, theirs).with_reason(Reason::Limit);
        assert_eq!(redeem_message(&many), theirs);
        let refused = "Приглашение не подошло: код неверный, уже использован, отозван или устарел.";
        let used = ApiError::new(Code::NotFound, refused).with_reason(Reason::LinkCodeInvalid);
        assert_eq!(redeem_message(&used), refused);
        // Without them (a proxy's English, nothing at all), ours: no lifetime the app cannot know, «отозван»
        // included, the real window.
        let bare = |code: Code, detail: &str| ApiError {
            code,
            reason: Reason::Unspecified,
            message: hz_core::api::default_message(code).into(),
            detail: detail.into(),
            details: vec![],
            human: false,
        };
        let ours = redeem_message(&bare(Code::NotFound, "not found"));
        assert_eq!(ours, invite_refused());
        assert!(ours.contains("отозван") && !ours.contains("7"));
        assert!(redeem_message(&bare(Code::ResourceExhausted, "slow down")).contains("15"));
        let other = ApiError::new(Code::Unavailable, "Нет связи с сервером.");
        assert_eq!(redeem_message(&other), "Нет связи с сервером.");
        assert_eq!(
            ProbeFail::of(&ProbeError::Unreachable { home: true }),
            ProbeFail::Unreachable
        );
        assert_eq!(ProbeFail::of(&ProbeError::NotHvatit), ProbeFail::NotHvatit);
        assert_eq!(
            ProbeFail::of(&ProbeError::InsecureLogin),
            ProbeFail::InsecureLogin
        );
        assert_eq!(ProbeFail::of(&ProbeError::DevServer), ProbeFail::DevServer);
    }

    #[test]
    fn the_server_in_english() {
        with_locale(Locale::En, || {
            assert_eq!(official().name(), "Stop Overeating");
            assert_eq!(
                official().consent_lead(),
                "To count calories, these go to “Stop Overeating” and Claude (Anthropic):"
            );
            assert_eq!(
                family().settings_line(),
                "Семейный дневник Ивановых · 192.168.1.10:9090 · invite only · unencrypted"
            );
            // The backend's Russian phrases read as English; the server's own name stays its own.
            assert_eq!(
                family().provider_line().as_deref(),
                Some("Photos and texts are read by: OpenAI-compatible model (openrouter.ai).")
            );
            let fake = ServerView {
                ai_provider: "нет — тестовый режим без ИИ".into(),
                ..family()
            };
            assert!(fake.no_ai());
            assert_eq!(
                fake.provider_line().as_deref(),
                Some("Photos and texts are read by: none: test mode without AI.")
            );
            assert_eq!(
                provider_shown("OpenAI-совместимая модель на сервере оператора (llm.lan)"),
                "OpenAI-compatible model on the operator's server (llm.lan)"
            );
            assert_eq!(family().sign_in_line(), "with an invite from the admin");
            assert!(!invite_refused().chars().any(|c| matches!(c, 'а'..='я')));
            for v in [
                official(),
                family(),
                ServerView {
                    mode: AuthMode::Off,
                    ..family()
                },
            ] {
                for s in [v.consent_lead(), v.sign_in_line(), v.settings_line()] {
                    let s = s.replace(v.name(), "");
                    assert!(
                        !s.chars().any(|c| matches!(c, 'а'..='я' | 'А'..='Я')),
                        "{s}"
                    );
                }
            }
        });
    }
}
