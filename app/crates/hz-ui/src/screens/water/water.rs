//! S31 · Вода — `/water` (DESIGN.md §9.17, §10).
//!
//! The upper part of the screen is the day's water itself: «1 250» in `NUM_XL`, «мл, осталось 1 450», the share of
//! the goal, the pace «К 14:00 по плану 1 260 — ты в графике.», and under them the level with its waves, which rises
//! with the total and is poured into by a stream whenever water is added here.
//!
//! The sheet over it, «Из чего пьёшь?»: the person's containers (ADR-0005 §6.1) as round photos, three in a row. A
//! tap pours a full one, with the switch «Половина» on half of it; a long press opens S45 «Сколько выпил». «Новая
//! ёмкость» opens S44, the «…» of the top bar S43. «Другой объём» (the amount sheet, 10–5 000 мл) is for water from
//! anything else. Without containers the tray holds a glass, a can and a bottle of those sizes and
//! the invitation to photograph one's own.
//!
//! «Сегодня»: the entries with where each came from; «Отменить» in the row of the newest one that did not come
//! with a meal (`UndoLastWater`); how the norm is counted.

use std::{rc::Rc, time::Instant};

use gpui::{
    AnyElement, App, Context, Div, ElementId, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, prelude::FluentBuilder as _, px,
};

use hz_core::containers::Container;

use super::{
    list::{amount_action, editor_action, kind_pic, long_press, on_secondary, pic, thumb},
    model::{WaterEntry, pace_line},
};
use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize,
        button::icon_button,
        chips::choice_chip,
        chrome::top_bar,
        col,
        controls::{Amount, amount_row, fitted, number_ems, toggle},
        nowrap, row,
        surface::skeleton_line,
        text,
    },
    design::{
        BODY, BODY_M, CAPTION, COLUMN_W, DISH, Face, H2, H3, Look, NUM, NUM_XL, POUR, R_SHEET, RIM,
        look,
    },
    fmt,
    icons::{Ic, icon},
    marks,
    motion::{Odometer, Water, ease_out},
    screens::bank::stepper::{Repeat, Stepping, round_button, spin_value, stop_on_blur},
    shell::{
        Env,
        routes::{Route, Sheet},
    },
    stores::WaterChange,
};

/// The room the level moves in, over the sheet's edge, and how much of the water lies behind its round corners.
const TIDE: f32 = 104.;
const BEHIND: f32 = R_SHEET + 4.;
/// The level never leaves this much of the tide: an empty day still has a puddle, a full one keeps clear of the words.
const TIDE_LOW: f32 = 14.;
const TIDE_HIGH: f32 = TIDE - 16.;
/// How many containers the tray shows before «Все».
const TRAY: usize = 6;

/// One place of the tray that just poured.
#[derive(Clone)]
struct Poured {
    key: SharedString,
    at: Instant,
}

pub struct WaterScreen {
    env: Env,
    /// «Половина»: the next tap pours half of a container (then it is off again).
    half: bool,
    /// All of a long list of containers.
    all: bool,
    poured: Option<Poured>,
    /// Since when a stream runs: only for water the person pours here. The first answer of the server, a meal's soup
    /// or water from Health only raise the level.
    stream: Option<Instant>,
    _subs: Vec<Subscription>,
}

