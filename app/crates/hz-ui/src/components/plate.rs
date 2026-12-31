//! The plate (DESIGN.md §9.14): the day's calories around a white enamel plate with a thin cobalt rim. A herb segment
//! per meal in time order, with its photo where there is room; the open drafts after them, hatched in mustard; what
//! the bank took at the end, hatched in grey-blue; the number in the middle is what is left. [`Ring`] decides what
//! lies where, this file draws it, moves it and says it.
//!
//! Everything is measured from the size (the canvas's 300 units): the ring is 8 % of it with its middle at 37,3 %, the
//! inner line at 29,3 %.

use std::{
    cell::Cell,
    f32::consts::{PI, TAU},
    rc::Rc,
    time::Instant,
};

use gpui::{
    App, Bounds, Div, ElementId, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    PathBuilder, PathStyle, Pixels, Point, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, StrokeOptions, Styled as _, Window, canvas, div, point,
    prelude::FluentBuilder as _, px,
};
use lyon_tessellation::LineCap;

use super::{
    col,
    ring::{Hit, Measure, Ring, Seg},
    row, text,
};
use crate::{
    design::{
        BASE, BODY_M, CAPTION, FLY, HIT, LABEL, Look, NUM_HERO, NUM_HERO_S, NUM_L, NUM_PLATE,
        Palette, RIM_PIC, SCORE, look, sh2,
    },
    fmt,
    icons::{Ic, icon},
    marks,
    model::day::{Key, Pick, Plate, PlateState, Slice, SliceKind},
    motion::{self, Odometer},
    photo::PhotoTile,
};

/// The plate of «Сегодня» on a 390 wide phone; [`today_size`] fits it to others.
pub const TODAY: f32 = 278.;
/// In the morning, under the carry card (S18).
pub const MORNING: f32 = 216.;
/// The component sheet.
pub const SHEET: f32 = 150.;
/// S24.
pub const DAY: f32 = 128.;
/// The calendar's mini ring: size and ring.
pub const MINI: (f32, f32) = (30., 3.);

/// The plate in a column `width` wide: 278 of 390, as much smaller as the phone is narrower; it grows with the text,
/// which stands inside it.
pub fn today_size(width: f32, text_scale: f32, morning: bool) -> f32 {
    let base = if morning { MORNING } else { TODAY };
    // Under 204 «ккал впереди» no longer fits into the well.
    let fit = (base * (width / 390.).min(1.)).max(204.);
    let room = (width - 40.).max(200.);
    (fit * text_scale.clamp(1., 1.25)).min(room).round()
}

/// The measures of a plate of one size.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Dim {
    size: f32,
    /// The ring's width and the radius of its middle.
    ring: f32,
    r: f32,
    /// The radius of the inner line, the edge of the well.
    line: f32,
    rim: f32,
    /// A photo on the ring.
    bead: f32,
}

impl Dim {
    fn of(size: f32) -> Self {
        Self {
            size,
            ring: size * 0.08,
            r: size * 0.3733,
            line: size * 0.2933,
            rim: (size / 100.).clamp(2., 3.),
            bead: (size * 0.151).round(),
        }
    }

    fn measure(&self) -> Measure {
        let k = (self.size / TODAY).max(0.6);
        Measure {
            turn: TAU * self.r,
            gap: 4. * k,
            min: 4. * k,
            bead: self.bead + 12.,
        }
    }

    /// The point of the ring's middle at the share `at` of a turn, from the plate's top left corner.
    fn on_ring(&self, at: f32) -> (f32, f32) {
        let a = TAU * at;
        (
            self.size / 2. + self.r * a.sin(),
            self.size / 2. - self.r * a.cos(),
        )
    }
}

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

/// The hatch of drafts and of the bank (§9.14, §9.15): `color` stripes `stripe` wide every `period` (measured across),
/// rising from bottom left to top right, clipped to `region`. Drawn as filled polygons: gpui's `pattern_slash` counts
/// device pixels.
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
        // No norm, no verdict: the day's meals in the colour of a mark.
        PlateState::NoTargets => p.line_strong,
        _ => p.good,
    }
}

