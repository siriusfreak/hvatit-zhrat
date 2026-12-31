//! S23 · История — `/history` (DESIGN.md §10).
//!
//! Top bar «‹ Сегодня» · «История»; «Неделя / Месяц»; the week, open on the page: «неделя · 19–25 декабря», «2 090 ккал в
//! день в среднем» and the week in words; then the month of mini plates (the day's rim in its status colour,
//! a dashed rim for a day not fully logged, the bare track for a day without entries, today in `accent_ink`)
//! with its legend, or the seven days of the week as rows. A day opens S24.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, Entity, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, ScrollHandle, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use jiff::civil::Date;

use super::{
    model::{
        DayState, DaySummary, WeekSummary, month_cells, month_span, month_title, range_label,
        short_label, weekdays,
    },
    store::{HistoryMode, HistoryStore},
};
use crate::components::chrome::fade_under;
use crate::components::meters::verdict;
use crate::{
    components::{
        Action,
        chrome::top_bar,
        col,
        controls::segmented,
        dateline,
        plate::mini_ring,
        pulse, row,
        surface::{card, group, skeleton_line},
        text,
    },
    design::{BODY, BODY_M, CAPTION, CAPTION_M, H3, LABEL, Look, NUM_L, look},
    fmt,
    icons::{Ic, icon},
    marks,
    model::day::Plate,
    shell::{
        Env,
        routes::{Route, Tab},
    },
};

pub struct HistoryScreen {
    env: Env,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl HistoryScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        // A new day while the screen is open ([`HistoryStore::reset`]) forgets the last days: asked again.
        let subs = vec![cx.observe(&env.stores.history, |_, history, cx| {
            history.update(cx, |h, cx| h.ensure_visible(cx));
            cx.notify()
        })];
        env.stores.history.update(cx, |h, cx| h.ensure_visible(cx));
        Self {
            env,
            scroll: ScrollHandle::new(),
            _subs: subs,
        }
    }
}

/// What the screen draws, read once per frame.
struct Snapshot {
    today: Date,
    mode: HistoryMode,
    month: (i16, i8),
    can_forward: bool,
    /// Of the week shown, or of the month up to today.
    week: WeekSummary,
    /// Its days are all known.
    week_known: bool,
    /// The days of the month or week on screen.
    days: HashMap<Date, DaySummary>,
    /// The dates of the month or week on screen the server has not told about yet.
    unknown: HashSet<Date>,
    from: Date,
    to: Date,
    /// `ListDays` failed and days on screen are missing: why, with «Повторить».
    failed: Option<crate::stores::LoadError>,
}

impl Snapshot {
    fn read(h: &HistoryStore) -> Self {
        let (from, to) = match h.mode {
            HistoryMode::Week => (h.week_start(), h.week_end),
            HistoryMode::Month => month_span(h.month.0, h.month.1).unwrap_or((h.today, h.today)),
        };
        let mut unknown = HashSet::new();
        let mut d = from;
        while d <= to {
            if !h.is_known(d) {
                unknown.insert(d);
            }
            match d.tomorrow() {
                Ok(n) => d = n,
                Err(_) => break,
            }
        }
        let span = h.summary_span();
        let week_known = h.range_known(span.0, span.1);
        let failed = h
            .failure()
            .filter(|_| !unknown.is_empty() || !week_known)
            .cloned();
        Self {
            today: h.today,
            mode: h.mode,
            month: h.month,
            can_forward: h.can_go_forward(),
            week: h.overview(),
            week_known,
            days: h.range(from, to).into_iter().map(|d| (d.date, d)).collect(),
            unknown,
            from,
            to,
            failed,
        }
    }
}

/// Opens a day: a finished one in S24 (which asks for it), today in «Сегодня».
fn open_day(env: &Env, date: Date) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let nav = env.nav.clone();
    let history = env.stores.history.clone();
    move |_, _, cx| {
        let today = history.read(cx).today;
        if date == today {
            nav.update(cx, |n, cx| n.select(Tab::Today, cx));
        } else if date < today {
            nav.update(cx, |n, cx| n.push(Route::Day { date }, cx));
        }
    }
}

fn stepper(
    history: &Entity<HistoryStore>,
    forward: bool,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let h = history.clone();
    move |_, _, cx| h.update(cx, |s, cx| s.step(forward, cx))
}

