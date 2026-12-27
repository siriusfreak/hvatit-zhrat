//! Meters (DESIGN.md §9.15–§9.17): the generic meter, the macro meters of «Сегодня», the water and movement
//! cards, and the bank day bar (the plate's bite unrolled).

use gpui::{
    Div, ElementId, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, canvas, div, prelude::FluentBuilder as _, px,
    relative,
};

use super::{Btn, BtnKind, BtnSize, col, row, text};
use crate::{
    design::{BODY_M, CAPTION, CAPTION_M, LABEL, Look, NUM_M},
    icons::{Ic, icon},
    model::{
        Light,
        day::{MacroMeter, Movement, Water},
    },
};

/// A meter: `height` tall, radius 4 (5 for 10 tall), a track and a fill of `fraction`.
pub fn meter(fraction: f32, height: f32, track: Hsla, fill: Hsla) -> Div {
    let r = (height / 2.).min(4.);
    div()
        .relative()
        .w_full()
        .h(px(height))
        .rounded(px(r))
        .bg(track)
        .overflow_hidden()
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(relative(fraction.clamp(0., 1.)))
                .rounded(px(r))
                .bg(fill),
        )
}

/// (fill, track, word colour) of a status light.
pub fn light_colours(l: &Look, light: Light) -> (Hsla, Hsla, Hsla) {
    let p = &l.p;
    match light {
        Light::Good => (p.good, p.good_tint, p.good_ink),
        Light::Warn => (p.warn, p.warn_tint, p.warn_ink),
        Light::Bad => (p.bad, p.bad_tint, p.bad_ink),
    }
}

/// One macro meter of the four columns: the full name in `CAPTION_M` `ink2`, «66 / 151 г» in `LABEL`, a 6 tall
/// bar in the status colour, and when there is something to say the word («маловато», «чуть больше», «перебор»)
/// under the bar in the status ink with `triangle-alert` 14 (DESIGN.md §9.16). The icon goes with the word: next
/// to the value it covered the unit of «388 / 232 г», which already fills a column of a 402-wide phone.
pub fn macro_cell(l: &Look, m: &MacroMeter) -> gpui::Stateful<Div> {
    let p = l.p;
    let (fill, track, ink) = light_colours(l, m.light);
    col()
        .id(ElementId::Name(format!("macro-{}", m.kind.name()).into()))
        .flex_1()
        .min_w_0()
        .gap(px(5.))
        .role(Role::ProgressIndicator)
        .aria_label(m.kind.name())
        .aria_numeric_value(m.value)
        .aria_max_numeric_value(m.goal)
        .aria_value(m.a11y())
        .child(text(l, CAPTION_M, p.ink2, m.kind.name()).whitespace_nowrap())
        .child(text(l, LABEL, p.ink, m.value_text()).whitespace_nowrap())
        .child(meter(m.fraction(), 6., track, fill))
        .when(m.notable(), |d| {
            d.child(
                row()
                    .gap(px(4.))
                    .items_center()
                    .child(icon(Ic::TriangleAlert, 14., ink).flex_none())
                    .child(text(l, CAPTION, ink, m.word).whitespace_nowrap()),
            )
        })
}

/// The macro meters as rows (component sheet, wide layouts): name, bar, «66 / 151 г», the word — «по графику» too.
pub fn macro_rows(l: &Look, meters: &[MacroMeter]) -> Div {
    let p = l.p;
    super::surface::card(l)
        .px(px(14.))
        .py(px(12.))
        .gap(px(10.))
        .children(meters.iter().map(|m| {
            let (fill, track, ink) = light_colours(l, m.light);
            row()
                .gap(px(12.))
                .child(
                    text(l, CAPTION_M, p.ink, m.kind.name())
                        .w(px(76.))
                        .whitespace_nowrap(),
                )
                .child(div().flex_1().child(meter(m.fraction(), 6., track, fill)))
                .child(
                    text(l, LABEL, p.ink, m.value_text())
                        .whitespace_nowrap()
                        .min_w(px(64.))
                        .text_right(),
                )
                .child(text(l, CAPTION, ink, m.word).whitespace_nowrap().w(px(84.)))
        }))
}

