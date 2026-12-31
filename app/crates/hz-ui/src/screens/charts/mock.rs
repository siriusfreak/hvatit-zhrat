//! Reports of the mock: the month is the design's (`tools/data.py` MONTH, the same rows as
//! [`crate::mock::MONTH`]: avg 2 061 against maintenance 2 471, deficit 10 666 over 26 counted days → −1,4 kg
//! ±0,8, the scales −1,5 kg); the week is its last seven days; three months, half a year and a year are weekly
//! bars drawn from a fixed seed around the same habits, so the period switch has something to show.

use gpui::App;
use jiff::{Span, civil::Date};

use super::{
    model::{Period, Report, fit_ticks, weight_ticks},
    store::Section,
};
use crate::{
    fmt,
    mock::{MAINTENANCE, MONTH, Moment, NORM, TODAY, WEIGH_INS, calories_month, weight_month},
    model::charts::{BarState, CaloriesChart, DayBar, WeightChart},
    shell::routes::ScreenId,
    stores::{Intent, Stores, WeakStores},
};

const KCAL_PER_KG: f64 = 7700.;
/// The plot of the calories chart (326 − the 40 gutter).
const PLOT_W: f32 = 286.;

fn day(i: i64) -> Date {
    // MONTH starts on 27 November.
    jiff::civil::date(2026, 11, 27)
        .checked_add(Span::new().days(i))
        .unwrap_or(TODAY)
}

/// One bar's days: counted ones (with the bar's average), days without entries, days below half the norm.
#[derive(Clone, Copy)]
struct Days {
    counted: u32,
    missing: u32,
    partial: u32,
}

fn build(
    period: Period,
    from: Date,
    calories: CaloriesChart,
    days: &[Days],
    weight: WeightChart,
    weigh_ins: Vec<(Date, f64)>,
) -> Report {
    let (mut counted, mut sum, mut balance, mut missing, mut partial) = (0u32, 0., 0., 0, 0);
    for (bar, d) in calories.days.iter().zip(days) {
        missing += d.missing;
        partial += d.partial;
        if bar.state == BarState::Counted {
            counted += d.counted;
            sum += (bar.eaten * d.counted as i64) as f64;
            balance += ((bar.eaten - MAINTENANCE) * d.counted as i64) as f64;
        }
    }
    let estimate_now = weight.estimate.last().copied();
    Report {
        period,
        from,
        to: TODAY,
        maintenance: MAINTENANCE,
        norm: NORM,
        avg: if counted > 0 {
            (sum / counted as f64).round() as i64
        } else {
            0
        },
        counted,
        missing,
        partial,
        burn: 0,
        balance: balance.round() as i64,
        kg: balance / KCAL_PER_KG,
        kg_spread: 0.1 * MAINTENANCE as f64 * counted as f64 / KCAL_PER_KG,
        calories,
        weight: Some(weight),
        weigh_ins,
        estimate_now,
    }
}

/// The days of a daily bar.
fn daily(state: BarState) -> Days {
    let (counted, missing, partial) = match state {
        BarState::Counted => (1, 0, 0),
        BarState::Empty => (0, 1, 0),
        BarState::Partial => (0, 0, 1),
        BarState::Today => (0, 0, 0),
    };
    Days {
        counted,
        missing,
        partial,
    }
}

/// The design's month.
pub fn month() -> Report {
    let weigh_ins = WEIGH_INS
        .iter()
        .map(|&(i, kg)| (day(i as i64), kg))
        .collect();
    let days: Vec<Days> = MONTH.iter().map(|d| daily(d.4)).collect();
    build(
        Period::Month,
        day(0),
        calories_month(),
        &days,
        weight_month(),
        weigh_ins,
    )
}

/// The lowest and highest point of a weight chart (band and weigh-ins).
fn bounds(estimate: &[f64], spread: &[f64], weigh_ins: &[(usize, f64)]) -> (f64, f64) {
    estimate
        .iter()
        .zip(spread)
        .flat_map(|(e, s)| [e - s, e + s])
        .chain(weigh_ins.iter().map(|w| w.1))
        .fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)))
}