/// The bank's hatch: grey-blue, never the mustard of a draft.
pub fn bank_colours(p: &Palette) -> (Hsla, Hsla) {
    (p.subtle, p.ink3)
}

/// One segment on its way (shares of a turn).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Piece {
    key: Key,
    kind: SliceKind,
    a0: f32,
    a1: f32,
}

/// The ring at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
struct Shown {
    pieces: Vec<Piece>,
    bite: Option<(f32, f32)>,
    gift: Option<(f32, f32)>,
    target: Option<f32>,
    base: Option<f32>,
}

impl Shown {
    fn of(r: &Ring) -> Self {
        Self {
            pieces: r
                .segs
                .iter()
                .map(|s| Piece {
                    key: s.key,
                    kind: s.kind,
                    a0: s.a0,
                    a1: s.a1,
                })
                .collect(),
            bite: r.bite,
            gift: r.gift,
            target: r.target,
            base: r.base,
        }
    }

    /// On the way from `self` to `to`: a segment that was there slides, a new one grows from where it starts.
    fn towards(&self, to: &Shown, k: f32) -> Shown {
        if k >= 1. {
            return to.clone();
        }
        let mix = |a: f32, b: f32| a + (b - a) * k;
        let span = |a: Option<(f32, f32)>, b: Option<(f32, f32)>| {
            b.map(|b| {
                // A new one opens from the end of the turn.
                let a = a.unwrap_or((b.1, b.1));
                (mix(a.0, b.0), mix(a.1, b.1))
            })
        };
        let mark = |a: Option<f32>, b: Option<f32>| b.map(|b| mix(a.unwrap_or(1.), b));
        Shown {
            pieces: to
                .pieces
                .iter()
                .map(|t| {
                    let f = self.pieces.iter().find(|f| f.key == t.key);
                    let (a0, a1) = f.map_or((t.a0, t.a0), |f| (f.a0, f.a1));
                    Piece {
                        a0: mix(a0, t.a0),
                        a1: mix(a1, t.a1),
                        ..*t
                    }
                })
                .collect(),
            bite: span(self.bite, to.bite),
            gift: span(self.gift, to.gift),
            target: mark(self.target, to.target),
            base: mark(self.base, to.base),
        }
    }
}

/// The ring's movement: it is swept in when it first appears and slides to every new state after that.
struct Moves {
    from: Shown,
    to: Shown,
    start: Option<Instant>,
    /// The first appearance (the sweep), else a change.
    sweep: bool,
    /// The photos on the ring and when each one popped up.
    beads: Vec<(Key, Instant)>,
}

/// The ring now: what is drawn, how far the sweep is (1 = the whole turn), the scale of each photo.
struct Frame {
    shown: Shown,
    sweep: f32,
    beads: Vec<(Key, f32)>,
    moving: bool,
}

impl Moves {
    fn new(ring: &Ring) -> Self {
        let now = Instant::now();
        Self {
            from: Shown::default(),
            to: Shown::of(ring),
            start: Some(now),
            sweep: true,
            // One after another, as the sweep passes them.
            beads: ring
                .segs
                .iter()
                .filter(|s| s.bead)
                .enumerate()
                .map(|(i, s)| {
                    let wait = std::time::Duration::from_millis(180 + 90 * i as u64);
                    (s.key, now + wait)
                })
                .collect(),
        }
    }