impl WaterScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subs = vec![
            cx.observe(&env.stores.water, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.today, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.containers, |_, _, cx| cx.notify()),
            cx.subscribe(&env.stores.today, |s, _, change: &WaterChange, cx| {
                if matches!(change, WaterChange::Added(..)) {
                    s.stream = Some(Instant::now());
                    cx.notify();
                }
            }),
        ];
        env.stores.water.update(cx, |w, cx| w.ensure(cx));
        env.stores.containers.update(cx, |c, cx| c.ensure(cx));
        Self {
            env,
            half: false,
            all: false,
            poured: None,
            stream: None,
            _subs: subs,
        }
    }

    /// How far the stream (and the hop of what pours) is, 0..1; None at rest or with reduce motion.
    fn pouring(&mut self, l: &Look, window: &mut Window) -> Option<f32> {
        let part = |at: Instant| at.elapsed().as_secs_f32() / POUR.as_secs_f32();
        self.stream = self.stream.filter(|at| !l.reduce_motion && part(*at) < 1.);
        self.poured = self
            .poured
            .take()
            .filter(|p| !l.reduce_motion && part(p.at) < 1.);
        if self.stream.is_some() || self.poured.is_some() {
            window.request_animation_frame();
        }
        self.stream.map(part)
    }

    /// How high the vessel `key` is held now: up, a moment there, and down.
    fn lift(&self, key: &str) -> f32 {
        let Some(p) = self.poured.as_ref().filter(|p| p.key == key) else {
            return 0.;
        };
        let t = p.at.elapsed().as_secs_f32() / POUR.as_secs_f32();
        let k = if t < 0.35 {
            ease_out(t / 0.35)
        } else if t < 0.7 {
            1.
        } else {
            1. - ease_out(((t - 0.7) / 0.3).min(1.))
        };
        16. * k
    }
}

/// «мл, осталось 1 450» / «ml, 1,450 to go»; at the goal «мл, норма выполнена», over it by how much.
fn left_line(ml: i64, goal: i64) -> String {
    let unit = fmt::units::ml();
    if goal <= 0 {
        return unit.to_string();
    }
    let left = goal - ml;
    match left {
        1.. => {
            let left = fmt::int(left);
            tf!("{unit}, осталось {left}", "{unit}, {left} to go")
        }
        0 => tf!("{unit}, норма выполнена", "{unit}, target reached"),
        _ => {
            let over = fmt::int(-left);
            tf!(
                "{unit}, норма выполнена и ещё {over}",
                "{unit}, target reached and {over} more"
            )
        }
    }
}

/// How deep the water is, from the bottom of the part behind the sheet's edge.
fn depth(ml: i64, goal: i64) -> f32 {
    let share = if goal > 0 {
        (ml as f32 / goal as f32).clamp(0., 1.)
    } else {
        0.
    };
    BEHIND + TIDE_LOW + (TIDE_HIGH - TIDE_LOW) * share
}

/// The part over the sheet: the number, what is left, the pace, the water.
fn level(l: &Look, ml: i64, goal: i64, now: fmt::Clock, width: f32) -> Div {
    let p = l.p;
    let of = (goal > 0).then(|| {
        let (percent, goal) = (
            fmt::percent((ml as f64 * 100. / goal as f64).round()),
            fmt::ml(goal),
        );
        tf!("{percent} от цели {goal}", "{percent} of {goal}")
    });
    let pace = (goal > 0 && ml < goal)
        .then(|| pace_line(ml, goal, now))
        .flatten()
        .map(|(on_track, s)| {
            let ic = if on_track {
                Ic::CircleCheck
            } else {
                Ic::TriangleAlert
            };
            row()
                .max_w_full()
                .items_start()
                .gap(px(5.))
                .child(div().pt(px(1.5)).child(icon(ic, 15., p.water_ink)))
                .child(text(l, CAPTION, p.water_ink, s).text_center())
        });
    let a11y = {
        let (ml, goal) = (fmt::liters_number(ml, 2), fmt::liters_number(goal, 2));
        tf!("Вода, {ml} литра из {goal}", "Water, {ml} of {goal} liters")
    };
    let number = fmt::int(ml);
    let role = fitted(l, NUM_XL, number_ems(&number), width - 40.);
    let depth = depth(ml, goal);
    col()
        .relative()
        .flex_none()
        .items_center()
        .px(px(20.))
        .pt(px(10.))
        .pb(px(TIDE + BEHIND))
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(TIDE + BEHIND))
                .child(Water::new("water-level", depth / (TIDE + BEHIND), p.water))
                .child(marks::mark("water-tide")),
        )
        .child(
            div()
                .id("water-meter")
                .role(Role::ProgressIndicator)
                .aria_label(a11y)
                .child(Odometer::new("water-total", number, role, p.ink)),
        )
        .child(text(l, BODY_M, p.ink, left_line(ml, goal)).text_center())
        .children(of.map(|s| text(l, CAPTION, p.water_ink, s).mt(px(2.)).text_center()))
        .children(pace.map(|d| d.mt(px(4.))))
}

