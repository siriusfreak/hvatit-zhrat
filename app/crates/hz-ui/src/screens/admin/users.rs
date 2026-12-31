//! S35 · Админ: люди — `/admin/users` (only `Me.is_admin`) (DESIGN.md §10), and the access sheet of one person.
//!
//! Counters only, never meals or photos (`ListUsers`): how many people, active this week, waiting. «ждут доступа»:
//! each request with ✓ (`SetAccess(APPROVED)`) and ✕ (`SetAccess(BLOCKED)`), both with an undo toast; «все» with
//! where they write, the week's meals and their access as a word; a tap opens «Открыть доступ / Закрыть доступ».
//! The server's state (`GetSystemStatus`), failures in `bad_ink`. The megaphone in the top bar writes an
//! announcement (S36). On a server in local mode (ADR-0002) the invites come under the counters
//! ([`super::invites`]): the identity provider of the other modes decides who signs in. There your own row opens
//! «Новый вход для себя» (a second phone, or the way back after a sign-out, which closes the device's session for
//! good); a new login into anyone else's account is the server operator's (`foodbot invite --for-user`) — it would
//! open that person's diary, and administrators see counters only — and their sheet says so.

use gpui::{
    App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use hz_core::server::AuthMode;
use jiff::civil::Date;

use crate::{
    components::{
        Btn, BtnKind, BtnSize,
        button::icon_button,
        chips::{TagKind, tag},
        chrome::avatar,
        col, row, text,
    },
    design::{BODY, BODY_M, CAPTION, Look, NUM_L, look},
    fmt::count,
    icons::{Ic, icon, icon_w},
    marks,
    screens::{
        onboarding::kit::{
            self, SRow, back_action, back_label, list_end, rows, screen, sectioned_in,
            sectioned_noted, top,
        },
        settings::account::{Access, AccountStore, InviteFor, PEOPLE, User},
    },
    shell::{
        Env,
        routes::{Route, Sheet},
    },
};

/// How many people «все» shows before «Показать всех».
pub const FIRST: usize = 4;

/// The gap of the screen's column (the board's `gap: 10px`); a section's group sits 4 under its header.
const GAP: f32 = 10.;

/// The access of a person in a word and its tag's kind: «админ», «доступ», «закрыт», «ждёт».
fn access_word(u: &User) -> (TagKind, &'static str) {
    match (u.is_admin, u.access) {
        (true, _) => (TagKind::Plain, t!("админ", "admin")),
        (_, Access::Approved) => (TagKind::Good, t!("доступ", "approved")),
        (_, Access::Blocked) => (TagKind::Bad, t!("закрыт", "blocked")),
        (_, Access::Pending) => (TagKind::Warn, t!("ждёт", "waiting")),
    }
}

/// The access of a person as a tag.
fn access_tag(l: &Look, u: &User) -> gpui::Div {
    let (kind, word) = access_word(u);
    tag(l, kind, None, word)
}

/// The first letter of a name for the avatar.
fn letter(name: &str) -> String {
    name.chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".into())
}

pub struct UsersScreen {
    env: Env,
    account: Entity<AccountStore>,
    /// «Показать всех» was tapped.
    expanded: bool,
    _subs: Vec<Subscription>,
}

impl UsersScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let local = env.stores.session.read(cx).server.mode == AuthMode::Local;
        let subs = vec![
            cx.observe(&account, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.session, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.feedback, |_, _, cx| cx.notify()),
            // Access changes still in their undo window go out when the person leaves the screen.
            cx.subscribe(&env.nav, |this, _, _: &crate::shell::nav::Navigated, cx| {
                let here = this.env.nav.read(cx).stack().last() == Some(&Route::AdminUsers);
                if !here {
                    this.account.update(cx, |a, cx| a.flush_held(cx));
                }
            }),
        ];
        account.update(cx, |a, cx| {
            a.load_admin(cx);
            if local {
                a.load_invites(cx);
            }
        });
        Self {
            env,
            account,
            expanded: false,
            _subs: subs,
        }
    }

    fn request_row(&self, l: &Look, u: &User, today: Date) -> SRow {
        let p = l.p;
        let (a1, a2) = (self.account.clone(), self.account.clone());
        let id = u.id;
        let approve = div()
            .relative()
            .child(
                div()
                    .id(format!("admin-users-approve-{id}"))
                    .size(px(44.))
                    .rounded(px(22.))
                    .bg(p.good_tint)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .role(Role::Button)
                    .aria_label(tf!("Открыть доступ: {}", "Approve: {}", u.name))
                    .child(icon_w(Ic::Check, 20., 2.6, p.good_ink))
                    .on_click(move |_, _, cx| {
                        a1.update(cx, |a, cx| a.set_access(id, Access::Approved, cx))
                    }),
            )
            .child(marks::mark(format!("admin-users-approve-{id}")));
        let block = div()
            .relative()
            .child(
                div()
                    .id(format!("admin-users-block-{id}"))
                    .size(px(44.))
                    .rounded(px(22.))
                    .border(px(1.5))
                    .border_color(p.line_strong)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .role(Role::Button)
                    .aria_label(tf!("Закрыть доступ: {}", "Block: {}", u.name))
                    .child(icon_w(Ic::X, 20., 2.4, p.ink2))
                    .on_click(move |_, _, cx| {
                        a2.update(cx, |a, cx| a.set_access(id, Access::Blocked, cx))
                    }),
            )
            .child(marks::mark(format!("admin-users-block-{id}")));
        SRow::new(format!("admin-users-request-{id}"), u.name.clone())
            .leading(avatar(l, &letter(&u.name), 38.))
            .title_role(BODY_M)
            .subtitle(u.request_line(today))
            .trailing(approve)
            .trailing(block)
            .min_h(62.)
    }

    /// A row of «все»; a tap opens the person's sheet (yours too on a server in local mode: «Новый вход»).
    fn user_row(&self, l: &Look, u: &User, index: usize, today: Date, local: bool) -> SRow {
        let nav = self.env.nav.clone();
        let id = u.id;
        let me = u.is_me && !local;
        let mut r = SRow::new(format!("admin-users-user-{id}"), u.name.clone())
            .leading(avatar(l, &letter(&u.name), 34.))
            .subtitle(u.usage_line(today, index == 0))
            .value(access_tag(l, u))
            // The screen reader hears the access with the name («Мама, доступ»), as the tag shows it.
            .a11y(format!("{}, {}", u.name, access_word(u).1))
            .min_h(58.)
            .mark(format!("admin-users-user-{id}"));
        if !me {
            r = r.on_click(move |_, _, cx| {
                nav.update(cx, |n, cx| n.open_sheet(Sheet::UserAccess { id }, cx))
            });
        }
        r
    }
}

