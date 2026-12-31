//! S33 · Напоминания — `/settings/reminders` (DESIGN.md §10, §11), and the sheets that edit a time and add one.
//!
//! The master switch «Напоминать»; «приёмы пищи» (if nothing is logged yet): each slot with its time chip and
//! switch, «+ Добавить время»; «и ещё»: water (every 2 hours 10–20, only while behind), the morning weigh-in (not
//! when a weight is already there), the day's summary, drafts waiting; «тишина»: the quiet hours. Every time is
//! editable; every change is kept and re-planned by the core (`reminders::plan` → `notify.schedule`). With the
//! notifications denied in the system, a banner leads to the system settings.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use hz_core::{
    platform::{KeyboardKind, NotifyAccess},
    storage::{ClockTime, MealSlot, ReminderSettings},
};

use crate::{
    components::{
        Btn, BtnKind, BtnSize,
        button::icon_button,
        col,
        controls::toggle,
        field::{FieldNote, TextField},
        row,
        surface::{BannerKind, banner},
        text,
    },
    design::{CAPTION, LABEL, Look, NUM_L, look},
    fmt::{count, words},
    icons::{Ic, icon},
    marks,
    screens::{
        onboarding::kit::{
            self, SRow, back_action, back_label, list_end, rows, screen, sectioned,
            sectioned_noted, time_chip, top,
        },
        settings::account::{AccountStore, clock},
    },
    shell::{
        Env,
        routes::{Route, Sheet},
    },
};

/// What a time sheet edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimeTarget {
    /// A meal check-in slot by its index.
    Meal(usize),
    WeighIn,
    Summary,
    /// Both times of «Черновики ждут».
    Drafts,
    /// The quiet hours: from, to.
    Quiet,
}

/// The times a target holds (one, or two for the drafts and the quiet hours).
fn times_of(r: &ReminderSettings, t: TimeTarget) -> Vec<ClockTime> {
    match t {
        TimeTarget::Meal(i) => r.meals.get(i).map(|m| vec![m.time]).unwrap_or_default(),
        TimeTarget::WeighIn => vec![r.weigh_in_time],
        TimeTarget::Summary => vec![r.summary_time],
        TimeTarget::Drafts => r.drafts_times.clone(),
        TimeTarget::Quiet => vec![r.quiet_from, r.quiet_to],
    }
}

fn set_times(r: &mut ReminderSettings, t: TimeTarget, v: &[ClockTime]) {
    match (t, v) {
        (TimeTarget::Meal(i), [x, ..]) => {
            if let Some(m) = r.meals.get_mut(i) {
                m.time = *x;
            }
            r.meals.sort_by_key(|m| m.time);
        }
        (TimeTarget::WeighIn, [x, ..]) => r.weigh_in_time = *x,
        (TimeTarget::Summary, [x, ..]) => r.summary_time = *x,
        (TimeTarget::Drafts, v) => {
            let mut v = v.to_vec();
            v.sort();
            v.dedup();
            r.drafts_times = v;
        }
        (TimeTarget::Quiet, [a, b]) => {
            r.quiet_from = *a;
            r.quiet_to = *b;
        }
        _ => {}
    }
}

/// «12:00 и 18:00» / «12:00 and 18:00».
fn and_list(times: &[ClockTime]) -> String {
    let t: Vec<String> = times.iter().map(|t| clock(*t)).collect();
    match t.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => {
            let rest = rest.join(", ");
            tf!("{rest} и {last}", "{rest} and {last}")
        }
    }
}

/// «22:30–7:30».
fn quiet_span(r: &ReminderSettings) -> String {
    if r.quiet_from == r.quiet_to {
        t!("выключена", "off").into()
    } else {
        format!("{}–{}", clock(r.quiet_from), clock(r.quiet_to))
    }
}

fn weigh_in_title() -> &'static str {
    t!("Утреннее взвешивание", "Morning weigh-in")
}

fn summary_title() -> &'static str {
    t!("Итог дня", "Daily summary")
}

fn drafts_title() -> &'static str {
    t!("Черновики ждут", "Drafts waiting")
}

fn quiet_title() -> &'static str {
    t!("Ночью не беспокоить", "Quiet at night")
}

/// One step of a time picker: hours wrap at 24, minutes go by 5 and wrap at 60.
pub fn step_time(t: ClockTime, hours: i32, minutes: i32) -> ClockTime {
    let total =
        (t.hour() as i32 * 60 + t.minute() as i32 + hours * 60 + minutes).rem_euclid(24 * 60);
    let mut m = total % 60;
    m -= m % 5;
    ClockTime::new((total / 60) as u8, m as u8)
}

