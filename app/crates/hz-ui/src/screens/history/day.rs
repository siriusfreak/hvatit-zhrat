//! S24 · День — `/day/:date` (DESIGN.md §10).
//!
//! Top bar «‹ История» · «пт, 25 декабря». The day, open on the page: plate 128 («+600 перебор»), «2 700» «из 2 100 ккал»,
//! the macro line and the tag of the day; what the bank did with its balance («Перебор разложен на 3 дня по
//! −200 — сегодня, завтра и в пн.» · «Банк»); the meals with their round photos; water and steps; «Добавить в этот день» (the text
//! sheet). `GetDay(date)` fills it; until then it is a skeleton.

use std::rc::Rc;

use gpui::{
    Context, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Role, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use jiff::civil::Date;

use super::model::{PastDay, long_label, short_label, water_amount};
use crate::components::meters::verdict;
use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize,
        chrome::top_bar,
        col,
        plate::{DAY, PlateView},
        row,
        surface::{card, skeleton_card},
        text,
    },
    design::{CAPTION, LABEL, Look, NUM_L, look},
    fmt::{self, Clock},
    icons::{Ic, icon},
    marks,
    model::day::Slice,
    screens::today::today::meal_row,
    shell::{
        Env,
        routes::{Route, Sheet, Tab},
    },
};

pub struct DayScreen {
    env: Env,
    pub date: Date,
    _subs: Vec<Subscription>,
}

impl DayScreen {
    pub fn new(env: Env, date: Date, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subs = vec![cx.observe(&env.stores.history, |_, _, cx| cx.notify())];
        env.stores.history.update(cx, |h, cx| h.open_day(date, cx));
        Self {
            env,
            date,
            _subs: subs,
        }
    }
}

/// The plate, the numbers and what they come to.
fn summary_card(l: &Look, d: &PastDay, today: Date) -> Div {
    let p = l.p;
    // The plate says «+600 перебор» itself.
    let said = d
        .verdict(today)
        .filter(|_| d.plate.eaten <= d.plate.effective)
        .map(|(word, light)| verdict(l, word, Some(light)).mt(px(2.)));
    // The 128 plate's middle holds 23 / 27 at ×1,0; from ×1,2 the plate grows with the text, so its centre
    // still fits inside the rim.
    let size = if l.large_text() {
        (DAY * l.text_scale).round()
    } else {
        DAY
    };
    row()
        .gap(px(18.))
        .px(px(4.))
        .py(px(6.))
        .child(
            PlateView::new("day-plate", d.plate, size, d.plate.a11y_value(&[]))
                .slices(d.meals.iter().map(Slice::meal).collect()),
        )
        .child(
            col()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .child(text(l, NUM_L, p.ink, fmt::int(d.plate.eaten)))
                .child(text(l, CAPTION, p.ink3, d.of_line()))
                .child(text(l, CAPTION, p.ink2, d.macros.line()))
                .children(said),
        )
}

/// «Перебор разложен на 3 дня по −200 — сегодня, завтра и в пн.» · «Банк».
fn bank_card(l: &Look, env: &Env, note: &str) -> Div {
    let p = l.p;
    let nav = env.nav.clone();
    card(l)
        .flex_row()
        .items_center()
        .gap(px(10.))
        .px(px(14.))
        .py(px(12.))
        .child(icon(Ic::PiggyBank, 20., p.warn_ink))
        .child(text(l, CAPTION, p.ink2, note.to_string()).flex_1())
        .child(
            l.role(div(), LABEL)
                .id("day-bank")
                .relative()
                .flex_none()
                .py(px(13.))
                .my(px(-13.))
                .px(px(6.))
                .mx(px(-6.))
                .text_color(p.accent_ink)
                .cursor_pointer()
                .role(Role::Link)
                .child(Route::Bank.title())
                .child(marks::mark("day-bank"))
                .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.select(Tab::Bank, cx))),
        )
}