impl Render for UsersScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (admin, today) = {
            let a = self.account.read(cx);
            (a.admin_view(), a.today)
        };
        let nav = self.env.nav.clone();
        let megaphone = icon_button(
            &l,
            "admin-users-announce",
            Ic::Megaphone,
            false,
            t!("Объявление", "Announcement"),
            move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::AdminAnnounce, cx)),
        )
        .relative()
        .child(marks::mark("admin-users-announce"));
        let top_bar = top(
            &l,
            Some((
                back_label(&self.env, &Route::AdminUsers, cx),
                back_action(&self.env),
            )),
            t!("Люди", "People"),
            Some(megaphone.into_any_element()),
        );
        let Some(a) = admin else {
            let body = col().px(px(16.)).child(text(
                &l,
                BODY,
                p.ink2,
                t!(
                    "Этот раздел — только для администратора.",
                    "This section is for admins only."
                ),
            ));
            return screen("admin-users", &l, top_bar, body, cx);
        };

        // Three counters spread over the card as on the board, at least 12 apart; when they do not fit (large
        // text) a label of several words wraps under its number, a one-word label never breaks, and none runs
        // into the next counter.
        let counter = |v: usize, label: String| {
            let one_word = !label.contains(' ');
            col()
                .when(one_word, |d| d.flex_none())
                .when(!one_word, |d| d.min_w_0())
                .child(text(&l, NUM_L, p.ink, crate::fmt::int(v as i64)).whitespace_nowrap())
                .child(text(&l, CAPTION, p.ink3, label).when(one_word, |d| d.whitespace_nowrap()))
        };
        let total = a.total();
        let people_word = count(total as i64, PEOPLE)
            .split_once('\u{00A0}')
            .map(|(_, w)| w.to_string())
            .unwrap_or_default();
        let counters = row()
            .items_start()
            .justify_between()
            .gap(px(12.))
            .px(px(4.))
            .py(px(6.))
            .child(counter(total, people_word))
            .child(counter(
                a.active_week(),
                t!("активны за неделю", "active this week").into(),
            ))
            .child(counter(a.pending().len(), t!("ждут", "waiting").into()));

        let pending = a.pending();
        let waiting = (!pending.is_empty()).then(|| {
            sectioned_in(
                &l,
                GAP,
                t!("ждут доступа", "waiting for access"),
                None,
                rows(
                    &l,
                    pending
                        .iter()
                        .map(|u| self.request_row(&l, u, today))
                        .collect(),
                ),
            )
        });

        let others = a.others();
        let shown = if self.expanded {
            others.len()
        } else {
            others.len().min(FIRST)
        };
        let local = self.env.stores.session.read(cx).server.mode == AuthMode::Local;
        let mut list: Vec<_> = others
            .iter()
            .take(shown)
            .enumerate()
            .map(|(i, u)| self.user_row(&l, u, i, today, local))
            .collect();
        let rest = others.len() - shown;
        if rest > 0 {
            let this = cx.entity().downgrade();
            list.push(
                SRow::new("admin-users-more", t!("Показать всех", "Show everyone"))
                    .title_color(p.accent_ink)
                    .value_text(tf!("ещё {rest}", "{rest} more"))
                    .trailing(icon(Ic::ChevronDown, 18., p.ink3))
                    .min_h(46.)
                    .mark("admin-users-more")
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |s, cx| {
                            s.expanded = true;
                            cx.notify();
                        });
                    }),
            );
        }
        let everyone = sectioned_noted(
            &l,
            GAP,
            t!("все", "everyone"),
            t!("только счётчики, не еда", "counts only, not food"),
            rows(&l, list),
        );

        let status = &a.system;
        let system = row()
            .items_start()
            .gap(px(10.))
            .px(px(4.))
            .py(px(6.))
            .child(icon(
                Ic::Activity,
                18.,
                if status.ok() { p.good_ink } else { p.bad_ink },
            ))
            .child(
                text(
                    &l,
                    CAPTION,
                    if status.ok() { p.ink2 } else { p.bad_ink },
                    status.line(),
                )
                .flex_1(),
            );

        let invites = local.then(|| super::invites::section(&l, &self.env, GAP, cx));
        let body = col()
            .px(px(16.))
            .pb(px(list_end(cx, 40.)))
            .gap(px(GAP))
            .child(counters)
            .children(invites)
            .children(waiting)
            .child(everyone)
            .child(system)
            .children(
                crate::screens::feedback::admin::users_row(&l, &self.env, cx)
                    .map(|r| rows(&l, vec![r])),
            );
        screen("admin-users", &l, top_bar, body, cx)
    }
}