/// The macro card of «Сегодня»: four columns, a 2 × 2 grid from text scale 1,2.
pub fn macro_card(l: &Look, meters: &[MacroMeter]) -> Div {
    let cells: Vec<_> = meters.iter().map(|m| macro_cell(l, m)).collect();
    let card = super::surface::card(l).px(px(14.)).py(px(12.));
    if l.large_text() {
        let mut it = cells.into_iter();
        let mut rows = Vec::new();
        while let (Some(a), b) = (it.next(), it.next()) {
            rows.push(row().items_start().gap(px(12.)).child(a).children(b));
        }
        card.gap(px(12.)).children(rows)
    } else {
        card.flex_row().items_start().gap(px(12.)).children(cells)
    }
}

/// The water card: `glass-water` 16 + «Вода», «1,25» `NUM_M` + « из 2,7 л», a 6 tall meter, «+250 мл».
pub fn water_card(
    l: &Look,
    w: Water,
    on_add: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let (num, rest) = w.parts();
    super::surface::card(l)
        .id("water-card")
        .flex_1()
        .min_w_0()
        .px(px(14.))
        .py(px(12.))
        .gap(px(6.))
        .child(
            row()
                .gap(px(6.))
                .child(icon(Ic::GlassWater, 16., p.water_ink))
                .child(text(l, CAPTION_M, p.water_ink, "Вода")),
        )
        .child(
            row()
                .items_end()
                .child(text(l, NUM_M, p.ink, num))
                .child(text(l, CAPTION, p.ink3, rest).pb(px(2.))),
        )
        .child(
            div()
                .id("water-meter")
                .role(Role::ProgressIndicator)
                .aria_label(format!(
                    "Вода, {} литра из {}",
                    crate::fmt::liters_number(w.ml, 2),
                    crate::fmt::liters_number(w.goal_ml, 2)
                ))
                .child(meter(w.fraction(), 6., p.water_tint, p.water)),
        )
        .child(
            div().mt(px(2.)).child(
                Btn::new("water-add", BtnKind::Water, BtnSize::S)
                    .label("+250\u{00A0}мл")
                    .icon(Ic::Plus)
                    .block()
                    .mark("today-water-add")
                    .on_click(on_add),
            ),
        )
}

/// The movement card: `heart-pulse` 16 + «Движение», steps, what a workout repaid, where it came from.
pub fn movement_card(l: &Look, m: &Movement) -> Div {
    let p = l.p;
    let steps = crate::fmt::int(m.steps);
    super::surface::card(l)
        .flex_1()
        .min_w_0()
        .px(px(14.))
        .py(px(12.))
        .gap(px(6.))
        .child(
            row()
                .gap(px(6.))
                .child(icon(Ic::HeartPulse, 16., p.ink2))
                .child(text(l, CAPTION_M, p.ink2, "Движение")),
        )
        .child(
            row().items_end().child(text(l, NUM_M, p.ink, steps)).child(
                text(
                    l,
                    CAPTION,
                    p.ink3,
                    format!(" {}", crate::fmt::plural(m.steps, crate::fmt::words::STEPS)),
                )
                .pb(px(2.)),
            ),
        )
        .when_some(m.credit.clone(), |d, (title, kcal)| {
            let verb = crate::model::Gender::of(&title).past("погасил");
            d.child(
                l.role(div(), CAPTION.sized(13., 17.))
                    .text_color(p.ink2)
                    .child(
                        gpui::StyledText::new(format!(
                            "{title} {verb} {}\u{00A0}ккал долга",
                            crate::fmt::int(kcal)
                        ))
                        .with_highlights(credit_highlight(
                            l,
                            &format!("{title} {verb} "),
                            kcal,
                        )),
                    ),
            )
        })
        .child(text(l, CAPTION, p.ink3, m.source.clone()))
}

