//! The server the app talks to (ADR-0002), with real taps and keystrokes.
//!
//! `HZ_E2E=server hvatit --e2e <dir>`: on the mock. S01 «Сменить» → «Свой сервер»: a wrong address, a development
//! server at home (its warning, «Подключиться без входа»), then the family's server found and connected → S01 in local
//! mode (the row shows the address, the note the server's name) → the invite entry: a used code refused, the right
//! one with a name lets in (the consent gate, the AI on its own line). The administrator of a local server invites
//! (name, admin switch, «Создать», the code once, «Готово»), revokes with the undo toast («Отменить» puts it back);
//! Мама's sheet names the operator's command for a new login into her account, their own sheet makes «Новый вход
//! для себя»; S32 without a bot has no Telegram row, «Выйти?» says the way back is a code and offers «Сначала
//! создать код для себя»;
//! «Сервер» → «Сменить сервер?» → «Выйти и сменить» → S01 with the sheet.
//!
//! `HZ_E2E=live-server hvatit --e2e <dir> --server <url> --data <fresh dir>`: the real core against a local
//! `foodbot api` at `--server`. The app starts on an unreachable server of its own (as a build whose server is down);
//! «Сменить» → the address of `--server` typed → «Проверить» (the real probe: name, version, how one signs in) →
//! «Подключиться» (the core moves, the choice is remembered). With `HZ_AUTH=local` and `HZ_E2E_INVITES=<admin
//! code>[,<second code>]` (from `foodbot invite --admin` and `foodbot invite`): the invite entry signs in with a
//! device session (no browser), the consent names the server's AI provider and operator, «Люди» makes and revokes an
//! invite on the server (after its undo window), the administrator makes «Новый вход для себя», «Выйти и сменить»
//! closes the session on the server (`SignOut`: the old token is refused afterwards), that code brings them back into
//! the same account (same user id, still an administrator), and a join link with the second code opens the invite
//! entry filled in (never redeemed by itself). With `HZ_AUTH=off` the same up to «Войти» (a development server: its
//! warning, «Подключиться без входа», then it lets in at once). Against an OIDC server (production, read only) the
//! login's discovery is checked as a real login would do it: the provider names itself, every endpoint is https.

use std::path::PathBuf;

use gpui::{App, AppContext as _, AsyncApp};
use hz_core::{pb, platform::PlatformEvent, server::AuthMode};
use hz_ui::{
    Env, ScreenId, marks,
    screens::entry::server::{Probe, Redeem},
    shell::routes::{Route, Sheet, Tab},
    stores::Gate,
};

use crate::{LiveArgs, e2e::Run};

fn route(env: &Env, cx: &App) -> Route {
    let gate = env.stores.session.read(cx).gate;
    env.nav.read(cx).current(gate)
}

fn sheet(env: &Env, cx: &App) -> Option<Sheet> {
    env.nav.read(cx).sheet().cloned()
}

fn toast(env: &Env, cx: &App) -> Option<String> {
    env.stores
        .toasts
        .read(cx)
        .current()
        .map(|t| t.text.to_string())
}

fn probe(env: &Env, cx: &App) -> Probe {
    env.stores.server.read(cx).probe.clone()
}

/// Selects everything in the focused field (⌘A) so the next keystrokes replace it.
async fn select_all(r: &mut Run, cx: &mut AsyncApp) {
    let h = r.handle;
    cx.update(|cx| {
        let _ = cx.update_window(h, |_, window, cx| {
            window.dispatch_keystroke(gpui::Keystroke::parse("cmd-a").expect("cmd-a"), cx)
        });
    });
    r.pause(30, cx).await;
}

/// Types `text` into the field under `mark` (its earlier text replaced).
async fn type_into(r: &mut Run, mark: &str, text: &str, cx: &mut AsyncApp) -> bool {
    // Near its top: a field's mark has the message under it, which may be taller than the field.
    if !r.click_at(mark, 0.3, 0.2, cx).await {
        return false;
    }
    select_all(r, cx).await;
    r.type_text(text, cx).await;
    r.pause(60, cx).await;
    true
}

// ---------------------------------------------------------------------------------------------------------------
// On the mock
// ---------------------------------------------------------------------------------------------------------------