    fn step(&mut self, ring: &Ring, reduce: bool) -> Frame {
        let now = Instant::now();
        let to = Shown::of(ring);
        let t = |s: Option<Instant>| s.map_or(1., |s| motion::progress(s, SCORE));
        if self.to != to {
            let k = if self.sweep {
                1.
            } else {
                motion::ease_out(t(self.start))
            };
            self.from = self.from.towards(&self.to, k);
            self.to = to;
            // A change in the middle of the sweep: the sweep goes on over the new state.
            if !self.sweep {
                self.start = Some(now);
            }
        }
        self.beads
            .retain(|(k, _)| ring.segs.iter().any(|s| s.bead && s.key == *k));
        for s in ring.segs.iter().filter(|s| s.bead) {
            if !self.beads.iter().any(|b| b.0 == s.key) {
                self.beads.push((s.key, now));
            }
        }
        let t = if reduce { 1. } else { t(self.start) };
        let k = motion::ease_out(t);
        let mut moving = t < 1.;
        let frame = Frame {
            shown: if self.sweep {
                self.to.clone()
            } else {
                self.from.towards(&self.to, k)
            },
            sweep: if self.sweep { k } else { 1. },
            beads: self
                .beads
                .iter()
                .map(|(key, at)| {
                    let t = now.saturating_duration_since(*at).as_secs_f32() / FLY.as_secs_f32();
                    if reduce || t >= 1. {
                        return (*key, 1.);
                    }
                    moving = true;
                    let k = if now < *at { 0. } else { motion::pop_scale(t) };
                    (*key, k)
                })
                .collect(),
            moving: false,
        };
        if t >= 1. {
            self.start = None;
            self.sweep = false;
        }
        Frame { moving, ..frame }
    }
}

/// Paints the ring of one moment. `lift` is how far each segment is picked (0..1): it grows wider.
#[allow(clippy::too_many_arguments)]
fn paint_ring(
    bounds: Bounds<Pixels>,
    d: Dim,
    p: &Palette,
    state: PlateState,
    f: &Shown,
    sweep: f32,
    lift: &[f32],
    window: &mut Window,
) {
    let c = bounds.center();
    if state == PlateState::NoTargets {
        if let Some(path) = dashed_circle(c, d.r, 1.5) {
            window.paint_path(path, p.line_strong);
        }
    } else if let Some(track) = arc(c, d.r, 0., TAU, d.ring, false) {
        window.paint_path(track, p.good_tint);
    }
    let hatch =
        |window: &mut Window, a0: f32, a1: f32, w: f32, fill: Hsla, ink: Hsla, share: f32| {
            let (a0, a1) = (TAU * a0, TAU * a1.min(sweep));
            if a1 - a0 < 0.002 {
                return;
            }
            if let Some(path) = arc(c, d.r, a0, a1, w, false) {
                window.paint_path(path, fill);
            }
            let period = d.ring * 0.375;
            let region = sector(c, d.r - w / 2., d.r + w / 2., a0, a1);
            paint_hatch_rising(window, &region, ink, period * share, period);
        };
    let clear = |window: &mut Window, a0: f32, a1: f32| {
        // The gap around a share lies on the white of the plate, not on the track.
        let g = d.measure().gap / d.measure().turn;
        if let Some(path) = arc(
            c,
            d.r,
            TAU * (a0 - g),
            TAU * (a1 + g).min(sweep).min(1.),
            d.ring + 1.,
            false,
        ) {
            window.paint_path(path, p.well);
        }
    };
    let bank_lift = lift.last().copied().unwrap_or(0.);
    if let Some((a0, a1)) = f.gift {
        clear(window, a0, a1);
        hatch(
            window,
            a0,
            a1,
            d.ring * (1. + 0.29 * bank_lift),
            p.good_tint,
            p.good,
            0.24,
        );
    }
    if let Some((a0, a1)) = f.bite {
        let (fill, ink) = bank_colours(p);
        clear(window, a0, a1);
        hatch(
            window,
            a0,
            a1,
            d.ring * (1. + 0.29 * bank_lift),
            fill,
            ink,
            0.4,
        );
    }
    for (i, s) in f.pieces.iter().enumerate() {
        let w = d.ring * (1. + 0.29 * lift.get(i).copied().unwrap_or(0.));
        clear(window, s.a0, s.a1);
        if s.kind == SliceKind::Draft {
            hatch(window, s.a0, s.a1, w, p.warn_tint, p.warn_fill, 0.5);
            continue;
        }
        let over = f
            .target
            .filter(|_| state != PlateState::NoTargets)
            .unwrap_or(1.);
        let colour = arc_colour(p, state);
        let end = s.a1.min(sweep);
        let within = if state == PlateState::NoTargets {
            colour
        } else {
            p.good
        };
        for (a0, a1, colour) in [(s.a0, end.min(over), within), (s.a0.max(over), end, colour)] {
            if let Some(path) = arc(c, d.r, TAU * a0, TAU * a1, w, false) {
                window.paint_path(path, colour);
            }
        }
    }
    let tick = |at: f32, window: &mut Window| {
        let a = TAU * at;
        for (w, colour) in [(5., p.well), (2., p.ink)] {
            if let Some(path) = line(
                polar(c, d.r - d.ring / 2. - 3., a),
                polar(c, d.r + d.ring / 2. + 3., a),
                w,
            ) {
                window.paint_path(path, colour);
            }
        }
    };
    if let Some(at) = f.target.or(f.base)
        && at > 0.
        && at < sweep
    {
        tick(at, window);
    }
}