/// The last seven days of the month.
pub fn week() -> Report {
    let m = calories_month();
    let w = weight_month();
    let start = m.days.len() - 7;
    let calories = CaloriesChart {
        days: m.days[start..].to_vec(),
        maintenance: m.maintenance,
        norm: m.norm,
        ticks: vec![
            (0, fmt::date_short(day(start as i64))),
            (3, fmt::date_short(day(start as i64 + 3))),
            (6, t!("сегодня", "today").into()),
        ],
    };
    let days: Vec<Days> = MONTH[start..].iter().map(|d| daily(d.4)).collect();
    let counted = days.iter().map(|d| d.counted).sum::<u32>() as f64;
    let estimate = w.estimate[start..].to_vec();
    let weigh_ins_idx: Vec<(usize, f64)> = WEIGH_INS
        .iter()
        .filter(|w| w.0 >= start)
        .map(|&(i, kg)| (i - start, kg))
        .collect();
    let spread: Vec<f64> = (0..7)
        .map(|i| 0.1 * MAINTENANCE as f64 * counted / KCAL_PER_KG * (i as f64 + 1.) / 7.)
        .collect();
    let (lo, hi) = bounds(&estimate, &spread, &weigh_ins_idx);
    let weight = WeightChart {
        estimate,
        spread,
        weigh_ins: weigh_ins_idx,
        y_ticks: weight_ticks(lo, hi),
        ticks: vec![
            (0, fmt::date_short(day(start as i64))),
            (6, t!("сегодня", "today").into()),
        ],
    };
    let weigh_ins = WEIGH_INS
        .iter()
        .filter(|w| w.0 >= start)
        .map(|&(i, kg)| (day(i as i64), kg))
        .collect();
    build(
        Period::Week,
        day(start as i64),
        calories,
        &days,
        weight,
        weigh_ins,
    )
}

/// A small deterministic generator (the design's mock is fixed, never random at run time).
struct Seed(u64);

impl Seed {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as f64) / ((1u64 << 31) as f64)
    }
}

/// The span of week `k` of `weeks`, the last one ending today.
fn week_span(k: usize, weeks: usize) -> (Date, Date) {
    let to = TODAY
        .checked_sub(Span::new().days(7 * (weeks - 1 - k) as i64))
        .unwrap_or(TODAY);
    (to.checked_sub(Span::new().days(6)).unwrap_or(to), to)
}

/// `weeks` weekly bars ending with the current one (20–26 December).
pub fn weekly(period: Period, weeks: usize) -> Report {
    let mut rng = Seed(weeks as u64 * 7919);
    let mut bars = vec![];
    let mut days = vec![];
    for k in 0..weeks {
        let (from, to) = week_span(k, weeks);
        let r = rng.next();
        let (state, d) = if k + 1 == weeks {
            let d = Days {
                counted: 6,
                missing: 0,
                partial: 0,
            };
            (BarState::Today, d)
        } else if weeks > 20 && k == weeks / 3 {
            // A holiday week without entries.
            let d = Days {
                counted: 0,
                missing: 7,
                partial: 0,
            };
            (BarState::Empty, d)
        } else {
            // Now and then a day without entries, or one logged only in part.
            let missing = u32::from(r > 0.8);
            let partial = u32::from(r < 0.08);
            let d = Days {
                counted: 7 - missing - partial,
                missing,
                partial,
            };
            (BarState::Counted, d)
        };
        let eaten = match state {
            BarState::Empty => 0,
            BarState::Today => 2010,
            _ => ((2300. + rng.next() * 300. - 180.) / 10.).round() as i64 * 10,
        };
        let label = if from.month() == to.month() {
            let (d0, d1, m) = (from.day(), to.day(), fmt::month_short(to.month()));
            tf!("{d0}–{d1}{}{m}", "{m}{}{d0}–{d1}", fmt::NBSP)
        } else {
            format!("{} — {}", fmt::date_short(from), fmt::date_short(to))
        };
        bars.push(DayBar {
            label,
            eaten,
            target: NORM - if (k * 7) % 5 == 2 { 140 } else { 0 },
            state,
        });
        days.push(d);
    }
    // Labels under the weeks a month begins in, at most four, «сегодня» at the end.
    let starts: Vec<(usize, String)> = (0..weeks)
        .filter_map(|k| {
            let (from, to) = week_span(k, weeks);
            (from.month() != to.month() || from.day() == 1)
                .then(|| (k, hz_core::format::month_short(to.month()).to_string()))
        })
        .collect();
    let every = starts.len().div_ceil(4).max(1);
    let mut wanted: Vec<(usize, String)> = starts.into_iter().step_by(every).collect();
    wanted.push((weeks - 1, t!("сегодня", "today").into()));
    let ticks = fit_ticks(wanted, weeks, PLOT_W);
    let calories = CaloriesChart {
        days: bars.clone(),
        maintenance: MAINTENANCE,
        norm: NORM,
        ticks: ticks.clone(),
    };
    // The estimate: the cumulative balance per week, ending at the month's last weigh-in.
    let mut cum = 0.;
    let mut estimate = vec![];
    for (b, d) in bars.iter().zip(&days) {
        if b.state == BarState::Counted {
            cum += ((b.eaten - MAINTENANCE) * d.counted as i64) as f64 / KCAL_PER_KG;
        }
        estimate.push(cum);
    }
    let start_kg = 84.1 - cum;
    let estimate: Vec<f64> = estimate.iter().map(|e| start_kg + e).collect();
    let mut acc = 0u32;
    let spread: Vec<f64> = days
        .iter()
        .map(|d| {
            acc += d.counted;
            0.1 * MAINTENANCE as f64 * acc as f64 / KCAL_PER_KG
        })
        .collect();
    let weigh_ins_idx: Vec<(usize, f64)> = (0..weeks)
        .step_by(2)
        .map(|i| {
            let kg = estimate[i] + (rng.next() - 0.5) * 0.6;
            (i, (kg * 10.).round() / 10.)
        })
        .collect();
    let (lo, hi) = bounds(&estimate, &spread, &weigh_ins_idx);
    let weight = WeightChart {
        estimate,
        spread,
        weigh_ins: weigh_ins_idx.clone(),
        y_ticks: weight_ticks(lo, hi),
        ticks: vec![ticks[0].clone(), (weeks - 1, t!("сегодня", "today").into())],
    };
    let weigh_ins = weigh_ins_idx
        .iter()
        .map(|&(i, kg)| (week_span(i, weeks).1, kg))
        .collect();
    build(
        period,
        week_span(0, weeks).0,
        calories,
        &days,
        weight,
        weigh_ins,
    )
}

