//! «Графики» (DESIGN.md §9.20, §10 S25–S26): a report of a period (`GetReport(period)` + its weigh-ins) as the
//! screen tells it — the estimate in kilograms with its spread, the average against maintenance, calories by
//! day (by week from three months on) and the weight estimate against the scales, and the table twin.

use jiff::civil::Date;

use crate::{
    fmt,
    model::{
        Light,
        charts::{BarState, CaloriesChart, DayBar, WeightChart},
    },
    screens::history::model::range_label,
};

/// The periods of the segmented control (`Period`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Period {
    Week,
    Month,
    Quarter,
    HalfYear,
    Year,
}

impl Period {
    pub const ALL: [Period; 5] = [
        Period::Week,
        Period::Month,
        Period::Quarter,
        Period::HalfYear,
        Period::Year,
    ];

    /// «Неделя · Месяц · 3 мес · Полгода · Год».
    pub fn label(self) -> &'static str {
        match self {
            Period::Week => t!("Неделя", "Week"),
            Period::Month => t!("Месяц", "Month"),
            Period::Quarter => t!("3 мес", "3 mo"),
            Period::HalfYear => t!("Полгода", "6 mo"),
            Period::Year => t!("Год", "Year"),
        }
    }

    /// From three months on a bar is a week (`Report.weekly`).
    pub fn weekly(self) -> bool {
        matches!(self, Period::Quarter | Period::HalfYear | Period::Year)
    }

    /// «за месяц» (the chart's accessible name).
    pub fn spoken(self) -> &'static str {
        match self {
            Period::Week => t!("за неделю", "for the week"),
            Period::Month => t!("за месяц", "for the month"),
            Period::Quarter => t!("за 3 месяца", "for 3 months"),
            Period::HalfYear => t!("за полгода", "for 6 months"),
            Period::Year => t!("за год", "for the year"),
        }
    }
}

/// A period's report.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub period: Period,
    pub from: Date,
    pub to: Date,
    /// Maintenance (расход); 0 = no profile, no estimate.
    pub maintenance: i64,
    pub norm: i64,
    /// The average per counted day.
    pub avg: i64,
    /// Finished days that count.
    pub counted: u32,
    /// Finished days without entries (`Report.missing`).
    pub missing: u32,
    /// Finished days logged below half the norm (`Report.partial`).
    pub partial: u32,
    /// Logged activity per counted day.
    pub burn: i64,
    /// Σ (eaten − maintenance − burn) over the counted days.
    pub balance: i64,
    pub kg: f64,
    pub kg_spread: f64,
    pub calories: CaloriesChart,
    /// The estimate against the weigh-ins (None without a profile or a weigh-in).
    pub weight: Option<WeightChart>,
    /// The weigh-ins of the range, oldest first.
    pub weigh_ins: Vec<(Date, f64)>,
    /// The estimate at the end of the range.
    pub estimate_now: Option<f64>,
}

impl Report {
    pub fn has_estimate(&self) -> bool {
        self.maintenance > 0 && self.counted > 0
    }

    /// No finished day yet: the empty card instead of the bars.
    pub fn no_days(&self) -> bool {
        !self
            .calories
            .days
            .iter()
            .any(|d| d.state == BarState::Counted || d.state == BarState::Partial)
    }

    /// «27 ноября — 26 декабря · по расчёту».
    pub fn overline(&self, today: Date) -> String {
        // A range over the new year is told with short months, so the overline stays on one line.
        let range = if self.from.year() != self.to.year() {
            let (from, year, to) = (
                fmt::date_short(self.from),
                self.from.year(),
                fmt::date_short(self.to),
            );
            tf!("{from} {year} — {to}", "{from}, {year} – {to}")
        } else {
            range_label(self.from, self.to, today)
        };
        tf!("{range} · по расчёту", "{range} · estimated")
    }

    /// «−1,4 кг», «+0,3 кг».
    pub fn kg_text(&self) -> String {
        let v = (self.kg * 10.).round() / 10.;
        if v > 0. {
            format!("+{}", fmt::kg(v))
        } else {
            fmt::kg(v)
        }
    }

    /// «±0,8».
    pub fn spread_text(&self) -> String {
        fmt::pm_dec(self.kg_spread)
    }

