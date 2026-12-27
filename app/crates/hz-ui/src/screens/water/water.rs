//! S31 · Вода — `/water` (DESIGN.md §9.17, §10).
//!
//! Top bar «‹ Сегодня» · «Вода»; the day's water «1 250 из 2 700 мл · 46 %» with a 12 tall meter and the pace
//! «К 14:00 по плану 1 260 — ты в графике.»; «+250», «+330», «+500 мл» and the pencil (the amount sheet,
//! 10–5 000 мл); «Сегодня выпито» with «Убрать последний» (`UndoLastWater`) and the entries with where each
//! came from (a meal's water goes with the meal); how the norm is counted.

use std::rc::Rc;

use gpui::{
    Context, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Role, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};

use super::model::{WaterEntry, pace_line};
use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize,
        chips::{TagKind, tag},
        chrome::top_bar,
        col,
        meters::meter,
        row,
        surface::{card, group, skeleton_line},
        text,
    },
    design::{BODY, BODY_M, CAPTION, H3, LABEL, Look, NUM_HERO, look},
    fmt,
    icons::{Ic, icon},
    marks,
    screens::bank::stepper::{Repeat, Stepping, round_button, spin_value, stop_on_blur},
    shell::{
        Env,
        routes::{Route, Sheet},
    },
};

pub struct WaterScreen {
    env: Env,
    _subs: Vec<Subscription>,
}

impl WaterScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subs = vec![
            cx.observe(&env.stores.water, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.today, |_, _, cx| cx.notify()),
        ];
        env.stores.water.update(cx, |w, cx| w.ensure(cx));
        Self { env, _subs: subs }
    }
}

/// «1 250» «из 2 700 мл» … «46 %», the meter, the pace; a reached goal says «норма выполнена» under the meter.
/// From ×1,2 «из 2 700 мл» goes under the number.
fn total_card(l: &Look, ml: i64, goal: i64, now: fmt::Clock) -> Div {
    let p = l.p;
    let fraction = if goal > 0 {
        (ml as f32 / goal as f32).clamp(0., 1.)
    } else {
        0.
    };
    let reached = goal > 0 && ml >= goal;
    let number = text(l, NUM_HERO, p.ink, fmt::int(ml))
        .flex_none()
        .whitespace_nowrap();
    let of = text(l, LABEL, p.ink2, format!("из {}", fmt::ml(goal))).whitespace_nowrap();
    let percent = (goal > 0).then(|| {
        text(
            l,
            LABEL,
            p.water_ink,
            fmt::percent((ml as f64 * 100. / goal as f64).round()),
        )
        .flex_none()
        .whitespace_nowrap()
    });
    let head = if l.large_text() {
        col()
            .gap(px(2.))
            .child(
                row()
                    .items_end()
                    .gap(px(8.))
                    .child(number)
                    .child(div().flex_1())
                    .children(percent.map(|t| t.pb(px(6.)))),
            )
            .child(of)
    } else {
        row()
            .items_end()
            .gap(px(8.))
            .child(number)
            .child(of.pb(px(6.)))
            .child(div().flex_1())
            .children(percent.map(|t| t.pb(px(6.))))
    };
    let under = if reached {
        Some(
            div()
                .flex()
                .child(tag(l, TagKind::Good, Some(Ic::Check), "норма выполнена"))
                .into_any_element(),
        )
    } else {
        pace_line(ml, goal, now).map(|(on_track, s)| {
            let (ic, c) = if on_track {
                (Ic::CircleCheck, p.good_ink)
            } else {
                (Ic::TriangleAlert, p.warn_ink)
            };
            row()
                .items_start()
                .gap(px(6.))
                .child(div().pt(px(1.)).child(icon(ic, 15., c)))
                .child(text(l, CAPTION, p.ink2, s).flex_1())
                .into_any_element()
        })
    };
    card(l)
        .p(px(16.))
        .gap(px(10.))
        .child(head)
        .child(
            div()
                .id("water-meter")
                .role(Role::ProgressIndicator)
                .aria_label(format!(
                    "Вода, {} литра из {}",
                    fmt::liters_number(ml, 2),
                    fmt::liters_number(goal, 2)
                ))
                .child(meter(fraction, 12., p.water_tint, p.water)),
        )
        .children(under)
}

