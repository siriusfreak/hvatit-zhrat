//! The plate (DESIGN.md §9.14): the day's calories as the rim of a porcelain plate. The herb arc from 12 o'clock
//! is what was eaten (mustard up to +10 %, beet above), the hatched segment at the end of the rim is what the bank
//! took (separated from the track by notches in the well colour), the number in the well is what is left.
//!
//! Geometry: ring centre radius `r = size/2 − 11 − ring/2`; well diameter `size − 2·(11 + ring) − 14`; the full
//! rim is the base norm, or the effective target when the bank added (a 2 px `ink2` tick marks the base).

use std::f32::consts::{PI, TAU};

use gpui::{
    Animation, AnimationExt as _, Bounds, Div, ElementId, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, PathBuilder, PathStyle, Pixels, Point, Role,
    StatefulInteractiveElement as _, StrokeOptions, Styled as _, Window, canvas, div,
    ease_out_quint, linear_color_stop, linear_gradient, point, prelude::FluentBuilder as _, px,
};
use lyon_tessellation::LineCap;

use super::{col, row, text};
use crate::{
    design::{CAPTION, LABEL, Look, NUM_HERO, NUM_HERO_S, NUM_L, Palette, SCORE, sh2},
    fmt,
    model::day::{Plate, PlateState},
};

/// The plate sizes of the spec: (size, ring).
pub const TODAY: (f32, f32) = (200., 14.);
pub const TODAY_LARGE_TEXT: (f32, f32) = (240., 14.);
pub const MORNING: (f32, f32) = (176., 13.);
pub const SHEET: (f32, f32) = (150., 11.);
pub const DAY: (f32, f32) = (128., 10.);
pub const MINI: (f32, f32) = (30., 3.);

/// Clips a polygon to the half-plane `p·n ≥ lo` (Sutherland–Hodgman; the polygon may be concave).
fn clip(poly: &[Point<Pixels>], n: (f32, f32), lo: f32, keep_above: bool) -> Vec<Point<Pixels>> {
    let s = |p: &Point<Pixels>| p.x.as_f32() * n.0 + p.y.as_f32() * n.1;
    let inside = |p: &Point<Pixels>| if keep_above { s(p) >= lo } else { s(p) <= lo };
    let mut out = Vec::with_capacity(poly.len() + 4);
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        let (ia, ib) = (inside(&a), inside(&b));
        if ia {
            out.push(a);
        }
        if ia != ib {
            let (sa, sb) = (s(&a), s(&b));
            let t = (lo - sa) / (sb - sa);
            out.push(point(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t));
        }
    }
    out
}

/// The bank's hatch on the plate's bite (§9.14): `color` stripes `stripe` wide every `period` (measured across),
/// running from top left to bottom right as on the board, clipped to `region`. Drawn as filled polygons: gpui's
/// `pattern_slash` counts device pixels.
pub fn paint_hatch(
    window: &mut Window,
    region: &[Point<Pixels>],
    color: Hsla,
    stripe: f32,
    period: f32,
) {
    // Across the stripes: the normal of the direction (1, 1).
    let n = (
        std::f32::consts::FRAC_1_SQRT_2,
        -std::f32::consts::FRAC_1_SQRT_2,
    );
    hatch(window, region, color, stripe, period, n);
}

/// The same hatch rising from bottom left to top right: the bank's day bars (§9.15), as the board's
/// `repeating-linear-gradient(135deg, …)` draws them.
pub fn paint_hatch_rising(
    window: &mut Window,
    region: &[Point<Pixels>],
    color: Hsla,
    stripe: f32,
    period: f32,
) {
    let n = (
        std::f32::consts::FRAC_1_SQRT_2,
        std::f32::consts::FRAC_1_SQRT_2,
    );
    hatch(window, region, color, stripe, period, n);
}

