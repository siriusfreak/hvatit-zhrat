//! S25 · Графики: калории, S26 · вес и таблица — `/charts` (tab 4) (DESIGN.md §9.20, §10).
//!
//! Header «Графики» + «Таблица»; the periods «Неделя · Месяц · 3 мес · Полгода · Год» stay under it while the
//! cards scroll: the estimate «−1,4 кг ±0,8» against the scales with the arithmetic in words; calories by day
//! (neutral bars, colour only above the bank-adjusted target, «удержи и веди» scrubs a day); the weight
//! estimate with its ±10 % band against the weigh-ins and the caveat; «По дням», the table twin. «Таблица»
//! turns every chart into rows. S26 is the same screen scrolled to the weight card.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, Bounds, Context, Div, Entity, FontWeight, HighlightStyle, HitboxBehavior,
    InteractiveElement as _, IntoElement, LongPressEvent, MouseButton, ParentElement as _, Pixels,
    Render, Role, ScrollHandle, StatefulInteractiveElement as _, Styled as _, StyledText,
    Subscription, TouchPhase, Window, canvas, div, prelude::FluentBuilder as _, px,
};

use super::{
    model::{Period, Report, row_verdict},
    store::{ChartsStore, Section},
};
use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize,
        button::icon_button,
        charts::{calories_chart, calories_legend, plot_width, weight_chart},
        chrome::header,
        col,
        controls::segmented,
        dateline,
        meters::light_colours,
        row,
        surface::{card, group},
        text,
    },
    design::{BODY, BODY_M, CAPTION, H3, LABEL, Look, NUM_HERO, NUM_M, R_MD, look},
    fmt,
    icons::{Ic, icon},
    marks,
    model::charts::BarState,
    screens::capture::parts::{MenuItem, popover},
    screens::history::model::short_label,
    shell::{
        Env,
        routes::{Route, Sheet, TargetsStep},
    },
};

pub struct ChartsScreen {
    env: Env,
    scroll: ScrollHandle,
    /// Where the calories chart was laid out, for scrubbing.
    chart_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The weight card's «…» and the screen's root: the menu opens under the button.
    more_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    root_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    menu: bool,
    _subs: Vec<Subscription>,
}

impl ChartsScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subs = vec![cx.observe(&env.stores.charts, |_, _, cx| cx.notify())];
        Self {
            env,
            scroll: ScrollHandle::new(),
            chart_bounds: Rc::new(Cell::new(None)),
            more_bounds: Rc::new(Cell::new(None)),
            root_bounds: Rc::new(Cell::new(None)),
            menu: false,
            _subs: subs,
        }
    }
}

/// A canvas that records the bounds its parent was laid out at.
fn record(cell: &Rc<Cell<Option<Bounds<Pixels>>>>) -> impl IntoElement {
    let cell = cell.clone();
    canvas(move |b, _, _| cell.set(Some(b)), |_, _, _, _| {})
        .absolute()
        .inset_0()
}

/// The bar under `x` (window coordinates) in a chart laid out at `bounds` with `n` bars over a plot `plot` wide
/// (a finger in the gutter means the last bar).
fn bar_at(bounds: Bounds<Pixels>, x: Pixels, n: usize, plot: f32) -> Option<usize> {
    let dx = (x - bounds.origin.x).as_f32();
    if n == 0 || plot <= 0. || dx < 0. {
        return None;
    }
    let i = (dx / (plot / n as f32)).floor() as usize;
    Some(i.min(n - 1))
}

