//! Motion of «Эмаль» (DESIGN.md §7): the easings and the damped spring, a value that finds its place with it
//! ([`spring_to`]), the odometer, a pop, press feedback, the water surface, and photos that fly from one place
//! of the window to another.
//!
//! gpui has no transforms on elements or images (only on `svg()`), so a «scale» here is a factor `k` the caller
//! multiplies its sizes by, and nothing rotates. Every piece asks for frames only while it moves, and with reduce
//! motion ([`Look::reduce_motion`]) shows its last frame at once. Time is the wall clock: a dropped frame never
//! makes a movement longer.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, Bounds, ElementId, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, PathBuilder, Pixels, Point, RenderOnce, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled as _, TextRun, Window, canvas, div,
    point, px,
};

use crate::{
    components::{col, row},
    design::{FLY, Look, NUM_L, POUR, Role, SCORE, look},
    marks,
    photo::PhotoTile,
};

// ---------------------------------------------------------------- easings

/// A CSS `cubic-bezier(x1, y1, x2, y2)` at `t`.
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    if t <= 0. {
        return 0.;
    }
    if t >= 1. {
        return 1.;
    }
    let b = |a: f32, b: f32, s: f32| {
        let r = 1. - s;
        3. * r * r * s * a + 3. * r * s * s * b + s * s * s
    };
    // x(s) is monotonic for 0 ≤ x1, x2 ≤ 1: 24 halvings are finer than f32 needs.
    let (mut lo, mut hi) = (0f32, 1f32);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.;
        if b(x1, x2, mid) < t {
            lo = mid
        } else {
            hi = mid
        }
    }
    b(y1, y2, (lo + hi) / 2.)
}

/// `--out`: things that arrive (sheets, the arc, the digits).
pub fn ease_out(t: f32) -> f32 {
    cubic_bezier(0.22, 1., 0.36, 1., t)
}

/// The flight of a photo.
pub fn ease_fly(t: f32) -> f32 {
    cubic_bezier(0.45, 0.05, 0.3, 1., t)
}

/// Damping ratio and natural frequency (per duration) of `--spring`.
const ZETA: f32 = 0.566;
const OMEGA: f32 = 14.;

/// `--spring` over a normalised time 0..1: 11 % over the target at 0,27, at rest from about 0,6.
pub fn spring(t: f32) -> f32 {
    if t <= 0. {
        return 0.;
    }
    if t >= 1. {
        return 1.;
    }
    1. + offset(-1., 0., OMEGA, t).0
}

/// The offset from the target and its speed after `t`, starting at offset `x0` with speed `v0`.
fn offset(x0: f32, v0: f32, omega: f32, t: f32) -> (f32, f32) {
    let wd = omega * (1. - ZETA * ZETA).sqrt();
    let k = ZETA * omega;
    let (a, b) = (x0, (v0 + k * x0) / wd);
    let (sin, cos) = (wd * t).sin_cos();
    let e = (-k * t).exp();
    let x = e * (a * cos + b * sin);
    let v = e * ((b * wd - k * a) * cos - (a * wd + k * b) * sin);
    (x, v)
}

thread_local! {
    static ASKED: Cell<usize> = const { Cell::new(0) };
}

/// Draws the view again on the next frame.
pub(crate) fn ask_frame(window: &mut Window) {
    ASKED.with(|a| a.set(a.get() + 1));
    window.request_animation_frame();
}

/// How many frames this module asked for so far: the desktop's film strip checks that it stops.
pub fn frames_asked() -> usize {
    ASKED.with(|a| a.get())
}

pub(crate) fn progress(start: Instant, duration: Duration) -> f32 {
    (start.elapsed().as_secs_f32() / duration.as_secs_f32().max(0.001)).min(1.)
}

// ---------------------------------------------------------------- a value on a spring

/// A number moving to its target on `--spring`; a new target takes over position and speed.
#[derive(Clone, Copy, Debug)]
struct Spring {
    x0: f32,
    v0: f32,
    to: f32,
    start: Instant,
    moving: bool,
}