fn hatch(
    window: &mut Window,
    region: &[Point<Pixels>],
    color: Hsla,
    stripe: f32,
    period: f32,
    n: (f32, f32),
) {
    if region.len() < 3 {
        return;
    }
    let s = |p: &Point<Pixels>| p.x.as_f32() * n.0 + p.y.as_f32() * n.1;
    let (lo, hi) = region.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
        (lo.min(s(p)), hi.max(s(p)))
    });
    let mut k = (lo / period).floor();
    while k * period <= hi {
        let a = clip(region, n, k * period, true);
        let band = clip(&a, n, k * period + stripe, false);
        if band.len() >= 3 {
            let mut b = PathBuilder::fill();
            b.add_polygon(&band, true);
            if let Ok(path) = b.build() {
                window.paint_path(path, color);
            }
        }
        k += 1.;
    }
}

/// The ring segment between `a0` and `a1` as a polygon (outer arc, then the inner one back).
fn sector(c: Point<Pixels>, r_in: f32, r_out: f32, a0: f32, a1: f32) -> Vec<Point<Pixels>> {
    let steps = (((a1 - a0) * r_out / 2.).ceil() as usize).clamp(4, 96);
    let mut v: Vec<Point<Pixels>> = (0..=steps)
        .map(|i| polar(c, r_out, a0 + (a1 - a0) * i as f32 / steps as f32))
        .collect();
    v.extend(
        (0..=steps)
            .rev()
            .map(|i| polar(c, r_in, a0 + (a1 - a0) * i as f32 / steps as f32)),
    );
    v
}

fn polar(c: Point<Pixels>, r: f32, angle: f32) -> Point<Pixels> {
    // Angles run clockwise from 12 o'clock.
    point(c.x + px(r * angle.sin()), c.y - px(r * angle.cos()))
}

/// A stroked arc from `a0` to `a1` (radians clockwise from 12 o'clock); None when empty.
pub fn arc(
    c: Point<Pixels>,
    r: f32,
    a0: f32,
    a1: f32,
    width: f32,
    round: bool,
) -> Option<gpui::Path<Pixels>> {
    if a1 - a0 <= 0.0005 || r <= 0. {
        return None;
    }
    let cap = if round { LineCap::Round } else { LineCap::Butt };
    let opts = StrokeOptions::default()
        .with_line_width(width)
        .with_line_cap(cap);
    let mut b = PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(opts));
    b.move_to(polar(c, r, a0));
    // Split into arcs of at most half a turn: one arc command cannot describe a full circle.
    let mut a = a0;
    while a < a1 - 0.0001 {
        let next = (a + PI).min(a1);
        b.arc_to(point(px(r), px(r)), px(0.), false, true, polar(c, r, next));
        a = next;
    }
    // A full ring is closed: its two butt ends would leave an anti-aliased seam at 12 o'clock.
    if a1 - a0 >= TAU - 0.0005 {
        b.close();
    }
    b.build().ok()
}

fn dashed_circle(c: Point<Pixels>, r: f32, width: f32) -> Option<gpui::Path<Pixels>> {
    let mut b = PathBuilder::stroke(px(width)).dash_array(&[px(6.), px(5.)]);
    b.move_to(polar(c, r, 0.));
    b.arc_to(point(px(r), px(r)), px(0.), false, true, polar(c, r, PI));
    b.arc_to(
        point(px(r), px(r)),
        px(0.),
        false,
        true,
        polar(c, r, TAU - 0.0001),
    );
    b.build().ok()
}

fn line(a: Point<Pixels>, b2: Point<Pixels>, width: f32) -> Option<gpui::Path<Pixels>> {
    let opts = StrokeOptions::default()
        .with_line_width(width)
        .with_line_cap(LineCap::Round);
    let mut b = PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(opts));
    b.move_to(a);
    b.line_to(b2);
    b.build().ok()
}

fn arc_colour(p: &Palette, s: PlateState) -> Hsla {
    match s {
        PlateState::OverLittle => p.warn,
        PlateState::Over => p.bad,
        _ => p.good,
    }
}

