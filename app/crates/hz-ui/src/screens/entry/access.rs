//! S02 · Ждём доступа — `/access/pending`; S02b · Доступ закрыт — `/access/blocked` (DESIGN.md §10).
//!
//! Pending: «Выйти» in the top bar, the empty plate with an hourglass, who decides and when; a card for the
//! Telegram key, which opens the access at once (→ S04; only where the server has a bot, ADR-0002 O8); «Проверить
//! ещё раз» (`GetMe`) and who is signed in.
//! Every return of the app to the foreground asks `GetMe` again, quietly. The approval itself arrives through the
//! session (the route guard moves to S03) with the toast «Доступ открыт».
//! Blocked: `lock` + «Доступ закрыт», what to do, «Выйти»; no retry.

use gpui::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};

use crate::{
    components::{
        Btn, BtnKind, BtnSize, col, row,
        surface::{card, plate_art},
        text,
    },
    design::{BODY, BODY_M, CAPTION, H1, H3, LABEL, look},
    icons::{Ic, icon},
    marks,
    screens::{
        onboarding::kit::{self, bottom, note, screen, top},
        settings::account::{AccountStore, Busy},
    },
    shell::{Env, routes::Route},
    stores::Session,
};

pub struct AccessScreen {
    env: Env,
    session: Entity<Session>,
    account: Entity<AccountStore>,
    pub blocked: bool,
    _subs: Vec<Subscription>,
}

impl AccessScreen {
    pub fn new(env: Env, blocked: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = env.stores.session.clone();
        let account = kit::account(&env);
        let subs = vec![
            cx.observe(&session, |_, _, cx| cx.notify()),
            cx.observe(&account, |_, _, cx| cx.notify()),
            // «Polls GetMe on foreground»: iOS and Android report the app's return as the window's activation.
            cx.observe_window_activation(window, |this, window, cx| {
                if !this.blocked && window.is_window_active() {
                    this.account.update(cx, |a, cx| a.poll_access(cx));
                }
            }),
        ];
        Self {
            env,
            session,
            account,
            blocked,
            _subs: subs,
        }
    }

    fn logout_link(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let l = look(cx);
        let account = self.account.clone();
        div()
            .id("access-logout")
            .relative()
            .flex()
            .items_center()
            .h(px(44.))
            .min_w(px(44.))
            .justify_end()
            .cursor_pointer()
            .role(Role::Button)
            .aria_label("Выйти")
            .child(text(&l, LABEL, l.p.ink2, "Выйти"))
            .child(marks::mark("access-logout"))
            .on_click(move |_, _, cx| account.update(cx, |a, cx| a.sign_out(cx)))
            .into_any_element()
    }
}

impl Render for AccessScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (name, signed_in) = {
            let s = self.session.read(cx);
            (s.name.clone(), s.account.clone())
        };
        let (checking, telegram) = {
            let a = self.account.read(cx);
            (a.is_busy(Busy::Access), a.device.telegram)
        };
        let account = self.account.clone();
        let signed_in_line = (!signed_in.is_empty()).then(|| format!("Вошёл как {signed_in}"));

        if self.blocked {
            let body = col()
                .flex_1()
                .px(px(20.))
                .pt(px(18.))
                .child(
                    row()
                        .gap(px(10.))
                        .child(icon(Ic::Lock, 24., p.bad_ink))
                        .child(text(&l, H3, p.ink, "Доступ закрыт")),
                )
                .child(
                    text(
                        &l,
                        BODY,
                        p.ink2,
                        "Администратор закрыл доступ. Если это ошибка — напиши ему; дневник никуда не делся.",
                    )
                    .mt(px(10.)),
                )
                .child(
                    bottom(cx, 20., 44.)
                        .child(
                            Btn::new("access-logout-btn", BtnKind::Secondary, BtnSize::L)
                                .label("Выйти")
                                .icon(Ic::LogOut)
                                .block()
                                .mark("access-logout")
                                .on_click(move |_, _, cx| {
                                    account.update(cx, |a, cx| a.sign_out(cx))
                                }),
                        )
                        .children(signed_in_line.map(|s| note(&l, s))),
                );
            return screen("access", &l, top(&l, None, "", None), body, cx);
        }

        let first = if name.is_empty() {
            "Заявка у администратора — обычно он отвечает в тот же день. Как откроет, пришлю уведомление."
                .to_string()
        } else {
            format!(
                "{name}, заявка у администратора — обычно он отвечает в тот же день. Как откроет, пришлю уведомление."
            )
        };
        let nav = self.env.nav.clone();
        let key_card = telegram.then(|| {
            card(&l)
            .p(px(16.))
            .mt(px(22.))
            .gap(px(10.))
            .child(
                row()
                    .gap(px(10.))
                    .child(icon(Ic::KeyRound, 20., p.accent_ink))
                    .child(text(&l, BODY_M, p.ink, "Есть ключ из Telegram?")),
            )
            .child(text(
                &l,
                CAPTION,
                p.ink2,
                "Напиши боту «Хватит жрать» /app — ключ откроет доступ сразу и перенесёт дневник.",
            ))
            .child(
                Btn::new("access-key", BtnKind::Tint, BtnSize::S)
                    .label("Ввести ключ")
                    .block()
                    .height(44.)
                    .mark("access-key")
                    .on_click(move |_, _, cx| {
                        nav.update(cx, |n, cx| n.push(Route::Telegram { code: None }, cx))
                    }),
            )
        });
        let account = self.account.clone();
        let body = col()
            .flex_1()
            .px(px(20.))
            .pt(px(18.))
            .child(
                row()
                    .justify_center()
                    .pt(px(8.))
                    .pb(px(22.))
                    .child(plate_art(&l, Ic::Hourglass, 150.)),
            )
            .child(text(&l, H1, p.ink, "Ждём, пока откроют доступ"))
            .child(text(&l, BODY, p.ink2, first).mt(px(10.)))
            .children(key_card)
            .child(
                bottom(cx, 20., 44.)
                    .child(
                        Btn::new("access-recheck", BtnKind::Secondary, BtnSize::L)
                            .label("Проверить ещё раз")
                            .icon(Ic::RefreshCw)
                            .block()
                            .busy(checking)
                            .mark("access-recheck")
                            .on_click(move |_, _, cx| {
                                account.update(cx, |a, cx| a.check_access(cx))
                            }),
                    )
                    .children(signed_in_line.map(|s| note(&l, s))),
            );
        let top_bar = top(&l, None, "", Some(self.logout_link(cx)));
        screen("access", &l, top_bar, body, cx)
    }
}