impl Spring {
    fn rest(v: f32) -> Self {
        Self {
            x0: 0.,
            v0: 0.,
            to: v,
            start: Instant::now(),
            moving: false,
        }
    }

    /// (value, speed, still moving) `t` seconds after the start.
    fn at(&self, t: f32, duration: f32) -> (f32, f32, bool) {
        if !self.moving {
            return (self.to, 0., false);
        }
        let (x, v) = offset(self.x0, self.v0, OMEGA / duration, t);
        // A fast retarget may still swing at the end of the duration: twice the time is the hard stop.
        let eps = (self.x0.abs() * 0.002).max(1e-4);
        let done = t >= duration * 2. || (t >= duration * 0.5 && x.abs() < eps && v.abs() < eps);
        if done {
            (self.to, 0., false)
        } else {
            (self.to + x, v, true)
        }
    }

    fn retarget(&mut self, to: f32, t: f32, duration: f32) {
        let (x, v, _) = self.at(t, duration);
        *self = Self {
            x0: x - to,
            v0: v,
            to,
            start: Instant::now(),
            moving: x != to || v != 0.,
        };
    }
}

/// `target` as it is now on its way there: springs from the value of the last frame whenever the target changes.
/// The first frame shows `initial` (or stands at the target). Call it while rendering, under a stable `id`.
pub fn spring_to(
    id: impl Into<ElementId>,
    target: f32,
    initial: Option<f32>,
    duration: Duration,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let reduce = look(cx).reduce_motion;
    let state = window.use_keyed_state(id, cx, |_, _| Spring::rest(initial.unwrap_or(target)));
    let d = duration.as_secs_f32().max(0.001);
    let (v, moving) = state.update(cx, |s, _| {
        if reduce {
            *s = Spring::rest(target);
        } else if s.to != target {
            s.retarget(target, s.start.elapsed().as_secs_f32(), d);
        }
        let (v, _, moving) = s.at(s.start.elapsed().as_secs_f32(), d);
        s.moving = moving;
        (v, moving)
    });
    if moving {
        ask_frame(window);
    }
    v
}

/// The scale of a pop: 0,4 → 1 with the spring's overshoot.
pub fn pop_scale(t: f32) -> f32 {
    0.4 + 0.6 * spring(t)
}

/// A pop: the factor to multiply an element's sizes by, 0,4 → 1,07 → 1 over [`FLY`], played each time
/// `version` changes (a count, a hash of what is shown); `on_mount` plays it for the first frame too.
pub fn pop(
    id: impl Into<ElementId>,
    version: u64,
    on_mount: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let reduce = look(cx).reduce_motion;
    let state = window.use_keyed_state(id, cx, |_, _| (version, on_mount.then(Instant::now)));
    let k = state.update(cx, |(seen, start), _| {
        if *seen != version {
            *seen = version;
            *start = Some(Instant::now());
        }
        let t = start.map(|s| progress(s, FLY)).filter(|t| *t < 1.);
        if t.is_none() || reduce {
            *start = None;
            return None;
        }
        t.map(pop_scale)
    });
    if k.is_some() {
        ask_frame(window);
    }
    k.unwrap_or(1.)
}

/// Press feedback for `.active(|s| …)`: the element shrinks to about 96 % inside the room it already has, so
/// nothing around it moves. `h` is its height and `pad_x` its side padding at rest. The element's width must come
/// from its content or from stretching (not `w_full`, which does not count margins).
pub fn pressed(s: StyleRefinement, h: f32, pad_x: f32) -> StyleRefinement {
    let (dx, dy) = (3f32.min(pad_x), (h * 0.02).round().max(1.));
    s.mx(px(dx))
        .my(px(dy))
        .min_h(px(h - 2. * dy))
        .px(px(pad_x - dx))
}

// ---------------------------------------------------------------- the odometer

