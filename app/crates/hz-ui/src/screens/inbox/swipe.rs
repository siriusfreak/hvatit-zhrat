//! Swipes on the top card of «Нашлось» (DESIGN.md §9.12 «Свайп», §7): right = «Записать» (only where the card can
//! be saved), left = «Не еда». The threshold is 96 pt or 40 % of the card's width, whichever comes first; the
//! card follows the finger only once the movement is clearly sideways (|dx| > 2·|dy|) and longer than 24 pt; no
//! swipe starts while the card's text still scrolls. Crossing the threshold ticks the haptic once; a release before
//! it springs the card back, unless the finger was fast ([`FLING`]): then the card goes on where it was thrown. A
//! card past the threshold thrown back stays. The buttons stay: a swipe is an accelerator, not the only way.
//!
//! gpui turns a pan into scroll events (`ScrollEvent`, touch phases); a horizontal pan arrives with its axis
//! already locked. [`Gesture`] is the state machine over those events, free of gpui so it can be tested.

use std::{collections::VecDeque, time::Duration};

/// The movement before a card starts to follow the finger.
pub const CAPTURE: f32 = 24.;
/// The threshold in points…
pub const THRESHOLD: f32 = 96.;
/// …or this share of the card's width, whichever is less.
pub const THRESHOLD_SHARE: f32 = 0.4;
/// The list scrolled this recently: it still moves, no swipe starts.
pub const LIST_SETTLE: Duration = Duration::from_millis(120);
/// A release this fast (pt/s) decides by its direction, not by the threshold…
pub const FLING: f32 = 600.;
/// …once the card is this far out.
pub const FLING_MIN: f32 = 40.;
/// The speed at the release: the movement of the last moments. A finger that rested longer than this is not a fling.
const RECENT: Duration = Duration::from_millis(80);
/// How far a card gives in a direction it cannot go (a hint of resistance, not an action).
const RESIST: f32 = 0.15;
const RESIST_MAX: f32 = 24.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// «Записать».
    Right,
    /// «Не еда».
    Left,
}

/// Which way a card may go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Allowed {
    pub right: bool,
    pub left: bool,
}

impl Allowed {
    pub fn any(self) -> bool {
        self.right || self.left
    }
}

/// What an event did to the gesture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// Nothing for the card (not engaged, or not a swipe at all): the list may scroll.
    Ignored,
    /// The card moved with the finger.
    Moved,
    /// The card crossed the threshold outwards: one haptic tick.
    Armed,
}

/// One gesture over one card.
#[derive(Clone, Debug, PartialEq)]
pub struct Gesture {
    pub id: i64,
    dx: f32,
    dy: f32,
    width: f32,
    allowed: Allowed,
    engaged: bool,
    armed: bool,
    /// It can never become a swipe: vertical, a caught fling, or the list was still moving.
    dead: bool,
    /// (when, how far) of the last movements.
    recent: VecDeque<(Duration, f32)>,
}

impl Gesture {
    /// A pan starts over card `id` (`width` wide) with its first movement; `list_moving` when the list scrolled
    /// a moment ago, `caught_fling` when the touch stopped a fling (it starts without movement).
    pub fn start(
        id: i64,
        width: f32,
        allowed: Allowed,
        dx: f32,
        dy: f32,
        list_moving: bool,
        caught_fling: bool,
    ) -> Self {
        let mut g = Self {
            id,
            dx: 0.,
            dy: 0.,
            width,
            allowed,
            engaged: false,
            armed: false,
            dead: list_moving || caught_fling || !allowed.any(),
            recent: VecDeque::new(),
        };
        g.moved(dx, dy);
        g
    }

    pub fn threshold(&self) -> f32 {
        THRESHOLD.min(self.width * THRESHOLD_SHARE)
    }

    pub fn engaged(&self) -> bool {
        self.engaged
    }

    pub fn armed(&self) -> bool {
        self.armed
    }

    /// The way the card is going now (None before it moves).
    pub fn dir(&self) -> Option<Dir> {
        if !self.engaged || self.dx == 0. {
            None
        } else if self.dx > 0. {
            Some(Dir::Right)
        } else {
            Some(Dir::Left)
        }
    }

    fn may(&self, d: Dir) -> bool {
        match d {
            Dir::Right => self.allowed.right,
            Dir::Left => self.allowed.left,
        }
    }

    /// Where the card is drawn: with the finger in an allowed direction, a little resistance otherwise.
    pub fn offset(&self) -> f32 {
        if !self.engaged {
            return 0.;
        }
        match self.dir() {
            Some(d) if self.may(d) => self.dx,
            Some(_) => (self.dx * RESIST).clamp(-RESIST_MAX, RESIST_MAX),
            None => 0.,
        }
    }

