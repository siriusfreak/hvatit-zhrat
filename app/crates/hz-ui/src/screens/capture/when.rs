//! «Изменить время» of a draft (S16) or a meal (S21), and the text sheet's «другое время» (S19): the day
//! («Вчера · Сегодня»; an older day selects neither, its date is under the time) and the time in steps of 5
//! minutes, with the usual meal times as chips. Today stops at the present: nothing is eaten in the future.

use std::rc::Rc;

use gpui::{
    App, Context, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window, div,
    px,
};
use jiff::civil::Date;

use super::{
    parts::{HeaderEnd, screen_of, sheet_header},
    stepper::{Repeater, Steps, stepper, stop_on_blur},
};
use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize, chips::answer_chip, col, controls::segmented, row,
    },
    design::look,
    fmt::{self, Clock},
    shell::{
        Env,
        routes::{Sheet, SheetTarget},
    },
};

/// Minutes per step.
const STEP: i32 = 5;
/// The last step of a day: 23:55.
const LAST: i32 = 24 * 60 - STEP;
const PRESETS: [(u16, u16); 3] = [(8, 0), (13, 0), (19, 0)];

pub struct WhenSheet {
    env: Env,
    target: SheetTarget,
    day: Date,
    at: Clock,
    today: Date,
    repeat: Repeater,
    _subs: Vec<Subscription>,
}

/// Now in the device zone: its day and the time rounded down to 5 minutes.
fn now_in(cx: &App) -> (Date, Clock) {
    let z = crate::platform::now(cx);
    let m = (z.minute() as u16 / STEP as u16) * STEP as u16;
    (z.date(), Clock::hm(z.hour() as u16, m))
}

/// The time a step from `at` lands on: within the day, and not after `latest` (now, on today).
pub fn stepped(at: Clock, by: i32, latest: Option<Clock>) -> Clock {
    let m = (at.0 as i32 + by).clamp(0, LAST) as u16;
    Clock(latest.map_or(m, |l| m.min(l.0)))
}

/// The segment of `day`: 0 «Вчера», 1 «Сегодня», none for an older day.
pub fn day_segment(day: Date, today: Date) -> Option<usize> {
    if day == today {
        Some(1)
    } else if today.yesterday().is_ok_and(|y| y == day) {
        Some(0)
    } else {
        None
    }
}

impl WhenSheet {
    pub fn new(env: Env, target: SheetTarget, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let today = env.stores.inbox.read(cx).today;
        let now_clock = || now_in(cx).1;
        let (day, at) = match target {
            SheetTarget::Draft(id) => {
                let set = env
                    .stores
                    .capture
                    .read(cx)
                    .detail(id)
                    .and_then(|d| d.eaten_at);
                let draft = env
                    .stores
                    .inbox
                    .read(cx)
                    .drafts
                    .iter()
                    .find(|d| d.id == id)
                    .map(|d| (d.day, d.from));
                set.or(draft).unwrap_or((today, now_clock()))
            }
            SheetTarget::Meal(id) => env
                .stores
                .meals
                .read(cx)
                .meal(id)
                .map(|m| (m.day, m.at))
                .unwrap_or((today, now_clock())),
            SheetTarget::Text => env
                .stores
                .capture
                .read(cx)
                .text_when
                .unwrap_or((today, now_clock())),
        };
        Self {
            env,
            target,
            day,
            at,
            today,
            repeat: Repeater::default(),
            _subs: vec![stop_on_blur(window, cx)],
        }
    }

    /// The latest time the chosen day allows: now on today (when the store's today is the device's), else none.
    fn latest(&self, cx: &App) -> Option<Clock> {
        let (date, now) = now_in(cx);
        (self.day == self.today && date == self.today).then_some(now)
    }

    fn set_at(&mut self, at: Clock, cx: &mut Context<Self>) {
        self.at = at;
        cx.notify();
    }

    fn set_day(&mut self, day: Date, cx: &mut Context<Self>) {
        self.day = day;
        if let Some(l) = self.latest(cx) {
            self.at = Clock(self.at.0.min(l.0));
        }
        cx.notify();
    }

    fn close(&self, cx: &mut App) {
        let back_to_text = self.target == SheetTarget::Text;
        self.env.nav.update(cx, |n, cx| {
            if back_to_text {
                n.open_sheet(Sheet::Text, cx)
            } else {
                n.close_sheet(cx)
            }
        });
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (day, at) = (self.day, self.at);
        match self.target {
            SheetTarget::Draft(id) => {
                let inbox = self.env.stores.inbox.read(cx);
                let draft = inbox.shown_draft(id);
                let version = draft.as_ref().map(|d| d.version).unwrap_or_default();
                // A ready draft takes its new time at once (ADR-0004); else it goes with the confirm.
                let instant = inbox.instant && draft.as_ref().is_some_and(|d| d.editable());
                let what = format!(
                    "{} {}",
                    crate::model::MealType::of_hour(at.hour()).word(),
                    at.list()
                );
                let done = instant
                    && self.env.stores.inbox.update(cx, |s, cx| {
                        s.edit(
                            id,
                            crate::model::edit::DraftEdit::Time { day, at },
                            &what,
                            cx,
                        )
                    });
                if !done {
                    self.env
                        .stores
                        .capture
                        .update(cx, |c, cx| c.set_time(id, version, day, at, cx));
                }
            }
            SheetTarget::Meal(id) => self
                .env
                .stores
                .meals
                .update(cx, |m, cx| m.set_time(id, day, at, cx)),
            SheetTarget::Text => self
                .env
                .stores
                .capture
                .update(cx, |c, cx| c.set_text_when(Some((day, at)), cx)),
        }
        self.close(cx);
    }
}