/// One place of the number, counted from the right.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    glyph: Glyph,
    /// Digit position (0..9) and presence (0 = no width, 1 = there) at the start and at the end of the roll.
    pos: (f32, f32),
    here: (f32, f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Glyph {
    Digit,
    Mark(char),
}

/// What is drawn for a place at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shown {
    glyph: Glyph,
    pos: f32,
    here: f32,
}

fn places(s: &str) -> Vec<Place> {
    s.chars()
        .rev()
        .map(|c| {
            let (glyph, pos) = match c.to_digit(10) {
                Some(d) => (Glyph::Digit, d as f32),
                None => (Glyph::Mark(c), 0.),
            };
            Place {
                glyph,
                pos: (pos, pos),
                here: (1., 1.),
            }
        })
        .collect()
}

fn lerp((a, b): (f32, f32), k: f32) -> f32 {
    a + (b - a) * k
}

/// The places at eased progress `k`, from the right.
fn cells(v: &[Place], k: f32) -> Vec<Shown> {
    v.iter()
        .map(|p| Shown {
            glyph: p.glyph,
            pos: lerp(p.pos, k),
            here: lerp(p.here, k),
        })
        .filter(|c| c.here > 0.)
        .collect()
}

/// The roll from what is on screen (`from`) to the text `to`. A digit rolls through the digits between; a place
/// that was not there grows in rolling up from 0, one that is gone shrinks away; signs and spaces just change.
fn roll(from: &[Shown], to: &str) -> Vec<Place> {
    let mut v = places(to);
    for (i, p) in v.iter_mut().enumerate() {
        match from.get(i) {
            Some(c) => {
                p.here.0 = c.here;
                if c.glyph == Glyph::Digit && p.glyph == Glyph::Digit {
                    p.pos.0 = c.pos;
                }
            }
            None => {
                p.here.0 = 0.;
                p.pos.0 = 0.;
            }
        }
    }
    v.extend(from.iter().skip(v.len()).map(|c| Place {
        glyph: c.glyph,
        pos: (c.pos, c.pos),
        here: (c.here, 0.),
    }));
    v
}

struct Odo {
    text: SharedString,
    places: Vec<Place>,
    start: Option<Instant>,
}

/// A number whose digits roll to a new value ([`SCORE`], `--out`): `Odometer::new("left", "1 067", NUM_PLATE,
/// p.ink)`. At rest it is one plain text, so it is as wide and as sharp as [`text`](crate::components::text). A change
/// in the middle of a roll goes on from the digits on screen. Screen readers get the final value at once.
#[derive(IntoElement)]
pub struct Odometer {
    id: ElementId,
    text: SharedString,
    role: Role,
    color: Hsla,
    a11y: Option<SharedString>,
    on_mount: bool,
}

impl Odometer {
    pub fn new(
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        role: Role,
        color: Hsla,
    ) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            role,
            color,
            a11y: None,
            on_mount: false,
        }
    }

    /// The accessible name when the number alone does not say it («Осталось 905 ккал»).
    pub fn a11y(mut self, s: impl Into<SharedString>) -> Self {
        self.a11y = Some(s.into());
        self
    }

    /// Rolls up from nothing when it first appears.
    pub fn on_mount(mut self) -> Self {
        self.on_mount = true;
        self
    }
}

impl RenderOnce for Odometer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let l = look(cx);
        let text = self.text;
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| Odo {
            text: text.clone(),
            places: if self.on_mount {
                roll(&[], &text)
            } else {
                places(&text)
            },
            start: self.on_mount.then(Instant::now),
        });
        let rolling = state.update(cx, |s, _| {
            let k = s.start.map_or(1., |t| ease_out(progress(t, SCORE)));
            if s.text != text {
                s.places = roll(&cells(&s.places, k), &text);
                s.text = text.clone();
                s.start = Some(Instant::now());
            }
            let t = s.start.map_or(1., |t| progress(t, SCORE));
            if l.reduce_motion || t >= 1. {
                s.start = None;
                return None;
            }
            Some(cells(&s.places, ease_out(t)))
        });
        let outer = l
            .role(div(), self.role)
            .id(self.id)
            .flex_none()
            .whitespace_nowrap()
            .text_color(self.color)
            .role(gpui::Role::Label)
            .aria_label(self.a11y.unwrap_or_else(|| text.clone()));
        let Some(cells) = rolling else {
            return outer.child(text);
        };
        ask_frame(window);
        outer.child(digits(&l, self.role, self.color, cells, window))
    }
}

