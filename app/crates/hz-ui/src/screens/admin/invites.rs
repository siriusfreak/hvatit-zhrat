//! Invites of a server in local mode (ADR-0002 O3), for administrators: S35's section «приглашения» («Пригласить»,
//! the open invites with «Отозвать» and its undo toast) and the sheet of a new invite — an optional name, the admin
//! switch, «Создать» (`AdminService.CreateInvite`, 7 days), then the code once in large type with «Поделиться
//! ссылкой» (the system share sheet with the join link `https://<server>/join#code=…`) and «Скопировать код». The
//! same sheet makes a new login into the administrator's own account («Новый вход для себя» of their sheet and of
//! «Выйти?»: `for_user_id`), their way back after a sign-out; anyone else's is the server operator's (`foodbot
//! invite --for-user`): it would open that person's diary. The server keeps only the code's hash: closed, the sheet
//! never shows it again.

use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, Window, px,
};
use hz_core::platform::KeyboardKind;

use crate::{
    components::{
        Btn, BtnKind, BtnSize, col,
        controls::toggle,
        field::{FieldEvent, TextField},
        overline, row, text,
    },
    design::{BODY, CAPTION, LABEL, Look, NUM_L, R_LG, look},
    icons::Ic,
    marks,
    screens::{
        entry::server::copy_to_clipboard,
        onboarding::kit::{self, SRow, rows, sectioned_in},
        settings::account::{AccountStore, Busy, InviteFor},
    },
    shell::{Env, routes::Sheet},
};

/// S35's «приглашения»: «Пригласить» and the invites still open.
pub fn section(l: &Look, env: &Env, gap: f32, cx: &gpui::App) -> Div {
    let p = l.p;
    let account = env.stores.account.clone();
    let (invites, today) = {
        let a = account.read(cx);
        (a.invites.clone(), a.today)
    };
    let nav = env.nav.clone();
    let open = account.clone();
    let invite = Btn::new("admin-invite", BtnKind::Tint, BtnSize::M)
        .label("Пригласить")
        .icon(Ic::Plus)
        .block()
        .mark("admin-invite")
        .on_click(move |_, _, cx| {
            open.update(cx, |a, cx| a.open_invite(InviteFor::New, cx));
            nav.update(cx, |n, cx| n.open_sheet(Sheet::CreateInvite, cx));
        });
    let list: AnyElement = match invites {
        None => text(l, CAPTION, p.ink3, "Читаю приглашения…")
            .px(px(4.))
            .into_any_element(),
        Some(v) if v.is_empty() => rows(
            l,
            vec![
                SRow::new("admin-invites-none", "Открытых приглашений нет")
                    .icon(Ic::KeyRound)
                    .title_color(p.ink2)
                    .subtitle("код открывает вход одному человеку, один раз")
                    .mark("admin-invites-none"),
            ],
        )
        .into_any_element(),
        Some(v) => rows(
            l,
            v.iter()
                .map(|i| {
                    let account = account.clone();
                    let id = i.id;
                    SRow::new(format!("admin-invite-{id}"), i.title())
                        .icon(Ic::KeyRound)
                        .subtitle(i.line(today))
                        .min_h(58.)
                        .trailing(
                            Btn::new(
                                gpui::ElementId::Name(format!("invite-revoke-{id}").into()),
                                BtnKind::DangerText,
                                BtnSize::S,
                            )
                            .label("Отозвать")
                            .a11y(format!("Отозвать приглашение «{}»", i.title()))
                            .mark(format!("invite-revoke-{id}"))
                            .on_click(move |_, _, cx| {
                                account.update(cx, |a, cx| a.revoke_invite(id, cx))
                            }),
                        )
                })
                .collect(),
        )
        .into_any_element(),
    };
    sectioned_in(
        l,
        gap,
        "приглашения",
        None,
        col().gap(px(8.)).child(invite).child(list),
    )
}

/// «Пригласить»: the form, then the code.
pub struct InviteSheet {
    env: Env,
    account: Entity<AccountStore>,
    name: Entity<TextField>,
    _subs: Vec<Subscription>,
}

