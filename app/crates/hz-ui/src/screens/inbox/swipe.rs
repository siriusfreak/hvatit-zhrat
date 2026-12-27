//! Swipes on a draft card (DESIGN.md §9.12 «Свайп», §7): right = «Подтвердить» (only where the card can be
//! confirmed), left = «Не еда». The threshold is 96 pt or 40 % of the card's width, whichever comes first; the
//! card follows the finger only once the movement is clearly sideways (|dx| > 2·|dy|) and longer than 24 pt; no
//! swipe starts while the list still moves. Crossing the threshold ticks the haptic once; releasing before it
//! springs the card back. The buttons stay: a swipe is an accelerator, not the only way.
//!
//! gpui turns a pan into scroll events (`ScrollEvent`, touch phases); a horizontal pan arrives with its axis
//! already locked. [`Gesture`] is the state machine over those events, free of gpui so it can be tested.

use std::time::Duration;

/// The movement before a card starts to follow the finger.
pub const CAPTURE: f32 = 24.;
/// The threshold in points…
pub const THRESHOLD: f32 = 96.;
/// …or this share of the card's width, whichever is less.
pub const THRESHOLD_SHARE: f32 = 0.4;
/// The list scrolled this recently: it still moves, no swipe starts.
pub const LIST_SETTLE: Duration = Duration::from_millis(120);
/// How far a card gives in a direction it cannot go (a hint of resistance, not an action).
const RESIST: f32 = 0.15;
const RESIST_MAX: f32 = 24.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// «Подтвердить».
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