/// The places of a roll at one moment, side by side.
fn digits(l: &Look, role: Role, color: Hsla, cells: Vec<Shown>, window: &Window) -> gpui::Div {
    let r = l.resolve(role);
    let width = |c: char| {
        let run = TextRun {
            len: c.len_utf8(),
            font: r.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .layout_line(&c.to_string(), r.size, &[run], None)
            .width
    };
    // Tabular digits: any one is as wide as another.
    let digit = width('0');
    let line = r.line;
    l.role(div(), role)
        .text_color(color)
        .flex()
        .flex_row()
        .children(
            cells
                .into_iter()
                .rev()
                .map(|c| match c.glyph {
                    Glyph::Mark(ch) => div()
                        .flex_none()
                        .w(width(ch) * c.here)
                        .h(line)
                        .opacity(c.here)
                        .overflow_hidden()
                        .child(ch.to_string()),
                    Glyph::Digit => {
                        let below = c.pos.floor();
                        let shift = c.pos - below;
                        div()
                            .relative()
                            .flex_none()
                            .w(digit * c.here)
                            .h(line)
                            .opacity(c.here)
                            .overflow_hidden()
                            .children([0u8, 1].into_iter().filter_map(|i| {
                                let d = below as u8 + i;
                                (d <= 9 && (i == 0 || shift > 0.)).then(|| {
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top(line * (i as f32 - shift))
                                        .child(d.to_string())
                                })
                            }))
                    }
                })
                .collect::<Vec<_>>(),
        )
}

// ---------------------------------------------------------------- water

/// How long the surface keeps drifting after it moved.
const DRIFT: Duration = Duration::from_millis(2500);

/// The phase (radians) of the wave `t` (0..1) into its drift: it slows down and stops.
fn drift(t: f32) -> f32 {
    let r = 1. - t.clamp(0., 1.);
    std::f32::consts::TAU * 0.75 * (1. - r * r * r)
}

/// How far apart the points of the surface are.
const STEP: f32 = 4.;

/// Points of the water's outline: the wave at the height `y` across `w`, then back along the bottom; `r` rounds
/// the corners as the vessel's (gpui clips a painted path to a rectangle only).
fn surface_line(
    (w, h): (f32, f32),
    r: f32,
    y: f32,
    (amp, wave, phase): (f32, f32, f32),
) -> Vec<(f32, f32)> {
    let r = r.clamp(0., w.min(h) / 2.);
    // How far the rounded edge lies from the straight one at `x`.
    let round = |x: f32| {
        let d = (r - x.min(w - x)).max(0.);
        r - (r * r - d * d).max(0.).sqrt()
    };
    // A step of 4 bends a wave of 180 by less than a tenth of a point; the round corners take finer ones.
    let steps = ((w / STEP).ceil() as usize).clamp(2, 200);
    let mut at: Vec<f32> = (0..=steps).map(|i| w * i as f32 / steps as f32).collect();
    let turns = (r / 1.5).ceil() as usize;
    for i in 1..turns {
        let x = r * i as f32 / turns as f32;
        at.extend([x, w - x]);
    }
    at.sort_by(f32::total_cmp);
    at.dedup();
    let xs = at.into_iter();
    let mut v: Vec<(f32, f32)> = xs
        .clone()
        .map(|x| {
            let a = std::f32::consts::TAU * x / wave + phase;
            let (top, bottom) = (round(x), h - round(x));
            (x, (y + amp * a.sin()).clamp(top, bottom))
        })
        .collect();
    v.extend(xs.rev().map(|x| (x, h - round(x))));
    v
}

/// Water in a vessel or behind a whole screen: fills its (relative) parent up to `fraction`, with two waves on
/// top. A new level is poured on the spring ([`POUR`]) and the surface drifts to rest in two and a half seconds, after which
/// no more frames are asked for. Colours: `water`, or any fill whose text pair is in the contrast table.
#[derive(IntoElement)]
pub struct Water {
    id: ElementId,
    fraction: f32,
    fill: Hsla,
    amp: f32,
    radius: f32,
}

impl Water {
    pub fn new(id: impl Into<ElementId>, fraction: f32, fill: Hsla) -> Self {
        Self {
            id: id.into(),
            fraction,
            fill,
            amp: 5.,
            radius: 0.,
        }
    }

    /// The height of the waves (5; 2 in a small vessel).
    pub fn amplitude(mut self, a: f32) -> Self {
        self.amp = a;
        self
    }
}

impl Water {
    /// The corner radius of the vessel the water fills.
    pub fn radius(mut self, r: f32) -> Self {
        self.radius = r;
        self
    }
}

impl RenderOnce for Water {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let reduce = look(cx).reduce_motion;
        let target = self.fraction.clamp(0., 1.);
        let moved =
            window.use_keyed_state(ElementId::from((self.id.clone(), "drift")), cx, |_, _| {
                (target, Instant::now())
            });
        let t = moved.update(cx, |(seen, at), _| {
            if *seen != target {
                (*seen, *at) = (target, Instant::now());
            }
            if reduce { 1. } else { progress(*at, DRIFT) }
        });
        if t < 1. {
            ask_frame(window);
        }
        let level = spring_to(
            ElementId::from((self.id, "level")),
            target,
            None,
            POUR,
            window,
            cx,
        );
        let (fill, amp, phase, radius) = (self.fill, self.amp, drift(t), self.radius);
        canvas(
            |_, _, _| {},
            move |b, _, window, _| {
                if level <= 0. {
                    return;
                }
                let (w, h) = (b.size.width.as_f32(), b.size.height.as_f32());
                let y = h * (1. - level);
                // The second wave runs against the first one, behind it.
                for (alpha, amp, phase, wave) in
                    [(0.45, amp * 1.3, 2. - phase, 210.), (1., amp, phase, 180.)]
                {
                    let mut path = PathBuilder::fill();
                    let pts: Vec<Point<Pixels>> =
                        surface_line((w, h), radius, y, (amp, wave, phase))
                            .into_iter()
                            .map(|(x, y)| b.origin + point(px(x), px(y)))
                            .collect();
                    path.add_polygon(&pts, true);
                    if let Ok(path) = path.build() {
                        window.paint_path(path, fill.opacity(alpha));
                    }
                }
            },
        )
        .absolute()
        .inset_0()
    }
}