pub async fn scenario(mut r: Run, cx: &mut AsyncApp) -> bool {
    use hz_ui::screens::entry::mock;
    r.settle(5, cx).await;
    // ---- S01 on the official server.
    let row = marks::bounds("login-server").is_some();
    let host = r.read(cx, |env, cx| {
        env.stores.session.read(cx).server.host.clone()
    });
    r.check(
        "S01: «Войти» and the server row «Сервер: hvatit.siriusfrk.me · Сменить»",
        row && marks::bounds("login").is_some() && host == "hvatit.siriusfrk.me",
        format!("{host}; {}", marks::names().join(",")),
    );
    r.shot("login-official", cx);

    // ---- «Свой сервер»: a public address over http is refused under the field, then the family's server.
    if r.click("login-server", cx).await {
        r.settle(2, cx).await;
        let open = r.read(cx, |env, cx| sheet(env, cx) == Some(Sheet::Server));
        r.check(
            "«Сменить» opens «Свой сервер»",
            open,
            format!("{:?}", r.read(cx, sheet)),
        );
        type_into(&mut r, "server-field", "http://dnevnik.ivanovy.example", cx).await;
        r.click("server-check", cx).await;
        let p = r.read(cx, probe);
        r.check(
            "plain HTTP to the internet: «только для домашней сети» under the field",
            matches!(&p, Probe::Invalid(m) if m.contains(hz_core::t!("только для домашней сети", "home network only"))),
            format!("{p:?}"),
        );
        r.shot("server-insecure-refused", cx);
        type_into(&mut r, "server-field", "dead.example", cx).await;
        r.click("server-check", cx).await;
        r.wait("no answer", 5, cx, |env, cx| {
            matches!(probe(env, cx), Probe::Failed(..))
        })
        .await;
        r.settle(1, cx).await;
        r.check(
            "an unreachable server says «не отвечает»",
            matches!(r.read(cx, probe), Probe::Failed(_, m) if m.contains(hz_core::t!("не отвечает", "isn't answering")))
                && marks::bounds("server-error").is_some(),
            format!("{:?}", r.read(cx, probe)),
        );
        r.shot("server-unreachable", cx);
        // A development server at home: found, with its warning; connecting takes the words on the button.
        type_into(&mut r, "server-field", "devbox.lan:9090", cx).await;
        r.click("server-check", cx).await;
        r.wait("the development server", 5, cx, |env, cx| {
            matches!(probe(env, cx), Probe::Found(_))
        })
        .await;
        r.settle(1, cx).await;
        r.check(
            "a development server: «Сервер без входа» and «Подключиться без входа»",
            marks::bounds("server-dev").is_some()
                && marks::bounds("server-insecure").is_some()
                && marks::bounds("server-connect").is_some(),
            marks::names().join(","),
        );
        r.shot("server-dev", cx);
        type_into(&mut r, "server-field", "dnevnik.ivanovy.example", cx).await;
        r.click("server-check", cx).await;
        let found = r
            .wait("the family's server", 5, cx, |env, cx| {
                matches!(probe(env, cx), Probe::Found(_))
            })
            .await;
        r.settle(2, cx).await;
        r.check(
            "the card: the server's name, how one signs in, the AI provider",
            found
                && marks::bounds("server-card").is_some()
                && marks::bounds("server-connect").is_some(),
            format!("{:?}", r.read(cx, probe)),
        );
        r.shot("server-found", cx);
        if r.click("server-connect", cx).await {
            r.wait("on the family's server", 5, cx, |env, cx| {
                env.stores.session.read(cx).server.mode == AuthMode::Local
                    && sheet(env, cx).is_none()
            })
            .await;
        }
    }
    r.settle(3, cx).await;
    let (host, name) = r.read(cx, |env, cx| {
        let s = &env.stores.session.read(cx).server;
        (s.host.clone(), s.own_name().map(str::to_string))
    });
    r.check(
        "S01 on a local server: the row shows its address (never its name), the note its name",
        host == "dnevnik.ivanovy.example"
            && name.as_deref()
                == Some(hz_core::t!(
                    "Семейный дневник Ивановых",
                    "Miller family diary"
                )),
        format!("{host} {name:?}"),
    );
    r.shot("login-local", cx);

    // ---- The invite entry: a used code, then the right one with a name.
    if r.click("login", cx).await {
        r.settle(2, cx).await;
        let open = r.read(cx, |env, cx| sheet(env, cx) == Some(Sheet::Redeem));
        r.check(
            "«Войти по приглашению» opens the invite entry",
            open,
            format!("{:?}", r.read(cx, sheet)),
        );
        r.click("redeem-field", cx).await;
        r.type_text("0000 0000 0000", cx).await;
        let typed = r.read(cx, |env, cx| env.stores.server.read(cx).code.clone());
        r.check(
            "the code is normalised as typed",
            typed == mock::INVITE_USED,
            typed,
        );
        r.click("redeem-submit", cx).await;
        r.wait("the code refused", 5, cx, |env, cx| {
            matches!(env.stores.server.read(cx).redeem, Redeem::Failed(_))
        })
        .await;
        r.settle(1, cx).await;
        r.shot("invite-refused", cx);
        r.click("redeem-clear", cx).await;
        r.type_text("k7qm3xpv9dna", cx).await;
        r.click("redeem-name", cx).await;
        r.type_text("Мама", cx).await;
        let (code, name) = r.read(cx, |env, cx| {
            let s = env.stores.server.read(cx);
            (s.code.clone(), s.name.clone())
        });
        r.check(
            "the code and the name as typed",
            code == mock::INVITE && name == "Мама",
            format!("{code} {name}"),
        );
        r.shot("invite-typed", cx);
        r.click("redeem-submit", cx).await;
        let inside = r
            .wait("the invite lets in", 5, cx, |env, cx| {
                env.stores.session.read(cx).gate == Gate::Consent
            })
            .await;
        r.check(
            "signed in: the consent gate, the sheet gone",
            inside && r.read(cx, sheet).is_none(),
            format!("{:?}", r.read(cx, route)),
        );
        r.settle(3, cx).await;
        let lead = r.read(cx, |env, cx| {
            env.stores.session.read(cx).server.consent_lead()
        });
        r.check(
            "S03: the sentence names the server and «через него к ИИ», the AI on its own line",
            lead.ends_with(hz_core::t!("и через него к ИИ уходят:", "and on to an AI:"))
                && marks::bounds("consent-provider").is_some()
                && marks::bounds("consent-operator").is_some(),
            lead,
        );
        r.shot("consent-local", cx);
    }

    // ---- S35 of a local server: invite, then revoke.
    cx.update(|cx| {
        let env = r.env.clone();
        hz_ui::mock::stage(ScreenId::S35b, &env.stores, &env.nav, cx);
    });
    r.settle(3, cx).await;
    r.shot("admin-invites", cx);
    if r.click("admin-invite", cx).await {
        r.settle(2, cx).await;
        r.click("invite-name", cx).await;
        r.type_text("Таня", cx).await;
        r.click("invite-admin", cx).await;
        let form = r.read(cx, |env, cx| {
            env.stores.account.read(cx).invite_form.clone()
        });
        r.check(
            "the form: a name and the admin switch",
            form.name == "Таня" && form.admin,
            format!("{form:?}"),
        );
        r.shot("invite-form", cx);
        r.click("invite-create", cx).await;
        let made = r
            .wait("the code", 5, cx, |env, cx| {
                env.stores.account.read(cx).created.is_some()
            })
            .await;
        r.settle(2, cx).await;
        let created = r.read(cx, |env, cx| env.stores.account.read(cx).created.clone());
        r.check(
            "the code once in large type, «Поделиться ссылкой», «Скопировать код»",
            made && marks::bounds("invite-code").is_some()
                && marks::bounds("invite-share").is_some()
                && marks::bounds("invite-copy").is_some()
                && created
                    .as_ref()
                    .is_some_and(|c| c.join_url.ends_with(&c.code)),
            format!("{created:?}"),
        );
        r.shot("invite-code", cx);
        r.click("invite-done", cx).await;
        r.settle(2, cx).await;
        let listed = r.read(cx, |env, cx| {
            env.stores
                .account
                .read(cx)
                .invites
                .as_ref()
                .is_some_and(|v| v.iter().any(|i| i.id == 13 && i.admin))
        });
        r.check(
            "«Готово»: the sheet goes, the invite is in the list",
            listed && r.read(cx, sheet).is_none(),
            format!("{:?}", r.read(cx, sheet)),
        );
        let listed_13 = |env: &Env, cx: &App| {
            env.stores
                .account
                .read(cx)
                .invites
                .as_ref()
                .is_some_and(|v| v.iter().any(|i| i.id == 13))
        };
        if r.click("invite-revoke-13", cx).await {
            let gone = !r.read(cx, listed_13);
            let t = r.read(cx, toast);
            r.check(
                "«Отозвать»: gone at once, said in a toast with «Отменить»",
                gone && t.as_deref()
                    == Some(hz_core::t!(
                        "Приглашение «Таня» отозвано",
                        "Invite “Таня” revoked"
                    ))
                    && marks::bounds("toast-action").is_some(),
                format!("{t:?}"),
            );
            r.shot("invite-revoked", cx);
            r.click("toast-action", cx).await;
            r.settle(1, cx).await;
            r.check(
                "«Отменить»: the invite is back, nothing was revoked",
                r.read(cx, listed_13),
                format!("{:?}", r.read(cx, toast)),
            );
        }
    }

    // ---- Мама's sheet says who brings her back (the operator); your own has «Новый вход для себя».
    let mama = format!("admin-users-user-{}", hz_ui::screens::settings::mock::MAMA);
    r.scroll_into_view(&mama, cx).await;
    if r.click(&mama, cx).await {
        r.settle(1, cx).await;
        r.check(
            "Мама's sheet on a local server: no new login into her account, the operator's command named",
            marks::bounds("user-operator-note").is_some()
                && marks::bounds("user-new-login").is_none()
                && marks::bounds("user-access-close").is_some(),
            marks::names().join(","),
        );
        r.shot("user-sheet-local", cx);
        cx.update(|cx| {
            let env = r.env.clone();
            env.nav.update(cx, |n, cx| n.close_sheet(cx));
        });
        r.settle(1, cx).await;
    }
    r.scroll_into_view("admin-users-user-101", cx).await;
    if r.click("admin-users-user-101", cx).await {
        r.settle(1, cx).await;
        r.check(
            "your own sheet: only «Новый вход для себя»",
            marks::bounds("user-new-login").is_some()
                && marks::bounds("user-access-close").is_none(),
            marks::names().join(","),
        );
        r.shot("own-sheet", cx);
        r.click("user-new-login", cx).await;
        r.settle(1, cx).await;
        let whom = r.read(cx, |env, cx| {
            env.stores.account.read(cx).invite_form.whom.clone()
        });
        r.check(
            "«Новый вход для себя» opens the code sheet for your own account",
            r.read(cx, sheet) == Some(Sheet::NewLogin)
                && whom == hz_ui::screens::settings::account::InviteFor::Me,
            format!("{whom:?}"),
        );
        r.click("invite-create", cx).await;
        r.wait("my code", 5, cx, |env, cx| {
            env.stores.account.read(cx).created.is_some()
        })
        .await;
        r.settle(1, cx).await;
        let created = r.read(cx, |env, cx| env.stores.account.read(cx).created.clone());
        r.check(
            "the code of a new login into your own account",
            created.as_ref().is_some_and(|c| c.invite.second_device)
                && marks::bounds("invite-code").is_some(),
            format!("{created:?}"),
        );
        r.shot("new-login-code", cx);
        r.click("invite-done", cx).await;
        r.settle(1, cx).await;
    }

    // ---- S32 of a local server without a bot, for an administrator: no Telegram row; «Выйти?» names the way back.
    cx.update(|cx| {
        let env = r.env.clone();
        hz_ui::mock::stage(ScreenId::S32c, &env.stores, &env.nav, cx);
        env.stores
            .account
            .update(cx, |a, cx| a.set_dialog(None, cx));
    });
    r.settle(3, cx).await;
    r.check(
        "S32 on a server without a bot: no Telegram row",
        marks::bounds("settings-telegram").is_none() && marks::bounds("settings-theme").is_some(),
        marks::names().join(","),
    );
    r.scroll_into_view("settings-logout", cx).await;
    if r.click("settings-logout", cx).await {
        r.settle(1, cx).await;
        r.check(
            "«Выйти?» on a local server: «Сначала создать код для себя»",
            marks::bounds("logout-new-login").is_some()
                && marks::bounds("logout-confirm").is_some(),
            marks::names().join(","),
        );
        r.shot("logout-local", cx);
        r.click("logout-new-login", cx).await;
        r.settle(1, cx).await;
        let whom = r.read(cx, |env, cx| {
            env.stores.account.read(cx).invite_form.whom.clone()
        });
        r.check(
            "it opens «Новый вход» for your own account",
            r.read(cx, sheet) == Some(Sheet::NewLogin)
                && whom == hz_ui::screens::settings::account::InviteFor::Me,
            format!("{whom:?}"),
        );
        r.shot("new-login-me", cx);
    }

    // ---- S32 «Сервер» → «Сменить сервер?» → «Выйти и сменить».
    cx.update(|cx| {
        let env = r.env.clone();
        hz_ui::mock::stage(ScreenId::S32, &env.stores, &env.nav, cx);
    });
    r.settle(3, cx).await;
    r.scroll_into_view("settings-server", cx).await;
    r.settle(1, cx).await;
    r.shot("settings-server-row", cx);
    if r.click("settings-server", cx).await {
        r.settle(1, cx).await;
        r.check(
            "«Сменить сервер?» with «Выйти и сменить»",
            marks::bounds("server-change-confirm").is_some(),
            marks::names().join(","),
        );
        r.shot("settings-change-server", cx);
        r.click("server-change-confirm", cx).await;
        let back = r
            .wait("S01 with «Свой сервер»", 5, cx, |env, cx| {
                env.stores.session.read(cx).gate == Gate::SignedOut
                    && sheet(env, cx) == Some(Sheet::Server)
            })
            .await;
        r.check(
            "signed out, the sheet over S01",
            back,
            format!("{:?}", r.read(cx, sheet)),
        );
        r.settle(2, cx).await;
        r.shot("login-change-server", cx);
    }
    r.report();
    println!("e2e: {}", if r.failed { "FAILED" } else { "PASSED" });
    !r.failed
}