    /// The pan started at `now`: its first movement counts for the speed.
    pub fn at(mut self, now: Duration) -> Self {
        if self.dx != 0. {
            self.recent.push_back((now, self.dx));
        }
        self
    }

    /// Whether the card may still go where it is going (`allowed` now: the draft can change under the finger).
    pub fn still(&self, allowed: Allowed) -> bool {
        self.dir().is_none_or(|d| {
            !self.may(d)
                || if d == Dir::Right {
                    allowed.right
                } else {
                    allowed.left
                }
        })
    }

    /// More movement.
    pub fn moved(&mut self, dx: f32, dy: f32) -> Step {
        if self.dead {
            return Step::Ignored;
        }
        self.dx += dx;
        self.dy += dy;
        if !self.engaged {
            let (ax, ay) = (self.dx.abs(), self.dy.abs());
            if ay > CAPTURE && ay * 2. >= ax {
                // The list scrolls: this is not a swipe.
                self.dead = true;
                return Step::Ignored;
            }
            if ax > CAPTURE && ax > 2. * ay {
                self.engaged = true;
            } else {
                return Step::Ignored;
            }
        }
        let past =
            self.dir().is_some_and(|d| self.may(d)) && self.offset().abs() >= self.threshold();
        let crossed = past && !self.armed;
        self.armed = past;
        if crossed { Step::Armed } else { Step::Moved }
    }

    /// More movement, at `now` (any clock that only goes on).
    pub fn moved_at(&mut self, dx: f32, dy: f32, now: Duration) -> Step {
        self.recent.push_back((now, dx));
        self.forget(now);
        self.moved(dx, dy)
    }

    fn forget(&mut self, now: Duration) {
        while self
            .recent
            .front()
            .is_some_and(|(t, _)| now.saturating_sub(*t) > RECENT)
        {
            self.recent.pop_front();
        }
    }

    /// The sideways speed at `now`, pt/s (positive to the right).
    pub fn speed(&mut self, now: Duration) -> f32 {
        self.forget(now);
        let (Some((first, _)), Some((last, _))) = (self.recent.front(), self.recent.back()) else {
            return 0.;
        };
        // From the first movement to the last, not to the release: a late frame between them is not the finger's rest
        // (a real one empties the window). The first movement took about a frame before its time.
        let span = last.saturating_sub(*first).as_secs_f32() + 0.016;
        self.recent.iter().map(|(_, d)| d).sum::<f32>() / span
    }

    /// The finger lifted at `now`: where the card goes and how fast, or None: it springs back.
    pub fn released_at(&mut self, now: Duration) -> Option<(Dir, f32)> {
        if self.dead || !self.engaged {
            return None;
        }
        let v = self.speed(now);
        let dir = self.dir().filter(|d| self.may(*d))?;
        let along = if dir == Dir::Right { v } else { -v };
        let goes = if along <= -FLING {
            false
        } else {
            self.armed || (along >= FLING && self.dx.abs() >= FLING_MIN)
        };
        goes.then_some((dir, along.max(0.)))
    }