/// Paints the rim: track, notches and hatched bite, the base tick, the eaten arc grown to `grow` (0..1).
fn paint_rim(
    bounds: Bounds<Pixels>,
    plate: Plate,
    size: f32,
    ring: f32,
    p: Palette,
    grow: f32,
    window: &mut Window,
) {
    let k = bounds.size.width.as_f32() / size;
    let c = bounds.center();
    let r = (size / 2. - 11. - ring / 2.) * k;
    let ring = ring * k;
    let state = plate.state();
    if state == PlateState::NoTargets {
        if let Some(path) = dashed_circle(c, r, 2. * k) {
            window.paint_path(path, p.line_strong);
        }
        return;
    }
    if let Some(track) = arc(c, r, 0., TAU, ring, false) {
        window.paint_path(track, p.good_tint);
    }
    let rim = plate.rim() as f32;
    let cut = plate.cut();
    if cut > 0 {
        let start = TAU * plate.effective as f32 / plate.base as f32;
        let gap = 2.5 * k / r; // the notch: 2,5 pt of arc in the well colour at both ends
        let half = 0.5 * k / r;
        if let Some(notch) = arc(c, r, start - gap, TAU + gap, ring + 2. * k, false) {
            window.paint_path(notch, p.well);
        }
        if let Some(bite) = arc(c, r, start + half, TAU - half, ring, false) {
            window.paint_path(bite, p.warn_tint);
        }
        let region = sector(c, r - ring / 2., r + ring / 2., start + half, TAU - half);
        paint_hatch(window, &region, p.warn, 2.2 * k, 6. * k);
    }
    if plate.effective > plate.base {
        let a = TAU * plate.base as f32 / rim;
        if let Some(tick) = line(
            polar(c, r - ring / 2. - 3. * k, a),
            polar(c, r + ring / 2. + 3. * k, a),
            2. * k,
        ) {
            window.paint_path(tick, p.ink2);
        }
    }
    if plate.eaten > 0 {
        let frac = (plate.eaten as f32 / rim).min(0.999) * grow.clamp(0., 1.);
        if let Some(eaten) = arc(c, r, 0., TAU * frac, ring, true) {
            window.paint_path(eaten, arc_colour(&p, state));
        }
    }
}

/// The size of the number in the well: the largest of NUM_HERO, NUM_HERO_S, NUM_L whose line fits the well.
/// A tabular figure or a sign of TextMedium is about 0,62 em and the thousands' no-break space 0,25 em, so «1 972»
/// keeps NUM_HERO on Today's 200 plate (131 of 136) and «2 100» drops to NUM_HERO_S on the 176 morning plate, as on
/// the board; «+2 384» (a large surplus) at NUM_HERO is 160 wide and ran over the rim.
fn hero_role(value: &str, well: f32) -> crate::design::Role {
    let ems: f32 = value
        .chars()
        .map(|c| if c.is_whitespace() { 0.25 } else { 0.62 })
        .sum();
    [NUM_HERO, NUM_HERO_S]
        .into_iter()
        .find(|r| ems * r.size <= well)
        .unwrap_or(NUM_L)
}