impl InviteSheet {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let start = account.read(cx).invite_form.name.clone();
        let name = cx.new(|cx| {
            let mut f = TextField::new("Мама", KeyboardKind::Default, window, cx);
            if !start.is_empty() {
                f.set_value(&start, window, cx);
            }
            f
        });
        let subs = vec![
            cx.observe(&account, |_, _, cx| cx.notify()),
            cx.subscribe(&name, |this, _, ev: &FieldEvent, cx| match ev {
                FieldEvent::Changed(v) => {
                    let v = v.clone();
                    this.account
                        .update(cx, |a, cx| a.edit_invite(|f| f.name = v, cx));
                }
                FieldEvent::Submit(_) => this.account.update(cx, |a, cx| a.create_invite(cx)),
            }),
        ];
        Self {
            env,
            account,
            name,
            _subs: subs,
        }
    }

    /// «Новый вход для себя»: what the code does; then «Создать код».
    fn new_login(&self, l: &Look, busy: bool) -> Div {
        let p = l.p;
        let create_account = self.account.clone();
        col()
            .gap(px(12.))
            .pb(px(8.))
            .child(text(
                l,
                BODY,
                p.ink2,
                "Код откроет вход в твой аккаунт: на втором телефоне — или здесь, после выхода. Сохрани его: он \
                 показывается один раз. Действует 7\u{00A0}дней.",
            ))
            .child(
                Btn::new("invite-create", BtnKind::Primary, BtnSize::M)
                    .label("Создать код")
                    .icon(Ic::KeyRound)
                    .block()
                    .busy(busy)
                    .mark("invite-create")
                    .on_click(move |_, _, cx| {
                        create_account.update(cx, |a, cx| a.create_invite(cx))
                    }),
            )
    }

    fn form(&self, l: &Look, cx: &mut Context<Self>) -> Div {
        let p = l.p;
        let (admin, busy, whom) = {
            let a = self.account.read(cx);
            (
                a.invite_form.admin,
                a.is_busy(Busy::Invite),
                a.invite_form.whom.clone(),
            )
        };
        if whom.existing() {
            return self.new_login(l, busy);
        }
        let (toggle_account, create_account) = (self.account.clone(), self.account.clone());
        col()
            .gap(px(12.))
            .pb(px(8.))
            .child(text(
                l,
                BODY,
                p.ink2,
                "Код откроет вход на этот сервер одному человеку — новый аккаунт. Действует 7\u{00A0}дней.",
            ))
            .child(
                col()
                    .gap(px(6.))
                    .child(
                        row()
                            .justify_between()
                            .child(text(l, LABEL, p.ink2, "Имя"))
                            .child(text(l, CAPTION, p.ink3, "необязательно")),
                    )
                    .child(marks::marked("invite-name", self.name.clone())),
            )
            .child(
                row()
                    .gap(px(12.))
                    .py(px(4.))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(text(l, BODY, p.ink, "Администратор"))
                            .child(text(
                                l,
                                CAPTION,
                                p.ink3,
                                "сможет приглашать людей и закрывать доступ",
                            )),
                    )
                    .child(marks::marked(
                        "invite-admin",
                        toggle(
                            l,
                            "invite-admin",
                            "Администратор",
                            admin,
                            busy,
                            move |_, _, cx| {
                                toggle_account
                                    .update(cx, |a, cx| a.edit_invite(|f| f.admin = !f.admin, cx))
                            },
                        ),
                    )),
            )
            .child(
                Btn::new("invite-create", BtnKind::Primary, BtnSize::M)
                    .label("Создать")
                    .block()
                    .busy(busy)
                    .mark("invite-create")
                    .on_click(move |_, _, cx| {
                        create_account.update(cx, |a, cx| a.create_invite(cx))
                    }),
            )
    }

    fn created(&self, l: &Look, cx: &mut Context<Self>) -> Div {
        let p = l.p;
        let (created, today) = {
            let a = self.account.read(cx);
            (a.created.clone(), a.today)
        };
        let Some(c) = created else {
            return col();
        };
        let server = self.env.stores.session.read(cx).server.clone();
        // «для «Таня» · до 2 января 2027 · один раз», «вход в аккаунт «Мама» · до 2 января 2027 · один раз».
        let mut whom = vec![];
        let named = !c.invite.name.trim().is_empty();
        match (c.invite.second_device, named) {
            (true, true) => whom.push(format!("вход в аккаунт «{}»", c.invite.title())),
            (true, false) => whom.push("вход в аккаунт".into()),
            (false, true) => whom.push(format!("для «{}»", c.invite.title())),
            (false, false) => {}
        }
        whom.push(format!(
            "до {}",
            crate::fmt::date_long(c.invite.expires, today.year())
        ));
        if c.invite.admin {
            whom.push("админ".into());
        }
        whom.push("один раз".into());
        let (share_account, server_name) = (self.account.clone(), server.name().to_string());
        let code = c.code.clone();
        let toasts = self.env.stores.toasts.clone();
        let (done_account, nav) = (self.account.clone(), self.env.nav.clone());
        col()
            .gap(px(12.))
            .pb(px(8.))
            .child(
                col()
                    .items_center()
                    .gap(px(6.))
                    .py(px(18.))
                    .px(px(12.))
                    .rounded(px(R_LG))
                    .bg(p.subtle)
                    .child(overline(
                        l,
                        if c.invite.second_device {
                            "код нового входа"
                        } else {
                            "код приглашения"
                        },
                    ))
                    .child(marks::marked(
                        "invite-code",
                        text(l, NUM_L, p.ink, c.code.clone()).whitespace_nowrap(),
                    ))
                    .child(text(l, CAPTION, p.ink3, whom.join(" · ")).text_center()),
            )
            .child(
                Btn::new("invite-share", BtnKind::Primary, BtnSize::M)
                    .label("Поделиться ссылкой")
                    .icon(Ic::Share2)
                    .block()
                    .mark("invite-share")
                    .on_click(move |_, _, cx| {
                        share_account.update(cx, |a, cx| a.share_invite(&server_name, cx))
                    }),
            )
            .child(
                Btn::new("invite-copy", BtnKind::Secondary, BtnSize::M)
                    .label("Скопировать код")
                    .icon(Ic::Copy)
                    .block()
                    .mark("invite-copy")
                    .on_click(move |_, _, cx| {
                        copy_to_clipboard(&code, &toasts, "Код скопирован", cx)
                    }),
            )
            .child(
                row().justify_center().child(
                    Btn::new("invite-done", BtnKind::Tertiary, BtnSize::M)
                        .label("Готово")
                        .mark("invite-done")
                        .on_click(move |_, _, cx| {
                            done_account.update(cx, |a, cx| a.close_invite(cx));
                            nav.update(cx, |n, cx| n.close_sheet(cx));
                        }),
                ),
            )
            .child(
                text(
                    l,
                    CAPTION,
                    p.ink3,
                    "Код показан один раз: на сервере остаётся только его отпечаток.",
                )
                .text_center()
                .px(px(12.)),
            )
    }
}

impl Render for InviteSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        if self.account.read(cx).created.is_some() {
            self.created(&l, cx)
        } else {
            self.form(&l, cx)
        }
    }
}