pub struct RemindersScreen {
    env: Env,
    account: Entity<AccountStore>,
    _subs: Vec<Subscription>,
}

impl RemindersScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let subs = vec![cx.observe(&account, |_, _, cx| cx.notify())];
        Self {
            env,
            account,
            _subs: subs,
        }
    }

    fn edit(
        &self,
        f: fn(&mut ReminderSettings, bool),
        on: bool,
    ) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        let account = self.account.clone();
        move |_, _, cx| account.update(cx, |a, cx| a.edit_reminders(|r| f(r, on), cx))
    }

    fn open(&self, t: TimeTarget) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        let nav = self.env.nav.clone();
        move |_, _, cx| {
            nav.update(cx, |n, cx| {
                n.open_sheet(Sheet::ReminderTime { target: t }, cx)
            })
        }
    }
}

/// A switch with its e2e mark; `disabled` (the master switch is off): drawn at 40 % and deaf to taps.
fn switch(
    l: &Look,
    id: &str,
    label: &str,
    on: bool,
    disabled: bool,
    f: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .relative()
        .child(toggle(
            l,
            format!("{id}-toggle"),
            label.to_string(),
            on,
            disabled,
            // The row under it opens the time sheet: the switch keeps its tap to itself.
            move |ev, w, cx| {
                cx.stop_propagation();
                f(ev, w, cx)
            },
        ))
        .child(marks::mark(id.to_string()))
        .into_any_element()
}

