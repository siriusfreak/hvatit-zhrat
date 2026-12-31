//! S01 · Вход — `/login` (DESIGN.md §10, ADR-0002).
//!
//! A full-bleed tablecloth with dishes (390 × 400; navy checks in the dark theme) under the status bar; a
//! `bg` sheet overlaps it from 356 below the status bar (higher on a short phone or with large text) with top radius 28 and SH3: «Хватит жрать», the app's
//! promise in its voice, two promise rows, the main button and how the login works there. The main button follows
//! the server: «Войти» (the server's login page in the browser; busy while it is open), «Войти по приглашению»
//! (a server in local mode: the invite entry), «Выбрать сервер» (a build without its own server, before one is
//! chosen). Under it the server row «Сервер: hvatit.siriusfrk.me · Сменить» opens «Свой сервер». A network error
//! shows a banner above the button.

use gpui::{
    Context, Entity, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, Window, div, img,
    prelude::FluentBuilder as _, px,
};
use hz_core::server::AuthMode;

use crate::{
    components::{
        Btn, BtnKind, BtnSize,
        chrome::{FADE, fade},
        col, row,
        surface::{BannerKind, banner},
        text,
    },
    design::{BODY, CAPTION, DISPLAY, Look, R_SHEET, RIM, look},
    i18n,
    icons::{Ic, icon},
    platform::insets,
    screens::entry::server::{ServerView, server_row},
    shell::{Env, routes::Sheet},
    stores::Session,
};

/// The sheet starts this far below the status bar where there is room, never above [`SHEET_TOP_MIN`]: the art gives its
/// height to the words and the button.
const SHEET_TOP: f32 = 356.;
const SHEET_TOP_MIN: f32 = 96.;
/// What the sheet holds, at text scale 1.
const SHEET_H: f32 = 424.;

fn sheet_top(height: f32, text_scale: f32) -> f32 {
    (height - SHEET_H * text_scale.max(1.)).clamp(SHEET_TOP_MIN, SHEET_TOP)
}

pub struct LoginScreen {
    env: Env,
    session: Entity<Session>,
    _subs: Vec<Subscription>,
}

impl LoginScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = env.stores.session.clone();
        let server = env.stores.server.clone();
        let subs = vec![
            cx.observe(&session, |_, _, cx| cx.notify()),
            // S32 «Выйти и сменить»: «Свой сервер» over the login once it is here.
            cx.observe(&server, |this, server, cx| {
                if server.read(cx).want_sheet {
                    this.open_asked_sheet(cx);
                }
            }),
        ];
        let this = Self {
            env,
            session,
            _subs: subs,
        };
        if this.env.stores.server.read(cx).want_sheet {
            this.open_asked_sheet(cx);
        }
        this
    }

    fn open_asked_sheet(&self, cx: &mut Context<Self>) {
        let (server, nav) = (self.env.stores.server.clone(), self.env.nav.clone());
        cx.defer(move |cx| {
            if server.update(cx, |s, _| s.take_sheet()) {
                nav.update(cx, |n, cx| n.open_sheet(Sheet::Server, cx));
            }
        });
    }
}

fn promise(l: &Look, ic: Ic, s: &str) -> gpui::Div {
    let p = l.p;
    row()
        .gap(px(14.))
        .child(
            div()
                .size(px(40.))
                .flex_none()
                .rounded(px(20.))
                .bg(p.subtle)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(ic, 20., p.accent_ink)),
        )
        .child(text(l, BODY, p.ink, s.to_string()).flex_1())
}

/// How the login works on this server, under the button; the server's own name, when it has one, is here (the row
/// above shows its address).
pub fn login_note(server: &ServerView) -> String {
    let whose = server
        .own_name()
        .map(|n| tf!("сервера «{n}»", "“{n}”"))
        .unwrap_or_else(|| t!("этого сервера", "this server").into());
    match (server.chosen(), server.mode) {
        (false, _) => {
            let name = i18n::app_name();
            tf!(
                "Дневник живёт на сервере «Хватит жрать». Адрес даёт тот, кто его развернул, — или пришлёт \
                 ссылку-приглашение.",
                "Your diary lives on a {name} server. Whoever runs it gives you the address, or sends an invite \
                 link."
            )
        }
        (true, AuthMode::Local) => {
            tf!(
                "Код приглашения даёт администратор {whose}. Код одноразовый.",
                "The admin of {whose} gives you an invite code. It works once."
            )
        }
        (true, AuthMode::Off) => t!(
            "Сервер для разработки: войдёшь без пароля.",
            "A development server: you sign in without a password."
        )
        .into(),
        (true, AuthMode::Oidc) if server.official => t!(
            "Откроется страница входа в браузере — Google, Яндекс или пароль — и вернёт сюда. Доступ по \
             приглашению.",
            "A sign-in page opens in the browser (Google, Yandex or a password) and brings you back. Invite only."
        )
        .into(),
        (true, AuthMode::Oidc) => {
            tf!(
                "Откроется страница входа {whose} в браузере и вернёт сюда.",
                "The sign-in page of {whose} opens in the browser and brings you back."
            )
        }
    }
}