/// The stream from the top edge of the window down into the water, behind the words.
fn stream(l: &Look, t: f32, depth: f32) -> Div {
    let (top, bottom) = if t < 0.35 {
        (0., ease_out(t / 0.35))
    } else if t < 0.75 {
        (0., 1.)
    } else {
        ((t - 0.75) / 0.25, 1.)
    };
    div()
        .absolute()
        .top(px(depth * top))
        .left_0()
        .right_0()
        .h(px(depth * (bottom - top).max(0.)))
        .flex()
        .justify_center()
        .child(div().w(px(12.)).h_full().rounded(px(6.)).bg(l.p.water))
}

/// The entries while `GetWater` is on its way.
fn skeleton_rows(l: &Look) -> Div {
    let p = l.p;
    col().children((0..3).map(|i| {
        row()
            .min_h(px(52.))
            .gap(px(12.))
            .when(i > 0, |r| r.border_t_1().border_color(p.line))
            .child(div().size(px(28.)).rounded_full().bg(p.subtle))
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

/// A place of the tray: the round picture held `lift` high, the name, the amount a tap pours.
fn vessel(
    l: &Look,
    key: &str,
    picture: AnyElement,
    name: &str,
    ml: i64,
    lift: f32,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let ml = fmt::ml(ml);
    col()
        .id(ElementId::Name(key.to_string().into()))
        .relative()
        .flex_1()
        .min_w_0()
        .items_center()
        .pt(px(10.))
        .pb(px(6.))
        .px(px(4.))
        .rounded(px(R_SHEET - 8.))
        .cursor_pointer()
        .active(move |s| s.bg(p.water_tint))
        .role(Role::Button)
        .aria_label({
            let ml = ml.clone();
            tf!("Добавить {name}, {ml}", "Add {name}, {ml}")
        })
        .child(div().relative().top(px(-lift)).child(picture))
        .child(
            text(l, DISH.sized(14., 18.), p.ink, name.to_string())
                .mt(px(11.))
                .text_center()
                .line_clamp(2)
                .text_ellipsis(),
        )
        .child(text(l, CAPTION, p.ink3, ml))
        .child(marks::mark(key.to_string()))
}

/// The places in rows of `n`, the last row filled up so that every place is as wide as another.
fn tray(cups: Vec<AnyElement>, n: usize) -> Div {
    let mut grid = col().gap(px(2.));
    let mut cups = cups.into_iter().peekable();
    while cups.peek().is_some() {
        let mut line: Vec<AnyElement> = cups.by_ref().take(n).collect();
        while line.len() < n {
            line.push(div().flex_1().min_w_0().into_any_element());
        }
        grid = grid.child(row().items_start().gap(px(4.)).children(line));
    }
    grid
}

fn entry_row(
    l: &Look,
    env: &Env,
    e: &WaterEntry,
    first: bool,
    undo: bool,
    from: Option<&Container>,
) -> impl IntoElement {
    let p = l.p;
    let name = format!("water-entry-{}", e.id);
    let water = env.stores.water.clone();
    let meal = !e.removable();
    let entry = e.clone();
    let undo = undo.then(|| {
        let water = env.stores.water.clone();
        l.role(row(), BODY.face(Face::SemiBold))
            .id("water-undo-last")
            .relative()
            .flex_none()
            .h(px(44.))
            .px(px(8.))
            .text_color(p.accent_ink)
            .cursor_pointer()
            .role(Role::Button)
            .child(t!("Отменить", "Undo"))
            .child(marks::mark("water-undo-last"))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                water.update(cx, |s, cx| s.undo_last(cx))
            })
    });
    row()
        .id(ElementId::Name(name.clone().into()))
        .relative()
        .min_h(px(52.))
        .py(px(4.))
        .gap(px(12.))
        .when(!first, |r| r.border_t_1().border_color(p.line))
        .role(Role::Label)
        .aria_label(format!("{}, {}, {}", e.title, e.sub(), fmt::ml(e.ml)))
        .child(match from {
            Some(c) => thumb(l, c, 28.),
            None => div()
                .size(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(icon(e.icon(), 20., p.water_ink))
                .into_any_element(),
        })
        .child(
            col()
                .flex_1()
                .min_w_0()
                .child(text(l, BODY.sized(15., 20.), p.ink, e.title.clone()))
                .child(text(l, CAPTION, p.ink3, e.sub())),
        )
        .children(undo)
        .child(nowrap(l, NUM, p.ink, fmt::int(e.ml)))
        .when(meal, |r| {
            r.cursor_pointer()
                .child(marks::mark(name))
                .on_click(move |_, _, cx| {
                    water.update(cx, |w, cx| w.explain_meal_water(&entry, cx))
                })
        })
}

impl WaterScreen {
    /// The containers, or a glass, a can and a bottle.
    fn cups(&self, l: &Look, list: &[Container], cx: &mut Context<Self>) -> Vec<AnyElement> {
        let size = if l.large_text() { 82. } else { 74. };
        if list.is_empty() {
            let any = [
                (250, Ic::GlassWater, t!("Стакан", "Glass")),
                (330, Ic::CupSoda, t!("Банка", "Can")),
                (500, Ic::Milk, t!("Бутылка", "Bottle")),
            ];
            return any
                .into_iter()
                .map(|(ml, ic, name)| {
                    let key = format!("water-add-{ml}");
                    vessel(
                        l,
                        &key,
                        kind_pic(l, ic, size),
                        name,
                        ml as i64,
                        self.lift(&key),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.poured = Some(Poured {
                            key: key.clone().into(),
                            at: Instant::now(),
                        });
                        s.env.stores.water.update(cx, |w, cx| w.add(ml, cx))
                    }))
                    .into_any_element()
                })
                .collect();
        }
        let share = if self.half { 0.5 } else { 1. };
        list.iter()
            .take(if self.all { usize::MAX } else { TRAY })
            .map(|c| {
                let key = format!("S31-container-{}", c.id);
                let amount = amount_action(&self.env, c);
                let (of, name) = (c.clone(), key.clone());
                let cup = vessel(
                    l,
                    &key,
                    pic(l, c, size),
                    &c.name,
                    c.pour(share) as i64,
                    self.lift(&key),
                )
                .child(long_press(amount.clone()))
                .on_click(cx.listener(move |s, _, _, cx| {
                    let before = s.env.stores.today.read(cx).day.water.ml;
                    s.env
                        .stores
                        .containers
                        .update(cx, |c, cx| c.pour(&of, share, cx));
                    // The tap that ends a long press pours nothing.
                    if s.env.stores.today.read(cx).day.water.ml != before {
                        // «Половина» is for one pour: left on, it would quietly halve the next bottle.
                        s.half = false;
                        s.poured = Some(Poured {
                            key: name.clone().into(),
                            at: Instant::now(),
                        });
                    }
                }));
                on_secondary(cup, amount).into_any_element()
            })
            .collect()
    }

    /// Under the tray: half of a container, a new one, any amount.
    fn options(
        &self,
        l: &Look,
        list: &[Container],
        shown: bool,
        full: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = l.p;
        let open_amount = {
            let nav = self.env.nav.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                nav.update(cx, |n, cx| n.open_sheet(Sheet::WaterAmount, cx))
            }
        };
        let add = editor_action(&self.env, None);
        let pair = || row().flex_wrap().items_stretch().gap(px(8.));
        if list.is_empty() {
            let any = choice_chip(
                l,
                "water-custom",
                Some(Ic::Pencil),
                t!("Другой объём", "Other amount"),
                false,
                open_amount,
            )
            .flex_1()
            .whitespace_nowrap()
            .child(marks::mark("water-custom"));
            let own = shown.then(|| {
                choice_chip(
                    l,
                    "S31-add-container",
                    Some(Ic::Camera),
                    t!("Своя ёмкость", "Your own"),
                    false,
                    move |_, window, cx| add(window, cx),
                )
                .flex_1()
                .whitespace_nowrap()
                .child(marks::mark("S31-add-container"))
            });
            return col()
                .gap(px(10.))
                .child(pair().child(any).children(own))
                .when(shown, |d| {
                    d.child(text(
                        l,
                        CAPTION,
                        p.ink3,
                        t!(
                            "Сфотографируй свою бутылку или стакан: запомню объём и буду узнавать на фото.",
                            "Take a photo of your bottle or glass: I'll remember its volume and recognise it in photos."
                        ),
                    ))
                });
        }
        // A switch, so that it is seen what the next tap pours.
        let on = self.half;
        let turn = cx.listener(|s, _: &gpui::ClickEvent, _, cx| {
            s.half = !s.half;
            cx.notify();
        });
        let half = row()
            .relative()
            .min_h(px(48.))
            .gap(px(12.))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(text(l, BODY, p.ink, t!("Половина", "Half")))
                    .child(text(
                        l,
                        CAPTION,
                        p.ink3,
                        t!(
                            "следующая ёмкость — не до дна",
                            "the next container, half of it"
                        ),
                    )),
            )
            .child(
                toggle(l, "S31-half", t!("Половина", "Half"), on, false, turn)
                    .child(marks::mark("S31-half")),
            );
        let new = (!full).then(|| {
            choice_chip(
                l,
                "S31-new-container",
                Some(Ic::Camera),
                t!("Новая ёмкость", "New container"),
                false,
                move |_, window, cx| add(window, cx),
            )
            .flex_1()
            .whitespace_nowrap()
            .child(marks::mark("S31-new-container"))
        });
        let more = (list.len() > TRAY).then(|| {
            let label = if self.all {
                t!("Свернуть", "Show fewer").to_string()
            } else {
                let n = list.len();
                tf!("Все ёмкости, {n}", "All {n} containers")
            };
            choice_chip(
                l,
                "S31-all",
                None,
                &label,
                false,
                cx.listener(|s, _, _, cx| {
                    s.all = !s.all;
                    cx.notify();
                }),
            )
            .child(marks::mark("S31-all"))
        });
        // Water from anything else.
        let any = choice_chip(
            l,
            "water-custom",
            Some(Ic::Pencil),
            t!("Другой объём", "Other amount"),
            false,
            open_amount,
        )
        .flex_1()
        .whitespace_nowrap()
        .child(marks::mark("water-custom"));
        col()
            .gap(px(8.))
            .children(more)
            .child(half)
            .child(pair().child(any).children(new))
    }
}