    /// The finger lifted: the action, when the card was past the threshold in an allowed direction.
    pub fn released(&self) -> Option<Dir> {
        if self.dead || !self.armed {
            return None;
        }
        self.dir().filter(|d| self.may(*d))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: Allowed = Allowed {
        right: true,
        left: true,
    };

    #[test]
    fn a_short_or_slanted_move_is_not_a_swipe() {
        let mut g = Gesture::start(1, 358., BOTH, 10., 0., false, false);
        assert_eq!(g.offset(), 0.);
        assert_eq!(
            g.moved(10., 0.),
            Step::Ignored,
            "20 pt: still under the capture distance"
        );
        assert!(!g.engaged());
        // 30 across but 20 down: not clearly sideways, and then the list scrolls.
        let mut v = Gesture::start(1, 358., BOTH, 30., 20., false, false);
        assert!(!v.engaged());
        v.moved(0., 20.);
        assert_eq!(
            v.moved(80., 0.),
            Step::Ignored,
            "dead once the list scrolls"
        );
        assert_eq!(v.released(), None);
    }

    #[test]
    fn the_threshold_is_96_or_40_percent() {
        let g = Gesture::start(1, 358., BOTH, 0., 0., false, false);
        assert_eq!(g.threshold(), 96.);
        let narrow = Gesture::start(1, 200., BOTH, 0., 0., false, false);
        assert_eq!(narrow.threshold(), 80.);
    }

    #[test]
    fn crossing_the_threshold_ticks_once_and_confirms_on_release() {
        let mut g = Gesture::start(7, 358., BOTH, 30., 0., false, false);
        assert!(g.engaged());
        assert_eq!(g.offset(), 30.);
        assert_eq!(g.moved(40., 0.), Step::Moved);
        assert_eq!(g.moved(30., 0.), Step::Armed, "100 ≥ 96");
        assert_eq!(g.moved(20., 0.), Step::Moved, "no second tick");
        assert_eq!(g.released(), Some(Dir::Right));
        // Back under the threshold before lifting: nothing happens, the card springs back.
        assert_eq!(g.moved(-60., 0.), Step::Moved);
        assert_eq!(g.released(), None);
        assert_eq!(g.moved(60., 0.), Step::Armed, "crossing again ticks again");
    }

    #[test]
    fn left_is_not_food_and_a_forbidden_way_only_resists() {
        let mut g = Gesture::start(3, 358., BOTH, -30., 0., false, false);
        g.moved(-80., 0.);
        assert_eq!(g.released(), Some(Dir::Left));
        let only_left = Allowed {
            right: false,
            left: true,
        };
        let mut r = Gesture::start(3, 358., only_left, 30., 0., false, false);
        assert_eq!(r.moved(170., 0.), Step::Moved);
        assert_eq!(r.offset(), 24., "resistance is capped");
        assert_eq!(
            r.released(),
            None,
            "a READY-less card is never confirmed by a swipe"
        );
    }

    #[test]
    fn a_short_flick_survives_a_late_frame() {
        let ms = Duration::from_millis;
        // 80 pt in three movements, the release handled 60 ms after the last one.
        let mut g = Gesture::start(1, 358., BOTH, 26., 0., false, false).at(ms(0));
        g.moved_at(28., 0., ms(30));
        g.moved_at(26., 0., ms(62));
        assert!(matches!(g.released_at(ms(122)), Some((Dir::Right, v)) if v > FLING));
    }

    #[test]
    fn a_card_that_may_not_go_there_any_more_is_told() {
        let mut g = Gesture::start(1, 358., BOTH, 60., 0., false, false);
        g.moved(60., 0.);
        assert!(g.still(BOTH));
        assert!(g.still(Allowed {
            right: true,
            left: false
        }));
        assert!(!g.still(Allowed {
            right: false,
            left: true
        }));
    }

    #[test]
    fn a_fling_decides_by_its_speed() {
        let ms = Duration::from_millis;
        // 60 pt in 48 ms: short of the threshold, but thrown.
        let throw = |rest: u64| {
            let mut g = Gesture::start(1, 350., BOTH, 9., 0., false, false);
            g.moved_at(20., 0., ms(16));
            g.moved_at(20., 0., ms(32));
            g.moved_at(20., 0., ms(48));
            g.released_at(ms(48 + rest))
        };
        let (dir, v) = throw(8).expect("thrown to the right");
        assert_eq!(dir, Dir::Right);
        assert!(v > FLING, "{v}");
        assert_eq!(throw(200), None, "the finger rested: no fling");
        // Past the threshold and at rest: goes; thrown back: stays.
        let mut g = Gesture::start(1, 350., BOTH, -30., 0., false, false);
        g.moved_at(-90., 0., ms(16));
        assert_eq!(g.clone().released_at(ms(300)), Some((Dir::Left, 0.)));
        g.moved_at(10., 0., ms(216));
        g.moved_at(12., 0., ms(224));
        assert!(g.armed(), "98 of 96 left");
        assert_eq!(g.released_at(ms(226)), None);
        // Fast where it may not go: nothing.
        let left = Allowed {
            right: false,
            left: true,
        };
        let mut r = Gesture::start(1, 350., left, 30., 0., false, false);
        r.moved_at(60., 0., ms(16));
        assert_eq!(r.released_at(ms(20)), None);
    }

    #[test]
    fn no_swipe_while_the_list_moves_or_on_a_caught_fling() {
        let mut g = Gesture::start(1, 358., BOTH, 40., 0., true, false);
        assert_eq!(g.moved(100., 0.), Step::Ignored);
        assert_eq!(g.released(), None);
        let mut c = Gesture::start(1, 358., BOTH, 0., 0., false, true);
        assert_eq!(c.moved(120., 0.), Step::Ignored);
        let none = Gesture::start(1, 358., Allowed::default(), 120., 0., false, false);
        assert_eq!(none.released(), None);
    }
}