// ---------------------------------------------------------------- the access sheet

/// One person's access: «Открыть доступ» / «Закрыть доступ» (with the same undo toast as ✓ / ✕); on a server in
/// local mode who brings them back into their account; your own sheet there has «Новый вход для себя» only.
pub struct UserAccessSheet {
    env: Env,
    account: Entity<AccountStore>,
    id: i64,
    _subs: Vec<Subscription>,
}

impl UserAccessSheet {
    pub fn new(env: Env, id: i64, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let subs = vec![cx.observe(&account, |_, _, cx| cx.notify())];
        Self {
            env,
            account,
            id,
            _subs: subs,
        }
    }

    fn set(&self, access: Access) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        let (account, nav, id) = (self.account.clone(), self.env.nav.clone(), self.id);
        move |_, _, cx| {
            account.update(cx, |a, cx| a.set_access(id, access, cx));
            nav.update(cx, |n, cx| n.close_sheet(cx));
        }
    }

    /// «Новый вход для себя»: the code sheet for the administrator's own account.
    fn new_login(&self) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        let (account, nav) = (self.account.clone(), self.env.nav.clone());
        move |_, _, cx| {
            account.update(cx, |a, cx| a.open_invite(InviteFor::Me, cx));
            nav.update(cx, |n, cx| n.open_sheet(Sheet::NewLogin, cx));
        }
    }
}