/// ‹ or › of a card header: a 20 icon with a 44 × 44 hit area that reaches outwards (the two icons sit 4 apart,
/// each box takes the half of the gap on its side).
fn chevron(
    l: &Look,
    id: &str,
    forward: bool,
    enabled: bool,
    label: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let p = l.p;
    let colour = if enabled { p.ink3 } else { p.ink_disabled };
    let ic = if forward {
        Ic::ChevronRight
    } else {
        Ic::ChevronLeft
    };
    let hit = div()
        .id(ElementId::Name(id.to_string().into()))
        .absolute()
        .top(px(-12.))
        .w(px(44.))
        .h(px(44.))
        .role(Role::Button)
        .aria_label(label)
        .when(forward, |d| d.left(px(-2.)))
        .when(!forward, |d| d.left(px(-22.)))
        .when(enabled, |d| d.cursor_pointer().on_click(on_click))
        .child(marks::mark(id.to_string()));
    div()
        .relative()
        .size(px(20.))
        .child(icon(ic, 20., colour))
        .child(hit)
}

/// ‹ › for the month card or the week list.
fn chevrons(l: &Look, history: &Entity<HistoryStore>, s: &Snapshot) -> Div {
    let (back, ahead) = match s.mode {
        HistoryMode::Month => (
            t!("Предыдущий месяц", "Previous month"),
            t!("Следующий месяц", "Next month"),
        ),
        HistoryMode::Week => (
            t!("Предыдущая неделя", "Previous week"),
            t!("Следующая неделя", "Next week"),
        ),
    };
    row()
        .gap(px(4.))
        .child(chevron(
            l,
            "history-prev",
            false,
            true,
            back,
            stepper(history, false),
        ))
        .child(chevron(
            l,
            "history-next",
            true,
            s.can_forward,
            ahead,
            stepper(history, true),
        ))
}

/// The week, open on the page: dateline, the average and the week in words; a skeleton until its days are known.
fn week_card(l: &Look, w: &WeekSummary, overline: String, known: bool) -> Div {
    let p = l.p;
    if !known {
        return col()
            .px(px(4.))
            .py(px(6.))
            .gap(px(10.))
            .child(dateline(l, &overline))
            .child(skeleton_line(l, "history-week-a", 0.45, 28.))
            .child(skeleton_line(l, "history-week-b", 0.85, 12.));
    }
    let avg = row()
        .items_end()
        .gap(px(8.))
        .child(text(
            l,
            NUM_L,
            p.ink,
            w.avg.map(fmt::int).unwrap_or_else(|| "—".into()),
        ))
        .child(
            text(
                l,
                LABEL,
                p.ink2,
                t!("ккал в день в среднем", "kcal a day on average"),
            )
            .pb(px(3.)),
        );
    col()
        .px(px(4.))
        .py(px(6.))
        .gap(px(4.))
        .child(dateline(l, &overline))
        .child(avg)
        .child(text(l, CAPTION, p.ink2, w.line()))
}

