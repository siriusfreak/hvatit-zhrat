//! The mock's servers (ADR-0002): the official one, a family's server in local mode on the internet and on the
//! home network, and the answers «Проверить», «Подключиться» and the invite entry get from them; [`stage`] puts
//! the login, «Свой сервер» and the consent where the gallery shows them.
//!
//! What «Проверить» finds by the address typed: `hvatit.siriusfrk.me` → the official server; a home address
//! (`192.168.…`, `nas`, `*.local`) → the family's server over plain HTTP, `devbox.lan` → a development server at
//! home; `dead.example` → no answer; `example.org` → not a «Хватит жрать» server; `old.example` → the app must be
//! updated; `self-signed.example` → a certificate not trusted; `plain-login.example` → a login over plain HTTP;
//! anything else → the family's server under that name. The invite [`INVITE`] opens the family's account;
//! [`INVITE_USED`] is used up.

use std::time::Duration;

use gpui::{App, Entity};
use hz_core::server::{AuthMode, ProbeError, ServerAddr};

use crate::{
    screens::entry::server::{ProbeFail, Redeem, ServerIntent, ServerView, invite_refused},
    shell::routes::ScreenId,
    stores::{Gate, Stores, WeakStores},
};

/// The invite the mock's family server accepts, and one already used.
pub const INVITE: &str = "K7QM-3XPV-9DNA";
pub const INVITE_USED: &str = "0000-0000-0000";

pub fn official() -> ServerView {
    ServerView {
        url: "https://hvatit.siriusfrk.me".into(),
        host: "hvatit.siriusfrk.me".into(),
        instance: "Хватит жрать".into(),
        mode: AuthMode::Oidc,
        issuer_host: "login.example.org".into(),
        login_insecure: false,
        ai_provider: "Anthropic (Claude)".into(),
        operator: String::new(),
        contact: String::new(),
        version: "1.4.0".into(),
        insecure: false,
        official: true,
        without_bot: false,
    }
}

/// The family's server on the internet: local mode, an OpenAI-compatible model (as the backend names one), its
/// operator, no Telegram bot.
pub fn family() -> ServerView {
    ServerView {
        url: "https://dnevnik.ivanovy.example".into(),
        host: "dnevnik.ivanovy.example".into(),
        instance: t!("Семейный дневник Ивановых", "Miller family diary").into(),
        mode: AuthMode::Local,
        issuer_host: String::new(),
        login_insecure: false,
        ai_provider: "OpenAI-совместимая модель (openrouter.ai)".into(),
        operator: t!("Иван Иванов", "John Miller").into(),
        contact: "ivan@ivanovy.example".into(),
        version: "1.4.0".into(),
        insecure: false,
        official: false,
        without_bot: true,
    }
}

/// A development server at home: no login, no AI (the backend's test mode).
pub fn dev_at_home() -> ServerView {
    ServerView {
        url: "http://devbox.lan:9090".into(),
        host: "devbox.lan:9090".into(),
        instance: String::new(),
        mode: AuthMode::Off,
        issuer_host: String::new(),
        login_insecure: false,
        ai_provider: "нет — тестовый режим без ИИ".into(),
        operator: String::new(),
        contact: String::new(),
        version: "dev".into(),
        insecure: true,
        official: false,
        without_bot: true,
    }
}

/// The same server at home, over plain HTTP.
pub fn family_at_home() -> ServerView {
    ServerView {
        url: "http://192.168.1.10:9090".into(),
        host: "192.168.1.10:9090".into(),
        insecure: true,
        ..family()
    }
}

/// What «Проверить» finds at `url`.
fn found(url: &str) -> Result<ServerView, ProbeError> {
    let Ok(addr) = ServerAddr::parse(url) else {
        return Err(ProbeError::Unreachable { home: false });
    };
    let host = addr.host();
    match host.as_str() {
        "hvatit.siriusfrk.me" => Ok(official()),
        "dead.example" => Err(ProbeError::Unreachable { home: false }),
        "example.org" => Err(ProbeError::NotHvatit),
        "old.example" => Err(ProbeError::UpdateRequired),
        "self-signed.example" => Err(ProbeError::Certificate),
        "plain-login.example" => Err(ProbeError::InsecureLogin),
        h if h.starts_with("devbox.lan") => Ok(ServerView {
            url: addr.url(),
            host,
            ..dev_at_home()
        }),
        _ if addr.is_home() => Ok(ServerView {
            url: addr.url(),
            host,
            insecure: addr.insecure(),
            ..family_at_home()
        }),
        _ => Ok(ServerView {
            url: addr.url(),
            host,
            ..family()
        }),
    }
}

/// Runs `f` `ms` later, as the server would answer.
fn later(cx: &mut App, ms: u64, f: impl FnOnce(&mut App) + 'static) {
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(ms))
            .await;
        cx.update(f);
    })
    .detach();
}

