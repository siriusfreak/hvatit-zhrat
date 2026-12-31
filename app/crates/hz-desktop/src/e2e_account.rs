//! The account's flows on the mock, with real taps and keystrokes (`HZ_E2E=account hvatit --e2e <dir>`): a
//! newcomer waiting for access types the bot's key and moves the diary over, agrees to the AI, grants photos,
//! Health and notifications and lands on «Сегодня» (the import brought the targets, so the wizard is skipped);
//! Settings switches a reminder, and with «Напоминать» off nothing under it reacts; the account's deletion ignores
//! a short tap and deletes after the 2-second hold; the administrator approves a request, takes it back, sends an
//! announcement, approves both requests in a row (the second undo toast waits for the first and still undoes) and
//! leaves the screen inside an undo window (the change goes out, its toast goes away).

use gpui::{
    App, AppContext as _, AsyncApp, InputEvent as _, Modifiers, MouseButton, MouseDownEvent,
    MouseUpEvent,
};
use hz_ui::{
    Env, ScreenId, marks,
    screens::settings::{
        account::{Access, LinkPhase},
        mock as account_mock,
    },
    shell::routes::{Route, Tab},
    stores::Gate,
};

use crate::e2e::Run;

fn route(env: &Env, cx: &App) -> Route {
    let gate = env.stores.session.read(cx).gate;
    env.nav.read(cx).current(gate)
}

fn toast(env: &Env, cx: &App) -> Option<String> {
    env.stores
        .toasts
        .read(cx)
        .current()
        .map(|t| t.text.to_string())
}

/// A press held for `ms` at the centre of `mark` (the hold-to-delete).
pub(crate) async fn hold(r: &mut Run, mark: &str, ms: u64, cx: &mut AsyncApp) -> bool {
    r.scroll_into_view(mark, cx).await;
    r.draw(cx);
    let Some(b) = marks::bounds(mark) else {
        r.check(&format!("hold {mark}"), false, "no such mark".into());
        return false;
    };
    let at = b.center();
    let h = r.handle;
    let dispatch = |ev: gpui::PlatformInput, cx: &mut AsyncApp| {
        cx.update(|cx| {
            let _ = cx.update_window(h, |_, window, cx| window.dispatch_event(ev, cx));
        })
    };
    dispatch(
        MouseDownEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        }
        .to_platform_input(),
        cx,
    );
    let mut left = ms;
    while left > 0 {
        let step = left.min(100);
        r.pause(step, cx).await;
        left -= step;
    }
    dispatch(
        MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::default(),
            click_count: 1,
        }
        .to_platform_input(),
        cx,
    );
    r.pause(30, cx).await;
    true
}

