//! The days behind «Сегодня» (DESIGN.md §10 S23–S24): a calendar day as `ListDays` summarises it, the week
//! summary, the month grid and a past day as `GetDay(date)` returns it; the date labels the screens share.

use jiff::civil::{Date, Weekday};

use crate::{
    fmt::{self, NBSP},
    model::{
        Light, Macros,
        day::{MealRow, Plate},
    },
};

/// How a calendar day is drawn (§10 S23): the mini ring in the status colour, a dashed rim for a day that
/// is not fully logged, the bare track for a day without entries, nothing for the days ahead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DayState {
    /// After today: the number only.
    Future,
    /// Today, still running: the arc so far.
    Today,
    /// No entries: the track only.
    Empty,
    /// Less than half of the target (`BAR_STATE_PARTIAL`): a dashed rim, not judged.
    Partial,
    /// No targets that day: the track only.
    NoTarget,
    Within,
    /// Over by ≤ 10 %.
    OverLittle,
    /// Over by more than 10 %.
    Over,
}

/// One calendar day (`DaySummary`).
#[derive(Clone, Debug, PartialEq)]
pub struct DaySummary {
    pub date: Date,
    pub eaten: i64,
    /// The effective target of that day (the norm with the bank).
    pub target: i64,
    pub entries: u32,
    pub water_ml: i64,
    /// Workouts logged that day (`ListActivities`), for «движение 3 раза».
    pub workouts: u32,
}

impl DaySummary {
    pub fn state(&self, today: Date) -> DayState {
        if self.date > today {
            DayState::Future
        } else if self.date == today {
            DayState::Today
        } else if self.entries == 0 {
            DayState::Empty
        } else if self.target <= 0 {
            DayState::NoTarget
        } else if (self.eaten as f64) < self.target as f64 * 0.5 {
            DayState::Partial
        } else if self.eaten <= self.target {
            DayState::Within
        } else if self.eaten as f64 <= self.target as f64 * 1.1 {
            DayState::OverLittle
        } else {
            DayState::Over
        }
    }

    /// The arc of the mini ring: eaten of the target, full when over.
    pub fn fraction(&self) -> f32 {
        if self.target <= 0 {
            0.
        } else {
            (self.eaten as f32 / self.target as f32).clamp(0., 1.)
        }
    }

    /// What a list row says about the day and in which ink: «перебор 600», «в норме», «без записей»,
    /// «не всё записано», «сегодня». A day not fully logged is not judged: no light (`ink3`), as its dashed rim.
    pub fn verdict(&self, today: Date) -> (String, Option<Light>) {
        match self.state(today) {
            DayState::Future => (String::new(), None),
            DayState::Today => (t!("сегодня", "today").into(), None),
            DayState::Empty => (t!("без записей", "no entries").into(), None),
            DayState::Partial => (t!("не всё записано", "not all logged").into(), None),
            DayState::NoTarget => (t!("нормы нет", "no target").into(), None),
            DayState::Within => (t!("в норме", "within target").into(), Some(Light::Good)),
            DayState::OverLittle => (over_by(self.eaten - self.target), Some(Light::Warn)),
            DayState::Over => (over_by(self.eaten - self.target), Some(Light::Bad)),
        }
    }
}

/// «перебор 600» / «over by 600» (as the chart rows say it).
pub fn over_by(kcal: i64) -> String {
    let n = fmt::int(kcal);
    tf!("перебор {n}", "{n} over")
}

/// «пт, 25 дек».
pub fn short_label(d: Date) -> String {
    format!(
        "{}, {}",
        fmt::weekday_short(d.weekday()),
        fmt::date_short(d)
    )
}

/// «пт, 25 декабря» (the year when it is not this year's).
pub fn long_label(d: Date, today: Date) -> String {
    format!(
        "{}, {}",
        fmt::weekday_short(d.weekday()),
        fmt::date_long(d, today.year())
    )
}

/// «сегодня» for today, otherwise «вс, 27 дек» (the bank's rows).
pub fn bank_label(d: Date, today: Date) -> String {
    if d == today {
        t!("сегодня", "today").into()
    } else {
        short_label(d)
    }
}

