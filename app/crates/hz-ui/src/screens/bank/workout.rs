//! S28 · Записать тренировку — sheet over S27 (DESIGN.md §10).
//!
//! The kinds as chips (wrap); «Километры / Минуты» (or «Этажи» for the stairs); the stepper «5 км · ≈ 33 мин»;
//! the live quote «330 ккал движения — это −330 долга, останется 198.» with how it is counted; «На весь долг ·
//! 7,9 км» and when it ended; «Записать» (`LogActivity`), whose toast is the bot's answer. The content scrolls
//! under its title while «Записать» stays at the bottom. The time chip turns the same sheet into «Когда это
//! было?» (yesterday or today, the time in steps of 5 minutes), whose «Готово» comes back to the form.

use gpui::{
    App, ClickEvent, Context, Div, ElementId, FontWeight, HighlightStyle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, StatefulInteractiveElement as _, Styled as _,
    StyledText, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use jiff::civil::Date;

use super::{
    model::{ActivityKind, FLOORS, Unit, duration, floors_label, km_label},
    stepper::{Repeat, Stepping, round_button, spin_value, stop_on_blur},
    store::{Quote, Workout},
};
use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize,
        chips::answer_chip,
        col,
        controls::{Amount, amount_row, segmented},
        row,
        surface::{card, skeleton_line},
        text,
    },
    design::{BODY, CAPTION, LABEL, Look, look},
    fmt::{self, Clock, NBSP},
    icons::{Ic, icon_w},
    marks,
    screens::capture::parts::{HeaderEnd, sheet_header},
    shell::{Env, routes::Sheet},
};

/// Minutes per step of the time.
const TIME_STEP: i32 = 5;

/// «сейчас», «сегодня, 8:30», «вчера, 21:00».
pub fn ended_label(ended: Option<(Date, Clock)>, today: Date) -> String {
    match ended {
        None => t!("сейчас", "now").into(),
        Some((d, t)) => format!("{}, {}", fmt::day_label(d, today), t.sentence()),
    }
}

/// One step of the stepper in the current unit, and its bounds.
fn step_of(unit: Unit) -> (f64, f64, f64) {
    match unit {
        Unit::Km => (0.5, 0.5, 100.),
        Unit::Minutes => (5., 5., 600.),
        Unit::Floors => (5., 5., 500.),
    }
}

/// The time of day now in the device zone, rounded down to 5 minutes, and today's date there.
fn now_rounded(cx: &App) -> (Date, Clock) {
    let z = crate::platform::now(cx);
    let m = (z.minute() as u16 / 5) * 5;
    (z.date(), Clock::hm(z.hour() as u16, m))
}

/// What the sheet shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Form,
    /// «Когда это было?»: the day and time being picked.
    When {
        day: Date,
        at: Clock,
    },
}

pub struct WorkoutSheet {
    env: Env,
    form: Workout,
    mode: Mode,
    /// Long-press repeat of − / +.
    repeat: Repeat,
    _subs: Vec<Subscription>,
}