impl Render for RemindersScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (r, denied) = {
            let a = self.account.read(cx);
            (
                a.settings.reminders.clone(),
                a.device.notify == NotifyAccess::Denied,
            )
        };
        let off = !r.enabled;
        // While «Напоминать» is off everything under it is drawn at 40 %, once, and nothing under it reacts: the
        // master switch is the way back. The marks stay, so a scripted tap finds the element and nothing happens.
        let chip = |id: String, label: String, mark: String, target: TimeTarget| {
            let open: Option<crate::components::OnClick> =
                (!off).then(|| Box::new(self.open(target)) as crate::components::OnClick);
            time_chip(&l, id, label, Some(mark), open).when(off, |d| d.opacity(0.4))
        };
        let tap = |row: SRow, target: TimeTarget| {
            if off {
                row
            } else {
                row.on_click(self.open(target))
            }
        };

        let master = rows(
            &l,
            vec![
                SRow::new("reminders-master-row", t!("Напоминать", "Remind me"))
                    .icon(Ic::Bell)
                    .trailing(switch(
                        &l,
                        "reminders-master",
                        t!("Напоминать", "Remind me"),
                        r.enabled,
                        false,
                        self.edit(|r, on| r.enabled = on, !r.enabled),
                    )),
            ],
        );

        let mut meal_rows: Vec<SRow> = r
            .meals
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let account = self.account.clone();
                let on = m.enabled;
                SRow::new(format!("reminders-meal-{i}"), m.display_label())
                    .trailing(chip(
                        format!("reminders-meal-{i}-time-chip"),
                        clock(m.time),
                        format!("reminders-meal-{i}-time"),
                        TimeTarget::Meal(i),
                    ))
                    .trailing(switch(
                        &l,
                        &format!("reminders-meal-{i}-switch"),
                        &m.display_label(),
                        on,
                        off,
                        move |_, _, cx| {
                            account.update(cx, |a, cx| {
                                a.edit_reminders(
                                    |r| {
                                        if let Some(m) = r.meals.get_mut(i) {
                                            m.enabled = !on
                                        }
                                    },
                                    cx,
                                )
                            })
                        },
                    ))
                    .min_h(48.)
                    .dim(off)
            })
            .collect();
        let nav = self.env.nav.clone();
        let add = SRow::new("reminders-add", t!("Добавить время", "Add a time"))
            .leading(icon(Ic::Plus, 18., p.accent_ink))
            .title_color(p.accent_ink)
            .min_h(46.)
            .dim(off)
            .mark("reminders-add");
        meal_rows.push(if off {
            add
        } else {
            add.on_click(move |_, _, cx| {
                nav.update(cx, |n, cx| n.open_sheet(Sheet::AddReminder, cx))
            })
        });

        let water_hours = hz_core::reminders::WATER_HOURS;
        let (every, from, to) = (
            count(2, words::HOURS),
            water_hours.first().copied().unwrap_or(10),
            water_hours.last().copied().unwrap_or(20),
        );
        let water_span = tf!(
            "раз в {every}, {from}–{to}, только если отстаёшь",
            "every {every}, {from}–{to}, only if you're behind"
        );
        let more = vec![
            SRow::new("reminders-water-row", t!("Вода", "Water"))
                .min_h(56.)
                .subtitle(water_span)
                .trailing(switch(
                    &l,
                    "reminders-water",
                    t!("Вода", "Water"),
                    r.water,
                    off,
                    self.edit(|r, on| r.water = on, !r.water),
                ))
                .dim(off),
            tap(
                SRow::new("reminders-weigh-row", weigh_in_title())
                    .min_h(56.)
                    .subtitle({
                        let at = clock(r.weigh_in_time);
                        tf!(
                            "{at} · не напомню, если вес уже есть",
                            "{at} · not if you've weighed in already"
                        )
                    })
                    .trailing(switch(
                        &l,
                        "reminders-weigh",
                        weigh_in_title(),
                        r.weigh_in,
                        off,
                        self.edit(|r, on| r.weigh_in = on, !r.weigh_in),
                    ))
                    .dim(off)
                    .mark("reminders-weigh-time"),
                TimeTarget::WeighIn,
            ),
            tap(
                SRow::new("reminders-summary-row", summary_title())
                    .min_h(56.)
                    .subtitle(clock(r.summary_time))
                    .trailing(switch(
                        &l,
                        "reminders-summary",
                        summary_title(),
                        r.summary,
                        off,
                        self.edit(|r, on| r.summary = on, !r.summary),
                    ))
                    .dim(off)
                    .mark("reminders-summary-time"),
                TimeTarget::Summary,
            ),
            tap(
                SRow::new("reminders-drafts-row", drafts_title())
                    .min_h(56.)
                    .subtitle({
                        let times = and_list(&r.drafts_times);
                        tf!(
                            "{times}, если есть незаписанные",
                            "{times}, if any aren't logged yet"
                        )
                    })
                    .trailing(switch(
                        &l,
                        "reminders-drafts",
                        drafts_title(),
                        r.drafts,
                        off,
                        self.edit(|r, on| r.drafts = on, !r.drafts),
                    ))
                    .dim(off)
                    .mark("reminders-drafts-time"),
                TimeTarget::Drafts,
            ),
        ];

        let quiet = rows(
            &l,
            vec![
                SRow::new("reminders-quiet", quiet_title())
                    .icon(Ic::Moon)
                    .trailing(chip(
                        "reminders-quiet-chip".into(),
                        quiet_span(&r),
                        "reminders-quiet".into(),
                        TimeTarget::Quiet,
                    ))
                    .dim(off),
            ],
        );

        let account = self.account.clone();
        let denied_banner = denied.then(|| {
            banner(
                &l,
                "reminders-denied",
                BannerKind::Attention,
                Ic::Bell,
                None,
                t!(
                    "Уведомления выключены в системе",
                    "Notifications are turned off in system settings",
                ),
                Some((
                    t!("Открыть настройки", "Open settings"),
                    Box::new(move |_, _, cx| {
                        account.update(cx, |a, cx| a.open_system_settings(cx))
                    }),
                )),
            )
        });

        let body = col()
            .px(px(16.))
            .pb(px(list_end(cx, 40.)))
            .gap(px(8.))
            .children(denied_banner)
            .child(master)
            .child(sectioned_noted(
                &l,
                8.,
                t!("приёмы пищи", "meals"),
                t!("если ещё не записано", "if not logged yet"),
                rows(&l, meal_rows),
            ))
            .child(sectioned(&l, t!("и ещё", "also"), None, rows(&l, more)))
            .child(sectioned(&l, t!("тишина", "quiet hours"), None, quiet));
        let top_bar = top(
            &l,
            Some((
                back_label(&self.env, &Route::Reminders, cx),
                back_action(&self.env),
            )),
            Route::Reminders.title(),
            None,
        );
        screen("reminders", &l, top_bar, body, cx)
    }
}

// ---------------------------------------------------------------- the time sheet