/// The day as a sentence names it: «сегодня», «завтра», «в пн», «во вт», a date further away.
pub fn day_word(d: Date, today: Date) -> String {
    if d == today {
        return t!("сегодня", "today").into();
    }
    if today.tomorrow().ok() == Some(d) {
        return t!("завтра", "tomorrow").into();
    }
    if today.yesterday().ok() == Some(d) {
        return t!("вчера", "yesterday").into();
    }
    let ahead = (d - today).get_days();
    if (2..7).contains(&ahead) {
        let wd = d.weekday();
        let prep = t!(if wd == Weekday::Tuesday { "во" } else { "в" }, "on");
        return format!("{prep} {}", fmt::weekday_short(wd));
    }
    fmt::date_short(d)
}

/// «19–25 декабря» within a month, «27 ноября — 26 декабря» across months, the year when it differs.
pub fn range_label(from: Date, to: Date, today: Date) -> String {
    if from == to {
        return fmt::date_long(from, today.year());
    }
    if from.year() == to.year() && from.month() == to.month() {
        match crate::i18n::current() {
            crate::i18n::Locale::Ru => {
                let tail = fmt::date_long(to, today.year());
                format!("{}–{tail}", from.day())
            }
            // «December 19–25», «December 19–25, 2025».
            crate::i18n::Locale::En => {
                let head = fmt::date_long(from, to.year());
                let year = if to.year() == today.year() {
                    String::new()
                } else {
                    format!(", {}", to.year())
                };
                format!("{head}–{}{year}", to.day())
            }
        }
    } else {
        let (a, b) = (
            fmt::date_long(from, today.year()),
            fmt::date_long(to, today.year()),
        );
        tf!("{a} — {b}", "{a} – {b}")
    }
}

const MONTHS: [&str; 12] = [
    "Январь",
    "Февраль",
    "Март",
    "Апрель",
    "Май",
    "Июнь",
    "Июль",
    "Август",
    "Сентябрь",
    "Октябрь",
    "Ноябрь",
    "Декабрь",
];

/// «Декабрь 2026» / «December 2026» (a year is never grouped).
pub fn month_title(year: i16, month: i8) -> String {
    let name = match crate::i18n::current() {
        crate::i18n::Locale::Ru => MONTHS[(month.clamp(1, 12) - 1) as usize],
        // English months have one form: the one dates use.
        crate::i18n::Locale::En => fmt::month_genitive(month),
    };
    format!("{name} {year}")
}

/// The weekday heads of the calendar, Monday first: «пн» … «вс» / «Mon» … «Sun».
pub fn weekdays() -> [&'static str; 7] {
    [
        Weekday::Monday,
        Weekday::Tuesday,
        Weekday::Wednesday,
        Weekday::Thursday,
        Weekday::Friday,
        Weekday::Saturday,
        Weekday::Sunday,
    ]
    .map(fmt::weekday_short)
}

/// The cells of a month, weeks starting on Monday: `None` before the 1st.
pub fn month_cells(year: i16, month: i8) -> Vec<Option<Date>> {
    let Ok(first) = Date::new(year, month, 1) else {
        return vec![];
    };
    let lead = first.weekday().to_monday_zero_offset() as usize;
    let mut cells: Vec<Option<Date>> = vec![None; lead];
    let mut d = first;
    while d.month() == month {
        cells.push(Some(d));
        match d.tomorrow() {
            Ok(n) => d = n,
            Err(_) => break,
        }
    }
    cells
}

/// The month before or after (`delta` months).
pub fn shift_month(year: i16, month: i8, delta: i32) -> (i16, i8) {
    let idx = year as i32 * 12 + (month as i32 - 1) + delta;
    ((idx.div_euclid(12)) as i16, (idx.rem_euclid(12) + 1) as i8)
}

/// The first and the last day of a month.
pub fn month_span(year: i16, month: i8) -> Option<(Date, Date)> {
    let first = Date::new(year, month, 1).ok()?;
    Some((first, first.last_of_month()))
}

/// The week card of S23: the seven days before today.
#[derive(Clone, Debug, PartialEq)]
pub struct WeekSummary {
    pub from: Date,
    pub to: Date,
    /// The average of the counted days (finished, at least half the target).
    pub avg: Option<i64>,
    pub within: u32,
    pub counted: u32,
    pub empty: u32,
    pub partial: u32,
    /// The average over the days with entries.
    pub water_avg_ml: Option<i64>,
    pub workouts: u32,
}