impl WorkoutSheet {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let form = env.stores.bank.read(cx).last.clone();
        env.stores.bank.update(cx, |b, cx| b.ensure(cx));
        let subs = vec![
            cx.observe(&env.stores.bank, |this: &mut WorkoutSheet, bank, cx| {
                let kinds = bank.read(cx).kinds.clone();
                this.fit_kind(&kinds);
                cx.notify();
            }),
            stop_on_blur(window, cx),
        ];
        let mut sheet = Self {
            env,
            form,
            mode: Mode::Form,
            repeat: Repeat::default(),
            _subs: subs,
        };
        let kinds = sheet.env.stores.bank.read(cx).kinds.clone();
        sheet.fit_kind(&kinds);
        sheet
    }

    /// The remembered kind is gone from the server's list: the first one, in its own unit.
    fn fit_kind(&mut self, kinds: &[ActivityKind]) {
        if kinds.iter().any(|k| k.kind == self.form.kind) {
            return;
        }
        if let Some(first) = kinds.first() {
            let minutes = self.form.minutes.max(5);
            self.form.kind = first.kind.clone();
            self.set_unit_from(first, first.unit(), minutes);
        }
    }

    fn kind(&self, cx: &App) -> Option<ActivityKind> {
        self.env.stores.bank.read(cx).kind(&self.form.kind).cloned()
    }

    fn select_kind(&mut self, k: &ActivityKind, cx: &mut Context<Self>) {
        let before = self.kind(cx);
        self.form.kind = k.kind.clone();
        let allowed = match (k.unit(), self.form.unit) {
            (Unit::Minutes, _) => Unit::Minutes,
            (Unit::Km, Unit::Floors) | (Unit::Floors, Unit::Km) => k.unit(),
            (_, u) => u,
        };
        // Keep the duration when the unit changes with the kind.
        if allowed != self.form.unit {
            let minutes = before
                .as_ref()
                .map(|b| self.form.duration(b))
                .unwrap_or(self.form.minutes);
            self.set_unit_from(k, allowed, minutes);
        }
        cx.notify();
    }

    fn set_unit_from(&mut self, k: &ActivityKind, unit: Unit, minutes: u32) {
        self.form.unit = unit;
        match unit {
            Unit::Km => self.form.km = ((k.km_for_minutes(minutes) * 2.).round() / 2.).max(0.5),
            Unit::Minutes => self.form.minutes = (minutes.div_ceil(5) * 5).max(5),
            Unit::Floors => {
                self.form.floors = (k.floors_for_minutes(minutes).div_ceil(5) * 5).max(5)
            }
        }
    }

    fn set_unit(&mut self, unit: Unit, cx: &mut Context<Self>) {
        let Some(k) = self.kind(cx) else { return };
        if unit != self.form.unit {
            let minutes = self.form.duration(&k);
            self.set_unit_from(&k, unit, minutes);
            cx.notify();
        }
    }

    fn bump(&mut self, sign: f64, times: f64, cx: &mut Context<Self>) {
        let (step, lo, hi) = step_of(self.form.unit);
        let d = sign * step * times;
        match self.form.unit {
            Unit::Km => self.form.km = (self.form.km + d).clamp(lo, hi),
            Unit::Minutes => {
                self.form.minutes = (self.form.minutes as f64 + d).clamp(lo, hi) as u32
            }
            Unit::Floors => self.form.floors = (self.form.floors as f64 + d).clamp(lo, hi) as u32,
        }
        cx.notify();
    }

    /// «Когда это было?» from the time chip, starting at the chosen time or now.
    fn pick_time(&mut self, cx: &mut Context<Self>) {
        let (day, at) = self.form.ended.unwrap_or_else(|| now_rounded(cx));
        self.mode = Mode::When { day, at };
        cx.notify();
    }

    /// A picked time, never after now.
    fn set_pick(&mut self, day: Date, at: Clock, cx: &mut Context<Self>) {
        let (today, now) = now_rounded(cx);
        let at = if day >= today { at.min(now) } else { at };
        self.mode = Mode::When {
            day: day.min(today),
            at,
        };
        cx.notify();
    }

    /// «Готово»: the form ends at the picked time (now again when it is the current five minutes).
    fn take_pick(&mut self, cx: &mut Context<Self>) {
        if let Mode::When { day, at } = self.mode {
            let now = now_rounded(cx);
            self.form.ended = (Some((day, at)) != Some(now)).then_some((day, at));
        }
        self.mode = Mode::Form;
        cx.notify();
    }

    fn back_to_form(&mut self, cx: &mut Context<Self>) {
        self.mode = Mode::Form;
        cx.notify();
    }
}