impl Steps for WhenSheet {
    fn repeater(&mut self) -> &mut Repeater {
        &mut self.repeat
    }

    fn step(&mut self, dir: i32, big: bool, cx: &mut Context<Self>) {
        let step = if big { STEP * 6 } else { STEP };
        let next = stepped(self.at, dir * step, self.latest(cx));
        if next != self.at {
            self.set_at(next, cx);
        }
    }
}

impl Render for WhenSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let me = cx.entity().downgrade();
        let close: Action = {
            let me = me.clone();
            Rc::new(move |_, cx| {
                let _ = me.update(cx, |s, cx| s.close(cx));
            })
        };
        let yesterday = self.today.yesterday().unwrap_or(self.today);
        // An older day (a draft from Thursday) selects neither «Вчера» nor «Сегодня»: its date is under the time.
        let selected = day_segment(self.day, self.today).unwrap_or(usize::MAX);
        let seg_me = me.clone();
        let (today, y) = (self.today, yesterday);
        let latest = self.latest(cx);
        let presets = row().justify_center().gap(px(6.)).flex_wrap().children(
            PRESETS
                .iter()
                .filter_map(|&(h, m)| {
                    let c = Clock::hm(h, m);
                    latest.is_none_or(|l| c.0 <= l.0).then_some(c)
                })
                .map(|c| {
                    let h = c.hour();
                    let me = me.clone();
                    answer_chip(
                        &l,
                        gpui::ElementId::Name(
                            format!("{}-when-preset-{h}", screen_of(self.target)).into(),
                        ),
                        // «Обед 13:00»: the slot follows from the hour.
                        &format!(
                            "{} {}",
                            fmt::capitalize(crate::model::MealType::of_hour(h).word()),
                            c.sentence()
                        ),
                        self.at == c,
                        move |_, _, cx| {
                            let _ = me.update(cx, |s, cx| s.set_at(c, cx));
                        },
                    )
                }),
        );
        let save = me.clone();
        let screen = screen_of(self.target);
        col()
            .child(sheet_header(
                &l,
                &format!("{screen}-when"),
                Sheet::When {
                    target: self.target,
                }
                .title(),
                HeaderEnd::Close(close),
                12.,
            ))
            .child(segmented(
                &l,
                &format!("{screen}-when-day"),
                &[t!("Вчера", "Yesterday"), t!("Сегодня", "Today")],
                selected,
                move |i, _, cx| {
                    let _ =
                        seg_me.update(cx, |s, cx| s.set_day(if i == 1 { today } else { y }, cx));
                },
            ))
            .child(div().mt(px(20.)).mb(px(12.)).child(stepper(
                &l,
                &format!("{screen}-when"),
                &self.at.sentence(),
                &fmt::day_label(self.day, self.today),
                me.clone(),
            )))
            .child(presets)
            .child(
                div().mt(px(16.)).child(
                    Btn::new("when-save", BtnKind::Primary, BtnSize::L)
                        .label(t!("Сохранить", "Save"))
                        .block()
                        .mark(format!("{screen}-when-save"))
                        .on_click(move |_, _, cx| {
                            let _ = save.update(cx, |s, cx| s.save(cx));
                        }),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_stay_in_the_day_and_never_pass_now() {
        assert_eq!(stepped(Clock::hm(13, 5), 5, None), Clock::hm(13, 10));
        assert_eq!(
            stepped(Clock::hm(23, 55), 5, None),
            Clock::hm(23, 55),
            "no wrap to the next day"
        );
        assert_eq!(stepped(Clock::hm(0, 0), -5, None), Clock::hm(0, 0));
        let now = Some(Clock::hm(13, 40));
        assert_eq!(stepped(Clock::hm(13, 35), 5, now), Clock::hm(13, 40));
        assert_eq!(
            stepped(Clock::hm(13, 40), 30, now),
            Clock::hm(13, 40),
            "today stops at now"
        );
        assert_eq!(stepped(Clock::hm(13, 40), -5, now), Clock::hm(13, 35));
    }

    #[test]
    fn an_older_day_selects_neither_segment() {
        let today = jiff::civil::date(2026, 12, 26);
        assert_eq!(day_segment(today, today), Some(1));
        assert_eq!(day_segment(jiff::civil::date(2026, 12, 25), today), Some(0));
        assert_eq!(day_segment(jiff::civil::date(2026, 12, 24), today), None);
    }
}