impl WeekSummary {
    /// The summary of `days` (any order; future days and today are left out).
    pub fn of(days: &[DaySummary], from: Date, to: Date, today: Date) -> Self {
        let mut s = WeekSummary {
            from,
            to,
            avg: None,
            within: 0,
            counted: 0,
            empty: 0,
            partial: 0,
            water_avg_ml: None,
            workouts: 0,
        };
        let (mut sum, mut water, mut logged) = (0i64, 0i64, 0i64);
        for d in days.iter().filter(|d| d.date >= from && d.date <= to) {
            s.workouts += d.workouts;
            match d.state(today) {
                DayState::Empty => s.empty += 1,
                DayState::Partial => s.partial += 1,
                DayState::Within | DayState::OverLittle | DayState::Over | DayState::NoTarget => {
                    s.counted += 1;
                    sum += d.eaten;
                    if d.state(today) == DayState::Within {
                        s.within += 1;
                    }
                }
                DayState::Today | DayState::Future => continue,
            }
            if d.entries > 0 {
                logged += 1;
                water += d.water_ml;
            }
        }
        if s.counted > 0 {
            s.avg = Some((sum as f64 / s.counted as f64).round() as i64);
        }
        if logged > 0 {
            s.water_avg_ml = Some((water as f64 / logged as f64).round() as i64);
        }
        s
    }

    /// «неделя · 19–25 декабря».
    pub fn overline(&self, today: Date) -> String {
        let range = range_label(self.from, self.to, today);
        tf!("неделя · {range}", "week · {range}")
    }

    /// «В норме 5 из 6 дней · 1 день без записей · вода 2,3 л в день · движение 3 раза».
    pub fn line(&self) -> String {
        let mut parts = vec![];
        if self.counted > 0 {
            // After «из» the count takes the genitive: «из 1 дня», «из 6 дней», «из 21 дня».
            let one = fmt::plural_of(self.counted as i64) == fmt::Plural::One;
            let of = t!(
                if one { "дня" } else { "дней" },
                if one { "day" } else { "days" }
            );
            let (within, counted) = (self.within, self.counted);
            parts.push(tf!(
                "В норме {within} из {counted}{NBSP}{of}",
                "{within} of {counted}{NBSP}{of} within target"
            ));
        }
        if self.empty > 0 {
            let days = fmt::count(self.empty as i64, fmt::words::DAYS);
            parts.push(tf!("{days} без записей", "{days} with no entries"));
        }
        if self.partial > 0 {
            parts.push(format!(
                "{} {}",
                self.partial,
                fmt::plural(
                    self.partial as i64,
                    fmt::forms(
                        ["неполный", "неполных", "неполных"],
                        ["partial day", "partial days"]
                    )
                )
            ));
        }
        if let Some(w) = self.water_avg_ml {
            let w = water_amount(w);
            parts.push(tf!("вода {w} в день", "water {w} a day"));
        }
        if self.workouts > 0 {
            let n = self.workouts as i64;
            parts.push(match crate::i18n::current() {
                crate::i18n::Locale::Ru => {
                    let times =
                        fmt::count(n, fmt::forms(["раз", "раза", "раз"], ["time", "times"]));
                    format!("движение {times}")
                }
                // «3 workouts»: English has no «movement 3 times».
                crate::i18n::Locale::En => fmt::count(n, fmt::words::WORKOUTS),
            });
        }
        let mut s = parts.join(" · ");
        if s.is_empty() {
            s = t!("За эту неделю записей нет.", "No entries this week.").into();
        }
        s
    }
}

/// Water in a sentence: «800 мл» below a litre, «2,3 л» from a litre (one decimal).
pub fn water_amount(ml: i64) -> String {
    if ml < 1000 {
        fmt::ml(ml)
    } else {
        format!(
            "{}{NBSP}{}",
            fmt::decimal(ml as f64 / 1000., 1),
            fmt::units::l()
        )
    }
}

/// What the bank did with a past day's balance: «Перебор разложен на 3 дня по −200 — сегодня, завтра и в пн.»
#[derive(Clone, Debug, PartialEq)]
pub struct CarryNote {
    /// true: a surplus lowered the next days; false: a deficit raised them.
    pub surplus: bool,
    /// The kcal of each day, in order (−200, −200, −200 or +175 …).
    pub days: Vec<(Date, i64)>,
}