impl Stepping for WorkoutSheet {
    fn step(&mut self, sign: f64, times: f64, cx: &mut Context<Self>) {
        match self.mode {
            Mode::Form => self.bump(sign, times, cx),
            Mode::When { day, at } => {
                let m = at.0 as i32 + sign as i32 * TIME_STEP * times as i32;
                // Across midnight the day changes with the time.
                let (day, m) = if m < 0 {
                    (day.yesterday().unwrap_or(day), m + 24 * 60)
                } else if m >= 24 * 60 {
                    (day.tomorrow().unwrap_or(day), m - 24 * 60)
                } else {
                    (day, m)
                };
                self.set_pick(day, Clock(m as u16), cx);
            }
        }
    }

    fn repeat(&mut self) -> &mut Repeat {
        &mut self.repeat
    }
}

/// A quiet chip on `subtle` without an edge: «На весь долг · 7,9 км», «сейчас».
fn fill_chip(
    l: &Look,
    id: &'static str,
    ic: Ic,
    label: String,
    a11y: String,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let p = l.p;
    div().flex_none().py(px(4.)).my(px(-4.)).child(
        l.role(row(), LABEL)
            .id(id)
            .relative()
            .min_h(px(36.))
            .px(px(14.))
            .gap(px(6.))
            .rounded(px(18.))
            .bg(p.subtle)
            .text_color(p.ink)
            .whitespace_nowrap()
            .cursor_pointer()
            .active(move |s| s.bg(p.subtle_strong))
            .role(Role::Button)
            .aria_label(a11y)
            .child(icon_w(ic, 18., 2., p.ink))
            .child(label)
            .child(marks::mark(id))
            .on_click(on_click),
    )
}

/// The value and its second line: «5» · «км · ≈ 33 мин».
fn value_lines(k: &ActivityKind, w: &Workout, minutes: u32) -> (String, String) {
    let (km, min) = (fmt::units::km(), fmt::units::min());
    match w.unit {
        Unit::Km => (
            fmt::decimal(w.km, 1),
            format!("{km} · ≈{NBSP}{}", duration(minutes)),
        ),
        Unit::Minutes if k.speed_kmh > 0. => (
            fmt::int(w.minutes as i64),
            format!("{min} · ≈{NBSP}{}", km_label(k.km_for_minutes(w.minutes))),
        ),
        Unit::Minutes if k.floors => (
            fmt::int(w.minutes as i64),
            format!(
                "{min} · ≈{NBSP}{}",
                floors_label(k.floors_for_minutes(w.minutes))
            ),
        ),
        Unit::Minutes => (fmt::int(w.minutes as i64), min.into()),
        Unit::Floors => (
            fmt::int(w.floors as i64),
            format!(
                "{} · ≈{NBSP}{}",
                fmt::plural(w.floors as i64, FLOORS),
                duration(minutes)
            ),
        ),
    }
}

/// The value of the stepper as a number, for screen readers.
fn value_number(w: &Workout) -> f64 {
    match w.unit {
        Unit::Km => w.km,
        Unit::Minutes => w.minutes as f64,
        Unit::Floors => w.floors as f64,
    }
}

/// «На весь долг · 7,9 км».
fn clear_label(c: &Workout) -> String {
    let amount = match c.unit {
        Unit::Km => km_label(c.km),
        Unit::Minutes => duration(c.minutes),
        Unit::Floors => floors_label(c.floors),
    };
    tf!("На весь долг · {amount}", "Whole debt · {amount}")
}

/// The stepper: − value +.
fn stepper(
    minus: impl IntoElement,
    value: impl IntoElement,
    plus: impl IntoElement,
    top: f32,
) -> Div {
    amount_row(minus, value, plus).mt(px(top))
}

/// The quote card while the bank (and the weight it needs) is on its way.
fn quote_skeleton(l: &Look) -> Div {
    card(l)
        .px(px(14.))
        .py(px(14.))
        .mt(px(8.))
        .gap(px(8.))
        .child(skeleton_line(l, "workout-quote-a", 0.9, 14.))
        .child(skeleton_line(l, "workout-quote-b", 0.6, 12.))
}