/// «72 ккал» of «Прогулка 25 мин погасила 72 ккал долга» in `good_ink` Medium; `prefix` is the text before it.
fn credit_highlight(
    l: &Look,
    prefix: &str,
    kcal: i64,
) -> Vec<(std::ops::Range<usize>, gpui::HighlightStyle)> {
    let num = format!("{}\u{00A0}ккал", crate::fmt::int(kcal));
    let start = prefix.len();
    vec![(
        start..start + num.len(),
        gpui::HighlightStyle {
            color: Some(l.p.good_ink),
            font_weight: Some(gpui::FontWeight::MEDIUM),
            ..Default::default()
        },
    )]
}

/// One day of the bank (§9.15): the date in `BODY_M` and «−200 +72 прогулка = 1 972» at the right; 7 under it
/// a 10 tall bar: the track is the base norm, the cut a hatched end (rising stripes) that starts with a 2 pt
/// `surface` separator.
pub fn bank_day(
    l: &Look,
    date: &str,
    right: impl IntoElement,
    base: i64,
    effective: i64,
    a11y: String,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let cut = (base - effective).max(0) as f32 / base.max(1) as f32;
    col()
        .id(ElementId::Name(format!("bank-{date}").into()))
        .gap(px(7.))
        .px(px(16.))
        .py(px(12.))
        .role(Role::Label)
        .aria_label(a11y)
        .child(
            row()
                .justify_between()
                .gap(px(8.))
                .child(text(l, BODY_M, p.ink, date.to_string()))
                .child(right),
        )
        .child(
            div()
                .relative()
                .w_full()
                .h(px(10.))
                .rounded(px(5.))
                .bg(p.good_tint)
                .overflow_hidden()
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            if cut <= 0. {
                                return;
                            }
                            let w = bounds.size.width.as_f32();
                            let cut_w = (w * cut).max(8.);
                            let sep = 2.;
                            // The separator is the first 2 pt of the cut (the board's `border-left`).
                            let xs = bounds.origin.x + px(w - cut_w);
                            let sep_bounds = gpui::Bounds::new(
                                gpui::point(xs, bounds.origin.y),
                                gpui::size(px(sep), bounds.size.height),
                            );
                            window.paint_quad(gpui::fill(sep_bounds, p.surface));
                            let x0 = xs + px(sep);
                            let b = gpui::Bounds::new(
                                gpui::point(x0, bounds.origin.y),
                                gpui::size(px(cut_w - sep), bounds.size.height),
                            );
                            let corners = gpui::Corners {
                                top_left: px(0.),
                                bottom_left: px(0.),
                                top_right: px(5.),
                                bottom_right: px(5.),
                            };
                            window.paint_quad(gpui::fill(b, p.warn_tint).corner_radii(corners));
                            // The cut's end is round like the bar: the stripes are clipped to the same shape.
                            let (x1, y0, y1) = (
                                b.origin.x + b.size.width,
                                b.origin.y.as_f32(),
                                (b.origin.y + b.size.height).as_f32(),
                            );
                            let rr = (y1 - y0) / 2.;
                            let mut region = vec![gpui::point(x0, px(y0))];
                            for i in 0..=12 {
                                let a = -std::f32::consts::FRAC_PI_2
                                    + std::f32::consts::PI * i as f32 / 12.;
                                region.push(gpui::point(
                                    x1 - px(rr) + px(rr * a.cos()),
                                    px(y0 + rr + rr * a.sin()),
                                ));
                            }
                            region.push(gpui::point(x0, px(y1)));
                            super::plate::paint_hatch_rising(window, &region, p.warn, 2., 6.);
                        },
                    )
                    .absolute()
                    .inset_0(),
                ),
        )
}