impl Render for WaterScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let w = self.env.stores.today.read(cx).day.water;
        let (entries, now, last, loading) = {
            let s = self.env.stores.water.read(cx);
            (
                s.entries(),
                s.now,
                s.last_removable().map(|e| e.id),
                s.is_loading(),
            )
        };
        let (shown, containers, full) = {
            let c = self.env.stores.containers.read(cx);
            (c.shown(), c.list(), c.full())
        };
        let pouring = self.pouring(&l, window);
        let insets = crate::platform::insets(cx);
        let nav = self.env.nav.clone();
        let back: Action = Rc::new(move |_, cx| {
            nav.update(cx, |n, cx| {
                n.back(cx);
            })
        });
        let cups = self.cups(&l, &containers, cx);
        let options = self.options(&l, &containers, shown, full, cx);
        let entries_el = col().children(entries.iter().enumerate().map(|(i, e)| {
            let from = e
                .poured
                .as_ref()
                .and_then(|p| containers.iter().find(|c| c.id == p.container_id));
            entry_row(&l, &self.env, e, i == 0, last == Some(e.id), from)
        }));
        let sheet = col()
            .relative()
            .flex_1()
            .flex_shrink_0()
            .mt(px(-R_SHEET))
            .bg(p.surface)
            .rounded_tl(px(R_SHEET))
            .rounded_tr(px(R_SHEET))
            .border_t(px(RIM))
            .border_color(p.rim)
            .px(px(20.))
            .pt(px(18.))
            .pb(px(insets.bottom + 24.))
            .child(text(&l, H2, p.ink, t!("Из чего пьёшь?", "What are you drinking from?")))
            .child(
                div()
                    .mx(px(-8.))
                    .mt(px(4.))
                    .child(tray(cups, if l.large_text() { 2 } else { 3 })),
            )
            .child(options.mt(px(10.)))
            .child(text(&l, H3, p.ink, t!("Сегодня", "Today")).mt(px(24.)).mb(px(2.)))
            .when(loading, |b| b.child(skeleton_rows(&l)))
            .when(!loading && entries.is_empty(), |b| {
                b.child(
                    text(&l, BODY, p.ink2, t!("Пока ни глотка.", "Not a sip yet.")).mt(px(4.)),
                )
            })
            .when(!loading, |b| b.child(entries_el))
            .child(
                text(
                    &l,
                    CAPTION,
                    p.ink3,
                    t!(
                        "Норма — 33\u{00A0}мл на кг веса. Чай и суп считаются; вода из Здоровья приходит сама.",
                        "The target is 33\u{00A0}ml per kg of body weight. Tea and soup count; water from Health comes in on its own."
                    ),
                )
                .mt(px(14.)),
            );
        let width = f32::from(window.viewport_size().width).min(COLUMN_W);
        // The stream ends just under the surface, wherever text of any size put it.
        let end = marks::bounds("water-tide")
            .map(|b| f32::from(b.bottom()) - depth(w.ml, w.goal_ml) + 12.)
            .unwrap_or(300.)
            .max(0.);
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.water_tint)
            .children(pouring.map(|t| stream(&l, t, end)))
            .child(div().flex_none().h(px(insets.top)))
            .child(top_bar(
                &l,
                Some((Route::Water.back_label().into(), back)),
                t!("Вода", "Water"),
                shown.then(|| {
                    let nav = self.env.nav.clone();
                    div()
                        .relative()
                        .child(icon_button(
                            &l,
                            "S31-containers",
                            Ic::Ellipsis,
                            false,
                            t!("Ёмкости", "Containers"),
                            move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::Containers, cx)),
                        ))
                        .child(marks::mark("S31-containers"))
                        .into_any_element()
                }),
            ))
            .child(
                div()
                    .id("water-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        col()
                            .min_h_full()
                            .child(level(&l, w.ml, w.goal_ml, now, width))
                            .child(sheet),
                    ),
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
                .label({
                    let ml = fmt::ml(ml);
                    tf!("Добавить · {ml}", "Add · {ml}")
                })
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
                amount_row(
                    round_button(
                        &l,
                        "water-amount-minus",
                        Ic::Minus,
                        t!("Меньше", "Less"),
                        -1.,
                        cx,
                    ),
                    spin_value(
                        div()
                            .id("water-amount-value")
                            .child(Amount::new(fmt::int(ml)).unit(fmt::units::ml())),
                        fmt::ml(ml),
                        ml as f64,
                        10.,
                        5000.,
                        10.,
                        cx,
                    ),
                    round_button(
                        &l,
                        "water-amount-plus",
                        Ic::Plus,
                        t!("Больше", "More"),
                        1.,
                        cx,
                    ),
                )
                .pt(px(4.)),
            )
            .child(
                text(&l, CAPTION, p.ink3, {
                    let (max, ml) = (fmt::int(5000), fmt::units::ml());
                    tf!(
                        "От 10 до {max}{NBSP}{ml} за раз.",
                        "From 10 to {max}{NBSP}{ml} at a time.",
                        NBSP = fmt::NBSP
                    )
                })
                .w_full()
                .text_center(),
            )
            .child(save)
    }
}