// ---------------------------------------------------------------------------------------------------------------
// Against a local foodbot api
// ---------------------------------------------------------------------------------------------------------------

/// The app's own (unreachable) server: the build's server is down, the person picks another.
const DEAD_DEFAULT: &str = "http://127.0.0.1:1";

pub fn run_live(dir: PathBuf, mut live: LiveArgs) -> i32 {
    let _ = std::fs::create_dir_all(&dir);
    let target = live.server.clone();
    live.server = DEAD_DEFAULT.into();
    if let Ok(store) = hz_core::storage::Store::open(&live.data) {
        let _ = store
            .update::<hz_core::storage::Settings, _>(|s| s.theme = hz_core::storage::Theme::Light);
    }
    let parts = live.parts();
    let events = parts.platform.events.clone();
    let platform = parts.platform.clone();
    let invites: Vec<String> = std::env::var("HZ_E2E_INVITES")
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    println!(
        "e2e live-server: the app's own server {DEAD_DEFAULT}, the one to pick {target}, data {}, {} invite(s)",
        live.data.display(),
        invites.len()
    );
    gpui::Application::with_platform(gpui_platform::current_platform(false))
        .with_assets(hz_ui::Assets)
        .run(move |cx: &mut App| {
            hz_ui::init(platform, cx);
            hz_ui::design::set_reduce_motion(true, cx);
            let z = jiff::ZonedDateTime::now();
            cx.set_global(hz_ui::platform::SimulatedChrome {
                time: format!("{}:{:02}", z.hour(), z.minute()),
            });
            let (handle, env) = crate::e2e_live::open(cx);
            let run = Run::new(handle, env, dir);
            cx.spawn(async move |cx| {
                let ok = live_scenario(run, target, invites, events, cx).await;
                std::process::exit(if ok { 0 } else { 1 });
            })
            .detach();
        });
    1
}

