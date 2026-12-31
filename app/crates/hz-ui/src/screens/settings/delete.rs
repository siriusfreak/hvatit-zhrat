//! S34 · Удалить аккаунт — `/settings/delete` (DESIGN.md §10, §12).
//!
//! What goes and cannot come back (meals, water, movement and weight; photos on the server and receipts; profile,
//! targets and bank), the Telegram warning when the bot's diary is linked, what stays (photos on the phone and in
//! Health, the Google or Yandex login). The danger outline «Удерживай, чтобы удалить» deletes after a 2-second
//! hold while a `bad_tint` fill grows left to right; letting go earlier cancels. A screen reader's double tap opens
//! the dialog «Удалить навсегда?» instead. Then `DeleteAccount(confirm=true)`, sign-out, S01 with «Аккаунт удалён».

use std::{rc::Rc, time::Duration};

use gpui::{
    AccessibleAction, Animation, AnimationExt as _, AnyElement, Context, Entity,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px, relative,
};

use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize, col,
        overlay::dialog,
        row, spinner,
        surface::{load_error, skeleton_line},
        text,
    },
    design::{BODY, BODY_M, BUTTON_L, CAPTION, H1, R_LG, R_XL, look},
    fmt::{count, words},
    icons::{Ic, icon, icon_w},
    marks,
    screens::{
        onboarding::kit::{
            self, back_action, back_label, bottom, centred, modal, screen_with, top,
        },
        settings::account::{AccountStore, Busy},
    },
    shell::{Env, routes::Route},
};

/// How long the button must be held.
pub const HOLD: Duration = Duration::from_secs(2);

pub struct DeleteScreen {
    env: Env,
    account: Entity<AccountStore>,
    /// The press being held: its number (a new animation each time) and the timer that deletes at its end.
    hold: Option<(u64, Task<()>)>,
    presses: u64,
    /// The screen reader's confirmation is open.
    confirm: bool,
    _subs: Vec<Subscription>,
}