/// The plate with its centre, the bite tag and the «Задать» button of a day without targets.
pub fn plate(
    l: &Look,
    id: impl Into<ElementId>,
    plate: Plate,
    (size, ring): (f32, f32),
    a11y: String,
    set_targets: Option<super::OnClick>,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let id: ElementId = id.into();
    let well = size - 2. * (11. + ring) - 14.;
    let wo = (size - well) / 2.;
    let state = plate.state();
    let (value, word, sub) = plate.centre();
    // Plates under 176 (the day's 128, the component sheet's 150) have a well of 70–92: the number in NUM_L,
    // the word without «ккал», no third line (as the board draws them).
    let small = size < MORNING.0;
    let hero = match &value {
        // S24's 128: the board's 26/30; the component sheet's 150: NUM_L.
        _ if size <= DAY.0 => NUM_L.sized(26., 30.),
        _ if small => NUM_L,
        Some(v) => hero_role(v, well),
        None => NUM_HERO,
    };
    let word = if small {
        word.trim_start_matches("ккал ")
    } else {
        word
    };
    let word_role = if small { CAPTION } else { LABEL };
    // The centre stays inside the rim: a line longer than that (a large text size) wraps, centred, instead of
    // running over the porcelain (the board lets «пока ничего не съедено» cross the well, not the rim).
    let centre = col()
        .absolute()
        .inset_0()
        .px(px(12.))
        .items_center()
        .justify_center()
        .text_center()
        .when_some(value, |d, v| d.child(text(l, hero, p.ink, v)))
        .child(text(l, word_role, p.ink2, word).mt(px(-2.)))
        .when(!sub.is_empty() && !small, |d| {
            d.child(text(l, CAPTION, p.ink3, sub).mt(px(4.)))
        })
        .when_some(
            set_targets.filter(|_| state == PlateState::NoTargets),
            |d, f| {
                d.child(
                    super::Btn::new(
                        ElementId::from((id.clone(), "set")),
                        super::BtnKind::Tint,
                        super::BtnSize::S,
                    )
                    .label("Задать")
                    .height(36.)
                    .mark("plate-set-targets")
                    .on_click(move |ev, w, cx| f(ev, w, cx)),
                )
            },
        );
    let rim = {
        let reduce = l.reduce_motion;
        let base = div().absolute().inset_0();
        let draw = move |d: Div, grow: f32| {
            d.child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        paint_rim(bounds, plate, size, ring, p, grow, window)
                    },
                )
                .absolute()
                .inset_0(),
            )
        };
        if reduce {
            draw(base, 1.).into_any_element()
        } else {
            base.with_animation(
                ElementId::from((id.clone(), "grow")),
                Animation::new(SCORE).with_easing(ease_out_quint()),
                draw,
            )
            .into_any_element()
        }
    };
    let tag = plate.shows_bite_tag().then(|| {
        let mid = TAU * (plate.effective as f32 / plate.base as f32 + 1.) / 2.;
        let r = size / 2. - 11. - ring / 2.;
        let rr = r + ring / 2. + 20.;
        let (tx, ty) = (size / 2. + rr * mid.sin(), size / 2. - rr * mid.cos());
        row()
            .absolute()
            .left(px(tx - 60.))
            .top(px(ty - 2. - 13.))
            .w(px(120.))
            .justify_center()
            .child(
                l.role(div(), crate::design::TAB)
                    .h(px(26.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(13.))
                    .border_2()
                    .border_color(p.bg)
                    .bg(p.warn_tint)
                    .text_color(p.warn_ink)
                    .whitespace_nowrap()
                    .child(if small {
                        fmt::signed(plate.bank_delta())
                    } else {
                        format!("банк {}", fmt::signed(plate.bank_delta()))
                    }),
            )
    });
    div()
        .id(id)
        .relative()
        .flex_none()
        .size(px(size))
        .role(Role::Image)
        .aria_label("Тарелка дня")
        .aria_value(a11y)
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded_full()
                .bg(linear_gradient(
                    145.,
                    linear_color_stop(p.surface_raised, 0.),
                    linear_color_stop(p.well, 1.),
                ))
                .shadow(sh2(&p))
                .border_1()
                .border_color(p.line),
        )
        .child(
            div()
                .absolute()
                .left(px(wo))
                .top(px(wo))
                .size(px(well))
                .rounded_full()
                .bg(p.well)
                .border_1()
                .border_color(p.line),
        )
        .child(rim)
        .child(centre)
        .children(tag)
}

