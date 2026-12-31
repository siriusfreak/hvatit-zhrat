//! The invite entry over S01 (ADR-0002 O3): the login of a server in local mode. The code `XXXX-XXXX-XXXX` from
//! the administrator (the key field of S04 with twelve symbols: upper-cased as typed, dashes, Crockford's and the
//! Russian layout's look-alikes folded, «Вставить» — a whole message pasted gives the code of its link, or nothing:
//! «Здесь нет кода приглашения»), an optional name, «Войти» (`AuthService.RedeemInvite`, busy while it goes); why a
//! code did not work under it (the server's words). A join link fills the code in; it is never sent by itself. The
//! same entry brings a person back into their own account with a code of a new login (an administrator's «Новый
//! вход для себя», or the operator's `foodbot invite --for-user`).

use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window, px,
};
use hz_core::platform::KeyboardKind;

use crate::{
    components::{
        Btn, BtnKind, BtnSize, col,
        field::{FieldEvent, TextField},
        row, text,
    },
    design::{BODY, CAPTION, LABEL, look},
    icons::Ic,
    marks,
    screens::entry::{
        server::{Redeem, ServerEvent, ServerStore},
        telegram::{CodeFormat, KeyChanged, KeyField},
    },
    shell::Env,
};

pub struct RedeemSheet {
    env: Env,
    store: Entity<ServerStore>,
    code: Entity<KeyField>,
    name: Entity<TextField>,
    /// The last paste held no code: said under the field.
    not_code: bool,
    _subs: Vec<Subscription>,
}

impl RedeemSheet {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = env.stores.server.clone();
        let (start_code, start_name) = {
            let s = store.read(cx);
            (s.code.clone(), s.name.clone())
        };
        let failed = matches!(store.read(cx).redeem, Redeem::Failed(_));
        let code = cx.new(|cx| KeyField::with_format(CodeFormat::Invite, window, cx));
        if !start_code.is_empty() {
            code.update(cx, |f, cx| f.put(&start_code, window, cx));
        }
        // The sheet opens on what the store knows (the code was refused already).
        code.update(cx, |f, cx| f.set_failed(failed, cx));
        let name = cx.new(|cx| {
            let mut f = TextField::new(t!("Саша", "Sasha"), KeyboardKind::Default, window, cx);
            if !start_name.is_empty() {
                f.set_value(&start_name, window, cx);
            }
            f
        });
        let subs = vec![
            cx.observe(&store, |this, store, cx| {
                let failed = matches!(store.read(cx).redeem, Redeem::Failed(_));
                this.code.update(cx, |f, cx| f.set_failed(failed, cx));
                cx.notify();
            }),
            cx.subscribe(&code, |this, _, ev: &KeyChanged, cx| {
                if this.not_code != ev.not_code {
                    this.not_code = ev.not_code;
                    cx.notify();
                }
                this.store.update(cx, |s, cx| s.set_code(&ev.key, cx));
            }),
            cx.subscribe(&name, |this, _, ev: &FieldEvent, cx| match ev {
                FieldEvent::Changed(v) => this.store.update(cx, |s, cx| s.set_name(v, cx)),
                FieldEvent::Submit(_) => this.store.update(cx, |s, cx| s.redeem(cx)),
            }),
            // In: the sheet goes (the gate moves on to the consent or the app).
            cx.subscribe(&store, |this, _, ev: &ServerEvent, cx| {
                if *ev == ServerEvent::Redeemed {
                    this.env.nav.update(cx, |n, cx| n.close_sheet(cx));
                }
            }),
        ];
        Self {
            env,
            store,
            code,
            name,
            not_code: false,
            _subs: subs,
        }
    }
}

impl Render for RedeemSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let server = self.env.stores.session.read(cx).server.clone();
        let (redeem, can) = {
            let s = self.store.read(cx);
            (s.redeem.clone(), s.can_redeem())
        };
        let store = self.store.clone();
        let error = match &redeem {
            Redeem::Failed(m) => Some(
                text(&l, LABEL, p.bad_ink, m.clone())
                    .mt(px(6.))
                    .relative()
                    .child(marks::mark("redeem-error")),
            ),
            _ if self.not_code => Some(
                text(&l, CAPTION, p.ink2, CodeFormat::Invite.not_code())
                    .mt(px(6.))
                    .relative()
                    .child(marks::mark("redeem-not-code")),
            ),
            _ => None,
        };
        col()
            .gap(px(12.))
            .pb(px(8.))
            .child(text(
                &l,
                BODY,
                p.ink2,
                tf!(
                    "Код даёт администратор сервера «{}»: в приложении — «Люди», «Пригласить».",
                    "The admin of the “{}” server gives you the code: in the app, People → Invite.",
                    server.name()
                ),
            ))
            .child(
                col()
                    .gap(px(6.))
                    .child(text(&l, LABEL, p.ink2, t!("Код приглашения", "Invite code")))
                    .child(self.code.clone())
                    .children(error),
            )
            .child(
                col()
                    .gap(px(6.))
                    .child(
                        row()
                            .justify_between()
                            .child(text(&l, LABEL, p.ink2, t!("Как тебя называть", "What should I call you")))
                            .child(text(&l, CAPTION, p.ink3, t!("необязательно", "optional"))),
                    )
                    .child(marks::marked("redeem-name", self.name.clone())),
            )
            .child(
                Btn::new("redeem-submit", BtnKind::Primary, BtnSize::M)
                    .label(t!("Войти", "Sign in"))
                    .icon(Ic::LogIn)
                    .block()
                    .busy(redeem == Redeem::Busy)
                    .disabled(!can && redeem != Redeem::Busy)
                    .mark("redeem-submit")
                    .on_click(move |_, _, cx| store.update(cx, |s, cx| s.redeem(cx))),
            )
            .child(
                text(
                    &l,
                    CAPTION,
                    p.ink3,
                    t!(
                        "Код одноразовый. В аккаунт, который уже есть (второй телефон, вход после выхода), пускает \
                         код нового входа: администратор создаёт его себе сам, другим — тот, кто ведёт сервер.",
                        "A code works once. To get into an existing account (a second phone, after signing out) you \
                         need a new sign-in code: admins make their own, everyone else gets one from whoever runs \
                         the server."
                    ),
                )
                .text_center()
                .px(px(12.)),
            )
    }
}