impl Render for UserAccessSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (user, today) = {
            let a = self.account.read(cx);
            (a.users().into_iter().find(|u| u.id == self.id), a.today)
        };
        let Some(u) = user else {
            return col().child(text(
                &l,
                BODY,
                p.ink2,
                t!("Человек не найден.", "Person not found."),
            ));
        };
        let head = row()
            .gap(px(12.))
            .child(avatar(&l, &letter(&u.name), 44.))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(text(&l, BODY_M, p.ink, u.name.clone()))
                    .child(text(&l, CAPTION, p.ink3, u.usage_line(today, true))),
            )
            .child(access_tag(&l, &u));
        let local = self.env.stores.session.read(cx).server.mode == AuthMode::Local;
        let mut buttons = vec![];
        // Your own sheet (local mode only): no access of yours to change here, only a new login.
        if u.is_me {
            buttons.push(
                Btn::new("user-new-login", BtnKind::Primary, BtnSize::M)
                    .label(t!("Новый вход для себя", "New sign-in for myself"))
                    .icon(Ic::KeyRound)
                    .block()
                    .mark("user-new-login")
                    .on_click(self.new_login())
                    .into_any_element(),
            );
            return col()
                .gap(px(16.))
                .pb(px(8.))
                .child(head)
                .child(text(
                    &l,
                    CAPTION,
                    p.ink3,
                    t!(
                        "Код для второго телефона — или чтобы вернуться после выхода: выход закрывает вход на этом \
                         устройстве насовсем. Если других администраторов нет, без такого кода вернуть доступ \
                         сможет только тот, у кого есть доступ к самому серверу.",
                        "A code for a second phone, or to come back after signing out: signing out ends the sign-in \
                         on this device for good. If there are no other admins, without such a code only someone \
                         with access to the server itself can let you back in."
                    ),
                ))
                .child(col().gap(px(8.)).children(buttons));
        }
        if u.access != Access::Approved {
            buttons.push(
                Btn::new("user-access-open", BtnKind::Primary, BtnSize::M)
                    .label(t!("Открыть доступ", "Open access"))
                    .icon(Ic::Check)
                    .block()
                    .mark("user-access-open")
                    .on_click(self.set(Access::Approved))
                    .into_any_element(),
            );
        }
        if u.access != Access::Blocked {
            buttons.push(
                Btn::new("user-access-close", BtnKind::Secondary, BtnSize::M)
                    .label(t!("Закрыть доступ", "Close access"))
                    .icon(Ic::Lock)
                    .block()
                    .mark("user-access-close")
                    .on_click(self.set(Access::Blocked))
                    .into_any_element(),
            );
        }
        // Who makes a new login into this account (a second phone, the way back after a sign-out): never the app.
        let new_login = local.then(|| {
            text(
                &l,
                CAPTION,
                p.ink3,
                tf!(
                    "Новый вход в этот аккаунт — второй телефон, вход после выхода — создаёт оператор сервера \
                     командой foodbot invite --for-user {}: код открыл бы чужой дневник, а администратору видны \
                     только счётчики.",
                    "A new sign-in to this account (a second phone, after signing out) is made by the server's \
                     operator with foodbot invite --for-user {}: the code would open someone else's diary, and \
                     admins see only counts.",
                    u.id
                ),
            )
            .relative()
            .child(marks::mark("user-operator-note"))
        });
        col()
            .gap(px(16.))
            .pb(px(8.))
            .child(head)
            .child(text(
                &l,
                CAPTION,
                p.ink3,
                t!(
                    "Закрытый доступ не удаляет дневник: откроешь — всё на месте.",
                    "Closing access doesn't delete the diary: open it again and everything is there."
                ),
            ))
            .child(col().gap(px(8.)).children(buttons))
            .children(new_login)
    }
}