/// The calendar's mini ring (30 / 3, the arc on a 12 radius): the `subtle_strong` track (the calendar ring
/// track of §3.1) and the day's arc; a partial day is a dashed `ink3` rim over the track.
pub fn mini_ring(l: &Look, plate: Plate, partial: bool, label: impl IntoElement) -> Div {
    let p = l.p;
    let (size, ring) = MINI;
    div()
        .relative()
        .size(px(size))
        .flex_none()
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let c = bounds.center();
                    let r = size / 2. - ring;
                    if let Some(t) = arc(c, r, 0., TAU, ring, false) {
                        window.paint_path(t, p.subtle_strong);
                    }
                    if partial {
                        let mut b = PathBuilder::stroke(px(2.)).dash_array(&[px(2.), px(2.5)]);
                        b.move_to(polar(c, r, 0.));
                        b.arc_to(point(px(r), px(r)), px(0.), false, true, polar(c, r, PI));
                        b.arc_to(
                            point(px(r), px(r)),
                            px(0.),
                            false,
                            true,
                            polar(c, r, TAU - 0.0001),
                        );
                        if let Ok(path) = b.build() {
                            window.paint_path(path, p.ink3);
                        }
                        return;
                    }
                    if plate.eaten > 0 && plate.state() != PlateState::NoTargets {
                        let frac = (plate.eaten as f32 / plate.rim() as f32).min(0.999);
                        if let Some(a) = arc(c, r, 0., TAU * frac, ring, true) {
                            window.paint_path(a, arc_colour(&p, plate.state()));
                        }
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(label),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plate_geometry_matches_the_spec() {
        let (size, ring) = TODAY;
        assert_eq!(size / 2. - 11. - ring / 2., 82.);
        assert_eq!(size - 2. * (11. + ring) - 14., 136.);
        let (size, ring) = DAY;
        assert_eq!(size - 2. * (11. + ring) - 14., 72.);
    }

    #[test]
    fn the_number_fits_its_well() {
        let well = |(size, ring): (f32, f32)| size - 2. * (11. + ring) - 14.;
        let today = well(TODAY);
        assert_eq!(hero_role("905", today), NUM_HERO);
        assert_eq!(hero_role("1\u{202F}972", today), NUM_HERO);
        // A surplus of thousands with its sign: NUM_HERO would cross the rim.
        assert_eq!(hero_role("+2\u{202F}384", today), NUM_HERO_S);
        assert_eq!(hero_role("+12\u{202F}345", today), NUM_L);
        let morning = well(MORNING);
        assert_eq!(hero_role("640", morning), NUM_HERO);
        assert_eq!(hero_role("2\u{202F}100", morning), NUM_HERO_S);
        assert_eq!(hero_role("+1\u{202F}234", morning), NUM_L);
    }

    #[test]
    fn arcs_split_into_half_turns() {
        let c = point(px(100.), px(100.));
        assert!(arc(c, 82., 0., TAU, 14., false).is_some());
        assert!(arc(c, 82., 0., 0., 14., true).is_none());
        assert!(arc(c, 82., 1.0, 0.5, 14., true).is_none());
        assert!(dashed_circle(c, 82., 2.).is_some());
    }

    #[test]
    fn stripes_are_clipped_to_their_region() {
        // A 10 × 10 square, one stripe 2 wide across it: the clipped band stays inside the square.
        let sq = [
            point(px(0.), px(0.)),
            point(px(10.), px(0.)),
            point(px(10.), px(10.)),
            point(px(0.), px(10.)),
        ];
        let n = (
            std::f32::consts::FRAC_1_SQRT_2,
            -std::f32::consts::FRAC_1_SQRT_2,
        );
        let a = clip(&sq, n, -1., true);
        let band = clip(&a, n, 1., false);
        assert!(band.len() >= 4);
        for p in &band {
            assert!(
                (-1e-4..=10.0001).contains(&p.x.as_f32())
                    && (-1e-4..=10.0001).contains(&p.y.as_f32())
            );
            let s = p.x.as_f32() * n.0 + p.y.as_f32() * n.1;
            assert!((-1.0001..=1.0001).contains(&s), "{s}");
        }
        let ring = sector(point(px(100.), px(100.)), 75., 89., 5.9, TAU - 0.01);
        assert!(ring.len() >= 10);
    }
}