/// A picker of one time: hours and minutes, each with ▲ / ▼ (minutes by 5). The hour has no leading zero, as
/// times in settings («7:30», §4.3). The steppers' marks are `<id>-h-up`, `<id>-h-down`, `<id>-m-up`, `<id>-m-down`.
fn picker(
    l: &Look,
    id: &str,
    label: Option<&str>,
    t: ClockTime,
    on_step: impl Fn(i32, i32, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let p = l.p;
    let on_step = std::rc::Rc::new(on_step);
    let column = |unit: &str, value: String, h: i32, m: i32| {
        // ▲ (`dir` "up", forward by `h`:`m`) or ▼ ("down", back), with its mark.
        let step = |dir: &str, ic: Ic, label: &'static str, sign: i32| {
            let name = format!("{id}-{unit}-{dir}");
            let f = on_step.clone();
            icon_button(l, name.clone(), ic, true, label, move |_, w, cx| {
                f(sign * h, sign * m, w, cx)
            })
            .relative()
            .child(marks::mark(name))
        };
        let (more, less) = if unit == "h" {
            (
                t!("Час вперёд", "Hour later"),
                t!("Час назад", "Hour earlier"),
            )
        } else {
            (
                t!("Минуты вперёд", "Minutes later"),
                t!("Минуты назад", "Minutes earlier"),
            )
        };
        col()
            .items_center()
            .gap(px(4.))
            .child(step("up", Ic::ChevronUp, more, 1))
            .child(text(l, NUM_L, p.ink, value).flex_none().whitespace_nowrap())
            .child(step("down", Ic::ChevronDown, less, -1))
    };
    col()
        .flex_1()
        .items_center()
        .gap(px(6.))
        .children(label.map(|s| text(l, CAPTION, p.ink3, s.to_string())))
        .child(
            row()
                .gap(px(10.))
                .child(column("h", t.hour().to_string(), 1, 0))
                .child(text(l, NUM_L, p.ink, ":"))
                .child(column("m", format!("{:02}", t.minute()), 0, 5)),
        )
        .into_any_element()
}

/// The sheet that edits the time(s) of a reminder; for a meal slot it also removes it.
pub struct ReminderTimeSheet {
    env: Env,
    account: Entity<AccountStore>,
    target: TimeTarget,
    times: Vec<ClockTime>,
}

impl ReminderTimeSheet {
    pub fn new(env: Env, target: TimeTarget, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let times = times_of(&account.read(cx).settings.reminders, target);
        Self {
            env,
            account,
            target,
            times,
        }
    }

    fn save(&mut self, _: &gpui::ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let (target, times) = (self.target, self.times.clone());
        self.account.update(cx, |a, cx| {
            a.edit_reminders(|r| set_times(r, target, &times), cx)
        });
        self.env.nav.update(cx, |n, cx| n.close_sheet(cx));
    }

    fn remove(&mut self, _: &gpui::ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if let TimeTarget::Meal(i) = self.target {
            self.account.update(cx, |a, cx| {
                a.edit_reminders(
                    |r| {
                        if i < r.meals.len() {
                            r.meals.remove(i);
                        }
                    },
                    cx,
                )
            });
        }
        self.env.nav.update(cx, |n, cx| n.close_sheet(cx));
    }
}

impl Render for ReminderTimeSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let r = self.account.read(cx).settings.reminders.clone();
        let (what, labels): (String, [&str; 2]) = match self.target {
            TimeTarget::Meal(i) => (
                r.meals
                    .get(i)
                    .map(|m| m.display_label())
                    .unwrap_or_default(),
                ["", ""],
            ),
            TimeTarget::WeighIn => (weigh_in_title().into(), ["", ""]),
            TimeTarget::Summary => (summary_title().into(), ["", ""]),
            TimeTarget::Drafts => (
                drafts_title().into(),
                [t!("первое", "first"), t!("второе", "second")],
            ),
            TimeTarget::Quiet => (quiet_title().into(), [t!("с", "from"), t!("до", "to")]),
        };
        let this = cx.entity().downgrade();
        let pickers: Vec<AnyElement> = self
            .times
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let this = this.clone();
                let label = (self.times.len() > 1).then_some(labels[i.min(1)]);
                picker(&l, &format!("time-{i}"), label, *t, move |h, m, _, cx| {
                    let _ = this.update(cx, |s, cx| {
                        if let Some(t) = s.times.get_mut(i) {
                            *t = step_time(*t, h, m);
                        }
                        cx.notify();
                    });
                })
            })
            .collect();
        col()
            .gap(px(16.))
            .pb(px(8.))
            .child(text(&l, LABEL, p.ink2, what))
            .child(row().justify_center().gap(px(24.)).children(pickers))
            .child(
                Btn::new("reminder-time-save", BtnKind::Primary, BtnSize::M)
                    .label(t!("Сохранить", "Save"))
                    .block()
                    .mark("reminder-time-save")
                    .on_click(cx.listener(Self::save)),
            )
            .children(matches!(self.target, TimeTarget::Meal(_)).then(|| {
                row().justify_center().child(
                    Btn::new("reminder-remove", BtnKind::DangerText, BtnSize::M)
                        .label(t!("Убрать напоминание", "Remove reminder"))
                        .mark("reminder-remove")
                        .on_click(cx.listener(Self::remove)),
                )
            }))
    }
}

