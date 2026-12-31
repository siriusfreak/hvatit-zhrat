//! Meters (DESIGN.md §9.15–§9.17): the generic meter, the macro meters of «Сегодня», the water strip and the movement
//! row, and the bank day bar (the plate's hatched share unrolled).

use std::rc::Rc;

use gpui::{
    App, Div, ElementId, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    PathBuilder, RenderOnce, Role, StatefulInteractiveElement as _, Styled as _, Window, canvas,
    div, prelude::FluentBuilder as _, px, relative,
};

use super::{Btn, BtnKind, BtnSize, col, nowrap, row, text};
use crate::{
    design::{BODY_M, CAPTION, LABEL, Look, NUM, NUM_S, POUR, R_CARD, look},
    icons::{Ic, icon},
    model::{
        Light,
        day::{MacroMeter, Movement, Water},
    },
    motion::{self, Odometer},
};

/// A meter: `height` tall, round ends, a track and a fill of `fraction`.
pub fn meter(fraction: f32, height: f32, track: Hsla, fill: Hsla) -> Div {
    let r = height / 2.;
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

/// (fill, track, word colour) of a status light: every track is `subtle`, the fill and the word say the status.
pub fn light_colours(l: &Look, light: Light) -> (Hsla, Hsla, Hsla) {
    let p = &l.p;
    match light {
        Light::Good => (p.good, p.subtle, p.good_ink),
        Light::Warn => (p.warn, p.subtle, p.warn_ink),
        Light::Bad => (p.bad, p.subtle, p.bad_ink),
    }
}

/// What a day came to, «перебор 600» or «в норме», the same everywhere a day has a line: its word in the ink of its
/// light, no pill and no icon.
pub fn verdict(l: &Look, word: impl Into<gpui::SharedString>, light: Option<Light>) -> Div {
    let ink = light.map_or(l.p.ink3, |li| light_colours(l, li).2);
    crate::components::nowrap(l, crate::design::CAPTION_M, ink, word)
}

/// One macro meter of the four columns: the full name in `CAPTION` `ink2`, «66 / 151» in `NUM`, a 6 tall bar in the
/// status colour, and when there is something to say the word («маловато», «чуть больше», «перебор») under the bar in
/// the status ink with `triangle-alert` 14 (DESIGN.md §9.16).
pub fn macro_cell(l: &Look, m: &MacroMeter) -> gpui::Stateful<Div> {
    let p = l.p;
    let (fill, track, ink) = light_colours(l, m.light);
    let (value, goal) = m.parts();
    col()
        .id(ElementId::Name(format!("macro-{}", m.kind.name()).into()))
        // No `min_w_0`: a column is never narrower than its name and value, the row wraps instead.
        .flex_1()
        .role(Role::ProgressIndicator)
        .aria_label(m.kind.name())
        .aria_numeric_value(m.value)
        .aria_max_numeric_value(m.goal)
        .aria_value(m.a11y())
        .child(text(l, CAPTION, p.ink2, m.kind.name()).whitespace_nowrap())
        .child(
            row()
                .items_baseline()
                .child(nowrap(l, NUM, p.ink, value))
                .child(nowrap(l, CAPTION, p.ink3, goal)),
        )
        .child(div().mt(px(5.)).child(meter(m.fraction(), 6., track, fill)))
        .when(m.notable(), |d| {
            d.child(
                row()
                    .mt(px(4.))
                    .gap(px(4.))
                    .items_start()
                    .child(
                        div()
                            .pt(px(2.))
                            .flex_none()
                            .child(icon(Ic::TriangleAlert, 14., ink)),
                    )
                    .child(text(l, CAPTION, ink, m.word)),
            )
        })
}

/// The macros of «Сегодня»: four columns straight on the table, a 2 × 2 grid from text scale 1,2.
pub fn macro_row(l: &Look, meters: &[MacroMeter]) -> Div {
    let mut cells = meters.iter().map(|m| macro_cell(l, m));
    // Two pairs that wrap: four columns where they fit, a 2 × 2 grid on a narrow phone (320 pt) where «290 / 232»
    // would not fit a quarter of the row.
    let mut pairs = Vec::new();
    while let (Some(a), b) = (cells.next(), cells.next()) {
        pairs.push(
            row()
                .flex_1()
                .items_start()
                .gap(px(14.))
                .when(l.large_text(), |d| d.w_full().flex_none())
                .child(a)
                .children(b),
        );
    }
    row().flex_wrap().items_start().gap(px(14.)).children(pairs)
}

/// The outline of a vessel `w` × `h` with corners `r`, filled from the left up to `x` (gpui clips a child to its
/// parent's rectangle only, so the level follows the corners itself).
fn level_outline((w, h): (f32, f32), r: f32, x: f32) -> Vec<(f32, f32)> {
    let r = r.min(w / 2.).min(h / 2.);
    let x = x.clamp(0., w);
    // How far the edge lies from the top (and from the bottom) at `x`.
    let round = |x: f32| {
        let d = (r - x.min(w - x)).max(0.);
        r - (r * r - d * d).max(0.).sqrt()
    };
    // Fine steps along the corners only.
    let mut xs: Vec<f32> = (0..=12).map(|i| r * i as f32 / 12.).collect();
    xs.extend((0..=12).map(|i| w - r + r * i as f32 / 12.));
    xs.retain(|v| *v < x);
    xs.push(x);
    let mut v: Vec<(f32, f32)> = xs.iter().map(|&x| (x, round(x))).collect();
    v.extend(xs.iter().rev().map(|&x| (x, h - round(x))));
    v
}

type Tap = Rc<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>;

/// The water of the day in one strip that is the vessel itself: `glass-water`, «1 250 из 2 700 мл» over the level,
/// and the quick button with what one tap pours (a container's «750», else «250»).
#[derive(IntoElement)]
pub struct WaterStrip {
    water: Water,
    add_ml: i64,
    add_a11y: String,
    on_add: Tap,
}

impl WaterStrip {
    pub fn new(
        water: Water,
        add_ml: i64,
        add_a11y: String,
        on_add: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            water,
            add_ml,
            add_a11y,
            on_add: Rc::new(on_add),
        }
    }
}