/// The report of `period`.
pub fn report(period: Period) -> Report {
    match period {
        Period::Week => week(),
        Period::Month => month(),
        Period::Quarter => weekly(period, 13),
        Period::HalfYear => weekly(period, 26),
        Period::Year => weekly(period, 52),
    }
}

pub fn apply(_moment: Moment, stores: &Stores, cx: &mut App) {
    stores.charts.update(cx, |c, cx| {
        c.clear(cx);
        for p in Period::ALL {
            c.set_report(report(p), cx);
        }
        c.select_period(Period::Month, cx);
        c.set_table(false, cx);
    });
}

/// The mock server's answers to «Графики»: the report of a period after a moment; a weigh-in is already in the
/// store's reports.
pub fn answer(intent: &Intent, stores: &WeakStores, cx: &mut App) -> bool {
    match intent {
        Intent::LoadReport { period } => {
            let (charts, r) = (stores.charts.clone(), report(*period));
            crate::screens::history::mock::later(cx, move |cx| {
                let _ = charts.update(cx, |c, cx| c.set_report(r, cx));
            });
            true
        }
        Intent::AddWeight { .. } => true,
        _ => false,
    }
}

/// S26 is S25 scrolled to the weight card.
pub fn stage(screen: ScreenId, stores: &Stores, cx: &mut App) {
    let section = match screen {
        ScreenId::S26 => Section::Weight,
        ScreenId::S25 => Section::Top,
        _ => return,
    };
    stores.charts.update(cx, |c, cx| c.reveal(section, cx));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::history::model::short_label;

    #[test]
    fn the_months_numbers_are_the_designs() {
        let r = month();
        assert_eq!((r.avg, r.counted, r.balance), (2061, 26, -10666));
        assert_eq!((r.missing, r.partial), (2, 1));
        assert!((r.kg - -1.385).abs() < 0.001);
        assert!((r.kg_spread - 0.834).abs() < 0.001);
        assert_eq!(short_label(r.weigh_ins[0].0), "пт, 27\u{00A0}ноя");
        let w = week();
        assert_eq!(w.calories.days.len(), 7);
        assert_eq!(w.calories.days[6].state, BarState::Today);
    }

    #[test]
    fn the_long_periods_stay_plausible() {
        for (p, weeks) in [
            (Period::Quarter, 13),
            (Period::HalfYear, 26),
            (Period::Year, 52),
        ] {
            let r = weekly(p, weeks);
            assert!(r.avg > 2000 && r.avg < 2400, "{p:?}: {}", r.avg);
            let ticks = r.weight.as_ref().unwrap().y_ticks.len();
            assert!((1..=4).contains(&ticks), "{p:?}: {ticks}");
            assert!(r.calories.ticks.len() <= 5, "{p:?}");
            assert_eq!(
                r.calories.ticks.last().map(|t| t.1.as_str()),
                Some("сегодня")
            );
        }
    }
}