    /// What the scales say over the range: the last weigh-in minus the first.
    pub fn scale_change(&self) -> Option<String> {
        let (first, last) = (self.weigh_ins.first()?, self.weigh_ins.last()?);
        if self.weigh_ins.len() < 2 {
            return None;
        }
        let v = ((last.1 - first.1) * 10.).round() / 10.;
        Some(if v > 0. {
            format!("+{}", fmt::kg(v))
        } else {
            fmt::kg(v)
        })
    }

    /// «В среднем 2 061 ккал в день при расходе 2 471: дефицит 10 666 ккал за 26 дней.»
    pub fn average_line(&self) -> String {
        let (avg, maint) = (fmt::kcal(self.avg as f64), fmt::int(self.maintenance));
        let mut s = tf!(
            "В среднем {avg} в день при расходе {maint}",
            "On average {avg} a day against a burn of {maint}"
        );
        if self.burn > 0 {
            let burn = fmt::int(self.burn);
            s.push_str(&tf!(", движение +{burn}", ", activity +{burn}"));
        }
        let word = if self.balance > 0 {
            t!("профицит", "surplus")
        } else {
            t!("дефицит", "deficit")
        };
        let (bal, days) = (
            fmt::kcal(self.balance.abs() as f64),
            fmt::count(self.counted as i64, fmt::words::DAYS),
        );
        s.push_str(&tf!(
            ": {word} {bal} за {days}.",
            ": a {word} of {bal} over {days}."
        ));
        s
    }

    /// «Не в счёте: 2 дня без записей и 1 неполный (меньше половины нормы).»
    pub fn not_counted_line(&self) -> Option<String> {
        let mut parts = vec![];
        if self.missing > 0 {
            let days = fmt::count(self.missing as i64, fmt::words::DAYS);
            parts.push(tf!("{days} без записей", "{days} with no entries"));
        }
        if self.partial > 0 {
            parts.push(format!(
                "{} {}",
                fmt::int(self.partial as i64),
                fmt::plural(
                    self.partial as i64,
                    fmt::forms(
                        ["неполный", "неполных", "неполных"],
                        ["partial day", "partial days"]
                    )
                )
            ));
        }
        if parts.is_empty() {
            return None;
        }
        let tail = if self.partial > 0 {
            t!(" (меньше половины нормы).", " (under half the target).")
        } else {
            "."
        };
        let parts = parts.join(t!(" и ", " and "));
        Some(tf!(
            "Не в счёте: {parts}{tail}",
            "Not counted: {parts}{tail}"
        ))
    }

    /// «Сегодня по расчёту» «84,2 кг» · «на весах» «84,1 кг».
    pub fn weight_line(&self) -> Option<(String, Option<String>)> {
        let est = self.estimate_now?;
        Some((fmt::kg(est), self.weigh_ins.last().map(|w| fmt::kg(w.1))))
    }

    /// The caveat under the weight chart.
    pub fn caveat(&self) -> String {
        let (ten, kg) = (fmt::percent(10.), fmt::kg(self.kg_spread));
        tf!(
            "Это расчёт, а не весы: расход живого человека бывает на {ten} выше или ниже — итог сдвинется на {kg}.",
            "This is an estimate, not a scale reading: a real person's burn can be {ten} higher or lower — the result would shift by {kg}."
        )
    }

    /// «Калории за месяц, 26 дней в счёте, в среднем 2 061».
    pub fn a11y(&self) -> String {
        tf!(
            "Калории {}, {} в счёте, в среднем {}",
            "Calories {}, {} counted, {} on average",
            self.period.spoken(),
            fmt::count(self.counted as i64, fmt::words::DAYS),
            fmt::int(self.avg)
        )
    }

    /// The bar shown selected until the person scrubs: the last finished one.
    pub fn default_selected(&self) -> Option<usize> {
        self.calories
            .days
            .iter()
            .rposition(|d| d.state == BarState::Counted)
    }

    /// The table twin: finished bars, newest first.
    pub fn rows(&self) -> Vec<&DayBar> {
        self.calories
            .days
            .iter()
            .rev()
            .filter(|d| d.state != BarState::Today)
            .collect()
    }

