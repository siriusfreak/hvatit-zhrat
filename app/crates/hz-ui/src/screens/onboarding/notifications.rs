//! S09 · Напоминания — `/onboarding/notifications` (step 5) (DESIGN.md §10, §11).
//!
//! Two notifications as the system will show them (the app icon, the title, the time, the text of §11), then the
//! person picks what they want **before** the system prompt: drafts waiting, meal check-ins, water, the day's
//! summary, the morning weigh-in (the defaults of `ReminderSettings`: everything but the weigh-in). «Разрешить
//! уведомления» asks `notify.request`, then the core plans them (`reminders::plan` → `notify.schedule`); «Без
//! уведомлений» switches every reminder off. The quiet hours are named under the list.

use gpui::{
    AnyElement, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window, div, px,
};
use hz_core::storage::ReminderSettings;

use crate::{
    components::{Btn, BtnKind, BtnSize, col, controls::toggle, row, text},
    design::{CAPTION, CAPTION_M, H1, Look, R_XL, look, sh1},
    fmt::{count, words},
    icons::Ic,
    screens::{
        onboarding::{
            flow,
            kit::{self, SRow, app_icon, bottom, centred, dots, rows, screen_with, top},
        },
        settings::account::{AccountEvent, AccountStore, Busy, Step, clock},
    },
    shell::{Env, routes::Route},
};

/// A notification as iOS draws it on the lock screen, small: the app icon 30, the title, the time, the body.
pub fn notification_preview(l: &Look, title: &str, body: &str, time: &str) -> AnyElement {
    let p = l.p;
    row()
        .items_start()
        .gap(px(10.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(R_XL))
        .bg(p.surface_raised)
        .border_1()
        .border_color(p.line)
        .shadow(sh1(&p))
        .child(app_icon(30., 8.))
        .child(
            col()
                .flex_1()
                .min_w_0()
                .child(
                    row()
                        .justify_between()
                        .gap(px(8.))
                        .child(text(l, CAPTION_M, p.ink, title.to_string()))
                        .child(text(l, CAPTION, p.ink3, time.to_string()).whitespace_nowrap()),
                )
                .child(text(l, CAPTION, p.ink2, body.to_string())),
        )
        .into_any_element()
}

/// «9:00 · 13:30 · 19:30, если ещё пусто».
pub fn meals_line(r: &ReminderSettings) -> String {
    let times: Vec<String> = r
        .meals
        .iter()
        .filter(|m| m.enabled)
        .map(|m| clock(m.time))
        .collect();
    if times.is_empty() {
        return t!("выключены", "off").into();
    }
    let times = times.join(" · ");
    tf!(
        "{times}, если ещё пусто",
        "{times}, if nothing's logged yet"
    )
}

/// «в 12:00 и 18:00, если есть».
pub fn drafts_line(r: &ReminderSettings) -> String {
    let times: Vec<String> = r.drafts_times.iter().map(|t| clock(*t)).collect();
    match times.as_slice() {
        [] => t!("когда есть черновики", "when there are drafts").into(),
        [one] => tf!("в {one}, если есть", "at {one}, if there are any"),
        [rest @ .., last] => {
            let rest = rest.join(", ");
            tf!(
                "в {rest} и {last}, если есть",
                "at {rest} and {last}, if there are any"
            )
        }
    }
}

/// «Ночью — тишина, 22:30–7:30. Время меняется в настройках.»
pub fn quiet_line(r: &ReminderSettings) -> String {
    if r.quiet_from == r.quiet_to {
        return t!(
            "Время каждого напоминания меняется в настройках.",
            "You can change the time of each reminder in Settings."
        )
        .into();
    }
    let (from, to) = (clock(r.quiet_from), clock(r.quiet_to));
    tf!(
        "Ночью — тишина, {from}–{to}. Время меняется в настройках.",
        "Quiet at night, {from}–{to}. You can change the times in Settings."
    )
}

pub struct NotificationsScreen {
    env: Env,
    account: Entity<AccountStore>,
    _subs: Vec<Subscription>,
}

impl NotificationsScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let subs = vec![
            cx.observe(&account, |_, _, cx| cx.notify()),
            cx.subscribe(&account, |this, _, ev: &AccountEvent, cx| {
                if *ev == AccountEvent::NotificationsAnswered
                    && flow::on_top(&this.env, &Route::NotificationsPrimer, cx)
                {
                    this.next(cx);
                }
            }),
        ];
        Self {
            env,
            account,
            _subs: subs,
        }
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        if flow::onboarding(&self.env, cx) {
            flow::advance(&self.env, Step::Notifications, cx);
        } else {
            self.env.nav.update(cx, |n, cx| {
                n.back(cx);
            });
        }
    }
}