/// The size of the number in the well: the largest role whose line fits it. A bold tabular digit or a sign is about
/// 0,66 em and the thousands' no-break space 0,2 em; `room` is the chord at the number's height.
fn number_role(value: &str, room: f32) -> crate::design::Role {
    let ems: f32 = value
        .chars()
        .map(|c| if c.is_whitespace() { 0.2 } else { 0.66 })
        .sum();
    [NUM_PLATE, NUM_HERO, NUM_HERO_S, NUM_L]
        .into_iter()
        .find(|r| ems * r.size <= room)
        .unwrap_or(NUM_L.sized(22., 26.))
}

type OnPick = Rc<dyn Fn(Option<Pick>, &mut Window, &mut App)>;
type OnOpen = Rc<dyn Fn(Pick, &mut Window, &mut App)>;

/// The plate with everything on it.
#[derive(IntoElement)]
pub struct PlateView {
    id: ElementId,
    plate: Plate,
    size: f32,
    slices: Vec<Slice>,
    a11y: String,
    picked: Option<Pick>,
    on_pick: Option<OnPick>,
    on_open: Option<OnOpen>,
    set_targets: Option<super::OnClick>,
}

impl PlateView {
    pub fn new(id: impl Into<ElementId>, plate: Plate, size: f32, a11y: String) -> Self {
        Self {
            id: id.into(),
            plate,
            size,
            slices: vec![],
            a11y,
            picked: None,
            on_pick: None,
            on_open: None,
            set_targets: None,
        }
    }

    /// The meals in time order, then the open drafts.
    pub fn slices(mut self, slices: Vec<Slice>) -> Self {
        self.slices = slices;
        self
    }