impl CarryNote {
    pub fn text(&self, today: Date) -> String {
        let n = self.days.len() as i64;
        let per = self.days.iter().map(|d| d.1.abs()).max().unwrap_or(0);
        let what = if self.surplus {
            t!("Перебор", "Surplus")
        } else {
            t!("Недобор", "Shortfall")
        };
        let sign = if self.surplus { fmt::MINUS } else { '+' };
        let words: Vec<String> = self.days.iter().map(|d| day_word(d.0, today)).collect();
        let list = match words.len() {
            0 => String::new(),
            1 => words[0].clone(),
            _ => {
                let (head, last) = (words[..words.len() - 1].join(", "), &words[words.len() - 1]);
                tf!("{head} и {last}", "{head} and {last}")
            }
        };
        let (days, per) = (fmt::count(n, fmt::words::DAYS), fmt::int(per));
        tf!(
            "{what} разложен на {days} по {sign}{per} — {list}.",
            "{what} spread over {days} at {sign}{per} a day — {list}."
        )
    }
}

/// A finished day as S24 shows it (`GetDay(date)`).
#[derive(Clone, Debug, PartialEq)]
pub struct PastDay {
    pub date: Date,
    /// The base norm, the effective target, what was eaten.
    pub plate: Plate,
    pub macros: Macros,
    pub meals: Vec<MealRow>,
    pub water_ml: i64,
    /// From the health store; 0 = unknown.
    pub steps: i64,
    pub carry: Option<CarryNote>,
}

impl PastDay {
    /// The tag of the day: «перебор 600» (beet above +10 %, mustard up to it), «в норме», «не всё записано».
    pub fn verdict(&self, today: Date) -> Option<(String, Light)> {
        let s = DaySummary {
            date: self.date,
            eaten: self.plate.eaten,
            target: self.plate.effective,
            entries: self.meals.len() as u32,
            water_ml: self.water_ml,
            workouts: 0,
        };
        let (word, light) = s.verdict(today);
        light.map(|l| (word, l))
    }

