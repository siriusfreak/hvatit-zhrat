//! S01 · Вход — `/login` (DESIGN.md §10, ADR-0002).
//!
//! A full-bleed tablecloth with dishes (390 × 400; charcoal gingham in the dark theme) under the status bar; a
//! `bg` sheet overlaps it from 356 below the status bar with top radius 28 and SH3: «Хватит жрать», the app's
//! promise in its voice, two promise rows, the main button and how the login works there. The main button follows
//! the server: «Войти» (the server's login page in the browser; busy while it is open), «Войти по приглашению»
//! (a server in local mode: the invite entry), «Выбрать сервер» (a build without its own server, before one is
//! chosen). Under it the server row «Сервер: hvatit.siriusfrk.me · Сменить» opens «Свой сервер». A network error
//! shows a banner above the button.

use gpui::{
    Context, Entity, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, Render,
    Styled as _, StyledImage as _, Subscription, Window, div, img, prelude::FluentBuilder as _, px,
};
use hz_core::server::AuthMode;

use crate::{
    components::{
        Btn, BtnKind, BtnSize, col, row,
        surface::{BannerKind, banner},
        text,
    },
    design::{ASIDE, BODY, CAPTION, DISPLAY, Look, R_SHEET, look, sh3},
    icons::{Ic, icon},
    platform::insets,
    screens::entry::server::{ServerView, server_row},
    shell::{Env, routes::Sheet},
    stores::Session,
};

/// The art is 390 × 400; the sheet starts 356 below the status bar.
const ART_H: f32 = 400.;
const SHEET_TOP: f32 = 356.;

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
        .items_start()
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
        .child(text(l, BODY, p.ink, s.to_string()).flex_1().pt(px(2.)))
}

/// How the login works on this server, under the button; the server's own name, when it has one, is here (the row
/// above shows its address).
pub fn login_note(server: &ServerView) -> String {
    let whose = server
        .own_name()
        .map(|n| format!("сервера «{n}»"))
        .unwrap_or_else(|| "этого сервера".into());
    match (server.chosen(), server.mode) {
        (false, _) => "Дневник живёт на сервере «Хватит жрать». Адрес даёт тот, кто его развернул, — или пришлёт \
                       ссылку-приглашение."
            .into(),
        (true, AuthMode::Local) => {
            format!("Код приглашения даёт администратор {whose}. Код одноразовый.")
        }
        (true, AuthMode::Off) => "Сервер для разработки: войдёшь без пароля.".into(),
        (true, AuthMode::Oidc) if server.official => "Откроется страница входа в браузере — Google, Яндекс или \
                                                      пароль — и вернёт сюда. Доступ по приглашению."
            .into(),
        (true, AuthMode::Oidc) => {
            format!("Откроется страница входа {whose} в браузере и вернёт сюда.")
        }
    }
}

impl Render for LoginScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                .label("Выбрать сервер")
                .icon(Ic::Globe)
                .block()
                .mark("login")
                .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.open_sheet(Sheet::Server, cx)))
        } else if server.mode == AuthMode::Local {
            let nav = self.env.nav.clone();
            Btn::new("login", BtnKind::Primary, BtnSize::L)
                .label("Войти по приглашению")
                .icon(Ic::KeyRound)
                .block()
                .mark("login")
                .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.open_sheet(Sheet::Redeem, cx)))
        } else {
            let session = self.session.clone();
            Btn::new("login", BtnKind::Primary, BtnSize::L)
                .label("Войти")
                .icon(Ic::LogIn)
                .block()
                .busy(busy)
                .mark("login")
                .on_click(move |_, _, cx| session.update(cx, |s, cx| s.sign_in(cx)))
        };
        let sheet = col()
            .flex_1()
            .min_h_0()
            .relative()
            .bg(p.bg)
            .rounded_tl(px(R_SHEET))
            .rounded_tr(px(R_SHEET))
            .shadow(sh3(&p))
            .pt(px(28.))
            .px(px(20.))
            .child(text(&l, DISPLAY, p.ink, "Хватит жрать"))
            .child(
                text(
                    &l,
                    ASIDE,
                    p.ink2,
                    "Фотографируй еду как обычно —\nдневник заполнится сам.",
                )
                .mt(px(6.)),
            )
            .child(
                col()
                    .gap(px(12.))
                    .mt(px(20.))
                    .child(promise(&l, Ic::Images, "Сам находит еду в галерее"))
                    .child(promise(
                        &l,
                        Ic::CheckCheck,
                        "Ты только подтверждаешь черновики",
                    )),
            )
            .child(
                col()
                    .mt_auto()
                    .gap(px(8.))
                    .pt(px(12.))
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
                    .child(
                        text(&l, CAPTION, p.ink3, login_note(&server))
                            .px(px(12.))
                            .text_center(),
                    ),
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
                    .h(px(ART_H))
                    .object_fit(ObjectFit::Cover),
            )
            .child(div().flex_none().h(px(ins.top + SHEET_TOP)))
            .child(sheet)
    }
}