impl Render for LoginScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let ins = insets(cx);
        let (busy, error, server) = {
            let s = self.session.read(cx);
            (s.busy, s.error.clone(), s.server.clone())
        };
        let art = if p.dark {
            "art/login-dark.svg"
        } else {
            "art/login-light.svg"
        };
        let main = if !server.chosen() {
            let nav = self.env.nav.clone();
            Btn::new("login", BtnKind::Primary, BtnSize::L)
                .label(t!("Выбрать сервер", "Choose a server"))
                .icon(Ic::Globe)
                .block()
                .mark("login")
                .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.open_sheet(Sheet::Server, cx)))
        } else if server.mode == AuthMode::Local {
            let nav = self.env.nav.clone();
            Btn::new("login", BtnKind::Primary, BtnSize::L)
                .label(t!("Войти по приглашению", "Sign in with an invite"))
                .icon(Ic::KeyRound)
                .block()
                .mark("login")
                .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.open_sheet(Sheet::Redeem, cx)))
        } else {
            let session = self.session.clone();
            Btn::new("login", BtnKind::Primary, BtnSize::L)
                .label(t!("Войти", "Sign in"))
                .icon(Ic::LogIn)
                .block()
                .busy(busy)
                .mark("login")
                .on_click(move |_, _, cx| session.update(cx, |s, cx| s.sign_in(cx)))
        };
        let top = sheet_top(
            f32::from(window.viewport_size().height) - ins.top - ins.bottom,
            l.text_scale,
        );
        let words = col()
            .pt(px(28.))
            .px(px(20.))
            .pb(px(FADE))
            .child(text(&l, DISPLAY, p.ink, i18n::WORDMARK))
            .when_some(i18n::wordmark_gloss(), |d, g| {
                d.child(text(&l, CAPTION, p.ink3, g).mt(px(2.)))
            })
            .child(
                text(
                    &l,
                    BODY,
                    p.ink2,
                    t!(
                        "Фотографируй еду как обычно —\nдневник заполнится сам.",
                        "Snap your food as usual —\nthe diary fills itself in."
                    ),
                )
                .mt(px(6.)),
            )
            .child(
                col()
                    .gap(px(12.))
                    .mt(px(20.))
                    .child(promise(
                        &l,
                        Ic::Images,
                        t!(
                            "Сам находит еду в галерее",
                            "Finds the food in your gallery"
                        ),
                    ))
                    .child(promise(
                        &l,
                        Ic::CheckCheck,
                        t!(
                            "Ты только проверяешь черновики",
                            "You just check the drafts"
                        ),
                    )),
            )
            .when(l.large_text(), |d| {
                d.child(text(&l, CAPTION, p.ink3, login_note(&server)).mt(px(20.)))
            });
        // The button and what it does are always in sight; the words scroll over them.
        let sheet = col()
            .flex_1()
            .min_h_0()
            .relative()
            .bg(p.bg)
            .rounded_tl(px(R_SHEET))
            .rounded_tr(px(R_SHEET))
            .border_t(px(RIM))
            .border_color(p.rim)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("login-words")
                            .size_full()
                            .overflow_y_scroll()
                            .child(words),
                    )
                    .child(fade(p.bg)),
            )
            .child(
                col()
                    .flex_none()
                    .gap(px(8.))
                    .px(px(20.))
                    .pt(px(8.))
                    .pb(px(10. + ins.bottom))
                    .when_some(error, |d, e| {
                        d.child(
                            banner(
                                &l,
                                "login-error",
                                BannerKind::Error,
                                Ic::WifiOff,
                                None,
                                &e,
                                None,
                            )
                            .mb(px(4.)),
                        )
                    })
                    .child(main)
                    .when(server.chosen(), |d| {
                        d.child(server_row(&l, &server, &self.env))
                    })
                    .when(!l.large_text(), |d| {
                        d.child(
                            text(&l, CAPTION, p.ink3, login_note(&server))
                                .px(px(12.))
                                .text_center(),
                        )
                    }),
            );
        div()
            .id("login-screen")
            .relative()
            .size_full()
            .bg(p.bg)
            .flex()
            .flex_col()
            .child(
                img(art)
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    // It goes on under the sheet's rounded corners whatever the status bar takes.
                    .h(px(ins.top + top + R_SHEET + 16.))
                    .object_fit(ObjectFit::Cover),
            )
            .child(div().flex_none().h(px(ins.top + top)))
            .child(sheet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_art_gives_way_to_the_words() {
        assert_eq!(sheet_top(844. - 47. - 34., 1.), 339.);
        assert_eq!(sheet_top(956. - 62. - 34., 1.), SHEET_TOP);
        assert_eq!(sheet_top(667. - 20., 1.), 223.);
        assert_eq!(sheet_top(568., 1.3), SHEET_TOP_MIN);
    }
}