    /// «По дням» / «По неделям».
    pub fn rows_title(&self) -> &'static str {
        if self.period.weekly() {
            t!("По неделям", "By week")
        } else {
            t!("По дням", "By day")
        }
    }

    pub fn chart_title(&self) -> &'static str {
        if self.period.weekly() {
            t!("Калории по неделям", "Calories by week")
        } else {
            t!("Калории по дням", "Calories by day")
        }
    }
}

/// The x labels of a chart of `n` bars over a plot `plot_w` wide: `wanted` (bar index, label), the last one
/// at the end of the plot; a centred label whose centre comes closer than 70 to the end is dropped, so it
/// never runs into «сегодня».
pub fn fit_ticks(wanted: Vec<(usize, String)>, n: usize, plot_w: f32) -> Vec<(usize, String)> {
    let slot = plot_w / n.max(1) as f32;
    wanted
        .into_iter()
        .filter(|(i, _)| *i == 0 || *i + 1 >= n || plot_w - (*i as f32 + 0.5) * slot >= 70.)
        .collect()
}

/// Ticks of the weight axis between `lo` and `hi`: the smallest step of 0,5, 1, 2, 5, 10 or 20 kg that leaves at
/// most three gaps and gives two to four ticks. A range too narrow for two (a quiet week) gets the half
/// kilograms around it, which widen the axis ([`WeightChart::y_range`] takes the ticks in), so the plot always
/// has a scale.
///
/// [`WeightChart::y_range`]: crate::model::charts::WeightChart::y_range
pub fn weight_ticks(lo: f64, hi: f64) -> Vec<f64> {
    let ticks = |step: f64| {
        let mut out = vec![];
        let mut t = (lo / step - 1e-9).ceil() * step;
        while t <= hi + 1e-9 && out.len() < 5 {
            out.push((t * 10.).round() / 10.);
            t += step;
        }
        out
    };
    let span = (hi - lo).max(0.);
    for step in [0.5, 1., 2., 5., 10., 20.] {
        if span / step > 3. + 1e-9 {
            continue;
        }
        let t = ticks(step);
        if (2..=4).contains(&t.len()) {
            return t;
        }
    }
    let below = (lo * 2.).floor() / 2.;
    let above = ((hi * 2.).ceil() / 2.).max(below + 0.5);
    vec![below, above]
}

