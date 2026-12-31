//! What the plate's ring shows and where (DESIGN.md §9.14), without drawing it: one segment per meal in time order,
//! the open drafts after them, the bank's bite (or gift) at the end. Everything is in shares of a turn, clockwise
//! from 12 o'clock.
//!
//! The full turn is the base norm, or the effective target when the bank added. When what was eaten together with
//! the drafts is more than that, the whole of it becomes the turn (nothing is ever cut off) and a tick marks where
//! the target ends.

use crate::model::day::{Key, Plate, PlateState, Slice, SliceKind};

/// Lengths along the middle of the ring, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measure {
    /// The whole turn.
    pub turn: f32,
    /// Between two segments.
    pub gap: f32,
    /// The shortest visible segment.
    pub min: f32,
    /// A segment at least this long carries its photo.
    pub bead: f32,
}

/// A segment as it is drawn: from `a0` to `a1` (the gaps are already outside).
#[derive(Clone, Debug, PartialEq)]
pub struct Seg {
    pub kind: SliceKind,
    /// Indices into the slices: one, or a run of tiny ones drawn as one.
    pub members: Vec<usize>,
    pub key: Key,
    pub a0: f32,
    pub a1: f32,
    /// Its photo lies on it.
    pub bead: bool,
}

impl Seg {
    pub fn mid(&self) -> f32 {
        (self.a0 + self.a1) / 2.
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ring {
    pub segs: Vec<Seg>,
    /// What the bank took and nothing has eaten into yet.
    pub bite: Option<(f32, f32)>,
    /// What the bank added and is not eaten yet.
    pub gift: Option<(f32, f32)>,
    /// Where the target ends, when it is not the end of the turn: past it the segments are «перебор».
    pub target: Option<f32>,
    /// Where the base norm ends, when the bank added.
    pub base: Option<f32>,
}

/// What lies under a tap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Seg(usize),
    Bank,
    Nothing,
}

impl Ring {
    /// Lays out `slices` (the meals, then the drafts) on the ring of `plate`. The meals together take what the plate
    /// says was eaten, whatever their own sum is.
    pub fn new(plate: Plate, slices: &[Slice], m: Measure) -> Ring {
        let no_target = plate.state() == PlateState::NoTargets;
        let sum = |k: SliceKind| -> f32 {
            slices
                .iter()
                .filter(|s| s.kind == k)
                .map(|s| s.kcal.max(0) as f32)
                .sum()
        };
        let eaten = plate.eaten.max(0) as f32;
        let (meals, drafts) = (sum(SliceKind::Meal), sum(SliceKind::Draft));
        // Meals that do not say what they were (a day read without them): one segment nobody can open.
        let nameless = eaten > 0. && meals <= 0.;
        let used = eaten + drafts;
        let rim = if no_target { 0. } else { plate.rim() as f32 };
        let full = rim.max(used).max(1.);
        let per_kcal = m.turn / full;
        let scale = if meals > 0. { eaten / meals } else { 0. };

        struct Group {
            kind: SliceKind,
            members: Vec<usize>,
            len: f32,
            tiny: bool,
        }
        let tiny = m.gap + m.min;
        let mut groups: Vec<Group> = vec![];
        if nameless {
            groups.push(Group {
                kind: SliceKind::Meal,
                members: vec![],
                len: eaten * per_kcal,
                tiny: false,
            });
        }
        for kind in [SliceKind::Meal, SliceKind::Draft] {
            for (i, s) in slices.iter().enumerate().filter(|(_, s)| s.kind == kind) {
                let k = if kind == SliceKind::Meal { scale } else { 1. };
                let len = s.kcal.max(0) as f32 * k * per_kcal;
                if len <= 0. {
                    continue;
                }
                let small = len < tiny;
                match groups.last_mut() {
                    Some(g) if small && g.tiny && g.kind == kind => {
                        g.members.push(i);
                        g.len += len;
                    }
                    _ => groups.push(Group {
                        kind,
                        members: vec![i],
                        len,
                        tiny: small,
                    }),
                }
            }
        }
        // A tiny segment still shows: the long ones give it the room, so that the end stays where it is.
        let need: f32 = groups.iter().map(|g| (tiny - g.len).max(0.)).sum();
        let rich: f32 = groups
            .iter()
            .filter(|g| g.len > 3. * tiny)
            .map(|g| g.len)
            .sum();
        let give = if rich > 0. {
            (need / rich).min(0.5)
        } else {
            0.
        };
        let mut at = 0.;
        let mut segs = vec![];
        for g in groups {
            let len = if g.len > 3. * tiny {
                g.len * (1. - give)
            } else {
                g.len.max(tiny)
            };
            let (from, to) = (at + m.gap / 2., at + len - m.gap / 2.);
            at += len;
            let one = (g.members.len() == 1).then(|| &slices[g.members[0]]);
            segs.push(Seg {
                kind: g.kind,
                key: g.members.first().map_or(Key::Meal(0), |&i| slices[i].key),
                bead: g.kind == SliceKind::Meal
                    && to - from >= m.bead
                    && one.is_some_and(|s| s.photo.is_some()),
                members: g.members,
                a0: from / m.turn,
                a1: (to / m.turn).min(1.),
            });
        }
        let end = at / m.turn;
        let mut ring = Ring {
            segs,
            ..Default::default()
        };
        if no_target {
            return ring;
        }
        let share = |kcal: i64| kcal as f32 / full;
        // The bank's part from where the food ends; a small one keeps a visible length.
        let part = |from: i64, to: i64| {
            let (from, to) = (share(from).max(end), share(to));
            let (gap, min) = (m.gap / m.turn, m.min / m.turn);
            let from = from.min(to - gap - min).max(end);
            (to - from > gap + min * 0.5).then_some((from + gap / 2., to - gap / 2.))
        };
        if plate.effective < plate.base {
            ring.bite = part(plate.effective, plate.base);
        } else if plate.effective > plate.base {
            ring.gift = part(plate.base, plate.effective);
            ring.base = Some(share(plate.base));
        }
        if used > plate.effective as f32 {
            ring.target = Some(share(plate.effective));
        }
        ring
    }

