//! The data of «Графики» (DESIGN.md §9.20, S25–S26): calories by day against the bank-adjusted target, and the
//! weight estimate with its ±10 % band against the weigh-ins.

/// How a day's bar is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarState {
    /// A finished day that counts.
    Counted,
    /// Less than half of the norm (`BAR_STATE_PARTIAL`): an outline, not in the count.
    Partial,
    /// Nothing logged: a dash on the baseline.
    Empty,
    /// Not finished yet: a dashed outline.
    Today,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DayBar {
    /// «пт, 25 дек» (tooltip, table).
    pub label: String,
    pub eaten: i64,
    /// The target with the bank that day.
    pub target: i64,
    pub state: BarState,
}

impl DayBar {
    /// What the table twin says about the day: «перебор 600», «в норме», «не всё записано», «без записей».
    pub fn verdict(&self) -> (String, crate::model::Light) {
        use crate::model::Light;
        match self.state {
            BarState::Empty => (t!("без записей", "no entries").into(), Light::Warn),
            BarState::Partial => (t!("не всё записано", "not all logged").into(), Light::Warn),
            BarState::Today => (t!("сегодня", "today").into(), Light::Good),
            BarState::Counted if self.eaten > self.target => {
                let over = self.eaten - self.target;
                let light = if (self.eaten as f64) <= self.target as f64 * 1.1 {
                    Light::Warn
                } else {
                    Light::Bad
                };
                (tf!("перебор {}", "{} over", crate::fmt::int(over)), light)
            }
            BarState::Counted => (t!("в норме", "within target").into(), Light::Good),
        }
    }
}

/// Calories by day.
#[derive(Clone, Debug, PartialEq)]
pub struct CaloriesChart {
    pub days: Vec<DayBar>,
    /// Maintenance (расход), the dotted line.
    pub maintenance: i64,
    /// The base norm (a gutter label).
    pub norm: i64,
    /// x labels under the plot: (day index, «27 ноя»).
    pub ticks: Vec<(usize, String)>,
}

impl CaloriesChart {
    /// The top of the value axis: the largest value, target or maintenance with 7 % headroom, rounded up to a
    /// hundred (2 900 for a month whose largest day is 2 700).
    pub fn y_max(&self) -> f64 {
        let m = self
            .days
            .iter()
            .map(|d| d.eaten.max(d.target))
            .max()
            .unwrap_or(0)
            .max(self.maintenance);
        ((m as f64 * 1.07 / 100.).ceil() * 100.).max(100.)
    }

    /// «Не в счёте: 2 дня без записей и 1 неполный».
    pub fn not_counted(&self) -> Option<String> {
        let empty = self
            .days
            .iter()
            .filter(|d| d.state == BarState::Empty)
            .count() as i64;
        let partial = self
            .days
            .iter()
            .filter(|d| d.state == BarState::Partial)
            .count() as i64;
        let mut parts = vec![];
        if empty > 0 {
            parts.push(tf!(
                "{} без записей",
                "{} with no entries",
                crate::fmt::count(empty, crate::fmt::words::DAYS)
            ));
        }
        if partial > 0 {
            parts.push(format!(
                "{} {}",
                crate::fmt::int(partial),
                crate::fmt::plural(
                    partial,
                    crate::fmt::forms(
                        ["неполный", "неполных", "неполных"],
                        ["partial one", "partial ones"],
                    ),
                )
            ));
        }
        (!parts.is_empty()).then(|| {
            tf!(
                "Не в счёте: {}",
                "Not counted: {}",
                parts.join(t!(" и ", " and "))
            )
        })
    }
}

/// The weight estimate.
#[derive(Clone, Debug, PartialEq)]
pub struct WeightChart {
    /// The cumulative estimate per day (`Bar.cum_kg` + the first weigh-in), kg.
    pub estimate: Vec<f64>,
    /// ± spread of the estimate per day (10 % of maintenance accumulated), kg.
    pub spread: Vec<f64>,
    /// (day index, kg) weigh-ins.
    pub weigh_ins: Vec<(usize, f64)>,
    /// y labels («86 кг», «85 кг», «84 кг»).
    pub y_ticks: Vec<f64>,
    pub ticks: Vec<(usize, String)>,
}

impl WeightChart {
    /// The value axis: from the lowest point (band, weigh-ins, ticks) to the highest + 0,2 kg of headroom, so
    /// every tick sits inside the plot (the board's month: 83,4–86,2 for the ticks 84 / 85 / 86).
    pub fn y_range(&self) -> (f64, f64) {
        let ticks = self.y_ticks.iter().copied();
        let lo = self
            .estimate
            .iter()
            .zip(&self.spread)
            .map(|(e, s)| e - s)
            .chain(self.weigh_ins.iter().map(|w| w.1))
            .chain(ticks.clone())
            .fold(f64::MAX, f64::min);
        let hi = self
            .estimate
            .iter()
            .zip(&self.spread)
            .map(|(e, s)| e + s)
            .chain(self.weigh_ins.iter().map(|w| w.1))
            .chain(ticks)
            .fold(f64::MIN, f64::max);
        if lo > hi {
            (0., 1.)
        } else {
            ((lo * 10.).round() / 10., hi + 0.2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(eaten: i64, state: BarState) -> DayBar {
        DayBar {
            label: "пт, 25 дек".into(),
            eaten,
            target: 2100,
            state,
        }
    }

    #[test]
    fn verdicts_and_the_not_counted_line() {
        assert_eq!(bar(2700, BarState::Counted).verdict().0, "перебор 600");
        assert_eq!(bar(1960, BarState::Counted).verdict().0, "в норме");
        let chart = CaloriesChart {
            days: vec![
                bar(0, BarState::Empty),
                bar(0, BarState::Empty),
                bar(820, BarState::Partial),
                bar(1067, BarState::Today),
            ],
            maintenance: 2471,
            norm: 2100,
            ticks: vec![],
        };
        assert_eq!(
            chart.not_counted().as_deref(),
            Some("Не в счёте: 2\u{00A0}дня без записей и 1 неполный")
        );
        assert!(chart.y_max() > 2471.);
    }
}