    /// «из 2 100 ккал».
    pub fn of_line(&self) -> String {
        let target = fmt::kcal(self.plate.effective as f64);
        tf!("из {target}", "of {target}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn day(d: i8, eaten: i64, target: i64, entries: u32) -> DaySummary {
        DaySummary {
            date: date(2026, 12, d),
            eaten,
            target,
            entries,
            water_ml: 0,
            workouts: 0,
        }
    }

    #[test]
    fn calendar_states_follow_the_spec() {
        let today = date(2026, 12, 26);
        assert_eq!(day(25, 2700, 2100, 4).state(today), DayState::Over);
        assert_eq!(day(11, 2260, 2100, 3).state(today), DayState::OverLittle);
        assert_eq!(
            day(12, 2170, 1960, 3).state(today),
            DayState::Over,
            "+10,7 %"
        );
        assert_eq!(day(24, 1960, 2100, 3).state(today), DayState::Within);
        assert_eq!(day(9, 820, 2100, 1).state(today), DayState::Partial);
        assert_eq!(day(4, 0, 2100, 0).state(today), DayState::Empty);
        assert_eq!(day(26, 1067, 1972, 3).state(today), DayState::Today);
        assert_eq!(day(27, 0, 2100, 0).state(today), DayState::Future);
        assert_eq!(day(25, 2700, 2100, 4).verdict(today).0, "перебор 600");
        assert_eq!(day(24, 1960, 2100, 3).verdict(today).0, "в норме");
        assert_eq!(
            day(9, 820, 2100, 1).verdict(today),
            ("не всё записано".into(), None),
            "neutral, not mustard"
        );
        assert!((day(3, 1720, 2100, 2).fraction() - 1720. / 2100.).abs() < 1e-6);
        assert_eq!(day(25, 2700, 2100, 4).fraction(), 1.);
    }

    #[test]
    fn labels() {
        let today = date(2026, 12, 26);
        assert_eq!(short_label(date(2026, 12, 25)), "пт, 25\u{00A0}дек");
        assert_eq!(
            long_label(date(2026, 12, 25), today),
            "пт, 25\u{00A0}декабря"
        );
        assert_eq!(bank_label(today, today), "сегодня");
        assert_eq!(bank_label(date(2026, 12, 27), today), "вс, 27\u{00A0}дек");
        assert_eq!(day_word(date(2026, 12, 27), today), "завтра");
        assert_eq!(day_word(date(2026, 12, 28), today), "в пн");
        assert_eq!(day_word(date(2026, 12, 29), today), "во вт");
        assert_eq!(
            range_label(date(2026, 12, 19), date(2026, 12, 25), today),
            "19–25\u{00A0}декабря"
        );
        assert_eq!(
            range_label(date(2026, 11, 27), today, today),
            "27\u{00A0}ноября — 26\u{00A0}декабря"
        );
        assert_eq!(month_title(2026, 12), "Декабрь 2026");
    }

    #[test]
    fn december_2026_starts_on_tuesday() {
        let cells = month_cells(2026, 12);
        assert_eq!(cells.len(), 1 + 31);
        assert_eq!(cells[0], None);
        assert_eq!(cells[1], Some(date(2026, 12, 1)));
        assert_eq!(shift_month(2026, 12, 1), (2027, 1));
        assert_eq!(shift_month(2026, 1, -1), (2025, 12));
        assert_eq!(
            month_span(2026, 2),
            Some((date(2026, 2, 1), date(2026, 2, 28)))
        );
    }

    #[test]
    fn the_week_card_reads_as_the_board() {
        let today = date(2026, 12, 26);
        let mut days = vec![
            day(19, 0, 2100, 0),
            day(20, 1890, 2100, 3),
            day(21, 2070, 2100, 4),
            day(22, 1950, 2100, 3),
            day(23, 1970, 2100, 3),
            day(24, 1960, 2100, 3),
            day(25, 2700, 2100, 4),
        ];
        for (d, w) in days.iter_mut().zip([0, 2300, 2400, 2200, 2300, 2300, 2300]) {
            d.water_ml = w;
        }
        days[1].workouts = 1;
        days[3].workouts = 1;
        days[5].workouts = 1;
        let s = WeekSummary::of(&days, date(2026, 12, 19), date(2026, 12, 25), today);
        assert_eq!(s.avg, Some(2090));
        assert_eq!((s.within, s.counted, s.empty), (5, 6, 1));
        assert_eq!(s.overline(today), "неделя · 19–25\u{00A0}декабря");
        assert_eq!(
            s.line(),
            "В норме 5 из 6\u{00A0}дней · 1\u{00A0}день без записей · вода 2,3\u{00A0}л в день · движение 3\u{00A0}раза"
        );
    }

    #[test]
    fn the_carry_note_names_the_days() {
        let today = date(2026, 12, 26);
        let n = CarryNote {
            surplus: true,
            days: vec![
                (date(2026, 12, 26), -200),
                (date(2026, 12, 27), -200),
                (date(2026, 12, 28), -200),
            ],
        };
        assert_eq!(
            n.text(today),
            "Перебор разложен на 3\u{00A0}дня по \u{2212}200 — сегодня, завтра и в пн."
        );
    }

    #[test]
    fn the_history_reads_in_english() {
        use crate::i18n::{Locale, with_locale};
        with_locale(Locale::En, || {
            let today = date(2026, 12, 26);
            assert_eq!(day(25, 2700, 2100, 4).verdict(today).0, "600 over");
            assert_eq!(day(24, 1960, 2100, 3).verdict(today).0, "within target");
            assert_eq!(short_label(date(2026, 12, 25)), "Fri, Dec\u{00A0}25");
            assert_eq!(day_word(date(2026, 12, 28), today), "on Mon");
            assert_eq!(
                range_label(date(2026, 12, 19), date(2026, 12, 25), today),
                "December\u{00A0}19–25"
            );
            assert_eq!(
                range_label(date(2025, 12, 19), date(2025, 12, 25), today),
                "December\u{00A0}19–25, 2025"
            );
            assert_eq!(
                range_label(date(2026, 11, 27), today, today),
                "November\u{00A0}27 – December\u{00A0}26"
            );
            assert_eq!(month_title(2026, 12), "December 2026");
            assert_eq!(weekdays()[0], "Mon");
            let mut days = vec![
                day(19, 0, 2100, 0),
                day(20, 1890, 2100, 3),
                day(21, 2070, 2100, 4),
            ];
            days[1].water_ml = 2300;
            days[2].water_ml = 2300;
            days[1].workouts = 1;
            let s = WeekSummary::of(&days, date(2026, 12, 19), date(2026, 12, 25), today);
            assert_eq!(s.overline(today), "week · December\u{00A0}19–25");
            assert_eq!(
                s.line(),
                "2 of 2\u{00A0}days within target · 1\u{00A0}day with no entries · water 2.3\u{00A0}L a day · 1\u{00A0}workout"
            );
            let n = CarryNote {
                surplus: true,
                days: vec![
                    (date(2026, 12, 26), -200),
                    (date(2026, 12, 27), -200),
                    (date(2026, 12, 28), -200),
                ],
            };
            assert_eq!(
                n.text(today),
                "Surplus spread over 3\u{00A0}days at \u{2212}200 a day — today, tomorrow and on Mon."
            );
        });
    }
}