    /// Taps on the ring: `on_pick` with what the middle should show now, `on_open` for a tap on its name.
    pub fn picks(
        mut self,
        picked: Option<Pick>,
        on_pick: impl Fn(Option<Pick>, &mut Window, &mut App) + 'static,
        on_open: impl Fn(Pick, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.picked = picked;
        self.on_pick = Some(Rc::new(on_pick));
        self.on_open = Some(Rc::new(on_open));
        self
    }

    /// «Задать» of a day without targets.
    pub fn set_targets(mut self, f: super::OnClick) -> Self {
        self.set_targets = Some(f);
        self
    }
}

/// What the middle says.
struct Centre {
    value: Option<String>,
    word: String,
    sub: String,
    /// The word and the line open something.
    open: Option<Pick>,
}

/// The next pick after a tap on `hit`: a second tap on the same place goes back; a run of tiny meals shows them one
/// after another first.
pub fn next_pick(ring: &Ring, slices: &[Slice], now: Option<Pick>, hit: Hit) -> Option<Pick> {
    match hit {
        Hit::Nothing => None,
        Hit::Bank => (now != Some(Pick::Bank)).then_some(Pick::Bank),
        Hit::Seg(i) => {
            let m = &ring.segs[i].members;
            let at = m
                .iter()
                .position(|&s| now == Some(Pick::Slice(slices[s].key)));
            let next = at.map_or(0, |i| i + 1);
            m.get(next).map(|&s| Pick::Slice(slices[s].key))
        }
    }
}

fn centre_of(plate: Plate, ring: &Ring, slices: &[Slice], pick: Option<Pick>) -> Centre {
    let of_slice = |k: Key| {
        let i = slices.iter().position(|s| s.key == k)?;
        let s = &slices[i];
        let run = ring
            .segs
            .iter()
            .map(|g| &g.members)
            .find(|m| m.len() > 1 && m.contains(&i));
        // A run of tiny meals is one place on the ring: which of them this is.
        let sub = match run.and_then(|m| Some((m.iter().position(|&x| x == i)? + 1, m.len()))) {
            Some((n, of)) => tf!("{n} из {of}, {}", "{n} of {of}, {}", s.sub),
            None => s.sub.clone(),
        };
        Some(Centre {
            value: Some(s.kcal_text()),
            word: s.title.clone(),
            sub,
            open: s.open.map(|_| Pick::Slice(k)),
        })
    };
    match pick {
        Some(Pick::Slice(k)) => of_slice(k),
        Some(Pick::Bank) if plate.bank_delta() != 0 => {
            let took = plate.bank_delta() < 0;
            Some(Centre {
                value: Some(fmt::signed(plate.bank_delta())),
                word: if took {
                    t!("забрал банк", "taken by the bank").into()
                } else {
                    t!("добавил банк", "added by the bank").into()
                },
                sub: if took {
                    t!("за перебор", "for a surplus").into()
                } else {
                    t!("за недобор", "for a shortfall").into()
                },
                open: Some(Pick::Bank),
            })
        }
        _ => None,
    }
    .unwrap_or_else(|| {
        let (value, word, sub) = plate.centre();
        Centre {
            value,
            word: word.into(),
            sub,
            open: None,
        }
    })
}

impl RenderOnce for PlateView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let d = Dim::of(self.size);
        let state = self.plate.state();
        let ring = Ring::new(self.plate, &self.slices, d.measure());
        // A meal that is gone (deleted, moved) is not shown any more.
        let pick = self.picked.filter(|k| match k {
            Pick::Bank => ring.bite.or(ring.gift).is_some(),
            Pick::Slice(k) => self.slices.iter().any(|s| s.key == *k),
        });
        let moves =
            window.use_keyed_state(ElementId::from((self.id.clone(), "moves")), cx, |_, _| {
                Moves::new(&ring)
            });
        let frame = moves.update(cx, |m, _| m.step(&ring, l.reduce_motion));
        if frame.moving {
            motion::ask_frame(window);
        }
        let holds = |s: &Seg| {
            s.members
                .iter()
                .any(|&i| pick == Some(Pick::Slice(self.slices[i].key)))
        };
        let mut lift: Vec<f32> = ring
            .segs
            .iter()
            .map(|s| {
                motion::spring_to(
                    ElementId::from((self.id.clone(), format!("lift-{:?}", s.key))),
                    holds(s) as u8 as f32,
                    None,
                    BASE,
                    window,
                    cx,
                )
            })
            .collect();
        lift.push(motion::spring_to(
            ElementId::from((self.id.clone(), "lift-bank")),
            (pick == Some(Pick::Bank)) as u8 as f32,
            None,
            BASE,
            window,
            cx,
        ));