impl WorkoutSheet {
    /// The form: kinds, unit, amount, the quote, «На весь долг», the time.
    fn form_body(&mut self, l: &Look, k: &ActivityKind, cx: &mut Context<Self>) -> (Div, Btn) {
        let p = l.p;
        let (kinds, kg, debt, ready, today) = {
            let b = self.env.stores.bank.read(cx);
            (b.kinds.clone(), b.weight_kg, b.debt(), b.ready(), b.today)
        };
        let q = Quote::of(k, &self.form, kg, debt);
        let this = cx.entity();

        let chips = row()
            .flex_wrap()
            .gap(px(6.))
            .children(kinds.iter().map(|kind| {
                let s = this.clone();
                let kk = kind.clone();
                let name = format!("workout-kind-{}", kind.kind);
                answer_chip(
                    l,
                    ElementId::Name(name.clone().into()),
                    &kind.name,
                    kind.kind == self.form.kind,
                    move |_, _, cx| s.update(cx, |w, cx| w.select_kind(&kk, cx)),
                )
                .child(marks::mark(name))
            }));

        let units: Option<(Vec<&str>, Vec<Unit>)> = match k.unit() {
            Unit::Km => Some((
                vec![t!("Километры", "Kilometers"), t!("Минуты", "Minutes")],
                vec![Unit::Km, Unit::Minutes],
            )),
            Unit::Floors => Some((
                vec![t!("Этажи", "Floors"), t!("Минуты", "Minutes")],
                vec![Unit::Floors, Unit::Minutes],
            )),
            Unit::Minutes => None,
        };
        let units_el = units.map(|(labels, values)| {
            let selected = values
                .iter()
                .position(|u| *u == self.form.unit)
                .unwrap_or(0);
            let s = this.clone();
            div().mt(px(14.)).child(segmented(
                l,
                "workout-unit",
                &labels,
                selected,
                move |i, _, cx| {
                    let u = values[i];
                    s.update(cx, |w, cx| w.set_unit(u, cx))
                },
            ))
        });

        let (value, unit_line) = value_lines(k, &self.form, q.minutes);
        let (step, lo, hi) = step_of(self.form.unit);
        let value_el = spin_value(
            div()
                .id("workout-value")
                .child(Amount::new(value.clone()).under(unit_line.clone())),
            format!("{value} {unit_line}"),
            value_number(&self.form),
            lo,
            hi,
            step,
            cx,
        );
        // The board's margins collapse (6 under the stepper, 8 over the quote: 8 between them).
        let stepper = stepper(
            round_button(l, "workout-minus", Ic::Minus, t!("Меньше", "Less"), -1., cx),
            value_el,
            round_button(l, "workout-plus", Ic::Plus, t!("Больше", "More"), 1., cx),
            14.,
        );

        let quote = if ready {
            let (sentence, marks_hl) = q.sentence();
            let hl: Vec<(std::ops::Range<usize>, HighlightStyle)> = marks_hl
                .into_iter()
                .map(|(r, good)| {
                    (
                        r,
                        HighlightStyle {
                            color: Some(if good { p.good_ink } else { p.ink }),
                            font_weight: Some(FontWeight::MEDIUM),
                            ..Default::default()
                        },
                    )
                })
                .collect();
            card(l)
                .px(px(14.))
                .py(px(12.))
                .mt(px(8.))
                .gap(px(2.))
                .id("workout-quote")
                .role(Role::Status)
                .child(
                    l.role(div(), BODY)
                        .text_color(p.ink)
                        .child(StyledText::new(sentence).with_highlights(hl)),
                )
                .child(text(
                    l,
                    CAPTION,
                    p.ink3,
                    t!(
                        "Чистый расход сверх покоя × 0,85: обычная активность уже в норме.",
                        "Net burn above rest × 0.85: everyday activity is already in your target."
                    ),
                ))
                .into_any_element()
        } else {
            quote_skeleton(l).into_any_element()
        };

        let clear = q.to_clear.clone().filter(|_| ready).map(|c| {
            let s = this.clone();
            let label = clear_label(&c);
            fill_chip(
                l,
                "workout-clear",
                Ic::Target,
                label.clone(),
                label,
                move |_, _, cx| {
                    let c = c.clone();
                    s.update(cx, |w, cx| {
                        w.form.km = c.km;
                        w.form.minutes = c.minutes;
                        w.form.floors = c.floors;
                        cx.notify();
                    })
                },
            )
        });
        let when = ended_label(self.form.ended, today);
        let ago = {
            let s = this.clone();
            fill_chip(
                l,
                "workout-time",
                Ic::Clock,
                when.clone(),
                tf!(
                    "Время тренировки: {when}. Изменить",
                    "Workout time: {when}. Change"
                ),
                move |_, _, cx| s.update(cx, |w, cx| w.pick_time(cx)),
            )
        };
        let save = {
            let bank = self.env.stores.bank.clone();
            let nav = self.env.nav.clone();
            let form = self.form.clone();
            Btn::new("workout-save", BtnKind::Primary, BtnSize::L)
                .label(t!("Записать", "Log"))
                .block()
                .disabled(!ready)
                .mark("workout-save")
                .on_click(move |_, _, cx| {
                    let form = form.clone();
                    bank.update(cx, |b, cx| b.log(form, cx));
                    nav.update(cx, |n, cx| n.close_sheet(cx));
                })
        };
        let body = col()
            .child(chips)
            .children(units_el)
            .child(stepper)
            .child(quote)
            .child(
                row()
                    .flex_wrap()
                    .gap(px(8.))
                    .mt(px(10.))
                    .children(clear)
                    .child(ago),
            );
        (body, save)
    }