/// «Таблица» in the header: `LABEL` `accent_ink`, 8 down, a 44 tall hit area; while the charts are rows it is a
/// toggle that is on (an `accent_tint` pill), a tap brings the charts back.
fn table_link(l: &Look, table: bool, store: &gpui::Entity<ChartsStore>) -> AnyElement {
    let p = l.p;
    let s = store.clone();
    let label = l
        .role(div(), LABEL)
        .px(px(8.))
        .rounded(px(R_MD))
        .text_color(p.accent_ink)
        .when(table, |d| d.bg(p.accent_tint).py(px(3.)).my(px(-3.)))
        .child(t!("Таблица", "Table"));
    div()
        .id("charts-table")
        .relative()
        // The text sits 8 down as on the board; the 44 tall hit area takes no room in the header.
        .mt(px(-5.))
        .mb(px(-13.))
        .py(px(13.))
        .mr(px(-8.))
        .cursor_pointer()
        .role(Role::Switch)
        .aria_label(t!("Таблица", "Table"))
        .aria_toggled(if table {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .child(label)
        .child(marks::mark("charts-table"))
        .on_click(move |_, _, cx| s.update(cx, |c, cx| c.toggle_table(cx)))
        .into_any_element()
}

/// The estimate: «−1,4 кг ±0,8», «на весах −1,5 кг», the average in words.
fn summary(l: &Look, r: &Report, today: jiff::civil::Date) -> Div {
    let p = l.p;
    let scales = r.scale_change().map(|v| {
        row()
            .items_end()
            .gap(px(6.))
            .pb(px(4.))
            .child(
                text(l, CAPTION, p.ink3, t!("на весах", "on the scale"))
                    .whitespace_nowrap()
                    .pb(px(2.)),
            )
            .child(text(l, NUM_M, p.ink, v).whitespace_nowrap())
    });
    // On a narrow phone or at a large text size the range takes a second line rather than lose «по расчёту».
    let head = dateline(l, &r.overline(today))
        .whitespace_normal()
        .line_clamp(2);
    // The number the screen is about lies on the page itself; the cards under it are the drawings.
    col()
        .px(px(4.))
        .pt(px(6.))
        .pb(px(8.))
        .gap(px(6.))
        .child(head)
        .child(
            // The scale's change goes under the estimate when the two do not fit side by side (320 pt, English).
            row()
                .flex_wrap()
                .items_end()
                .justify_between()
                .gap_x(px(16.))
                .gap_y(px(2.))
                .child(
                    row()
                        .items_end()
                        .gap(px(8.))
                        .child(
                            text(l, NUM_HERO.sized(40., 44.), p.ink, r.kg_text())
                                .flex_none()
                                .whitespace_nowrap(),
                        )
                        .child(
                            text(l, LABEL, p.ink2, r.spread_text())
                                .flex_none()
                                .whitespace_nowrap()
                                .pb(px(6.)),
                        ),
                )
                .children(scales),
        )
        .child(text(l, CAPTION, p.ink2, r.average_line()))
}

/// Without a profile there is no maintenance, so no estimate.
fn no_profile(l: &Look, env: &Env) -> Div {
    let p = l.p;
    let nav = env.nav.clone();
    card(l)
        .p(px(14.))
        .gap(px(8.))
        .child(text(
            l,
            BODY_M,
            p.ink,
            t!(
                "Чтобы оценить вес, заполни профиль",
                "Fill in your profile to estimate weight"
            ),
        ))
        .child(text(
            l,
            CAPTION,
            p.ink3,
            t!(
                "Без роста, веса, возраста и пола расход не посчитать.",
                "Without height, weight, age and sex there's no way to work out your burn."
            ),
        ))
        .child(
            div().child(
                Btn::new("charts-profile", BtnKind::Tint, BtnSize::S)
                    .label(t!("Заполнить профиль", "Fill in profile"))
                    .mark("charts-profile")
                    .on_click(move |_, _, cx| {
                        nav.update(cx, |n, cx| n.push(Route::Targets(TargetsStep::About), cx))
                    }),
            ),
        )
}

fn no_days(l: &Look) -> Div {
    let p = l.p;
    card(l)
        .p(px(14.))
        .gap(px(6.))
        .items_center()
        .child(icon(Ic::ChartColumn, 26., p.ink3))
        .child(
            text(
                l,
                BODY_M,
                p.ink,
                t!(
                    "Пока нет ни одного законченного дня",
                    "No finished days yet"
                ),
            )
            .w_full()
            .text_center(),
        )
        .child(
            text(
                l,
                CAPTION,
                p.ink3,
                t!(
                    "Первый столбец появится завтра утром.",
                    "The first bar shows up tomorrow morning."
                ),
            )
            .w_full()
            .text_center(),
        )
}

/// A row of the table twin: «пт, 25 дек» · «перебор 600» · «2 700».
/// `inset`: the 16 of a row in a group; rows inside a card (the table mode) start at the card's padding.
fn day_row(
    l: &Look,
    label: &str,
    word: String,
    ink: gpui::Hsla,
    kcal: String,
    first: bool,
    inset: bool,
) -> Div {
    let p = l.p;
    row()
        .min_h(px(44.))
        .when(inset, |r| r.px(px(16.)))
        .gap(px(12.))
        .when(!first, |r| r.border_t_1().border_color(p.line))
        .child(text(l, BODY.sized(15., 20.), p.ink, label.to_string()).flex_1())
        .child(text(l, CAPTION, ink, word).whitespace_nowrap())
        .child(
            text(l, BODY_M, p.ink, kcal)
                .w(px(52.))
                .text_right()
                .whitespace_nowrap(),
        )
}

/// The table twin: in a group under «По дням», or bare inside the calories card in the table mode.
fn day_rows(l: &Look, r: &Report, framed: bool) -> Div {
    let p = l.p;
    let rows = r.rows().into_iter().enumerate().map(|(i, d)| {
        let (word, light) = row_verdict(d);
        let ink = light.map(|li| light_colours(l, li).2).unwrap_or(p.ink3);
        let kcal = if d.state == BarState::Empty {
            "—".into()
        } else {
            fmt::int(d.eaten)
        };
        day_row(l, &d.label, word, ink, kcal, i == 0, framed)
    });
    if framed {
        group(l).children(rows)
    } else {
        col().children(rows)
    }
}

/// Scrubbing (§9.20 «удержи и веди»): on a touch screen a long press over the chart claims the touch and the
/// finger then moves the selection (a pan that starts on the chart scrolls the screen, a tap picks a bar); with
/// a mouse a press picks the bar and dragging moves it.
fn scrubbing(
    l: &Look,
    store: &Entity<ChartsStore>,
    bounds: &Rc<Cell<Option<Bounds<Pixels>>>>,
    n: usize,
) -> impl IntoElement {
    let look = *l;
    let (store, cell) = (store.clone(), bounds.clone());
    canvas(
        move |b, window, _| {
            cell.set(Some(b));
            window.insert_hitbox(b, HitboxBehavior::Normal)
        },
        move |b, hitbox, window, _| {
            // The listener is registered anew with every frame; the claim lives in the window until the touch
            // ends.
            window.on_mouse_event(move |e: &LongPressEvent, phase, window, cx| {
                if !phase.bubble() {
                    return;
                }
                match e.phase {
                    TouchPhase::Started if hitbox.is_hovered(window) => {
                        window.capture_long_press(&store);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                    TouchPhase::Moved if window.has_long_press_capture(&store) => {}
                    _ => return,
                }
                let plot = plot_width(&look, b.size.width.as_f32());
                if let Some(i) = bar_at(b, e.position.x, n, plot) {
                    store.update(cx, |s, cx| s.scrub(i, cx));
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

/// The calories card: the chart (or its rows), the legend and what is not counted.
fn calories_card(
    l: &Look,
    r: &Report,
    table: bool,
    selected: Option<usize>,
    store: &gpui::Entity<ChartsStore>,
    bounds: &Rc<Cell<Option<Bounds<Pixels>>>>,
) -> Div {
    let p = l.p;
    let mut c = card(l)
        .pt(px(14.))
        .px(px(14.))
        .pb(px(12.))
        .gap(px(10.))
        .child(
            row()
                .flex_wrap()
                .justify_between()
                .gap_x(px(8.))
                .child(text(l, H3, p.ink, r.chart_title()))
                .when(!table, |d| {
                    d.child(
                        text(l, CAPTION, p.ink3, t!("удержи и веди", "hold and drag"))
                            .whitespace_nowrap(),
                    )
                }),
        );
    if table {
        c = c.child(day_rows(l, r, false));
    } else {
        let n = r.calories.days.len();
        let look = *l;
        let at = move |b: Bounds<Pixels>, x: Pixels| {
            bar_at(b, x, n, plot_width(&look, b.size.width.as_f32()))
        };
        let (down_store, move_store) = (store.clone(), store.clone());
        let (down_b, move_b) = (bounds.clone(), bounds.clone());
        let chart = calories_chart(l, &r.calories, selected, r.a11y())
            .cursor_pointer()
            .child(scrubbing(l, store, bounds, n))
            .child(marks::mark("charts-kcal"))
            .on_mouse_down(MouseButton::Left, move |ev, _, cx| {
                if let Some(i) = down_b.get().and_then(|b| at(b, ev.position.x)) {
                    down_store.update(cx, |s, cx| s.scrub(i, cx));
                }
            })
            .on_mouse_move(move |ev, _, cx| {
                if ev.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                if let Some(i) = move_b.get().and_then(|b| at(b, ev.position.x)) {
                    move_store.update(cx, |s, cx| s.scrub(i, cx));
                }
            });
        c = c.child(chart).child(calories_legend(l));
    }
    c.children(r.not_counted_line().map(|s| text(l, CAPTION, p.ink3, s)))
}

/// «— расчёт ±10 %» «● весы».
fn weight_legend(l: &Look) -> Div {
    let p = l.p;
    row()
        .gap(px(10.))
        .child(
            row()
                .gap(px(5.))
                .child(div().w(px(16.)).h(px(2.)).bg(p.chart_est))
                .child(text(
                    l,
                    CAPTION,
                    p.ink2,
                    tf!("расчёт ±{}", "estimate ±{}", fmt::percent(10.)),
                )),
        )
        .child(
            row()
                .gap(px(5.))
                .child(div().size(px(9.)).rounded(px(5.)).bg(p.chart_scale))
                .child(text(l, CAPTION, p.ink2, t!("весы", "scale"))),
        )
}

/// «Сегодня по расчёту 84,2 кг · на весах 84,1 кг», the numbers in `ink` Medium.
fn weight_line(l: &Look, est: &str, scale: Option<&str>) -> Div {
    let p = l.p;
    let piece = |a: &str, b: &str| {
        let s = format!("{a} {b}");
        let hl = vec![(
            a.len() + 1..s.len(),
            HighlightStyle {
                color: Some(p.ink),
                font_weight: Some(FontWeight::MEDIUM),
                ..Default::default()
            },
        )];
        l.role(div(), CAPTION)
            .text_color(p.ink2)
            .whitespace_nowrap()
            .child(StyledText::new(s).with_highlights(hl))
    };
    row()
        .flex_wrap()
        .gap_x(px(12.))
        .child(piece(t!("Сегодня по расчёту", "Estimated today"), est))
        .children(scale.map(|s| piece(t!("на весах", "on the scale"), s)))
}

/// The weight card's title row: «Вес», the legend when there is a chart, the «…» with «Записать вес».
fn weight_head(l: &Look, legend: bool, more: AnyElement) -> Div {
    row()
        .flex_wrap()
        .justify_between()
        .gap_x(px(8.))
        .child(text(l, H3, l.p.ink, t!("Вес", "Weight")))
        .child(
            row()
                .gap(px(2.))
                .when(legend, |d| d.child(weight_legend(l)))
                .child(more),
        )
}

/// No estimate to draw yet (no weigh-in in the period, or no profile): what is missing, and «Записать вес».
fn weight_empty(l: &Look, env: &Env, r: &Report, more: AnyElement) -> Div {
    let p = l.p;
    let nav = env.nav.clone();
    let (line, hint) = if r.weigh_ins.is_empty() {
        (
            t!("Пока ни одного взвешивания", "No weigh-ins yet"),
            t!(
                "Запиши вес — рядом с расчётом появятся весы.",
                "Log your weight — your weigh-ins will show up next to the estimate."
            ),
        )
    } else {
        (
            t!("Расчёта веса пока нет", "No weight estimate yet"),
            t!(
                "Он появится, когда будет профиль и хотя бы один законченный день.",
                "It shows up once there's a profile and at least one finished day."
            ),
        )
    };
    card(l)
        .pt(px(14.))
        .px(px(14.))
        .pb(px(14.))
        .gap(px(8.))
        .child(weight_head(l, false, more))
        .child(text(l, BODY_M, p.ink, line))
        .child(text(l, CAPTION, p.ink3, hint))
        .child(
            div().pt(px(2.)).child(
                Btn::new("charts-weight-add", BtnKind::Tint, BtnSize::S)
                    .label(Sheet::Weight.title())
                    .icon(Ic::Scale)
                    .mark("charts-weight-add")
                    .on_click(move |_, _, cx| {
                        nav.update(cx, |n, cx| n.open_sheet(Sheet::Weight, cx))
                    }),
            ),
        )
}

fn weight_card(l: &Look, env: &Env, r: &Report, table: bool, more: AnyElement) -> Div {
    let p = l.p;
    let (Some(chart), true, Some((est, scale))) =
        (r.weight.as_ref(), r.has_estimate(), r.weight_line())
    else {
        return weight_empty(l, env, r, more);
    };
    let body: AnyElement = if table {
        let est_at = |i: usize| chart.estimate.get(i).copied();
        col()
            .children(
                r.weigh_ins
                    .iter()
                    .zip(&chart.weigh_ins)
                    .rev()
                    .enumerate()
                    .map(|(i, ((date, kg), (idx, _)))| {
                        let est = est_at(*idx).map(fmt::kg).unwrap_or_default();
                        day_row(
                            l,
                            &short_label(*date),
                            tf!("расчёт {est}", "estimate {est}"),
                            p.ink3,
                            fmt::kg(*kg),
                            i == 0,
                            false,
                        )
                    }),
            )
            .into_any_element()
    } else {
        weight_chart(
            l,
            chart,
            tf!(
                "Вес {}: по расчёту {}, на весах {}",
                "Weight {}: estimated {}, on the scale {}",
                r.period.spoken(),
                r.kg_text(),
                r.scale_change().unwrap_or_default()
            ),
        )
        .into_any_element()
    };
    card(l)
        .pt(px(14.))
        .px(px(14.))
        .pb(px(12.))
        .gap(px(10.))
        .child(weight_head(l, true, more))
        .child(body)
        .child(weight_line(l, &est, scale.as_deref()))
        .child(text(l, BODY, p.ink2, r.caveat()))
}

impl Render for ChartsScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let store = self.env.stores.charts.clone();
        // The tab stays alive: a report forgotten on a new day, or outdated by a meal, is asked for when it is looked at.
        let reveal = store.update(cx, |s, cx| {
            s.ensure(cx);
            s.take_reveal()
        });
        match reveal {
            Some(Section::Top) => self.scroll.set_offset(gpui::point(px(0.), px(0.))),
            Some(Section::Weight) => self.scroll.scroll_to_top_of_item(2),
            None => {}
        }
        let today = self.env.stores.history.read(cx).today;
        let s = store.read(cx);
        let (period, table, selected) = (s.period, s.table, s.selected_bar());
        let report = s.report().cloned();
        let failed = s.failure().cloned();

        let periods = {
            let st = store.clone();
            let labels: Vec<&str> = Period::ALL.iter().map(|p| p.label()).collect();
            let idx = Period::ALL.iter().position(|x| *x == period).unwrap_or(1);
            div().px(px(16.)).pt(px(10.)).child(segmented(
                &l,
                "charts-period",
                &labels,
                idx,
                move |i, _, cx| st.update(cx, |c, cx| c.select_period(Period::ALL[i], cx)),
            ))
        };

        // The scroll children are tracked one by one (S26 scrolls to the weight card, index 2): each section
        // carries the 10 of the gap above it.
        let section = |el: AnyElement| div().pt(px(10.)).child(el).into_any_element();
        let mut sections: Vec<AnyElement> = vec![];
        match &report {
            None => {
                sections.push(section(match &failed {
                    Some(e) => {
                        let charts = store.clone();
                        crate::components::surface::load_error(
                            &l,
                            "charts-error",
                            e,
                            Box::new(move |_, _, cx| charts.update(cx, |c, cx| c.retry(cx))),
                        )
                        .child(marks::mark("charts-error"))
                        .into_any_element()
                    }
                    None => {
                        crate::components::surface::skeleton_card(&l, "charts-1").into_any_element()
                    }
                }));
            }
            Some(r) => {
                sections.push(section(if r.maintenance > 0 && r.counted > 0 {
                    summary(&l, r, today).into_any_element()
                } else if r.maintenance <= 0 {
                    no_profile(&l, &self.env).into_any_element()
                } else {
                    div().into_any_element()
                }));
                sections.push(section(if r.no_days() {
                    no_days(&l).into_any_element()
                } else {
                    calories_card(&l, r, table, selected, &store, &self.chart_bounds)
                        .into_any_element()
                }));
                let more = {
                    let screen = cx.entity();
                    icon_button(
                        &l,
                        "charts-weight-more",
                        Ic::Ellipsis,
                        false,
                        t!("Ещё: записать вес", "More: log weight"),
                        move |_, _, cx| {
                            screen.update(cx, |s, cx| {
                                s.menu = !s.menu;
                                cx.notify();
                            })
                        },
                    )
                    .relative()
                    .my(px(-12.))
                    .mr(px(-12.))
                    .child(record(&self.more_bounds))
                    .child(marks::mark("charts-weight-more"))
                    .into_any_element()
                };
                sections.push(section(
                    weight_card(&l, &self.env, r, table, more).into_any_element(),
                ));
                if !table && !r.no_days() {
                    sections.push(section(
                        col()
                            .gap(px(10.))
                            .child(
                                row()
                                    .justify_between()
                                    .pt(px(4.))
                                    .px(px(4.))
                                    .child(text(&l, H3, p.ink, r.rows_title()))
                                    .child(text(
                                        &l,
                                        CAPTION,
                                        p.ink3,
                                        t!("то же, что на графике", "same as the chart"),
                                    )),
                            )
                            .child(day_rows(&l, r, true))
                            .into_any_element(),
                    ));
                }
            }
        }
        // «…» of the weight card: «Записать вес» (S26), under the button.
        let menu = self.menu.then(|| {
            let top = match (self.more_bounds.get(), self.root_bounds.get()) {
                (Some(b), Some(root)) => (b.bottom() - root.top()).as_f32() - 4.,
                _ => 120.,
            };
            let screen = cx.entity();
            let close: Action = Rc::new(move |_, cx| {
                screen.update(cx, |s, cx| {
                    s.menu = false;
                    cx.notify();
                })
            });
            let nav = self.env.nav.clone();
            let weigh: Action =
                Rc::new(move |_, cx| nav.update(cx, |n, cx| n.open_sheet(Sheet::Weight, cx)));
            popover(
                &l,
                "charts-menu",
                top,
                vec![MenuItem::new(
                    "weight",
                    Ic::Scale,
                    Sheet::Weight.title(),
                    weigh,
                )],
                close,
            )
        });
        col()
            .relative()
            .size_full()
            .bg(p.bg)
            .child(header(
                &l,
                Route::Charts.title(),
                None,
                Some(table_link(&l, table, &store)),
            ))
            .child(periods)
            .child(
                div()
                    .id("charts-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col()
                    .px(px(16.))
                    .pb(px(24.))
                    .children(sections),
            )
            .child(record(&self.root_bounds))
            .children(menu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    #[test]
    fn scrubbing_finds_the_bar_under_the_finger() {
        let b = Bounds::new(point(px(30.), px(0.)), size(px(326.), px(176.)));
        assert_eq!(bar_at(b, px(30.), 30, 286.), Some(0));
        assert_eq!(bar_at(b, px(30. + 286. - 1.), 30, 286.), Some(29));
        assert_eq!(
            bar_at(b, px(30. + 320.), 30, 286.),
            Some(29),
            "the gutter is the last bar"
        );
        assert_eq!(bar_at(b, px(10.), 30, 286.), None);
    }
}