/// «2,1 л воды» · «8 120 шагов».
fn water_steps(l: &Look, d: &PastDay) -> Option<Div> {
    let p = l.p;
    if d.water_ml <= 0 && d.steps <= 0 {
        return None;
    }
    Some(
        row()
            .gap(px(14.))
            .when(d.water_ml > 0, |r| {
                r.child(
                    row()
                        .gap(px(5.))
                        .child(icon(Ic::GlassWater, 15., p.water_ink))
                        .child(text(
                            l,
                            CAPTION,
                            p.water_ink,
                            tf!("{} воды", "{} of water", water_amount(d.water_ml)),
                        )),
                )
            })
            .when(d.steps > 0, |r| {
                r.child(
                    row()
                        .gap(px(5.))
                        .child(icon(Ic::Footprints, 15., p.ink2))
                        .child(text(
                            l,
                            CAPTION,
                            p.ink2,
                            fmt::count(d.steps, fmt::words::STEPS),
                        )),
                )
            }),
    )
}

impl Render for DayScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (today, detail, failed) = {
            let h = self.env.stores.history.read(cx);
            (
                h.today,
                h.detail(self.date).cloned(),
                h.day_failure(self.date).cloned(),
            )
        };
        let nav = self.env.nav.clone();
        let back: Action = Rc::new(move |_, cx| {
            nav.update(cx, |n, cx| {
                n.back(cx);
            })
        });
        // The text sheet of S19 with `eaten_at` on this day (noon until the person picks a time there).
        let add = {
            let (nav, capture, date) = (
                self.env.nav.clone(),
                self.env.stores.capture.clone(),
                self.date,
            );
            Btn::new("day-add", BtnKind::Secondary, BtnSize::M)
                .label(t!("Добавить в этот день", "Add to this day"))
                .icon(Ic::Plus)
                .block()
                .mark("day-add")
                .on_click(move |_, _, cx| {
                    capture.update(cx, |c, cx| {
                        c.set_text_when(Some((date, Clock::hm(12, 0))), cx)
                    });
                    nav.update(cx, |n, cx| n.open_sheet(Sheet::Text, cx))
                })
        };
        let mut body = col().px(px(16.)).pb(px(24.)).gap(px(12.));
        match &detail {
            None => match &failed {
                Some(e) => {
                    let (history, date) = (self.env.stores.history.clone(), self.date);
                    body = body.child(
                        crate::components::surface::load_error(
                            &l,
                            "day-error",
                            e,
                            Box::new(move |_, _, cx| {
                                history.update(cx, |h, cx| h.retry_day(date, cx))
                            }),
                        )
                        .child(marks::mark("day-error")),
                    );
                }
                None => {
                    body = body
                        .child(skeleton_card(&l, "day-1"))
                        .child(skeleton_card(&l, "day-2"));
                }
            },
            Some(d) if d.meals.is_empty() => {
                body = body.child(card(&l).p(px(16.)).child(text(
                    &l,
                    CAPTION,
                    p.ink2,
                    t!(
                        "В этот день ничего не записано.",
                        "Nothing was logged on this day."
                    ),
                )));
            }
            Some(d) => {
                body = body.child(summary_card(&l, d, today));
                if let Some(note) = &d.carry {
                    body = body.child(bank_card(&l, &self.env, &note.text(today)));
                }
                let n = d.meals.len();
                body = body.child(
                    col().children(
                        d.meals
                            .iter()
                            .enumerate()
                            .map(|(i, m)| meal_row(&l, m, i + 1 == n, &self.env.nav, "day")),
                    ),
                );
                body = body.children(water_steps(&l, d));
            }
        }
        body = body.child(add);
        col()
            .size_full()
            .bg(p.bg)
            // From ×1,2 the title is the short date («пт, 25 дек»): the long one would lose its month.
            .child(top_bar(
                &l,
                Some((Route::Day { date: self.date }.back_label().into(), back)),
                &if l.large_text() {
                    short_label(self.date)
                } else {
                    long_label(self.date, today)
                },
                None,
            ))
            .child(
                div()
                    .id(ElementId::Name(format!("day-scroll-{}", self.date).into()))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}