/// GetMe with `token` as the Bearer, straight to `server` (is the device session still open there?).
async fn get_me_with(
    server: &str,
    token: &str,
) -> Result<pb::GetMeResponse, hz_core::api::ApiError> {
    let api = hz_core::api::Api::new(server, "e2e", None)?;
    let bearer = format!("Bearer {token}");
    api.public(pb::GetMeRequest {}, move |c, mut r| {
        let bearer = bearer.clone();
        async move {
            if let Ok(v) = bearer.parse() {
                r.metadata_mut().insert("authorization", v);
            }
            c.account().get_me(r).await
        }
    })
    .await
}

async fn live_scenario(
    mut r: Run,
    target: String,
    invites: Vec<String>,
    events: hz_core::events::EventBus,
    cx: &mut AsyncApp,
) -> bool {
    // ---- S01 on a server that does not answer.
    let restored = r
        .wait("the session restored", 30, cx, |env, cx| {
            env.stores.session.read(cx).gate != Gate::Restoring
        })
        .await;
    if !restored {
        r.report();
        return false;
    }
    r.settle(3, cx).await;
    let (gate, error) = r.read(cx, |env, cx| {
        let s = env.stores.session.read(cx);
        (s.gate, s.error.clone())
    });
    r.check(
        "S01 on the app's own server, which does not answer",
        gate == Gate::SignedOut && marks::bounds("login-server").is_some(),
        format!("{gate:?} {error:?}"),
    );
    r.shot("start", cx);

    // ---- «Свой сервер»: the real probe of --server.
    let typed = target
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_end_matches('/')
        .to_string();
    r.click("login-server", cx).await;
    r.settle(2, cx).await;
    type_into(&mut r, "server-field", &typed, cx).await;
    r.click("server-check", cx).await;
    r.wait("the probe answered", 15, cx, |env, cx| {
        !matches!(probe(env, cx), Probe::Checking | Probe::Idle)
    })
    .await;
    r.settle(2, cx).await;
    let found = match r.read(cx, probe) {
        Probe::Found(v) => Some(v),
        other => {
            r.check("«Проверить» finds the server", false, format!("{other:?}"));
            None
        }
    };
    let Some(found) = found else {
        r.shot("probe-failed", cx);
        r.report();
        return false;
    };
    r.check(
        "the card: a «Хватит жрать» server, its version and login",
        !found.version.is_empty() && marks::bounds("server-card").is_some(),
        format!(
            "{} · {} · {:?} · ИИ {:?} · ведёт {:?} · insecure {}",
            found.name(),
            found.version,
            found.mode,
            found.ai_provider,
            found.operator,
            found.insecure
        ),
    );
    r.note(
        "probe",
        serde_json::json!({
            "server": found.url, "name": found.name(), "version": found.version,
            "mode": format!("{:?}", found.mode), "ai_provider": found.ai_provider,
            "operator": found.operator, "contact": found.contact, "insecure": found.insecure,
        }),
    );
    if found.mode == AuthMode::Off {
        r.check(
            "a development server: its warning and «Подключиться без входа»",
            marks::bounds("server-dev").is_some(),
            marks::names().join(","),
        );
    }
    r.shot("server-found", cx);
    r.click("server-connect", cx).await;
    let moved = r
        .wait("on the picked server", 15, cx, |env, cx| {
            let s = env.stores.session.read(cx);
            s.server.url == found.url && sheet(env, cx).is_none()
        })
        .await;
    let (core_server, remembered) = r.read(cx, |_, cx| {
        let core = hz_ui::live::core(cx).cloned();
        (
            core.as_ref().map(|c| c.server()).unwrap_or_default(),
            core.map(|c| c.settings().server).unwrap_or_default(),
        )
    });
    r.check(
        "the core moved and the choice is remembered",
        moved && core_server == found.url && remembered.as_deref() == Some(found.url.as_str()),
        format!("{core_server} {remembered:?}"),
    );
    r.settle(3, cx).await;
    r.shot("login-picked", cx);

    match found.mode {
        AuthMode::Local => local(&mut r, &found.url, &invites, &events, cx).await,
        AuthMode::Off => {
            // A development server lets in as it is restored after the switch; «Войти» only if it did not yet.
            if r.read(cx, |env, cx| env.stores.session.read(cx).gate) == Gate::SignedOut {
                r.click("login", cx).await;
            }
            let inside = r
                .wait("a development server lets in", 15, cx, |env, cx| {
                    matches!(
                        env.stores.session.read(cx).gate,
                        Gate::Consent | Gate::Ready
                    )
                })
                .await;
            r.check(
                "a development server lets in without a login",
                inside,
                format!("{:?}", r.read(cx, route)),
            );
            r.settle(3, cx).await;
            r.shot("inside", cx);
            change_server_from_settings(&mut r, cx).await;
        }
        AuthMode::Oidc => {
            // The first step of a real login, without the browser: the provider's discovery, with the checks of the
            // app (it names the issuer the server gave, every endpoint is https or on the home network).
            let core = r.read(cx, |_, cx| hz_ui::live::core(cx).cloned());
            let cfg = core.as_ref().and_then(|c| c.session.auth_config());
            let started = match cfg {
                Some(cfg) => {
                    let http = hz_core::auth::Http::new();
                    match http {
                        Ok(http) => hz_core::rt::on_rt(async move {
                            hz_core::auth::Login::start(&http, &cfg, hz_core::DESKTOP_REDIRECT_URI)
                                .await
                                .map(|l| l.url.split('?').next().unwrap_or("").to_string())
                        })
                        .await
                        .map_err(|e| e.to_string()),
                        Err(e) => Err(e.to_string()),
                    }
                }
                None => Err("no login settings".into()),
            };
            r.check(
                "the OIDC login starts: the provider names itself, its endpoints are https",
                started.as_ref().is_ok_and(|u| u.starts_with("https://")),
                format!("{started:?}"),
            );
            r.note(
                "oidc",
                serde_json::json!(
                    "an OIDC server: the browser step of the login is not part of this run"
                ),
            );
        }
    }
    r.report();
    println!("e2e: {}", if r.failed { "FAILED" } else { "PASSED" });
    !r.failed
}