/// The entries while `GetWater` is on its way.
fn skeleton_rows(l: &Look) -> Div {
    let p = l.p;
    group(l).children((0..3).map(|i| {
        row()
            .min_h(px(50.))
            .px(px(16.))
            .gap(px(12.))
            .when(i > 0, |r| r.border_t_1().border_color(p.line))
            .child(div().size(px(18.)).rounded(px(9.)).bg(p.subtle))
            .child(
                col()
                    .flex_1()
                    .gap(px(6.))
                    .child(skeleton_line(
                        l,
                        ElementId::Name(format!("water-skeleton-{i}-a").into()),
                        0.5,
                        12.,
                    ))
                    .child(skeleton_line(
                        l,
                        ElementId::Name(format!("water-skeleton-{i}-b").into()),
                        0.3,
                        10.,
                    )),
            )
    }))
}

fn entry_row(l: &Look, env: &Env, e: &WaterEntry, first: bool) -> impl IntoElement {
    let p = l.p;
    let name = format!("water-entry-{}", e.id);
    let water = env.stores.water.clone();
    let meal = !e.removable();
    let entry = e.clone();
    row()
        .id(ElementId::Name(name.clone().into()))
        .relative()
        .min_h(px(50.))
        .px(px(16.))
        .py(px(4.))
        .gap(px(12.))
        .when(!first, |r| r.border_t_1().border_color(p.line))
        .role(Role::Label)
        .aria_label(format!("{}, {}, {}", e.title, e.sub(), fmt::ml(e.ml)))
        .child(icon(e.icon(), 18., p.water_ink))
        .child(
            col()
                .flex_1()
                .min_w_0()
                .child(text(l, BODY.sized(15., 20.), p.ink, e.title.clone()))
                .child(text(l, CAPTION, p.ink3, e.sub())),
        )
        .child(text(l, BODY_M, p.ink, fmt::ml(e.ml)).whitespace_nowrap())
        .when(meal, |r| {
            r.cursor_pointer()
                .child(marks::mark(name))
                .on_click(move |_, _, cx| {
                    water.update(cx, |w, cx| w.explain_meal_water(&entry, cx))
                })
        })
}