// ---------------------------------------------------------------- photos that fly

/// Where a photo lands.
#[derive(Clone, Debug)]
pub enum Landing {
    Bounds(Bounds<Pixels>),
    /// The [mark](crate::marks) of an element, looked up every frame: it may scroll or appear on the way.
    Mark(SharedString),
}

/// One flight over everything else of the window.
#[derive(Clone, Debug)]
pub struct Flight {
    pub photo: SharedString,
    pub from: Bounds<Pixels>,
    pub to: Landing,
    /// Corner radii at the start and at the end (half the size = round).
    pub radius: (f32, f32),
}

type OnLand = Rc<dyn Fn(&mut Window, &mut App)>;

struct Airborne {
    flight: Flight,
    start: Instant,
    /// The last place the target was seen at.
    target: Option<Bounds<Pixels>>,
    on_land: OnLand,
}

thread_local! {
    static AIR: RefCell<Vec<Airborne>> = const { RefCell::new(Vec::new()) };
}

/// Sends a photo from one place of the window to another ([`FLY`]): it rises, grows a little and lands, then
/// `on_land` runs (change the value there: the arc and the number start as the photo arrives). With reduce motion
/// nothing flies and `on_land` runs right away.
pub fn fly(
    flight: Flight,
    on_land: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    if look(cx).reduce_motion {
        window.defer(cx, on_land);
        return;
    }
    // The place it stands at now: the marks may be empty while the first frame of the flight is made.
    let target = match &flight.to {
        Landing::Bounds(b) => Some(*b),
        Landing::Mark(m) => marks::bounds(m),
    };
    AIR.with(|a| {
        a.borrow_mut().push(Airborne {
            flight,
            start: Instant::now(),
            target,
            on_land: Rc::new(on_land),
        })
    });
    window.refresh();
}