    /// The segment at the share `at` of a turn; `near` is how far (in shares) a short one can still be caught.
    pub fn hit(&self, at: f32, near: f32) -> Hit {
        let off = |a0: f32, a1: f32| {
            // The turn closes on itself: 0,99 is next to 0,01.
            [at - 1., at, at + 1.]
                .into_iter()
                .map(|x| (a0 - x).max(x - a1).max(0.))
                .fold(f32::MAX, f32::min)
        };
        let short = |a0: f32, a1: f32| a1 - a0 < 2. * near;
        let mut best: Option<(f32, Hit)> = None;
        let mut take = |a0: f32, a1: f32, h: Hit| {
            let d = off(a0, a1);
            if d > near {
                return;
            }
            // Inside a short segment, or right next to it: the finger meant it, not its long neighbour.
            let score = if d == 0. {
                if short(a0, a1) { -2. } else { 0. }
            } else if short(a0, a1) && d < near / 2. {
                -1. + d
            } else {
                1. + d
            };
            if best.is_none_or(|(s, _)| score < s) {
                best = Some((score, h));
            }
        };
        for (i, s) in self.segs.iter().enumerate() {
            if !s.members.is_empty() {
                take(s.a0, s.a1, Hit::Seg(i));
            }
        }
        for (a0, a1) in self.bite.iter().chain(&self.gift) {
            take(*a0, *a1, Hit::Bank);
        }
        best.map_or(Hit::Nothing, |b| b.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: Measure = Measure {
        turn: 650.,
        gap: 4.,
        min: 4.,
        bead: 54.,
    };

    fn plate(base: i64, effective: i64, eaten: i64) -> Plate {
        Plate {
            base,
            effective,
            eaten,
        }
    }

    fn slice(id: i64, kcal: i64, kind: SliceKind) -> Slice {
        Slice {
            key: if kind == SliceKind::Meal {
                Key::Meal(id)
            } else {
                Key::Draft(id)
            },
            kind,
            kcal,
            approximate: false,
            title: format!("m{id}"),
            sub: String::new(),
            photo: Some("p".into()),
            open: None,
        }
    }

    fn meals(k: &[i64]) -> Vec<Slice> {
        k.iter()
            .enumerate()
            .map(|(i, k)| slice(i as i64 + 1, *k, SliceKind::Meal))
            .collect()
    }

    fn ordered(r: &Ring) {
        let mut last = 0.;
        for s in &r.segs {
            assert!(s.a0 >= last && s.a1 > s.a0 && s.a1 <= 1.0001, "{r:?}");
            last = s.a1;
        }
        if let Some((a, b)) = r.bite.or(r.gift) {
            assert!(a >= last && b > a && b <= 1., "{r:?}");
        }
    }

    #[test]
    fn a_segment_per_meal_in_order_and_the_bite_at_the_end() {
        let mut s = meals(&[430, 120, 517]);
        s.push(slice(103, 290, SliceKind::Draft));
        let r = Ring::new(plate(2100, 1972, 1067), &s, M);
        ordered(&r);
        assert_eq!(r.segs.len(), 4);
        assert_eq!(
            r.segs.iter().map(|s| s.bead).collect::<Vec<_>>(),
            [true, false, true, false],
            "a cappuccino is too short for its photo, a draft has none yet"
        );
        assert!((r.segs[2].a1 - (1067. / 2100. - 2. / 650.)).abs() < 1e-4);
        let (a, b) = r.bite.unwrap();
        assert!((a - (1972. / 2100. + 2. / 650.)).abs() < 1e-4 && b < 1.);
        assert_eq!((r.target, r.base, r.gift), (None, None, None));
    }

    #[test]
    fn tiny_meals_share_a_segment_and_stay_visible() {
        let r = Ring::new(plate(2000, 2000, 1012), &meals(&[500, 3, 4, 5, 500]), M);
        ordered(&r);
        assert_eq!(r.segs.len(), 3);
        assert_eq!(r.segs[1].members, vec![1, 2, 3]);
        assert!((r.segs[1].a1 - r.segs[1].a0) * M.turn >= M.min - 0.01);
        // The end does not move for it.
        let end = r.segs[2].a1 * M.turn + M.gap / 2.;
        assert!((end - 1012. / 2000. * M.turn).abs() < 0.5, "{end}");
    }

    #[test]
    fn a_dozen_meals_fit() {
        let k = [90, 160, 40, 210, 120, 15, 12, 180, 330, 95, 60, 240];
        let eaten = k.iter().sum();
        let r = Ring::new(plate(2100, 2100, eaten), &meals(&k), M);
        ordered(&r);
        assert_eq!(
            r.segs.iter().map(|s| s.members.len()).sum::<usize>(),
            k.len()
        );
    }

    #[test]
    fn over_the_target_everything_is_the_turn() {
        let r = Ring::new(plate(2100, 1972, 2700), &meals(&[1200, 1500]), M);
        ordered(&r);
        assert_eq!(r.bite, None, "eaten");
        assert!((r.target.unwrap() - 1972. / 2700.).abs() < 1e-4);
        // Into the bank's share, but within the norm: the turn is the norm, what is left of the bite shows.
        let r = Ring::new(plate(2100, 1900, 1950), &meals(&[1950]), M);
        assert!((r.target.unwrap() - 1900. / 2100.).abs() < 1e-4);
        assert!(r.bite.is_some());
    }

    #[test]
    fn drafts_over_the_ring_are_all_there() {
        let mut s = meals(&[1067]);
        s.extend([700, 700, 700].map(|k| slice(k, k, SliceKind::Draft)));
        let r = Ring::new(plate(2100, 1972, 1067), &s, M);
        ordered(&r);
        assert_eq!(r.segs.len(), 4);
        assert!(r.segs[3].a1 > 0.99);
        assert!((r.target.unwrap() - 1972. / 3167.).abs() < 1e-4);
    }

    #[test]
    fn the_bank_may_give() {
        let r = Ring::new(plate(2100, 2240, 1200), &meals(&[1200]), M);
        ordered(&r);
        assert_eq!(r.bite, None);
        let (a, b) = r.gift.unwrap();
        assert!(a > 2100. / 2240. && b < 1.);
        assert!((r.base.unwrap() - 2100. / 2240.).abs() < 1e-4);
    }

    #[test]
    fn days_without_a_target_or_with_a_zero_one() {
        let r = Ring::new(plate(0, 0, 900), &meals(&[300, 600]), M);
        ordered(&r);
        assert_eq!(r.segs.len(), 2);
        assert!(r.segs[1].a1 > 0.99, "the day's meals are the turn");
        assert_eq!((r.bite, r.gift, r.target), (None, None, None));
        // The bank took all of it.
        let r = Ring::new(plate(2100, 0, 0), &[], M);
        assert!(r.segs.is_empty() && r.bite.is_some_and(|(a, b)| b - a > 0.98));
        let r = Ring::new(plate(2100, 0, 300), &meals(&[300]), M);
        ordered(&r);
        assert_eq!(r.target, Some(0.));
        assert_eq!(Ring::new(plate(0, 0, 0), &[], M), Ring::default());
    }

    #[test]
    fn a_day_without_its_meals_is_one_segment() {
        let r = Ring::new(plate(2100, 2100, 800), &[], M);
        assert_eq!(r.segs.len(), 1);
        assert!(r.segs[0].members.is_empty());
        assert_eq!(r.hit(0.1, 0.02), Hit::Nothing);
    }

    #[test]
    fn a_tap_finds_the_segment_and_favours_a_short_one() {
        let r = Ring::new(plate(2000, 1800, 1020), &meals(&[500, 20, 500]), M);
        let near = 12. / 650.;
        assert_eq!(r.hit(0.1, near), Hit::Seg(0));
        assert_eq!(r.hit(r.segs[1].mid(), near), Hit::Seg(1));
        assert_eq!(r.hit(r.segs[1].a1 + 5. / 650., near), Hit::Seg(1));
        assert_eq!(r.hit(0.4, near), Hit::Seg(2));
        assert_eq!(r.hit(0.7, near), Hit::Nothing, "the empty track");
        assert_eq!(r.hit(0.95, near), Hit::Bank);
        assert_eq!(r.hit(0.999, near), Hit::Bank);
    }
}