/// The local mode: the invite entry, the consent naming the server's provider, the admin's invites, the sign-out
/// that closes the session on the server, and a join link.
async fn local(
    r: &mut Run,
    server: &str,
    invites: &[String],
    events: &hz_core::events::EventBus,
    cx: &mut AsyncApp,
) {
    let Some(admin_code) = invites.first().cloned() else {
        r.check(
            "HZ_E2E_INVITES has the administrator's code (foodbot invite --admin)",
            false,
            "none".into(),
        );
        return;
    };
    // ---- The invite entry.
    r.click("login", cx).await;
    r.settle(2, cx).await;
    r.click("redeem-field", cx).await;
    r.type_text(&admin_code.to_lowercase(), cx).await;
    r.click("redeem-name", cx).await;
    r.type_text("Админ", cx).await;
    r.shot("invite-typed", cx);
    r.click("redeem-submit", cx).await;
    let inside = r
        .wait("the invite lets in", 15, cx, |env, cx| {
            matches!(
                env.stores.session.read(cx).gate,
                Gate::Consent | Gate::Ready
            )
        })
        .await;
    let kind = match r.read(cx, |_, cx| hz_ui::live::core(cx).cloned()) {
        Some(core) => Some(core.session.tokens().kind().await),
        None => None,
    };
    let failed = r.read(cx, |env, cx| env.stores.server.read(cx).redeem.clone());
    r.check(
        "RedeemInvite: signed in with a device session, no browser",
        inside && kind == Some(Some(hz_core::auth::TokenKind::Session)),
        format!("{kind:?} {failed:?} {:?}", r.read(cx, route)),
    );
    if !inside {
        r.shot("invite-failed", cx);
        return;
    }
    let me = r.read(cx, |_, cx| {
        hz_ui::live::core(cx).and_then(|c| c.session.view().state.me().cloned())
    });
    r.check(
        "the admin invite made an administrator with the name typed",
        me.as_ref()
            .is_some_and(|m| m.is_admin && m.display_name == "Админ"),
        format!(
            "{:?}",
            me.as_ref()
                .map(|m| (m.user_id, m.is_admin, m.display_name.clone()))
        ),
    );
    r.settle(3, cx).await;
    // ---- S03 names the server's provider and operator.
    let (lead, name) = r.read(cx, |env, cx| {
        let s = &env.stores.session.read(cx).server;
        (s.consent_lead(), s.name().to_string())
    });
    r.check(
        "S03 names this server and its AI provider",
        lead.contains(&name),
        lead,
    );
    r.shot("consent", cx);
    if r.click("consent-agree", cx).await {
        r.wait("past the consent", 15, cx, |env, cx| {
            env.stores.session.read(cx).gate == Gate::Ready
        })
        .await;
    }
    // ---- «Люди»: an invite made on the server, then revoked.
    cx.update(|cx| {
        let env = r.env.clone();
        env.nav.update(cx, |n, cx| {
            n.reset(
                Tab::Today,
                vec![Route::Settings, Route::AdminUsers],
                None,
                cx,
            )
        });
    });
    r.wait("the open invites", 15, cx, |env, cx| {
        env.stores.account.read(cx).invites.is_some()
    })
    .await;
    r.settle(3, cx).await;
    r.shot("admin-invites", cx);
    r.click("admin-invite", cx).await;
    r.settle(2, cx).await;
    r.click("invite-name", cx).await;
    r.type_text("Таня", cx).await;
    r.click("invite-create", cx).await;
    let made = r
        .wait("the server's code", 15, cx, |env, cx| {
            env.stores.account.read(cx).created.is_some()
        })
        .await;
    let created = r.read(cx, |env, cx| env.stores.account.read(cx).created.clone());
    r.check(
        "CreateInvite: a twelve-symbol code and its join link",
        made && created.as_ref().is_some_and(|c| {
            hz_core::server::invite_complete(&c.code)
                && hz_core::server::parse_join(&c.join_url).is_some_and(|j| j.code == c.code)
        }),
        created
            .as_ref()
            .map(|c| {
                format!(
                    "{} · {}",
                    c.invite.title(),
                    c.join_url.split('#').next().unwrap_or("")
                )
            })
            .unwrap_or_default(),
    );
    r.settle(2, cx).await;
    r.shot("invite-code", cx);
    r.click("invite-done", cx).await;
    r.settle(2, cx).await;
    if let Some(c) = created {
        let id = c.invite.id;
        r.click(&format!("invite-revoke-{id}"), cx).await;
        r.shot("invite-revoked", cx);
        // «Отозвать» goes out when its undo window (6 s) ends.
        let core = r.read(cx, |_, cx| hz_ui::live::core(cx).cloned());
        let mut still = true;
        for _ in 0..24 {
            r.pause(500, cx).await;
            still = match &core {
                Some(core) => core
                    .api
                    .unary(
                        pb::ListInvitesRequest { include_used: true },
                        |c, r| async move { c.admin().list_invites(r).await },
                    )
                    .await
                    .map(|l| l.invites.iter().any(|i| i.id == id && !i.revoked))
                    .unwrap_or(true),
                None => true,
            };
            if !still {
                break;
            }
        }
        r.check(
            "RevokeInvite reached the server once its undo window was over",
            !still,
            format!("invite {id}"),
        );
    }
    // ---- «Новый вход для себя»: the code of the way back, made before the sign-out.
    let my_id = me.as_ref().map(|m| m.user_id).unwrap_or(0);
    let own = format!("admin-users-user-{my_id}");
    r.scroll_into_view(&own, cx).await;
    r.click(&own, cx).await;
    r.settle(1, cx).await;
    r.click("user-new-login", cx).await;
    r.settle(1, cx).await;
    r.click("invite-create", cx).await;
    let made = r
        .wait("the code of my new login", 15, cx, |env, cx| {
            env.stores.account.read(cx).created.is_some()
        })
        .await;
    let back_code = r.read(cx, |env, cx| {
        env.stores
            .account
            .read(cx)
            .created
            .as_ref()
            .filter(|c| c.invite.second_device)
            .map(|c| c.code.clone())
    });
    r.check(
        "«Новый вход для себя»: a code into my own account (for_user_id)",
        made && back_code.is_some(),
        format!("{back_code:?}"),
    );
    r.settle(1, cx).await;
    r.shot("new-login-me", cx);
    r.click("invite-done", cx).await;
    r.settle(1, cx).await;
    // ---- «Выйти и сменить»: the device session is closed on the server.
    let token = match r.read(cx, |_, cx| hz_ui::live::core(cx).cloned()) {
        Some(core) => core.session.tokens().snapshot().await.map(|t| t.access),
        None => None,
    };
    change_server_from_settings(r, cx).await;
    if let Some(token) = token {
        let after = get_me_with(server, &token).await;
        r.check(
            "SignOut closed the session: its token is refused",
            after.as_ref().is_err_and(|e| e.is_unauthenticated()),
            format!(
                "{:?}",
                after.as_ref().map(|_| "accepted").map_err(|e| e.code)
            ),
        );
    }
    // ---- Back into the same account with that code.
    if let Some(code) = back_code {
        cx.update(|cx| {
            let env = r.env.clone();
            env.nav.update(cx, |n, cx| n.close_sheet(cx));
        });
        r.settle(1, cx).await;
        r.click("login", cx).await;
        r.settle(2, cx).await;
        r.click("redeem-field", cx).await;
        r.type_text(&code, cx).await;
        r.click("redeem-submit", cx).await;
        let inside = r
            .wait("back in", 15, cx, |env, cx| {
                matches!(
                    env.stores.session.read(cx).gate,
                    Gate::Consent | Gate::Ready
                )
            })
            .await;
        let again = r.read(cx, |_, cx| {
            hz_ui::live::core(cx).and_then(|c| c.session.view().state.me().cloned())
        });
        r.check(
            "the code of «Новый вход» brings the administrator back into the same account",
            inside
                && again
                    .as_ref()
                    .is_some_and(|m| m.user_id == my_id && m.is_admin),
            format!(
                "{:?}",
                again
                    .as_ref()
                    .map(|m| (m.user_id, m.is_admin, m.display_name.clone()))
            ),
        );
        r.settle(3, cx).await;
        r.shot("back-in", cx);
        sign_out_from_settings(r, cx).await;
    }
    // ---- A join link while signed out: the invite entry with the code, nothing sent by itself.
    let Some(second) = invites.get(1).cloned() else {
        r.note(
            "join",
            serde_json::json!("no second code in HZ_E2E_INVITES: the join link is not tried"),
        );
        return;
    };
    cx.update(|cx| {
        let env = r.env.clone();
        env.nav.update(cx, |n, cx| n.close_sheet(cx));
    });
    events.publish(PlatformEvent::Deeplink {
        url: hz_core::server::app_join_link(server, &second),
    });
    let filled = r
        .wait("the invite entry from the link", 10, cx, |env, cx| {
            sheet(env, cx) == Some(Sheet::Redeem)
                && env.stores.server.read(cx).code == hz_core::server::normalize_invite(&second)
        })
        .await;
    let gate = r.read(cx, |env, cx| env.stores.session.read(cx).gate);
    r.check(
        "a join link fills the invite entry and redeems nothing",
        filled && gate == Gate::SignedOut,
        format!("{gate:?} {:?}", r.read(cx, sheet)),
    );
    r.settle(2, cx).await;
    r.shot("join-link", cx);
    r.click("redeem-submit", cx).await;
    let inside = r
        .wait("the second invite lets in", 15, cx, |env, cx| {
            matches!(
                env.stores.session.read(cx).gate,
                Gate::Consent | Gate::Ready
            )
        })
        .await;
    r.check(
        "«Войти» with the link's code",
        inside,
        format!("{:?}", r.read(cx, route)),
    );
    r.settle(3, cx).await;
    r.shot("second-person", cx);
}