/// The place at `t`: a curve through a point above the way, 10 % larger there than the line between the sizes.
fn flight_at(from: Bounds<Pixels>, to: Bounds<Pixels>, t: f32) -> Bounds<Pixels> {
    let e = ease_fly(t);
    let (a, b) = (from.center(), to.center());
    let (dx, dy) = ((b.x - a.x).as_f32(), (b.y - a.y).as_f32());
    // The quadratic's control point, so that it passes (0,35 dx, 0,75 dy − 30) at 0,55.
    const S: f32 = 0.55;
    let (cx, cy) = (
        (0.35 * dx - S * S * dx) / (2. * S * (1. - S)),
        (0.75 * dy - 30. - S * S * dy) / (2. * S * (1. - S)),
    );
    let (k1, k2) = (2. * e * (1. - e), e * e);
    let centre = point(a.x + px(k1 * cx + k2 * dx), a.y + px(k1 * cy + k2 * dy));
    let bump = 1. + 0.4 * e * (1. - e);
    let size = gpui::size(
        (from.size.width + (to.size.width - from.size.width) * e) * bump,
        (from.size.height + (to.size.height - from.size.height) * e) * bump,
    );
    Bounds::centered_at(centre, size)
}

/// The screen changed: the photos in the air have nowhere to land. Whoever waits for one counts its time itself.
pub fn drop_flights() {
    AIR.with(|a| a.borrow_mut().clear());
}

/// How many photos are in the air (the e2e checks look at it).
pub fn in_air() -> usize {
    AIR.with(|a| a.borrow().len())
}

/// The photos in the air, for the shell's root: absolute children in window coordinates that take no clicks.
pub fn flying(window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
    let mut landed: Vec<OnLand> = Vec::new();
    let mut out = Vec::new();
    AIR.with(|a| {
        a.borrow_mut().retain_mut(|f| {
            f.target = match &f.flight.to {
                Landing::Bounds(b) => Some(*b),
                Landing::Mark(m) => marks::bounds(m).or(f.target),
            };
            let t = progress(f.start, FLY);
            if t >= 1. || f.target.is_none() {
                landed.push(f.on_land.clone());
            }
            let Some(to) = f.target else { return false };
            let b = flight_at(f.flight.from, to, t);
            // The corners grow with the photo: a round one stays round at the top of its way.
            let plain = lerp(
                (f.flight.from.size.width.as_f32(), to.size.width.as_f32()),
                ease_fly(t),
            );
            let r = lerp(f.flight.radius, ease_fly(t)) * b.size.width.as_f32() / plain.max(1.);
            out.push(
                div()
                    .absolute()
                    .left(b.origin.x)
                    .top(b.origin.y)
                    .child(
                        PhotoTile::new(f.flight.photo.clone(), 48.)
                            .size(b.size.width.as_f32(), b.size.height.as_f32())
                            .radius(r),
                    )
                    .into_any_element(),
            );
            // The last frame still has it: what it lands on is drawn only in the next one.
            t < 1.
        })
    });
    for f in landed {
        window.defer(cx, move |w, cx| f(w, cx));
    }
    if !out.is_empty() {
        ask_frame(window);
    }
    out
}