impl Render for WaterScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let w = self.env.stores.today.read(cx).day.water;
        let (entries, now, can_undo, loading) = {
            let s = self.env.stores.water.read(cx);
            (
                s.entries(),
                s.now,
                s.last_removable().is_some(),
                s.is_loading(),
            )
        };
        let nav = self.env.nav.clone();
        let back: Action = Rc::new(move |_, cx| {
            nav.update(cx, |n, cx| {
                n.back(cx);
            })
        });
        let add = |ml: i32, label: &str| {
            let water = self.env.stores.water.clone();
            let name = format!("water-add-{ml}");
            Btn::new(
                ElementId::Name(name.clone().into()),
                BtnKind::Water,
                BtnSize::M,
            )
            .label(label.to_string())
            .a11y(format!("Добавить {}", fmt::ml(ml as i64)))
            .grow()
            .mark(name)
            .on_click(move |_, _, cx| water.update(cx, |s, cx| s.add(ml, cx)))
        };
        let custom = {
            let nav = self.env.nav.clone();
            Btn::new("water-custom", BtnKind::Water, BtnSize::M)
                .icon(Ic::Pencil)
                .pad_x(18.)
                .a11y("Другое количество")
                .mark("water-custom")
                .on_click(move |_, _, cx| {
                    nav.update(cx, |n, cx| n.open_sheet(Sheet::WaterAmount, cx))
                })
        };
        let undo = {
            let water = self.env.stores.water.clone();
            l.role(div(), LABEL)
                .id("water-undo-last")
                .relative()
                .flex_none()
                .py(px(13.))
                .my(px(-13.))
                .px(px(8.))
                .mx(px(-8.))
                .whitespace_nowrap()
                .text_color(if can_undo {
                    p.accent_ink
                } else {
                    p.ink_disabled
                })
                .role(Role::Button)
                .child("Убрать последний")
                .child(marks::mark("water-undo-last"))
                .when(can_undo, |d| {
                    d.cursor_pointer()
                        .on_click(move |_, _, cx| water.update(cx, |s, cx| s.undo_last(cx)))
                })
        };
        let n = entries.len();
        let body = col()
            .px(px(16.))
            .pb(px(24.))
            .gap(px(12.))
            .child(total_card(&l, w.ml, w.goal_ml, now))
            // From ×1,2 the four buttons are a 2 × 2 grid: «+500 мл» never breaks inside.
            .child(if l.large_text() {
                col()
                    .gap(px(8.))
                    .child(row().gap(px(8.)).child(add(250, "+250")).child(add(330, "+330")))
                    .child(
                        row()
                            .gap(px(8.))
                            .child(add(500, "+500\u{00A0}мл"))
                            .child(custom.grow()),
                    )
            } else {
                row()
                    .gap(px(8.))
                    .child(add(250, "+250"))
                    .child(add(330, "+330"))
                    .child(add(500, "+500\u{00A0}мл"))
                    .child(custom)
            })
            .child(
                row()
                    .flex_wrap()
                    .justify_between()
                    .gap_x(px(8.))
                    .gap_y(px(2.))
                    .pt(px(4.))
                    .px(px(4.))
                    .child(text(&l, H3, p.ink, "Сегодня выпито"))
                    .child(undo),
            )
            .when(loading, |b| b.child(skeleton_rows(&l)))
            .when(!loading && n > 0, |b| {
                b.child(group(&l).children(
                    entries
                        .iter()
                        .enumerate()
                        .map(|(i, e)| entry_row(&l, &self.env, e, i == 0)),
                ))
            })
            .child(
                text(
                    &l,
                    CAPTION,
                    p.ink3,
                    "Норма — 33\u{00A0}мл на кг веса. Чай и суп считаются; вода из Здоровья приходит сама.",
                )
                .px(px(4.)),
            );
        col()
            .size_full()
            .bg(p.bg)
            .child(top_bar(
                &l,
                Some((Route::Water.back_label().into(), back)),
                "Вода",
                None,
            ))
            .child(
                div()
                    .id("water-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}

/// The amount sheet of S31's pencil: 10–5 000 мл, steps of 10 (50 while held).
pub struct WaterAmountSheet {
    env: Env,
    ml: i64,
    repeat: Repeat,
    _subs: Vec<Subscription>,
}

impl WaterAmountSheet {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            env,
            ml: 300,
            repeat: Repeat::default(),
            _subs: vec![stop_on_blur(window, cx)],
        }
    }
}

impl Stepping for WaterAmountSheet {
    fn step(&mut self, sign: f64, times: f64, cx: &mut Context<Self>) {
        let d = (sign * 10. * times) as i64;
        self.ml = (self.ml + d).clamp(10, 5000);
        cx.notify();
    }

    fn repeat(&mut self) -> &mut Repeat {
        &mut self.repeat
    }
}

impl Render for WaterAmountSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let ml = self.ml;
        let save = {
            let water = self.env.stores.water.clone();
            let nav = self.env.nav.clone();
            Btn::new("water-amount-add", BtnKind::Primary, BtnSize::L)
                .label(format!("Добавить · {}", fmt::ml(ml)))
                .block()
                .mark("water-amount-add")
                .on_click(move |_, _, cx| {
                    water.update(cx, |s, cx| s.add(ml as i32, cx));
                    nav.update(cx, |n, cx| n.close_sheet(cx));
                })
        };
        col()
            .gap(px(14.))
            .child(
                row()
                    .justify_center()
                    .gap(px(16.))
                    .pt(px(4.))
                    .child(round_button(
                        &l,
                        "water-amount-minus",
                        Ic::Minus,
                        "Меньше",
                        -1.,
                        cx,
                    ))
                    .child(spin_value(
                        col()
                            .id("water-amount-value")
                            .w(px(140.))
                            .items_center()
                            .child(text(&l, NUM_HERO, p.ink, fmt::int(ml)))
                            .child(text(&l, LABEL, p.ink2, "мл")),
                        fmt::ml(ml),
                        ml as f64,
                        10.,
                        5000.,
                        10.,
                        cx,
                    ))
                    .child(round_button(
                        &l,
                        "water-amount-plus",
                        Ic::Plus,
                        "Больше",
                        1.,
                        cx,
                    )),
            )
            .child(
                text(
                    &l,
                    CAPTION,
                    p.ink3,
                    "От 10 до 5\u{202F}000\u{00A0}мл за раз.",
                )
                .w_full()
                .text_center(),
            )
            .child(save)
    }
}