/// Settings → «Выйти» → «Выйти»: S01.
async fn sign_out_from_settings(r: &mut Run, cx: &mut AsyncApp) {
    cx.update(|cx| {
        let env = r.env.clone();
        env.nav.update(cx, |n, cx| {
            n.reset(Tab::Today, vec![Route::Settings], None, cx)
        });
    });
    r.settle(3, cx).await;
    r.scroll_into_view("settings-logout", cx).await;
    r.click("settings-logout", cx).await;
    r.settle(1, cx).await;
    r.shot("logout-dialog", cx);
    r.click("logout-confirm", cx).await;
    let out = r
        .wait("signed out", 15, cx, |env, cx| {
            env.stores.session.read(cx).gate == Gate::SignedOut
        })
        .await;
    r.check("«Выйти»: signed out", out, String::new());
    r.settle(2, cx).await;
}

/// Settings → «Сервер» → «Выйти и сменить»: S01 with «Свой сервер».
async fn change_server_from_settings(r: &mut Run, cx: &mut AsyncApp) {
    cx.update(|cx| {
        let env = r.env.clone();
        env.nav.update(cx, |n, cx| {
            n.reset(Tab::Today, vec![Route::Settings], None, cx)
        });
    });
    r.settle(3, cx).await;
    r.scroll_into_view("settings-server", cx).await;
    r.shot("settings-server-row", cx);
    r.click("settings-server", cx).await;
    r.settle(1, cx).await;
    r.shot("change-server-dialog", cx);
    r.click("server-change-confirm", cx).await;
    let back = r
        .wait("S01 with «Свой сервер»", 15, cx, |env, cx| {
            env.stores.session.read(cx).gate == Gate::SignedOut
                && sheet(env, cx) == Some(Sheet::Server)
        })
        .await;
    r.check(
        "«Выйти и сменить»: signed out, the sheet over S01",
        back,
        format!("{:?}", r.read(cx, sheet)),
    );
    r.settle(2, cx).await;
    r.shot("login-change-server", cx);
}