        // ---- the photos, the places a photo lands at, the segments for a screen reader and the e2e driver.
        let at = |a: f32, size: f32| {
            let (x, y) = d.on_ring(a);
            div()
                .absolute()
                .left(px(x - size / 2.))
                .top(px(y - size / 2.))
                .size(px(size))
        };
        let beads: Vec<Div> = ring
            .segs
            .iter()
            .filter(|s| s.bead)
            .filter_map(|s| {
                let photo = self.slices[s.members[0]].photo.clone()?;
                let k = frame
                    .beads
                    .iter()
                    .find(|b| b.0 == s.key)
                    .map_or(1., |b| b.1);
                let piece = frame.shown.pieces.iter().find(|x| x.key == s.key)?;
                (k > 0.).then(|| {
                    let size = d.bead * k;
                    at((piece.a0 + piece.a1) / 2., size + 6.)
                        .rounded_full()
                        .bg(p.well)
                        .p(px(3.))
                        .child(PhotoTile::new(photo, size).radius(size / 2.))
                })
            })
            .collect();
        let interactive = self.on_pick.is_some();
        let seats: Vec<Div> = ring
            .segs
            .iter()
            .filter(|s| s.kind == SliceKind::Draft)
            .flat_map(|s| {
                let long = (s.a1 - s.a0) * d.measure().turn >= d.measure().bead;
                let size = if long { d.bead } else { d.ring };
                let seat =
                    |id: i64| at(s.mid(), size).child(marks::mark(format!("plate-seat-{id}")));
                s.members
                    .iter()
                    .filter_map(|&i| match self.slices[i].key {
                        Key::Draft(id) => Some(seat(id)),
                        Key::Meal(_) => None,
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let id = self.id.clone();
        // A press of the assistive technology is a click at the node's centre, which lies on the ring: the plate's own
        // handler takes it. The nodes say what is there and that it can be pressed.
        let node = move |name: String, a: f32, label: String, mark: String| {
            at(a, HIT)
                .id(ElementId::from((id.clone(), name)))
                .role(Role::Button)
                .aria_label(label)
                .child(marks::mark(mark))
                .on_click(|_, _, _| {})
        };
        let mut nodes = vec![];
        if interactive {
            for s in ring.segs.iter().filter(|s| !s.members.is_empty()) {
                let label = s
                    .members
                    .iter()
                    .map(|&i| self.slices[i].a11y())
                    .collect::<Vec<_>>()
                    .join("; ");
                let mark = match s.key {
                    Key::Meal(id) => format!("plate-meal-{id}"),
                    Key::Draft(id) => format!("plate-draft-{id}"),
                };
                nodes.push(node(mark.clone(), s.mid(), label, mark));
            }
            if let Some((a0, a1)) = ring.bite.or(ring.gift) {
                let kcal = fmt::kcal(self.plate.bank_delta().abs() as f64);
                let label = if self.plate.bank_delta() < 0 {
                    tf!("Банк забрал {kcal}", "The bank took {kcal}")
                } else {
                    tf!("Банк добавил {kcal}", "The bank added {kcal}")
                };
                nodes.push(node(
                    "plate-bank".into(),
                    (a0 + a1) / 2.,
                    label,
                    "plate-bank".into(),
                ));
            }
        }

        // ---- the middle
        // The size without what it grew for the text.
        let size = d.size / l.text_scale.max(1.);
        let small = size < 160.;
        let c = centre_of(self.plate, &ring, &self.slices, pick);
        let room = 1.72 * d.line / l.text_scale;
        let picked = pick.is_some();
        let number = c.value.map(|v| {
            // S24's 128 has room for 23, the component sheet's 150 for 28 (at ×1,0: the plate grows with the text).
            let role = if small {
                NUM_L.sized((size * 0.18).round(), (size * 0.21).round())
            } else {
                number_role(&v, room)
            };
            let said = format!("{v} {}", c.word);
            Odometer::new(ElementId::from((self.id.clone(), "number")), v, role, p.ink).a11y(said)
        });
        let word = if small {
            c.word.trim_start_matches(t!("ккал ", "kcal ")).to_string()
        } else {
            c.word
        };
        let words = col()
            .items_center()
            .max_w(px(d.line * 1.7))
            .child(
                text(
                    &l,
                    if small {
                        CAPTION
                    } else if picked {
                        LABEL
                    } else {
                        BODY_M
                    },
                    if small { p.ink2 } else { p.ink },
                    word,
                )
                .when(picked, |t| t.line_clamp(2)),
            )
            .when(!c.sub.is_empty() && !small, |w| {
                w.child(
                    row()
                        .mt(px(2.))
                        .gap(px(2.))
                        .child(text(&l, CAPTION, p.ink3, c.sub))
                        .when(c.open.is_some(), |r| {
                            r.child(icon(Ic::ChevronRight, 14., p.ink3))
                        }),
                )
            });
        let words = match (c.open, self.on_open) {
            (Some(open), Some(f)) => div()
                .id(ElementId::from((self.id.clone(), "open")))
                .relative()
                .px(px(6.))
                .py(px(4.))
                .my(px(-4.))
                .cursor_pointer()
                .role(Role::Link)
                .child(words)
                .child(marks::mark("plate-open"))
                .on_click(move |_, w, cx| {
                    cx.stop_propagation();
                    f(open, w, cx)
                })
                .into_any_element(),
            _ => words.into_any_element(),
        };
        let centre = col()
            .absolute()
            .left(px(d.size / 2. - d.line))
            .top(px(d.size / 2. - d.line))
            .size(px(d.line * 2.))
            .items_center()
            .justify_center()
            .text_center()
            .children(number)
            .child(words)
            .when_some(
                self.set_targets
                    .filter(|_| state == PlateState::NoTargets && !picked),
                |c, f| {
                    c.child(
                        super::Btn::new(
                            ElementId::from((self.id.clone(), "set")),
                            super::BtnKind::Tint,
                            super::BtnSize::S,
                        )
                        .label(t!("Задать", "Set"))
                        .height(36.)
                        .mark("plate-set-targets")
                        .on_click(move |ev, w, cx| {
                            cx.stop_propagation();
                            f(ev, w, cx)
                        }),
                    )
                },
            )
            .when(interactive, |c| c.child(marks::mark("plate-centre")));

        let place: Rc<Cell<Bounds<Pixels>>> = Rc::default();
        let place_c = place.clone();
        let rim = canvas(
            move |b, _, _| place_c.set(b),
            move |b, _, window, _| {
                paint_ring(b, d, &p, state, &frame.shown, frame.sweep, &lift, window)
            },
        )
        .absolute()
        .inset_0();
        let circle = |r: f32| {
            div()
                .absolute()
                .left(px(d.size / 2. - r))
                .top(px(d.size / 2. - r))
                .size(px(r * 2.))
                .rounded_full()
        };
        div()
            .id(self.id)
            .relative()
            .flex_none()
            .size(px(d.size))
            // One picture, or a group with its segments to press.
            .role(if interactive {
                Role::Group
            } else {
                Role::Image
            })
            .aria_label(t!("Тарелка дня", "The day's plate"))
            .aria_value(SharedString::from(self.a11y))
            .child(
                circle(d.size / 2.)
                    .bg(p.well)
                    .shadow(sh2(&p))
                    .border(px(d.rim))
                    .border_color(p.rim),
            )
            .child(
                circle(d.line)
                    .border(px(RIM_PIC))
                    .border_color(p.rim.opacity(0.35)),
            )
            .child(rim)
            .children(beads)
            .children(seats)
            .children(nodes)
            .child(centre)
            .when_some(self.on_pick, |e, f| {
                let slices = self.slices;
                e.on_click(move |ev, w, cx| {
                    let b = place.get();
                    let (at, from) = polar_of(b.center(), ev.position());
                    // The centre goes back; the whole white band around the ring counts as the ring.
                    let hit = if from <= d.line {
                        Hit::Nothing
                    } else if from <= d.size / 2. {
                        ring.hit(at, 12. / d.measure().turn)
                    } else {
                        return;
                    };
                    let next = next_pick(&ring, &slices, pick, hit);
                    if next != pick {
                        f(next, w, cx)
                    }
                })
            })
    }
}

/// A point as (share of a turn from 12 o'clock, distance) around `c`.
fn polar_of(c: Point<Pixels>, at: Point<Pixels>) -> (f32, f32) {
    let (dx, dy) = ((at.x - c.x).as_f32(), (at.y - c.y).as_f32());
    (
        (dx.atan2(-dy) / TAU).rem_euclid(1.),
        (dx * dx + dy * dy).sqrt(),
    )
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
    fn the_plate_fits_its_screen() {
        assert_eq!(today_size(390., 1., false), 278.);
        assert_eq!(today_size(430., 1., false), 278.);
        assert_eq!(today_size(320., 1., false), 228.);
        assert_eq!(today_size(390., 1., true), 216.);
        assert_eq!(today_size(320., 1., true), 204.);
        assert_eq!(today_size(390., 1.3, false), 348.);
        assert_eq!(today_size(320., 1.6, false), 280.);
        let d = Dim::of(TODAY);
        // The ring lies between the inner line and the rim, a photo on it as well.
        assert!(d.r - d.ring * 1.29 / 2. > d.line);
        assert!(d.r + d.bead / 2. + 3. < d.size / 2.);
    }

    #[test]
    fn the_number_fits_its_well() {
        let room = |size: f32| 1.72 * Dim::of(size).line;
        let today = room(TODAY);
        assert_eq!(number_role("905", today), NUM_PLATE);
        assert_eq!(number_role("1\u{202F}972", today), NUM_HERO);
        assert_eq!(number_role("+2\u{202F}384", today), NUM_HERO_S);
        assert_eq!(number_role("+12\u{202F}345", today), NUM_L);
        assert_eq!(number_role("2\u{202F}100", room(MORNING)), NUM_HERO_S);
        assert_eq!(number_role("640", room(228.)), NUM_PLATE);
    }

    #[test]
    fn taps_are_read_around_the_centre() {
        let c = point(px(100.), px(100.));
        let at = |x: f32, y: f32| polar_of(c, point(px(x), px(y)));
        assert_eq!(at(100., 50.), (0., 50.));
        assert_eq!(at(150., 100.), (0.25, 50.));
        assert!((at(100., 150.).0 - 0.5).abs() < 1e-4);
        assert_eq!(at(50., 100.), (0.75, 50.));
    }

    fn slices(k: &[i64]) -> Vec<Slice> {
        k.iter()
            .enumerate()
            .map(|(i, k)| Slice {
                key: Key::Meal(i as i64),
                kind: SliceKind::Meal,
                kcal: *k,
                approximate: false,
                title: format!("m{i}"),
                sub: "08:40".into(),
                photo: None,
                open: Some(Key::Meal(i as i64)),
            })
            .collect()
    }

    #[test]
    fn taps_go_there_and_back_and_through_a_run() {
        let plate = Plate {
            base: 2100,
            effective: 1972,
            eaten: 1010,
        };
        let s = slices(&[500, 5, 5, 500]);
        let ring = Ring::new(plate, &s, Dim::of(TODAY).measure());
        let pick = |i| Some(Pick::Slice(Key::Meal(i)));
        assert_eq!(next_pick(&ring, &s, None, Hit::Seg(0)), pick(0));
        assert_eq!(next_pick(&ring, &s, pick(0), Hit::Seg(0)), None);
        assert_eq!(next_pick(&ring, &s, pick(0), Hit::Seg(2)), pick(3));
        // Two tiny meals in one segment: one, the other, back.
        assert_eq!(next_pick(&ring, &s, pick(3), Hit::Seg(1)), pick(1));
        assert_eq!(next_pick(&ring, &s, pick(1), Hit::Seg(1)), pick(2));
        assert_eq!(next_pick(&ring, &s, pick(2), Hit::Seg(1)), None);
        assert_eq!(next_pick(&ring, &s, None, Hit::Bank), Some(Pick::Bank));
        assert_eq!(next_pick(&ring, &s, pick(1), Hit::Nothing), None);

        crate::i18n::with_locale(crate::i18n::Locale::Ru, || {
            let c = centre_of(plate, &ring, &s, pick(2));
            assert_eq!(
                (c.value.as_deref(), c.sub.as_str()),
                (Some("5"), "2 из 2, 08:40")
            );
            let c = centre_of(plate, &ring, &s, Some(Pick::Bank));
            assert_eq!(
                (c.value.as_deref(), c.word.as_str()),
                (Some("\u{2212}128"), "забрал банк")
            );
            let c = centre_of(plate, &ring, &s, None);
            assert_eq!(c.value.as_deref(), Some("962"));
        });
    }

    #[test]
    fn segments_slide_and_new_ones_grow() {
        let m = Dim::of(TODAY).measure();
        let plate = |eaten| Plate {
            base: 2000,
            effective: 2000,
            eaten,
        };
        let a = Shown::of(&Ring::new(plate(500), &slices(&[500]), m));
        let b = Shown::of(&Ring::new(plate(1000), &slices(&[500, 500]), m));
        let half = a.towards(&b, 0.5);
        assert_eq!(half.pieces[0], b.pieces[0], "was there");
        let (now, end) = (half.pieces[1], b.pieces[1]);
        assert_eq!(now.a0, end.a0);
        assert!((now.a1 - (end.a0 + end.a1) / 2.).abs() < 1e-5);
        assert_eq!(a.towards(&b, 1.), b);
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