/// A day of the calendar: its number in the mini ring, 42 tall (44 to the finger); a day the server has not
/// told about yet is a `subtle` disc without a ring.
fn day_cell(
    l: &Look,
    env: &Env,
    date: Date,
    day: Option<&DaySummary>,
    today: Date,
    known: bool,
) -> AnyElement {
    let p = l.p;
    if !known {
        return div()
            .flex_1()
            .min_w_0()
            .h(px(44.))
            .my(px(-1.))
            .flex()
            .items_center()
            .justify_center()
            .child(pulse(
                l,
                ElementId::Name(format!("history-day-{date}-loading").into()),
                div()
                    .size(px(30.))
                    .rounded(px(15.))
                    .bg(p.subtle)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(text(l, CAPTION, p.ink3, date.day().to_string())),
            ))
            .into_any_element();
    }
    let state = match day {
        Some(d) => d.state(today),
        None if date > today => DayState::Future,
        None if date == today => DayState::Today,
        None => DayState::Empty,
    };
    let (num_colour, num_role) = match state {
        DayState::Future => (p.ink3, CAPTION),
        DayState::Today => (p.accent_ink, CAPTION_M),
        _ => (p.ink, CAPTION),
    };
    let number = text(l, num_role, num_colour, date.day().to_string());
    let content: AnyElement = if state == DayState::Future {
        number.into_any_element()
    } else {
        let plate = match (state, day) {
            (DayState::Empty | DayState::NoTarget, _) | (_, None) => Plate {
                base: 1,
                effective: 1,
                eaten: 0,
            },
            (_, Some(d)) => Plate {
                base: d.target.max(1),
                effective: d.target.max(1),
                eaten: d.eaten,
            },
        };
        mini_ring(l, plate, state == DayState::Partial, number).into_any_element()
    };
    let name = format!("history-day-{date}");
    let a11y = match day {
        Some(d) if state != DayState::Future => {
            format!("{}: {}", short_label(date), d.verdict(today).0)
        }
        _ => short_label(date),
    };
    div()
        .id(ElementId::Name(name.clone().into()))
        .relative()
        .flex_1()
        .min_w_0()
        .h(px(44.))
        .my(px(-1.))
        .flex()
        .items_center()
        .justify_center()
        .role(Role::Button)
        .aria_label(a11y)
        .child(content)
        .when(state != DayState::Future, |d| {
            d.cursor_pointer()
                .on_click(open_day(env, date))
                .child(marks::mark(name))
        })
        .into_any_element()
}

/// The legend under the month: a word for every mark.
fn legend(l: &Look) -> Div {
    let p = l.p;
    let item = |dot: Div, s: &str| {
        row()
            .gap(px(5.))
            .child(dot.size(px(10.)).rounded(px(5.)).flex_none())
            .child(text(l, CAPTION, p.ink2, s.to_string()).whitespace_nowrap())
    };
    let filled = |c: Hsla| div().bg(c);
    row()
        .flex_wrap()
        .gap_x(px(12.))
        .gap_y(px(10.))
        .pt(px(10.))
        .px(px(4.))
        .child(item(filled(p.good), t!("в норме", "within target")))
        .child(item(
            filled(p.warn),
            &tf!("до +{}", "up to +{}", fmt::percent(10.)),
        ))
        .child(item(filled(p.bad), t!("перебор", "over")))
        .child(item(
            div().border(px(1.5)).border_color(p.ink3),
            t!("не всё записано", "not all logged"),
        ))
}

fn month_card(l: &Look, env: &Env, s: &Snapshot) -> Div {
    let p = l.p;
    let (year, month) = s.month;
    let head = row()
        .justify_between()
        .px(px(4.))
        .pb(px(8.))
        .child(text(l, H3, p.ink, month_title(year, month)))
        .child(chevrons(l, &env.stores.history, s));
    let weekdays = row().mb(px(4.)).children(weekdays().iter().map(|w| {
        text(l, CAPTION, p.ink3, w.to_string())
            .flex_1()
            .text_center()
    }));
    let mut weeks = col().gap(px(4.));
    for chunk in month_cells(year, month).chunks(7) {
        let mut r = row();
        for c in chunk {
            r = r.child(match c {
                Some(d) => day_cell(l, env, *d, s.days.get(d), s.today, !s.unknown.contains(d)),
                None => div().flex_1().h(px(42.)).into_any_element(),
            });
        }
        for _ in chunk.len()..7 {
            r = r.child(div().flex_1().h(px(42.)));
        }
        weeks = weeks.child(r);
    }
    card(l)
        .pt(px(12.))
        .px(px(12.))
        .pb(px(10.))
        .child(head)
        .child(weekdays)
        .child(weeks)
        .child(legend(l))
}