/// The word of a table row and its ink (none: `ink3`): days without entries and days not fully logged are not
/// judged, as the chart's outline and the calendar's dashed rim do not judge them.
pub fn row_verdict(d: &DayBar) -> (String, Option<Light>) {
    let (w, l) = d.verdict();
    match d.state {
        BarState::Empty | BarState::Partial => (w, None),
        _ => (w, Some(l)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_month_reads_as_the_board() {
        let r = super::super::mock::month();
        let today = crate::mock::TODAY;
        assert_eq!(
            r.overline(today),
            "27\u{00A0}ноября — 26\u{00A0}декабря · по расчёту"
        );
        assert_eq!(r.kg_text(), "\u{2212}1,4\u{00A0}кг");
        assert_eq!(r.spread_text(), "±0,8");
        assert_eq!(r.scale_change().as_deref(), Some("\u{2212}1,5\u{00A0}кг"));
        assert_eq!(
            r.average_line(),
            "В среднем 2\u{202F}061\u{00A0}ккал в день при расходе 2\u{202F}471: дефицит 10\u{202F}666\u{00A0}ккал за 26\u{00A0}дней."
        );
        assert_eq!(
            r.not_counted_line().as_deref(),
            Some("Не в счёте: 2\u{00A0}дня без записей и 1 неполный (меньше половины нормы).")
        );
        assert_eq!(
            r.weight_line(),
            Some(("84,2\u{00A0}кг".into(), Some("84,1\u{00A0}кг".into())))
        );
        assert_eq!(
            r.caveat(),
            "Это расчёт, а не весы: расход живого человека бывает на 10\u{00A0}% выше или ниже — итог сдвинется на 0,8\u{00A0}кг."
        );
        assert_eq!(
            r.a11y(),
            "Калории за месяц, 26\u{00A0}дней в счёте, в среднем 2\u{202F}061"
        );
        assert_eq!(r.default_selected(), Some(28), "пт, 25 дек");
        let rows = r.rows();
        assert_eq!(rows[0].label, "пт, 25\u{00A0}дек");
        assert_eq!(row_verdict(rows[0]).0, "перебор 600");
        assert_eq!(row_verdict(rows[1]).0, "в норме");
    }

    #[test]
    fn ticks_keep_clear_of_today() {
        let wanted = vec![
            (0, "окт".into()),
            (5, "ноя".into()),
            (10, "дек".into()),
            (12, "сегодня".into()),
        ];
        let got: Vec<usize> = fit_ticks(wanted, 13, 286.)
            .into_iter()
            .map(|t| t.0)
            .collect();
        assert_eq!(got, vec![0, 5, 12]);
        let month = vec![
            (0, "27 ноя".into()),
            (21, "18 дек".into()),
            (29, "сегодня".into()),
        ];
        assert_eq!(
            fit_ticks(month, 30, 286.).len(),
            3,
            "the board's «18 дек» stays"
        );
        assert_eq!(weight_ticks(83.4, 86.0), vec![84., 85., 86.]);
        assert_eq!(weight_ticks(83.0, 100.2), vec![90., 100.]);
        assert_eq!(weight_ticks(84.0, 89.5), vec![84., 86., 88.]);
        assert_eq!(
            weight_ticks(84.02, 84.93),
            vec![84., 85.],
            "a single half kilogram inside is not a scale: the whole ones around it"
        );
        assert_eq!(
            weight_ticks(83.96, 84.93),
            vec![84., 84.5],
            "a week gets half kilograms"
        );
        assert_eq!(
            weight_ticks(84.12, 84.31),
            vec![84., 84.5],
            "too narrow: the half kilograms around it"
        );
    }

    #[test]
    fn every_period_has_a_report() {
        for (p, bars) in Period::ALL.into_iter().zip([7, 30, 13, 26, 52]) {
            let r = super::super::mock::report(p);
            assert_eq!(r.period, p);
            assert!(r.counted > 0, "{p:?}");
            assert_eq!(r.calories.days.len(), bars, "{p:?}");
            assert!(r.calories.ticks.len() <= 5, "{p:?}");
            assert!(r.weight.is_some(), "{p:?}");
        }
    }

    #[test]
    fn the_month_reads_in_english() {
        use crate::i18n::{Locale, with_locale};
        with_locale(Locale::En, || {
            let r = super::super::mock::month();
            let today = crate::mock::TODAY;
            assert_eq!(
                r.overline(today),
                "November\u{00A0}27 – December\u{00A0}26 · estimated"
            );
            assert_eq!(r.kg_text(), "\u{2212}1.4\u{00A0}kg");
            assert_eq!(
                r.average_line(),
                "On average 2,061\u{00A0}kcal a day against a burn of 2,471: a deficit of 10,666\u{00A0}kcal over 26\u{00A0}days."
            );
            assert_eq!(
                r.not_counted_line().as_deref(),
                Some(
                    "Not counted: 2\u{00A0}days with no entries and 1 partial day (under half the target)."
                )
            );
            assert_eq!(
                r.caveat(),
                "This is an estimate, not a scale reading: a real person's burn can be 10% higher or lower — the result would shift by 0.8\u{00A0}kg."
            );
            assert_eq!(
                r.a11y(),
                "Calories for the month, 26\u{00A0}days counted, 2,061 on average"
            );
            assert_eq!(
                (r.rows_title(), r.chart_title()),
                ("By day", "Calories by day")
            );
            assert_eq!(
                Period::ALL.map(Period::label),
                ["Week", "Month", "3 mo", "6 mo", "Year"]
            );
            let rows = r.rows();
            assert_eq!(rows[0].label, "Fri, Dec\u{00A0}25");
            assert_eq!(row_verdict(rows[0]).0, "600 over");
            let q = super::super::mock::report(Period::Quarter);
            assert_eq!(q.calories.ticks.last().map(|t| t.1.as_str()), Some("today"));
            assert!(q.calories.days.last().unwrap().label.starts_with("Dec"));
        });
    }
}