impl Render for NotificationsScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (r, busy) = {
            let a = self.account.read(cx);
            (a.settings.reminders.clone(), a.is_busy(Busy::Notifications))
        };
        let onboarding = flow::onboarding(&self.env, cx);
        let top_bar = top(
            &l,
            kit::back(&self.env, &Route::NotificationsPrimer, cx),
            "",
            onboarding.then(|| dots(&l, Step::Notifications)),
        );

        let meals_on = r.meals.iter().any(|m| m.enabled);
        // (id, icon, title, sub, on, edit)
        type Edit = fn(&mut ReminderSettings, bool);
        let list: [(&str, Ic, &str, String, bool, Edit); 5] = [
            (
                "drafts",
                Ic::Images,
                t!("Черновики ждут", "Drafts waiting"),
                drafts_line(&r),
                r.drafts,
                |r, on| r.drafts = on,
            ),
            (
                "meals",
                Ic::Utensils,
                t!("Приёмы пищи", "Meals"),
                meals_line(&ReminderSettings {
                    meals: r
                        .meals
                        .iter()
                        .map(|m| hz_core::storage::MealSlot {
                            enabled: true,
                            ..m.clone()
                        })
                        .collect(),
                    ..r.clone()
                }),
                meals_on,
                |r, on| r.meals.iter_mut().for_each(|m| m.enabled = on),
            ),
            (
                "water",
                Ic::GlassWater,
                t!("Вода", "Water"),
                {
                    let every = count(2, words::HOURS);
                    tf!(
                        "раз в {every}, только если отстаёшь",
                        "every {every}, only if you're behind"
                    )
                },
                r.water,
                |r, on| r.water = on,
            ),
            (
                "summary",
                Ic::Moon,
                t!("Итог дня", "Daily summary"),
                clock(r.summary_time),
                r.summary,
                |r, on| r.summary = on,
            ),
            (
                "weigh",
                Ic::Scale,
                t!("Утреннее взвешивание", "Morning weigh-in"),
                clock(r.weigh_in_time),
                r.weigh_in,
                |r, on| r.weigh_in = on,
            ),
        ];
        let group: Vec<_> = list
            .into_iter()
            .map(|(id, ic, title, sub, on, edit)| {
                let account = self.account.clone();
                let tg = toggle(
                    &l,
                    format!("notifications-{id}-toggle"),
                    title,
                    on,
                    false,
                    move |_, _, cx| {
                        account.update(cx, |a, cx| {
                            a.edit_reminders(
                                |r| {
                                    r.enabled = true;
                                    edit(r, !on)
                                },
                                cx,
                            )
                        })
                    },
                );
                SRow::new(format!("notifications-{id}"), title)
                    .icon(ic)
                    .subtitle(sub)
                    .trailing(
                        div()
                            .relative()
                            .child(tg)
                            .child(crate::marks::mark(format!("notifications-{id}"))),
                    )
            })
            .collect();

        let account = self.account.clone();
        let none = cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
            this.account.update(cx, |a, cx| a.notifications_off(cx));
            this.next(cx);
        });
        let body = col()
            .flex_1()
            .px(px(20.))
            .pt(px(4.))
            .child(
                col()
                    .gap(px(8.))
                    .child(notification_preview(
                        &l,
                        t!("Обед?", "Lunch?"),
                        t!(
                            "Одно фото — и обед в дневнике. Считать калории — моя работа.",
                            "One photo and your lunch is in the diary. Counting calories is my job."
                        ),
                        "13:30",
                    ))
                    .child(notification_preview(
                        &l,
                        t!("Черновики ждут", "Drafts are waiting"),
                        // The notification's own words (variant 1 of the reminders).
                        &hz_core::reminders::drafts_body(2, 1),
                        "18:00",
                    )),
            )
            .child(
                text(
                    &l,
                    H1,
                    p.ink,
                    t!("Напомню без занудства", "Reminders, not nagging"),
                )
                .mt(px(18.)),
            )
            .child(rows(&l, group).mt(px(12.)))
            .child(text(&l, CAPTION, p.ink3, quiet_line(&r)).mt(px(10.)));
        let foot = bottom(cx, 20., 40.)
            .child(
                Btn::new("notifications-allow", BtnKind::Primary, BtnSize::L)
                    .label(t!("Разрешить уведомления", "Allow notifications"))
                    .icon(Ic::Bell)
                    .block()
                    .busy(busy)
                    .mark("notifications-allow")
                    .on_click(move |_, _, cx| {
                        account.update(cx, |a, cx| a.request_notifications(cx))
                    }),
            )
            .child(centred(
                Btn::new("notifications-none", BtnKind::Tertiary, BtnSize::M)
                    .label(t!("Без уведомлений", "No notifications"))
                    .mark("notifications-none")
                    .on_click(none),
            ));
        screen_with("notifications", &l, top_bar, body, foot, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hz_core::storage::ClockTime;

    #[test]
    fn the_lines_follow_the_settings() {
        crate::i18n::with_locale(crate::i18n::Locale::Ru, the_lines_in_russian);
    }

    fn the_lines_in_russian() {
        assert_eq!(
            hz_core::reminders::drafts_body(2, 1),
            "Я разобрал фото: 2\u{00A0}черновика ждут твоего «да»."
        );
        let mut r = ReminderSettings::default();
        assert_eq!(meals_line(&r), "9:00 · 13:30 · 19:30, если ещё пусто");
        assert_eq!(drafts_line(&r), "в 12:00 и 18:00, если есть");
        assert_eq!(
            quiet_line(&r),
            "Ночью — тишина, 22:30–7:30. Время меняется в настройках."
        );
        r.meals[1].enabled = false;
        assert_eq!(meals_line(&r), "9:00 · 19:30, если ещё пусто");
        r.drafts_times = vec![ClockTime::new(12, 0)];
        assert_eq!(drafts_line(&r), "в 12:00, если есть");
        r.drafts_times.push(ClockTime::new(15, 0));
        r.drafts_times.push(ClockTime::new(18, 0));
        assert_eq!(drafts_line(&r), "в 12:00, 15:00 и 18:00, если есть");
        r.meals.iter_mut().for_each(|m| m.enabled = false);
        assert_eq!(meals_line(&r), "выключены");
    }

    #[test]
    fn the_lines_in_english() {
        crate::i18n::with_locale(crate::i18n::Locale::En, || {
            let mut r = ReminderSettings::default();
            assert_eq!(
                meals_line(&r),
                "9:00 · 13:30 · 19:30, if nothing's logged yet"
            );
            assert_eq!(drafts_line(&r), "at 12:00 and 18:00, if there are any");
            assert_eq!(
                quiet_line(&r),
                "Quiet at night, 22:30–7:30. You can change the times in Settings."
            );
            r.meals.iter_mut().for_each(|m| m.enabled = false);
            assert_eq!(meals_line(&r), "off");
            r.drafts_times.clear();
            assert_eq!(drafts_line(&r), "when there are drafts");
        });
    }
}