/// A day of the week list (§10 S23): «пт, 25 дек» · «2 700» · «перебор 600»; a day not known yet has
/// skeletons in place of its numbers.
fn week_row(
    l: &Look,
    env: &Env,
    d: &DaySummary,
    today: Date,
    first: bool,
    known: bool,
) -> AnyElement {
    let p = l.p;
    let (word, light) = d.verdict(today);
    let name = format!("history-week-{}", d.date);
    let kcal = if d.entries > 0 {
        fmt::int(d.eaten)
    } else {
        "—".into()
    };
    let label = short_label(d.date);
    let row_el = row()
        .id(ElementId::Name(name.clone().into()))
        .relative()
        .min_h(px(44.))
        .px(px(16.))
        .gap(px(12.))
        .when(!first, |r| r.border_t_1().border_color(p.line))
        .child(text(l, BODY.sized(15., 20.), p.ink, label.clone()).flex_1());
    if !known {
        return row_el
            .child(
                div()
                    .w(px(120.))
                    .child(skeleton_line(l, format!("{name}-loading"), 1., 12.)),
            )
            .into_any_element();
    }
    let a11y = if d.entries > 0 {
        format!("{label}: {kcal}, {word}")
    } else {
        format!("{label}: {word}")
    };
    row_el
        .cursor_pointer()
        .active(move |s| s.bg(p.subtle))
        .role(Role::Button)
        .aria_label(a11y)
        .child(
            text(l, BODY_M, p.ink, kcal)
                .w(px(52. * l.text_scale.max(1.)))
                .text_right()
                .whitespace_nowrap(),
        )
        .child(verdict(l, word, light).min_w(px(96. * l.text_scale.max(1.))))
        .child(marks::mark(name))
        .on_click(open_day(env, d.date))
        .into_any_element()
}

fn week_list(l: &Look, env: &Env, s: &Snapshot) -> Div {
    let p = l.p;
    let mut rows = vec![];
    let mut d = s.to;
    while d >= s.from {
        let sum = s.days.get(&d).cloned().unwrap_or(DaySummary {
            date: d,
            eaten: 0,
            target: 0,
            entries: 0,
            water_ml: 0,
            workouts: 0,
        });
        rows.push(week_row(
            l,
            env,
            &sum,
            s.today,
            rows.is_empty(),
            !s.unknown.contains(&d),
        ));
        match d.yesterday() {
            Ok(y) => d = y,
            Err(_) => break,
        }
    }
    col()
        .gap(px(6.))
        .child(
            row()
                .justify_between()
                .px(px(4.))
                .pt(px(4.))
                .pb(px(2.))
                .child(text(
                    l,
                    H3,
                    p.ink,
                    fmt::capitalize(&range_label(s.from, s.to, s.today)),
                ))
                .child(chevrons(l, &env.stores.history, s)),
        )
        .child(group(l).children(rows))
}

impl Render for HistoryScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let s = Snapshot::read(self.env.stores.history.read(cx));
        let nav = self.env.nav.clone();
        let back: Action = Rc::new(move |_, cx| {
            nav.update(cx, |n, cx| {
                n.back(cx);
            })
        });
        let modes = {
            let history = self.env.stores.history.clone();
            segmented(
                &l,
                "history-mode",
                &[t!("Неделя", "Week"), t!("Месяц", "Month")],
                if s.mode == HistoryMode::Week { 0 } else { 1 },
                move |i, _, cx| {
                    let mode = if i == 0 {
                        HistoryMode::Week
                    } else {
                        HistoryMode::Month
                    };
                    history.update(cx, |h, cx| h.set_mode(mode, cx))
                },
            )
        };
        let failed = s.failed.as_ref().map(|e| {
            let history = self.env.stores.history.clone();
            crate::components::surface::load_error(
                &l,
                "history-error",
                e,
                Box::new(move |_, _, cx| history.update(cx, |h, cx| h.retry(cx))),
            )
            .child(marks::mark("history-error"))
        });
        let body = col()
            .px(px(16.))
            .pb(px(24.))
            .gap(px(12.))
            .child(modes)
            .children(failed)
            .child(week_card(
                &l,
                &s.week,
                match s.mode {
                    HistoryMode::Week => s.week.overline(s.today),
                    HistoryMode::Month => {
                        // An English month keeps its capital in a sentence.
                        let month = month_title(s.month.0, s.month.1);
                        let ru = crate::stores::lower_first(&month);
                        t!(format!("месяц · {ru}"), format!("month · {month}"))
                    }
                },
                s.week_known,
            ))
            .child(match s.mode {
                HistoryMode::Month => month_card(&l, &self.env, &s),
                HistoryMode::Week => week_list(&l, &self.env, &s),
            });
        col()
            .size_full()
            .bg(p.bg)
            .child(top_bar(
                &l,
                Some((Route::History.back_label().into(), back)),
                Route::History.title(),
                None,
            ))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("history-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(body),
                    )
                    .child(fade_under(p.bg, &self.scroll)),
            )
    }
}