    /// «Когда это было?»: «Вчера · Сегодня», the time, «Сейчас».
    fn when_body(&mut self, l: &Look, day: Date, at: Clock, cx: &mut Context<Self>) -> (Div, Btn) {
        let today = self.env.stores.bank.read(cx).today;
        let yesterday = today.yesterday().unwrap_or(today);
        let this = cx.entity();
        let days = {
            let s = this.clone();
            segmented(
                l,
                "workout-when-day",
                &[t!("Вчера", "Yesterday"), t!("Сегодня", "Today")],
                usize::from(day >= today),
                move |i, _, cx| {
                    let d = if i == 1 { today } else { yesterday };
                    s.update(cx, |w, cx| {
                        if let Mode::When { at, .. } = w.mode {
                            w.set_pick(d, at, cx)
                        }
                    })
                },
            )
        };
        let day_word = fmt::day_label(day, today);
        let value_el = spin_value(
            div()
                .id("workout-when-value")
                .child(Amount::new(at.sentence()).under(day_word.clone())),
            format!("{}, {day_word}", at.sentence()),
            at.0 as f64,
            0.,
            (24 * 60 - TIME_STEP) as f64,
            TIME_STEP as f64,
            cx,
        );
        let now = {
            let s = this.clone();
            fill_chip(
                l,
                "workout-when-now",
                Ic::Clock,
                t!("Сейчас", "Now").into(),
                t!("Сейчас", "Now").into(),
                move |_, _, cx| {
                    s.update(cx, |w, cx| {
                        w.form.ended = None;
                        w.back_to_form(cx)
                    })
                },
            )
        };
        let body = col()
            .child(days)
            .child(stepper(
                round_button(
                    l,
                    "workout-when-minus",
                    Ic::Minus,
                    t!("Раньше", "Earlier"),
                    -1.,
                    cx,
                ),
                value_el,
                round_button(
                    l,
                    "workout-when-plus",
                    Ic::Plus,
                    t!("Позже", "Later"),
                    1.,
                    cx,
                ),
                20.,
            ))
            .child(row().justify_center().mt(px(14.)).child(now));
        let done = {
            let s = this.clone();
            Btn::new("workout-when-done", BtnKind::Primary, BtnSize::L)
                .label(t!("Готово", "Done"))
                .block()
                .mark("workout-when-done")
                .on_click(move |_, _, cx| s.update(cx, |w, cx| w.take_pick(cx)))
        };
        (body, done)
    }
}