// ---------------------------------------------------------------- «Добавить время»

/// «+ Добавить время»: a label and a time for one more meal check-in.
pub struct AddReminderSheet {
    env: Env,
    account: Entity<AccountStore>,
    label: Entity<TextField>,
    time: ClockTime,
}

impl AddReminderSheet {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = kit::account(&env);
        let label =
            cx.new(|cx| TextField::new(t!("Перекус", "Snack"), KeyboardKind::Default, window, cx));
        Self {
            env,
            account,
            label,
            time: ClockTime::new(16, 0),
        }
    }

    fn add(&mut self, _: &gpui::ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.label.read(cx).value(cx).trim().to_string();
        if typed.chars().count() > 30 {
            self.label.update(cx, |f, cx| {
                f.set_note(
                    FieldNote::Error(t!("Не длиннее 30 знаков.", "30 characters at most.").into()),
                    cx,
                )
            });
            return;
        }
        // Stored as the core keeps names: a standard one by its Russian key, shown in either language.
        let label = if typed.is_empty() {
            "Перекус".to_string()
        } else {
            MealSlot::stored_label(&typed)
        };
        let time = self.time;
        self.account.update(cx, |a, cx| {
            a.edit_reminders(
                |r| {
                    r.meals.push(MealSlot {
                        time,
                        label,
                        enabled: true,
                    });
                    r.meals.sort_by_key(|m| m.time);
                },
                cx,
            )
        });
        self.env.nav.update(cx, |n, cx| n.close_sheet(cx));
    }
}

impl Render for AddReminderSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let this = cx.entity().downgrade();
        col()
            .gap(px(16.))
            .pb(px(8.))
            .child(
                col()
                    .gap(px(6.))
                    .child(text(&l, LABEL, p.ink2, t!("Название", "Name")))
                    .child(
                        div()
                            .relative()
                            .child(self.label.clone())
                            .child(marks::mark("add-reminder-label")),
                    ),
            )
            .child(row().justify_center().child(picker(
                &l,
                "add-time",
                None,
                self.time,
                move |h, m, _, cx| {
                    let _ = this.update(cx, |s, cx| {
                        s.time = step_time(s.time, h, m);
                        cx.notify();
                    });
                },
            )))
            .child(
                Btn::new("add-reminder-save", BtnKind::Primary, BtnSize::M)
                    .label(t!("Добавить", "Add"))
                    .block()
                    .mark("add-reminder-save")
                    .on_click(cx.listener(Self::add)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};

    #[test]
    fn times_step_and_wrap() {
        let t = ClockTime::new(23, 55);
        assert_eq!(step_time(t, 0, 5), ClockTime::new(0, 0));
        assert_eq!(step_time(t, 1, 0), ClockTime::new(0, 55));
        assert_eq!(
            step_time(ClockTime::new(0, 0), 0, -5),
            ClockTime::new(23, 55)
        );
        assert_eq!(step_time(ClockTime::new(9, 3), 0, 5), ClockTime::new(9, 5));
    }

    #[test]
    fn targets_read_and_write_their_times() {
        let mut r = ReminderSettings::default();
        with_locale(Locale::Ru, || {
            assert_eq!(and_list(&r.drafts_times), "12:00 и 18:00");
        });
        with_locale(Locale::En, || {
            assert_eq!(and_list(&r.drafts_times), "12:00 and 18:00");
            assert_eq!(r.meals[0].display_label(), "Breakfast");
            assert_eq!(MealSlot::stored_label("Snack"), "Перекус");
        });
        assert_eq!(quiet_span(&r), "22:30–7:30");
        set_times(&mut r, TimeTarget::Meal(0), &[ClockTime::new(14, 0)]);
        // The slot moved after «Обед» and the list stays in time order.
        let labels: Vec<&str> = r.meals.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, vec!["Обед", "Завтрак", "Ужин"]);
        set_times(
            &mut r,
            TimeTarget::Quiet,
            &[ClockTime::new(23, 0), ClockTime::new(7, 0)],
        );
        assert_eq!(quiet_span(&r), "23:00–7:00");
        set_times(
            &mut r,
            TimeTarget::Drafts,
            &[ClockTime::new(18, 0), ClockTime::new(12, 0)],
        );
        assert_eq!(
            times_of(&r, TimeTarget::Drafts),
            vec![ClockTime::new(12, 0), ClockTime::new(18, 0)]
        );
    }
}