impl DeleteScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let subs = vec![cx.observe(&account, |_, _, cx| cx.notify())];
        Self {
            env,
            account,
            hold: None,
            presses: 0,
            confirm: false,
            _subs: subs,
        }
    }

    fn press(&mut self, cx: &mut Context<Self>) {
        if self.account.read(cx).is_busy(Busy::Delete) {
            return;
        }
        self.presses += 1;
        let n = self.presses;
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOLD).await;
            let _ = this.update(cx, |s, cx| {
                if s.hold.as_ref().is_some_and(|(k, _)| *k == n) {
                    // Runs inside the held task itself: let it end instead of cancelling it.
                    if let Some((_, t)) = s.hold.take() {
                        t.detach();
                    }
                    s.account.update(cx, |a, cx| a.delete_account(cx));
                    cx.notify();
                }
            });
        });
        self.hold = Some((n, timer));
        cx.notify();
    }

    /// Let go before the end: nothing happens.
    fn release(&mut self, cx: &mut Context<Self>) {
        if self.hold.take().is_some() {
            cx.notify();
        }
    }

    fn hold_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let l = look(cx);
        let p = l.p;
        let deleting = self.account.read(cx).is_busy(Busy::Delete);
        let edge = 1.5;
        let inner = R_XL - edge;
        let fill = match (&self.hold, deleting) {
            (_, true) => Some(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(inner))
                    .bg(p.bad_tint)
                    .into_any_element(),
            ),
            (Some((n, _)), false) => Some(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(0.))
                    .rounded_tl(px(inner))
                    .rounded_bl(px(inner))
                    .bg(p.bad_tint)
                    .with_animation(
                        gpui::ElementId::Name(format!("delete-hold-{n}").into()),
                        Animation::new(HOLD),
                        move |d, t| {
                            let d = d.w(relative(t));
                            // The fill reaches the rounded end of the button: round its end too.
                            if t > 0.96 {
                                d.rounded_tr(px(inner)).rounded_br(px(inner))
                            } else {
                                d
                            }
                        },
                    )
                    .into_any_element(),
            ),
            _ => None,
        };
        let lead = if deleting {
            spinner(&l, "delete-spin", 20., p.bad_ink)
        } else {
            icon_w(Ic::Trash, 20., 2.2, p.bad_ink).into_any_element()
        };
        let this = cx.entity().downgrade();
        // 56 tall at the board's size; with large text the label wraps and the button grows with it (§4.4). The
        // label is drawn over the fill, which grows under it.
        div()
            .id("delete-hold")
            .relative()
            .min_h(px(56.))
            .w_full()
            .rounded(px(R_XL))
            .border(px(edge))
            .border_color(p.bad_ink)
            .cursor_pointer()
            .role(Role::Button)
            .aria_label(t!("Удалить аккаунт и данные", "Delete account and data"))
            .children(fill)
            .child(
                l.role(row(), BUTTON_L)
                    .relative()
                    .min_h(px(56. - 2. * edge))
                    .px(px(20. - edge))
                    .py(px(6.))
                    .justify_center()
                    .gap(px(8.))
                    .text_color(p.bad_ink)
                    .child(div().flex_none().child(lead))
                    .child(div().min_w_0().text_center().child(if deleting {
                        t!("Удаляю…", "Deleting…")
                    } else {
                        t!("Удерживай, чтобы удалить", "Hold to delete")
                    })),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.press(cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.release(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.release(cx)),
            )
            // VoiceOver / TalkBack: a double tap cannot hold; it asks instead.
            .on_a11y_action(AccessibleAction::Click, move |_, _, cx| {
                let _ = this.update(cx, |s, cx| {
                    s.confirm = true;
                    cx.notify();
                });
            })
            .child(marks::mark("delete-hold"))
            .into_any_element()
    }

    fn confirm_dialog(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let l = look(cx);
        let this = cx.entity().downgrade();
        let cancel: Action = Rc::new(move |_, cx| {
            let _ = this.update(cx, |s, cx| {
                s.confirm = false;
                cx.notify();
            });
        });
        let account = self.account.clone();
        let this = cx.entity().downgrade();
        let cancel2 = cancel.clone();
        let card = dialog(
            &l,
            t!("Удалить навсегда?", "Delete for good?"),
            t!(
                "Удалится всё, и вернуть не получится.",
                "Everything goes, and there's no getting it back.",
            ),
            vec![
                Btn::new("delete-confirm", BtnKind::DangerOutline, BtnSize::M)
                    .label(t!("Удалить аккаунт и данные", "Delete account and data"))
                    .block()
                    .mark("delete-confirm")
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |s, cx| {
                            s.confirm = false;
                            cx.notify();
                        });
                        account.update(cx, |a, cx| a.delete_account(cx));
                    })
                    .into_any_element(),
                Btn::new("delete-cancel", BtnKind::Tertiary, BtnSize::M)
                    .label(t!("Отмена", "Cancel"))
                    .block()
                    .mark("delete-cancel")
                    .on_click(move |_, w, cx| cancel2(w, cx))
                    .into_any_element(),
            ],
        );
        modal(&l, window, "delete", cancel, card)
    }
}