impl RenderOnce for WaterStrip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let w = self.water;
        let level = motion::spring_to("water-strip-level", w.fraction(), None, POUR, window, cx);
        let (num, rest) = w.ml_parts();
        let on_add = self.on_add;
        row()
            .id("water-strip")
            .relative()
            .min_h(px(56.))
            .pl(px(16.))
            .pr(px(6.))
            .py(px(6.))
            .gap(px(10.))
            .rounded(px(R_CARD))
            .bg(p.water_tint)
            .child(
                canvas(
                    |_, _, _| {},
                    move |b, _, window, _| {
                        let (w, h) = (b.size.width.as_f32(), b.size.height.as_f32());
                        let x = w * level.clamp(0., 1.);
                        if x < 0.5 {
                            return;
                        }
                        let pts: Vec<_> = level_outline((w, h), R_CARD, x)
                            .into_iter()
                            .map(|(x, y)| b.origin + gpui::point(px(x), px(y)))
                            .collect();
                        let mut path = PathBuilder::fill();
                        path.add_polygon(&pts, true);
                        if let Ok(path) = path.build() {
                            window.paint_path(path, p.water_level);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(
                row()
                    .id("water-meter")
                    .flex_1()
                    .min_w_0()
                    .gap(px(10.))
                    .role(Role::ProgressIndicator)
                    .aria_label(tf!(
                        "Вода, {} литра из {}",
                        "Water, {} of {} liters",
                        crate::fmt::liters_number(w.ml, 2),
                        crate::fmt::liters_number(w.goal_ml, 2)
                    ))
                    .child(
                        div()
                            .flex_none()
                            .child(icon(Ic::GlassWater, 20., p.water_ink)),
                    )
                    .child(
                        row()
                            .min_w_0()
                            .flex_wrap()
                            .items_baseline()
                            .gap_x(px(5.))
                            .child(Odometer::new("water-strip-ml", num, NUM_S, p.water_ink))
                            .child(nowrap(
                                &l,
                                LABEL.face(crate::design::Face::Text),
                                p.water_ink,
                                rest,
                            )),
                    ),
            )
            .child(
                Btn::new("water-add", BtnKind::OnWater, BtnSize::S)
                    .label(crate::fmt::int(self.add_ml))
                    .icon(Ic::Plus)
                    .height(44.)
                    .pad_x(18.)
                    .a11y(self.add_a11y)
                    .mark("today-water-add")
                    .on_click(move |ev, w, cx| on_add(ev, w, cx)),
            )
    }
}

/// Movement from Health in one quiet row: the steps and where they came from; what a workout gave back of the bank's
/// cut at the right. Steps and active energy never raise the norm.
pub fn movement_row(l: &Look, m: &Movement) -> gpui::Stateful<Div> {
    let p = l.p;
    let steps = crate::fmt::count(m.steps, crate::fmt::words::STEPS);
    let mut said = format!("{steps}, {}", m.source);
    let credit = m.credit.as_ref().map(|(title, kcal)| {
        let verb = crate::model::Gender::gave_back(title);
        let kcal_s = crate::fmt::kcal(*kcal as f64);
        said = format!("{said}. {title} {verb} {kcal_s}");
        col()
            .items_end()
            .child(nowrap(
                l,
                NUM.sized(14., 18.),
                p.good_ink,
                format!("+{kcal_s}"),
            ))
            .child(nowrap(l, CAPTION, p.ink2, title.clone()))
    });
    row()
        .id("today-movement")
        .gap(px(12.))
        .role(Role::Label)
        .aria_label(said)
        .child(div().flex_none().child(icon(Ic::Footprints, 20., p.ink2)))
        .child(
            col()
                .flex_1()
                .min_w_0()
                .when(m.steps > 0, |d| d.child(text(l, LABEL, p.ink, steps)))
                .child(text(l, CAPTION, p.ink3, m.source.clone())),
        )
        .children(credit)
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
                            let (ground, ink) = super::plate::bank_colours(&p);
                            window.paint_quad(gpui::fill(b, ground).corner_radii(corners));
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
                            super::plate::paint_hatch_rising(window, &region, ink, 2., 6.);
                        },
                    )
                    .absolute()
                    .inset_0(),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_level_follows_the_strips_corners() {
        for x in [1., 10., 160., 345., 358.] {
            let v = level_outline((358., 56.), 20., x);
            assert!(
                v.iter()
                    .all(|&(px, py)| (0. ..=x).contains(&px) && (0. ..=56.).contains(&py))
            );
            assert_eq!(v[0], (0., 20.));
        }
        // In the middle the edge is straight, at the full level it is the vessel's own.
        let v = level_outline((358., 56.), 20., 160.);
        assert!(v.contains(&(160., 0.)) && v.contains(&(160., 56.)));
        assert!(level_outline((358., 56.), 20., 358.).contains(&(358., 20.)));
    }
}