pub async fn scenario(mut r: Run, cx: &mut AsyncApp) -> bool {
    // ---- S02: a newcomer waiting for access.
    cx.update(|cx| {
        let env = r.env.clone();
        account_mock::stage(ScreenId::S02, &env.stores, cx);
        env.stores.session.update(cx, |s, cx| {
            s.name = "Саша".into();
            s.account = "sasha@… · Google".into();
            s.set_gate(Gate::Pending, cx);
        });
        env.nav
            .update(cx, |n, cx| n.reset(Tab::Today, vec![], None, cx));
    });
    r.settle(5, cx).await;
    r.check(
        "S02: «Проверить ещё раз», «Ввести ключ», «Выйти»",
        ["access-recheck", "access-key", "access-logout"]
            .iter()
            .all(|m| marks::bounds(m).is_some()),
        marks::names().join(","),
    );
    r.shot("access-pending", cx);

    // ---- S04: the bot's key, typed as a person would.
    if r.click("access-key", cx).await {
        r.settle(3, cx).await;
        let on_s04 = r.read(cx, |env, cx| {
            matches!(route(env, cx), Route::Telegram { .. })
        });
        r.check(
            "S04 over the waiting screen",
            on_s04,
            format!("{:?}", r.read(cx, route)),
        );
        r.click("telegram-field", cx).await;
        r.type_text("7k3mq9px", cx).await;
        r.wait("the key's preview", 5, cx, |env, cx| {
            matches!(env.stores.account.read(cx).link.phase, LinkPhase::Ready(_))
        })
        .await;
        let code = r.read(cx, |env, cx| env.stores.account.read(cx).link.code.clone());
        r.check(
            "the key is upper-cased with its dash as typed",
            code == "7K3M-Q9PX",
            code,
        );
        r.settle(2, cx).await;
        r.shot("telegram-preview", cx);
        if r.click("telegram-transfer", cx).await {
            let opened = r
                .wait("the key opens the access", 5, cx, |env, cx| {
                    env.stores.session.read(cx).gate == Gate::Consent
                })
                .await;
            let t = r.read(cx, toast);
            r.check(
                "toast «Готово: 412 приёмов здесь»",
                opened
                    && t.as_deref()
                        == Some(hz_core::t!(
                            "Готово: 412\u{00A0}приёмов здесь",
                            "Done: 412\u{00A0}meals moved over"
                        )),
                format!("{t:?}"),
            );
        }
    }

    // ---- S03 → S05 → S08 → S09 → «Сегодня».
    r.settle(3, cx).await;
    r.check(
        "S03: the consent gate",
        marks::bounds("consent-agree").is_some() && marks::bounds("consent-later").is_some(),
        marks::names().join(","),
    );
    r.shot("consent", cx);
    if r.click("consent-agree", cx).await {
        r.wait("past the consent: the photos step", 5, cx, |env, cx| {
            route(env, cx) == Route::PhotosAuto
        })
        .await;
    }
    r.settle(3, cx).await;
    r.shot("photos", cx);
    if r.click("photos-allow", cx).await {
        r.wait("the Health step", 5, cx, |env, cx| {
            route(env, cx) == Route::Health
        })
        .await;
    }
    r.settle(3, cx).await;
    if r.click("health-connect", cx).await {
        r.wait("the notifications step", 5, cx, |env, cx| {
            route(env, cx) == Route::NotificationsPrimer
        })
        .await;
    }
    r.settle(3, cx).await;
    if r.click("notifications-weigh", cx).await {
        let on = r.read(cx, |env, cx| {
            env.stores.account.read(cx).settings.reminders.weigh_in
        });
        r.check(
            "S09: the weigh-in switched on before the prompt",
            on,
            format!("{on}"),
        );
    }
    r.shot("notifications", cx);
    if r.click("notifications-allow", cx).await {
        let home = r
            .wait(
                "the onboarding ends on «Сегодня»",
                5,
                cx,
                |env, cx| route(env, cx) == Route::Today,
            )
            .await;
        let done = r.read(cx, |env, cx| !env.stores.account.read(cx).onboarding.active);
        r.check(
            "the import brought the targets: no wizard, the onboarding is over",
            home && done,
            format!("{:?}", r.read(cx, route)),
        );
    }

    // ---- Settings → Напоминания.
    r.settle(3, cx).await;
    if r.click("today-avatar", cx).await {
        r.wait("Settings", 3, cx, |env, cx| {
            route(env, cx) == Route::Settings
        })
        .await;
        r.settle(3, cx).await;
        r.shot("settings", cx);
        if r.click("settings-reminders", cx).await {
            r.settle(2, cx).await;
            let before = r.read(cx, |env, cx| {
                env.stores.account.read(cx).settings.reminders.water
            });
            r.click("reminders-water", cx).await;
            let after = r.read(cx, |env, cx| {
                env.stores.account.read(cx).settings.reminders.water
            });
            r.check(
                "S33: the water reminder switches",
                before != after,
                format!("{before} → {after}"),
            );
            r.shot("reminders", cx);
            // «Напоминать» off: everything under it looks disabled and nothing under it reacts.
            r.click("reminders-master", cx).await;
            let reminders =
                |env: &Env, cx: &App| env.stores.account.read(cx).settings.reminders.clone();
            let off = r.read(cx, reminders);
            r.click("reminders-meal-0-time", cx).await;
            r.click("reminders-add", cx).await;
            r.click("reminders-weigh-time", cx).await;
            r.click("reminders-quiet", cx).await;
            r.click("reminders-water", cx).await;
            let sheet = r.read(cx, |env, cx| env.nav.read(cx).sheet().cloned());
            let still = r.read(cx, reminders);
            r.check(
                "S33: with «Напоминать» off the chips, rows and switches under it do nothing",
                !off.enabled && sheet.is_none() && still == off,
                format!("sheet {sheet:?}, water {} → {}", off.water, still.water),
            );
            r.shot("reminders-off", cx);
            r.click("reminders-master", cx).await;
            let on = r.read(cx, |env, cx| {
                env.stores.account.read(cx).settings.reminders.enabled
            });
            r.check("S33: «Напоминать» on again", on, format!("{on}"));
            r.click("top-back", cx).await;
        }
    }

    // ---- S34: a tap is not a hold; the hold deletes.
    r.settle(2, cx).await;
    if r.click("settings-delete", cx).await {
        r.settle(2, cx).await;
        r.click("delete-hold", cx).await;
        r.pause(2600, cx).await;
        let still = r.read(cx, |env, cx| {
            env.stores.session.read(cx).gate == Gate::Ready
        });
        r.check(
            "S34: a short tap deletes nothing",
            still,
            format!("{:?}", r.read(cx, route)),
        );
        r.shot("delete", cx);
        if hold(&mut r, "delete-hold", 2300, cx).await {
            let out = r
                .wait("signed out after the deletion", 5, cx, |env, cx| {
                    env.stores.session.read(cx).gate == Gate::SignedOut
                })
                .await;
            let t = r.read(cx, toast);
            r.check(
                "toast «Аккаунт удалён»",
                out && t.as_deref() == Some(hz_core::t!("Аккаунт удалён", "Account deleted")),
                format!("{t:?}"),
            );
        }
    }

    // ---- S35 / S36: the administrator.
    r.settle(2, cx).await;
    if r.click("login", cx).await {
        r.wait("signed in again", 10, cx, |env, cx| {
            env.stores.session.read(cx).gate == Gate::Ready
        })
        .await;
        cx.update(|cx| {
            let env = r.env.clone();
            account_mock::apply(&env.stores, cx);
            env.nav.update(cx, |n, cx| {
                n.reset(Tab::Today, vec![Route::Settings], None, cx)
            });
        });
        r.settle(3, cx).await;
        if r.click("settings-admin", cx).await {
            r.settle(3, cx).await;
            r.shot("admin-users", cx);
            let pending = |env: &Env, cx: &App| {
                env.stores
                    .account
                    .read(cx)
                    .admin_view()
                    .map(|a| a.pending().len())
                    .unwrap_or(0)
            };
            if r.click("admin-users-approve-901", cx).await {
                let n = r.read(cx, pending);
                let t = r.read(cx, toast);
                r.check(
                    "S35: Лена approved at once, with an undo",
                    n == 1
                        && t.as_deref()
                            == Some(hz_core::t!("Лена: доступ открыт", "Lena: access granted")),
                    format!("{n} waiting, {t:?}"),
                );
                if r.click("toast-action", cx).await {
                    let n = r.read(cx, pending);
                    r.check(
                        "«Отменить» puts the request back",
                        n == 2,
                        format!("{n} waiting"),
                    );
                }
            }
            if r.click("admin-users-announce", cx).await {
                r.settle(3, cx).await;
                r.shot("admin-announce", cx);
                if r.click("admin-announce-send", cx).await {
                    let sent = r
                        .wait("the announcement is sent", 5, cx, |env, cx| {
                            toast(env, cx).as_deref()
                                == Some(hz_core::t!(
                                    "Отправил: 14 в приложении, 8 в Telegram",
                                    "Sent: 14 in the app, 8 in Telegram"
                                ))
                        })
                        .await;
                    let back = r.read(cx, |env, cx| route(env, cx) == Route::AdminUsers);
                    r.check(
                        "S36: «Отправил: 14 в приложении, 8 в Telegram», back to the people",
                        sent && back,
                        format!("{:?}", r.read(cx, route)),
                    );
                }
            }
            // Both requests approved one after the other: the second toast takes the place of the first, each
            // keeps its own window, and the second can be undone after the first went out.
            let sent = |env: &Env, cx: &App, id: i64| {
                env.stores
                    .account
                    .read(cx)
                    .admin
                    .as_ref()
                    .and_then(|a| a.users.iter().find(|u| u.id == id))
                    .map(|u| u.access)
            };
            let mut both = r.click("admin-users-approve-901", cx).await;
            let first = r.read(cx, toast);
            r.pause(2500, cx).await;
            both = both && r.click("admin-users-approve--902", cx).await;
            if both {
                r.wait("the first window ends", 9, cx, move |env, cx| {
                    sent(env, cx, 901) == Some(Access::Approved)
                })
                .await;
                let lena = r.read(cx, |env, cx| sent(env, cx, 901));
                let second = r.read(cx, toast).as_deref()
                    == Some(hz_core::t!("Дима: доступ открыт", "Dima: access granted"));
                r.check(
                    "two approvals: a toast each, Лена sent when her window ended while Дима still waits",
                    first.as_deref()
                        == Some(hz_core::t!("Лена: доступ открыт", "Lena: access granted"))
                        && second
                        && lena == Some(Access::Approved),
                    format!("{first:?}, Лена {lena:?}"),
                );
                if second && r.click("toast-action", cx).await {
                    let n = r.read(cx, pending);
                    let dima = r.read(cx, |env, cx| sent(env, cx, -902));
                    let t = r.read(cx, toast);
                    r.check(
                        "«Отменить» on the second toast puts Дима back",
                        n == 1 && dima == Some(Access::Pending) && t.is_none(),
                        format!("{n} waiting, Дима {dima:?}, toast {t:?}"),
                    );
                }
            }
            // Approve, then leave the screen inside the window: the change goes out and its toast goes with it.
            if r.click("admin-users-approve--902", cx).await {
                let held = r.read(cx, toast);
                r.click("admin-users-announce", cx).await;
                r.settle(2, cx).await;
                let dima = r.read(cx, |env, cx| sent(env, cx, -902));
                let t = r.read(cx, toast);
                r.check(
                    "leaving S35 sends the held approval and takes its toast away",
                    held.as_deref()
                        == Some(hz_core::t!("Дима: доступ открыт", "Dima: access granted"))
                        && dima == Some(Access::Approved)
                        && t.is_none(),
                    format!("{held:?} → Дима {dima:?}, toast {t:?}"),
                );
                r.click("top-back", cx).await;
                r.settle(2, cx).await;
            }
        }
    }
    r.pause(200, cx).await;
    r.report();
    println!("e2e: {}", if r.failed { "FAILED" } else { "PASSED" });
    !r.failed
}
