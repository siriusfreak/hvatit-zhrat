//! S36 · Админ: объявление — `/admin/announce` (DESIGN.md §10).
//!
//! The text (multi-line, focused when the screen opens), «так увидят»: the banner as people get it in the app
//! («Новости · сегодня»), «И в Telegram» with how many people still use the bot, «Отправить 14 людям»
//! (`PublishAnnouncement(text, telegram)`; the toast «Отправил: 14 в приложении, 8 в Telegram», «… 1 не дошло»),
//! «Отмена». The draft is kept while the person moves between screens.

use gpui::{
    AppContext as _, BoxShadow, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window, div, point,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Sizable as _,
    input::{InputEvent, Textarea, TextareaState},
};
use hz_core::platform::KeyboardKind;

use crate::{
    components::{Btn, BtnKind, BtnSize, col, controls::toggle, surface::card, text},
    design::{BODY, CAPTION, LABEL, R_LG, look},
    fmt::count,
    icons::{Ic, icon},
    marks,
    platform::{keyboard, keyboard_down_on_release},
    screens::{
        onboarding::kit::{
            self, SRow, back_action, back_label, bottom, centred, rows, screen, sectioned_in, top,
        },
        settings::account::{AccountEvent, AccountStore, Busy, PEOPLE_DATIVE, PERSONS},
    },
    shell::{Env, routes::Route},
};

pub struct AnnounceScreen {
    env: Env,
    account: Entity<AccountStore>,
    input: Entity<TextareaState>,
    /// The text has the focus (and raised the keyboard).
    focused: bool,
    _subs: Vec<Subscription>,
}

impl AnnounceScreen {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let draft = account
            .read(cx)
            .admin
            .as_ref()
            .map(|a| a.draft.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Что нового — коротко и на «ты»")
                .auto_grow(4, 12)
                .default_value(draft)
        });
        let subs = vec![
            cx.observe(&account, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &input,
                window,
                |this, input, ev: &InputEvent, _, cx| match ev {
                    InputEvent::Change => {
                        let v = input.read(cx).value().to_string();
                        this.account.update(cx, |a, cx| a.set_announcement(&v, cx));
                    }
                    InputEvent::Focus => {
                        this.focused = true;
                        keyboard(cx, true, KeyboardKind::Default);
                        cx.notify();
                    }
                    InputEvent::Blur => {
                        this.focused = false;
                        keyboard(cx, false, KeyboardKind::Default);
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => {}
                },
            ),
            cx.subscribe(&account, |this, _, ev: &AccountEvent, cx| {
                if *ev == AccountEvent::Published {
                    this.env.nav.update(cx, |n, cx| {
                        n.back(cx);
                    });
                }
            }),
        ];
        // The screen is for writing: the text has the focus (and the caret at its end) from the start.
        input.update(cx, |s, cx| {
            let end = s.value().len();
            s.set_selected_range(end..end, cx);
            s.focus(window, cx)
        });
        keyboard_down_on_release(cx, |this: &Self| this.focused);
        Self {
            env,
            account,
            input,
            focused: false,
            _subs: subs,
        }
    }
}

impl Render for AnnounceScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (admin, busy) = {
            let a = self.account.read(cx);
            (a.admin_view(), a.is_busy(Busy::Publish))
        };
        let top_bar = top(
            &l,
            Some((
                back_label(&self.env, &Route::AdminAnnounce, cx),
                back_action(&self.env),
            )),
            "Объявление",
            None,
        );
        let Some(a) = admin else {
            return screen("admin-announce", &l, top_bar, col(), cx);
        };
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        let (edge_w, edge_c) = if focused {
            (2.0, p.focus)
        } else {
            (1.5, p.field)
        };
        // The editor keeps 4 of padding on the sides (XSmall); the frame makes up the board's 16 / 14.
        let field = div()
            .id("admin-announce-field")
            .relative()
            .min_h(px(120.))
            .pl(px(16. - edge_w - 4.))
            .pr(px(16. - edge_w - 4.))
            .py(px(14. - edge_w))
            .rounded(px(R_LG))
            .bg(p.surface)
            .border(px(edge_w))
            .border_color(edge_c)
            .when(focused, |d| {
                d.shadow(vec![BoxShadow {
                    color: p.accent_tint,
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(4.),
                    inset: false,
                }])
            })
            .child(
                l.role(Textarea::new(&self.input).appearance(false).xsmall(), BODY)
                    .px_0()
                    .py_0()
                    .text_color(p.ink),
            )
            .child(marks::mark("admin-announce-field"));
        let text_now = a.draft.trim().to_string();
        let preview = card(&l)
            .flex_row()
            .items_start()
            .gap(px(12.))
            .p(px(14.))
            .child(icon(Ic::Megaphone, 20., p.accent_ink))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(text(&l, CAPTION, p.ink3, "Новости · сегодня"))
                    .child(text(
                        &l,
                        BODY,
                        if text_now.is_empty() { p.ink3 } else { p.ink },
                        if text_now.is_empty() {
                            "Здесь будет текст объявления.".to_string()
                        } else {
                            text_now.clone()
                        },
                    )),
            );
        let account = self.account.clone();
        let telegram = a.telegram;
        let in_bot = a.in_bot();
        let tg = rows(
            &l,
            vec![
                SRow::new("admin-announce-telegram-row", "И в Telegram")
                    .subtitle(format!("{} ещё в боте", count(in_bot as i64, PERSONS)))
                    .trailing(
                        div()
                            .relative()
                            .child(toggle(
                                &l,
                                "admin-announce-telegram-toggle",
                                "И в Telegram",
                                telegram,
                                false,
                                move |_, _, cx| {
                                    account.update(cx, |a, cx| {
                                        a.set_announcement_telegram(!telegram, cx)
                                    })
                                },
                            ))
                            .child(marks::mark("admin-announce-telegram")),
                    )
                    .min_h(56.),
            ],
        );
        let account = self.account.clone();
        let nav = self.env.nav.clone();
        let recipients = a.recipients();
        let body = col()
            .flex_1()
            .px(px(16.))
            .gap(px(10.))
            .child(text(&l, LABEL, p.ink2, "Текст").px(px(4.)))
            .child(field)
            .child(sectioned_in(&l, 10., "так увидят", None, preview))
            .child(tg)
            .child(
                bottom(cx, 0., 42.)
                    .child(
                        Btn::new("admin-announce-send", BtnKind::Primary, BtnSize::L)
                            .label(format!(
                                "Отправить {}",
                                count(recipients as i64, PEOPLE_DATIVE)
                            ))
                            .icon(Ic::Send)
                            .block()
                            .busy(busy)
                            .disabled(text_now.is_empty())
                            .mark("admin-announce-send")
                            .on_click(move |_, _, cx| account.update(cx, |a, cx| a.publish(cx))),
                    )
                    .child(centred(
                        Btn::new("admin-announce-cancel", BtnKind::Tertiary, BtnSize::M)
                            .label("Отмена")
                            .mark("admin-announce-cancel")
                            .on_click(move |_, _, cx| {
                                nav.update(cx, |n, cx| {
                                    n.back(cx);
                                })
                            }),
                    )),
            );
        screen("admin-announce", &l, top_bar, body, cx)
    }
}