/// The motion pieces on the component sheet, at rest and stopped half-way (the gallery runs with reduce motion).
pub(crate) fn specimen(l: &Look, window: &Window) -> gpui::Div {
    let p = l.p;
    let half = roll(&cells(&places("905"), 1.), "1\u{202F}067");
    let numbers = col()
        .gap(px(4.))
        .child(Odometer::new("spec-odo", "1\u{202F}067", NUM_L, p.ink))
        .child(digits(l, NUM_L, p.ink, cells(&half, 0.45), window));
    let photo = |b: Bounds<Pixels>, r: f32| {
        div().absolute().left(b.origin.x).top(b.origin.y).child(
            PhotoTile::new("mock:borscht", 48.)
                .size(b.size.width.as_f32(), b.size.height.as_f32())
                .radius(r),
        )
    };
    let place = |x: f32, y: f32, s: f32| Bounds::new(point(px(x), px(y)), gpui::size(px(s), px(s)));
    let (from, to) = (place(0., 50., 40.), place(76., 44., 26.));
    let flight = div()
        .relative()
        .w(px(104.))
        .h(px(90.))
        .children([0., 0.35, 0.5, 1.].map(|t| photo(flight_at(from, to, t), 10. + 3. * t)));
    let glass = div()
        .relative()
        .w(px(72.))
        .h(px(90.))
        .rounded(px(18.))
        .overflow_hidden()
        .bg(p.water_tint)
        .child(
            Water::new("spec-water", 0.46, p.water)
                .amplitude(3.)
                .radius(18.),
        );
    row()
        .justify_between()
        .gap(px(12.))
        .child(numbers)
        .child(flight)
        .child(glass)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() <= eps
    }

    #[test]
    fn the_spring_is_the_designs() {
        // `--spring` of ui.css: `linear(0, .009 1.05%, …)`.
        for (x, y) in [
            (0., 0.),
            (1.05, 0.009),
            (4.4, 0.141),
            (6.7, 0.281),
            (12.9, 0.723),
            (16.7, 0.938),
            (21.77, 1.077),
            (27.1, 1.108),
            (32.8, 1.075),
            (43.1, 1.01),
            (51., 0.988),
            (69.8, 0.998),
            (100., 1.),
        ] {
            let got = spring(x / 100.);
            assert!(close(got, y, 0.02), "{x} %: {got} instead of {y}");
        }
    }

    #[test]
    fn beziers_match_css() {
        assert_eq!((ease_out(0.), ease_out(1.)), (0., 1.));
        assert_eq!((ease_fly(-1.), ease_fly(2.)), (0., 1.));
        // The CSS `ease` curve at its middle.
        assert!(close(cubic_bezier(0.25, 0.1, 0.25, 1., 0.5), 0.8024, 0.001));
        assert!(close(cubic_bezier(0., 0., 1., 1., 0.3), 0.3, 0.001));
        assert!(ease_out(0.3) > 0.8, "arrives early");
        let mut last = 0.;
        for i in 0..=50 {
            let v = ease_fly(i as f32 / 50.);
            assert!(v >= last);
            last = v;
        }
    }

    #[test]
    fn a_new_target_takes_over_position_and_speed() {
        let mut s = Spring::rest(0.);
        s.retarget(100., 0., 1.);
        let (x, v, moving) = s.at(0.1, 1.);
        assert!(moving && x > 30. && v > 0.);
        s.retarget(20., 0.1, 1.);
        let (x2, v2, _) = s.at(0., 1.);
        assert!(close(x, x2, 0.01) && close(v, v2, 0.1));
        // …and it stops there, asking for no more frames.
        let (end, speed, moving) = s.at(2., 1.);
        assert_eq!((end, speed, moving), (20., 0., false));
        let mut still = Spring::rest(5.);
        still.retarget(5., 0., 1.);
        assert!(!still.moving);
    }

    #[test]
    fn a_pop_overshoots_and_ends_at_one() {
        assert_eq!((pop_scale(0.), pop_scale(1.)), (0.4, 1.));
        let top = (0..100)
            .map(|i| pop_scale(i as f32 / 100.))
            .fold(0., f32::max);
        assert!((1.04..1.1).contains(&top), "{top}");
    }

    fn shown(v: &[Shown]) -> String {
        v.iter()
            .rev()
            .map(|c| match c.glyph {
                Glyph::Digit => char::from_digit(c.pos.round() as u32, 10).unwrap(),
                Glyph::Mark(m) => m,
            })
            .collect()
    }

    #[test]
    fn the_odometer_starts_and_ends_on_the_numbers() {
        for (a, b) in [
            ("905", "615"),
            ("905", "1\u{202F}067"),
            ("1\u{202F}067", "905"),
            ("+120", "35"),
            ("−8", "1,25"),
            ("", "42"),
        ] {
            let v = roll(&cells(&places(a), 1.), b);
            assert_eq!(shown(&cells(&v, 1.)), b, "{a} → {b}: the end");
            let start = cells(&v, 0.);
            assert_eq!(start.len(), a.chars().count(), "{a} → {b}: the start");
        }
    }

    #[test]
    fn digits_roll_and_places_grow() {
        let v = roll(&cells(&places("905"), 1.), "1\u{202F}067");
        let half = cells(&v, 0.5);
        // From the right: 5 → 7, 0 → 6, 9 → 0, the space and the 1 on their way in.
        assert_eq!(half.len(), 5);
        assert_eq!((half[0].pos, half[1].pos, half[2].pos), (6., 3., 4.5));
        assert_eq!((half[3].here, half[4].here), (0.5, 0.5));
        assert_eq!(half[0].here, 1.);
        // A change on the way goes on from there.
        let again = roll(&half, "3");
        assert_eq!(again[0].pos, (6., 3.));
        assert_eq!(again[4].here, (0.5, 0.));
    }

    #[test]
    fn the_wave_stays_in_its_vessel_and_comes_to_rest() {
        for y in [0., 40., 100.] {
            for (x, y) in surface_line((120., 100.), 20., y, (5., 180., 1.)) {
                assert!((0. ..=120.).contains(&x) && (0. ..=100.).contains(&y));
            }
        }
        // The corners follow the vessel's.
        let full = surface_line((120., 100.), 20., 0., (0., 180., 0.));
        assert_eq!((full[0], *full.last().unwrap()), ((0., 20.), (0., 80.)));
        assert_eq!(drift(0.), 0.);
        assert!(drift(0.99) > drift(0.9) && close(drift(1.), drift(2.), 1e-6));
        assert!(
            drift(0.1) - drift(0.) > drift(1.) - drift(0.9),
            "slows down"
        );
    }

    #[test]
    fn a_flight_starts_and_lands_on_its_places() {
        let b = |x: f32, y: f32, s: f32| Bounds::new(point(px(x), px(y)), gpui::size(px(s), px(s)));
        let (from, to) = (b(20., 600., 80.), b(170., 200., 40.));
        let near = |a: Bounds<Pixels>, b: Bounds<Pixels>| {
            close(a.origin.x.as_f32(), b.origin.x.as_f32(), 0.01)
                && close(a.origin.y.as_f32(), b.origin.y.as_f32(), 0.01)
                && close(a.size.width.as_f32(), b.size.width.as_f32(), 0.01)
        };
        assert!(near(flight_at(from, to, 0.), from));
        assert!(near(flight_at(from, to, 1.), to));
        // It bows upwards: above the straight line in the middle.
        let mid = flight_at(from, to, 0.4);
        let f = (mid.center().x - from.center().x) / (to.center().x - from.center().x);
        let line = from.center().y + (to.center().y - from.center().y) * f;
        assert!(mid.center().y < line);
    }

    #[test]
    fn pressing_keeps_the_room() {
        let s = pressed(StyleRefinement::default(), 48., 20.);
        assert_eq!(s.margin.top, Some(px(1.).into()));
        assert_eq!(s.min_size.height, Some(px(46.).into()));
    }
}