impl Render for WorkoutSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let kinds = self.env.stores.bank.read(cx).kinds.clone();
        let this = cx.entity();
        let (title, close, content): (&str, Action, Option<(Div, Btn)>) = match self.mode {
            Mode::Form => {
                let nav = self.env.nav.clone();
                let close: Action = std::rc::Rc::new(move |_, cx| {
                    nav.update(cx, |n, cx| n.close_sheet(cx));
                });
                let k = kinds.iter().find(|k| k.kind == self.form.kind).cloned();
                let content = k.map(|k| self.form_body(&l, &k, cx));
                (Sheet::Workout.title(), close, content)
            }
            Mode::When { day, at } => {
                let close: Action = std::rc::Rc::new(move |_, cx| {
                    this.update(cx, |w, cx| w.back_to_form(cx));
                });
                (
                    t!("Когда это было?", "When was it?"),
                    close,
                    Some(self.when_body(&l, day, at, cx)),
                )
            }
        };
        let mark = if matches!(self.mode, Mode::Form) {
            "workout"
        } else {
            "workout-when"
        };
        // The title stays, the content scrolls under it, the primary action stays at the bottom: on a small
        // phone at a large text size nothing is out of reach.
        col()
            .flex_shrink_1()
            .min_h_0()
            .child(sheet_header(&l, mark, title, HeaderEnd::Close(close), 10.))
            .when_some(content, |d, (body, action)| {
                d.child(
                    div()
                        .id(ElementId::Name(format!("{mark}-scroll").into()))
                        .flex_shrink_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(body),
                )
                .child(div().flex_none().pt(px(14.)).child(action))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        let today = jiff::civil::date(2026, 12, 26);
        assert_eq!(ended_label(None, today), "сейчас");
        assert_eq!(
            ended_label(Some((today, Clock::hm(8, 30))), today),
            "сегодня, 8:30"
        );
        assert_eq!(
            ended_label(
                Some((jiff::civil::date(2026, 12, 25), Clock::hm(21, 0))),
                today
            ),
            "вчера, 21:00"
        );
    }

    #[test]
    fn the_board_stepper_line() {
        let run = super::super::model::activity_kinds()
            .into_iter()
            .find(|k| k.kind == "run")
            .unwrap();
        let w = Workout {
            kind: "run".into(),
            unit: Unit::Km,
            km: 5.,
            minutes: 30,
            floors: 20,
            ended: None,
        };
        assert_eq!(
            value_lines(&run, &w, 33),
            ("5".into(), "км · ≈\u{00A0}33\u{00A0}мин".into())
        );
        assert_eq!(
            clear_label(&Workout {
                km: 7.9,
                ..w.clone()
            }),
            "На весь долг · 7,9\u{00A0}км"
        );
    }

    #[test]
    fn the_sheet_reads_in_english() {
        use crate::i18n::{Locale, with_locale};
        with_locale(Locale::En, || {
            let today = jiff::civil::date(2026, 12, 26);
            assert_eq!(ended_label(None, today), "now");
            assert_eq!(
                ended_label(Some((today, Clock::hm(8, 30))), today),
                "today, 8:30"
            );
            let run = super::super::model::activity_kinds()
                .into_iter()
                .find(|k| k.kind == "run")
                .unwrap();
            let w = Workout {
                kind: "run".into(),
                unit: Unit::Km,
                km: 5.,
                minutes: 30,
                floors: 20,
                ended: None,
            };
            assert_eq!(
                value_lines(&run, &w, 33),
                ("5".into(), "km · ≈\u{00A0}33\u{00A0}min".into())
            );
            assert_eq!(
                clear_label(&Workout {
                    km: 7.9,
                    ..w.clone()
                }),
                "Whole debt · 7.9\u{00A0}km"
            );
            let floors = Workout {
                unit: Unit::Floors,
                floors: 1,
                ..w
            };
            assert_eq!(
                value_lines(&run, &floors, 1).1,
                "floor · ≈\u{00A0}1\u{00A0}min"
            );
        });
    }
}