/// The mock server's answers to the server intents.
pub fn answer(intent: ServerIntent, stores: &WeakStores, cx: &mut App) {
    let stores = stores.clone();
    match intent {
        ServerIntent::Probe { url, generation } => later(cx, 700, move |cx| {
            let result = found(&url).map_err(|e| (ProbeFail::of(&e), e.to_string()));
            let _ = stores
                .server
                .update(cx, |s, cx| s.probed(generation, result, cx));
        }),
        ServerIntent::Connect { url } => later(cx, 500, move |cx| {
            let view = found(&url).unwrap_or_else(|_| family());
            let _ = stores
                .session
                .update(cx, |s, cx| s.set_server(view.clone(), cx));
            let bot = !view.without_bot;
            let _ = stores.account.update(cx, |a, cx| {
                a.device.telegram = bot;
                cx.notify();
            });
            let _ = stores.server.update(cx, |s, cx| s.connected(Ok(view), cx));
        }),
        ServerIntent::Redeem { code, .. } => later(cx, 800, move |cx| {
            if code == INVITE {
                let _ = stores.server.update(cx, |s, cx| s.redeemed(Ok(()), cx));
                // A new account: the consent comes first.
                let _ = stores
                    .session
                    .update(cx, |s, cx| s.set_gate(Gate::Consent, cx));
            } else {
                let _ = stores
                    .server
                    .update(cx, |s, cx| s.redeemed(Err(invite_refused().into()), cx));
            }
        }),
        ServerIntent::SignOutAndChange => {
            let _ = stores.server.update(cx, |s, cx| s.ask_sheet(cx));
            cx.defer(move |cx| {
                let _ = stores
                    .session
                    .update(cx, |s, cx| s.set_gate(Gate::SignedOut, cx));
            });
        }
    }
}

fn set_server(stores: &Stores, view: ServerView, cx: &mut App) {
    stores.session.update(cx, |s, cx| s.set_server(view, cx));
}

fn server_store(stores: &Stores) -> Entity<crate::screens::entry::server::ServerStore> {
    stores.server.clone()
}

/// The server of every moment of the mock outside the gallery's ADR-0002 states: the official one.
pub fn apply(stores: &Stores, cx: &mut App) {
    set_server(stores, official(), cx);
    server_store(stores).update(cx, |s, cx| s.reset(cx));
}

/// «Свой сервер» over S01 of the official server: `typed` in the field and why it is no use.
fn failed(stores: &Stores, typed: &str, e: ProbeError, cx: &mut App) {
    use crate::screens::entry::server::Probe;
    set_server(stores, official(), cx);
    server_store(stores).update(cx, |s, cx| {
        s.input = typed.into();
        s.probe = Probe::Failed(ProbeFail::of(&e), e.to_string());
        cx.notify();
    });
}

/// Puts the server, the sheet's state and the invite entry where the gallery shows `screen`.
pub fn stage(screen: ScreenId, stores: &Stores, cx: &mut App) {
    use crate::screens::entry::server::Probe;
    use ScreenId::*;
    let store = server_store(stores);
    match screen {
        S01b => {
            set_server(stores, official(), cx);
            store.update(cx, |s, cx| {
                s.input = family().host;
                s.probe = Probe::Found(family());
                cx.notify();
            });
        }
        S01c => {
            set_server(stores, official(), cx);
            store.update(cx, |s, cx| {
                s.input = "dnevnik.ivanovy.example".into();
                s.probe = Probe::Failed(
                    ProbeFail::Unreachable,
                    ProbeError::Unreachable { home: false }.to_string(),
                );
                cx.notify();
            });
        }
        S01d => {
            set_server(stores, official(), cx);
            store.update(cx, |s, cx| {
                s.input = family_at_home().host;
                s.probe = Probe::Found(family_at_home());
                cx.notify();
            });
        }
        S01e => set_server(stores, family(), cx),
        S01f => {
            set_server(stores, family(), cx);
            store.update(cx, |s, cx| {
                s.code = INVITE.into();
                s.name = t!("Мама", "Mom").into();
                cx.notify();
            });
        }
        S01g => set_server(stores, ServerView::default(), cx),
        S01h => failed(stores, "example.org", ProbeError::NotHvatit, cx),
        S01i => failed(stores, "old.example", ProbeError::UpdateRequired, cx),
        S01j => failed(stores, "self-signed.example", ProbeError::Certificate, cx),
        S01k => {
            set_server(stores, official(), cx);
            store.update(cx, |s, cx| {
                s.input = "http://dnevnik.ivanovy.example".into();
                s.check(cx);
            });
        }
        S01l => {
            set_server(stores, family(), cx);
            store.update(cx, |s, cx| {
                s.code = INVITE_USED.into();
                s.redeem = Redeem::Failed(invite_refused().into());
                cx.notify();
            });
        }
        S01m => {
            set_server(stores, official(), cx);
            store.update(cx, |s, cx| {
                s.input = dev_at_home().host;
                s.probe = Probe::Found(dev_at_home());
                cx.notify();
            });
        }
        S03b | S32c | S35b | S35c | S35d | S35e | S35f | S35g => set_server(stores, family(), cx),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mock_finds_servers_by_their_address() {
        assert_eq!(found("hvatit.siriusfrk.me").unwrap(), official());
        let home = found("192.168.1.10:9090").unwrap();
        assert!(home.insecure && home.mode == AuthMode::Local);
        assert_eq!(home.url, "http://192.168.1.10:9090");
        assert_eq!(
            found("dead.example"),
            Err(ProbeError::Unreachable { home: false })
        );
        assert_eq!(found("example.org"), Err(ProbeError::NotHvatit));
        assert_eq!(found("old.example"), Err(ProbeError::UpdateRequired));
        assert_eq!(found("self-signed.example"), Err(ProbeError::Certificate));
        assert_eq!(found("plain-login.example"), Err(ProbeError::InsecureLogin));
        let dev = found("devbox.lan:9090").unwrap();
        assert!(dev.mode == AuthMode::Off && dev.insecure && dev.no_ai());
        let other = found("https://diary.example.net").unwrap();
        assert_eq!(other.host, "diary.example.net");
        assert_eq!(other.instance, family().instance);
    }
}