impl Render for DeleteScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (summary, failed, linked) = {
            let a = self.account.read(cx);
            (
                a.summary.clone(),
                a.summary_error.clone(),
                a.me.telegram.is_some(),
            )
        };
        let item = |ic: Ic, s: String| {
            row()
                .items_start()
                .gap(px(10.))
                .child(div().pt(px(2.)).child(icon(ic, 18., p.ink2)))
                .child(text(&l, BODY, p.ink, s).flex_1())
        };
        // No number that is not known: while the count is on its way, skeletons; when it failed, the words
        // without numbers and why, with «Повторить».
        let counted = |ic: Ic, id: &str, s: Option<String>, without: &str| match (s, &failed) {
            (Some(s), _) => item(ic, s).into_any_element(),
            (None, Some(_)) => item(ic, without.to_string()).into_any_element(),
            (None, None) => row()
                .items_center()
                .gap(px(10.))
                .h(px(22.))
                .child(icon(ic, 18., p.ink2))
                .child(
                    div()
                        .flex_1()
                        .child(skeleton_line(&l, id.to_string(), 0.7, 12.)),
                )
                .into_any_element(),
        };
        let meals = summary.as_ref().map(|s| {
            let meals = count(s.meals as i64, words::MEALS_FOOD);
            tf!(
                "{meals}, вода, движение и вес",
                "{meals}, water, movement and weight"
            )
        });
        let photos = summary.as_ref().map(|s| {
            let photos = count(s.photos as i64, words::PHOTOS);
            if s.receipts > 0 {
                let receipts = count(s.receipts as i64, words::RECEIPTS);
                tf!(
                    "{photos} на сервере и {receipts}",
                    "{photos} on the server and {receipts}"
                )
            } else {
                tf!("{photos} на сервере", "{photos} on the server")
            }
        });
        let retry = failed.as_ref().map(|e| {
            let account = self.account.clone();
            load_error(
                &l,
                "delete-summary-error",
                e,
                Box::new(move |_, _, cx| account.update(cx, |a, cx| a.retry_summary(cx))),
            )
            .mt(px(12.))
            .child(marks::mark("delete-summary-error"))
        });
        let warning = linked.then(|| {
            row()
                .items_start()
                .gap(px(10.))
                .mt(px(18.))
                .px(px(14.))
                .py(px(12.))
                .rounded(px(R_LG))
                .bg(p.bad_tint)
                .child(icon(Ic::TriangleAlert, 20., p.bad_ink))
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .child(text(
                            &l,
                            BODY_M,
                            p.ink,
                            t!(
                                "Дневник в Telegram тоже удалится",
                                "Your Telegram diary goes too",
                            ),
                        ))
                        .child(text(
                            &l,
                            CAPTION,
                            p.ink2,
                            t!(
                                "Он привязан к этому аккаунту: бот начнёт с нуля.",
                                "It's linked to this account: the bot starts from scratch.",
                            ),
                        )),
                )
        });
        let nav = self.env.nav.clone();
        let body = col()
            .flex_1()
            .px(px(20.))
            .pt(px(4.))
            .child(text(&l, H1, p.ink, Route::DeleteAccount.title()))
            .child(
                text(
                    &l,
                    BODY,
                    p.ink2,
                    t!(
                        "Удалится всё, и вернуть не получится:",
                        "Everything goes, and there's no getting it back:",
                    ),
                )
                .mt(px(8.)),
            )
            .child(
                col()
                    .gap(px(10.))
                    .mt(px(14.))
                    .child(counted(
                        Ic::Utensils,
                        "delete-meals-loading",
                        meals,
                        t!(
                            "Все приёмы пищи, вода, движение и вес",
                            "All meals, water, movement and weight",
                        ),
                    ))
                    .child(counted(
                        Ic::Images,
                        "delete-photos-loading",
                        photos,
                        t!(
                            "Все фото на сервере и чеки",
                            "All photos on the server and receipts",
                        ),
                    ))
                    .child(item(
                        Ic::PiggyBank,
                        t!("Профиль, норма и банк", "Profile, targets and bank").into(),
                    )),
            )
            .children(retry)
            .children(warning)
            .child(
                text(
                    &l,
                    CAPTION,
                    p.ink3,
                    t!(
                        "Фото на телефоне и в Здоровье останутся. Вход через Google или Яндекс тоже останется — он общий для других приложений.",
                        "Photos on the phone and in Health stay. Your Google or Yandex sign-in stays too: it's shared with other apps.",
                    ),
                )
                .mt(px(12.)),
            );
        let foot = bottom(cx, 20., 42.)
                    .child(self.hold_button(cx))
                    .child(
                        text(
                            &l,
                            CAPTION,
                            p.ink3,
                            t!(
                                "2\u{00A0}секунды · с VoiceOver и TalkBack — двойное касание и подтверждение",
                                "2\u{00A0}seconds · with VoiceOver or TalkBack: double-tap and confirm",
                            ),
                        )
                        .text_center(),
                    )
                    .child(centred(
                        Btn::new("delete-keep", BtnKind::Tertiary, BtnSize::M)
                            .label(t!("Оставить всё как есть", "Keep everything as it is"))
                            .mark("delete-keep")
                            .on_click(move |_, _, cx| {
                                nav.update(cx, |n, cx| {
                                    n.back(cx);
                                })
                            }),
                    ));
        let top_bar = top(
            &l,
            Some((
                back_label(&self.env, &Route::DeleteAccount, cx),
                back_action(&self.env),
            )),
            "",
            None,
        );
        let dialog = self.confirm.then(|| self.confirm_dialog(window, cx));
        screen_with("delete", &l, top_bar, body, foot, cx).children(dialog)
    }
}
