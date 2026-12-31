//! The bank (DESIGN.md §9.15, §10 S27–S28): the schedule of the days the bank changed, its debt, the spread
//! options, what clears the debt by moving, the workouts it counted, and the bot's activity maths
//! (`internal/profile/burn.go`: net MET over rest × 3,5 × kg / 200 × 0,85) for the live quote of S28.

use jiff::civil::Date;

use crate::{
    fmt::{self, Clock, NBSP},
    icons::Ic,
    screens::history::model::bank_label,
};

/// Activity already in the norm: the PAL covers everyday movement, a workout counts its net energy × 0,85.
pub const ALREADY_IN_TARGET: f64 = 0.85;
/// The spans of «Разложить заново» (§10 S27).
pub const SPREAD_DAYS: [u32; 4] = [3, 5, 7, 14];

/// What a workout is measured in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Unit {
    Km,
    Minutes,
    Floors,
}

/// The gender a credit's word agrees with: «прогулка вернула», «велосипед вернул», «плавание вернуло».
pub use crate::model::Gender;

/// An activity kind (`ActivityKind`).
#[derive(Clone, Debug, PartialEq)]
pub struct ActivityKind {
    /// walk | walk_fast | run | bike | swim | stairs | elliptical | strength
    pub kind: String,
    /// The chip's name: «Ходьба».
    pub name: String,
    pub met: f64,
    /// 0 = not a distance activity.
    pub speed_kmh: f64,
    pub floors: bool,
}

impl ActivityKind {
    pub fn new(kind: &str, name: &str, met: f64, speed_kmh: f64, floors: bool) -> Self {
        Self {
            kind: kind.into(),
            name: name.into(),
            met,
            speed_kmh,
            floors,
        }
    }

    /// The unit the stepper starts in.
    pub fn unit(&self) -> Unit {
        if self.floors {
            Unit::Floors
        } else if self.speed_kmh > 0. {
            Unit::Km
        } else {
            Unit::Minutes
        }
    }

    /// The icon of §6 (`ActivityKind.emoji` is never rendered).
    pub fn icon(&self) -> Ic {
        kind_icon(&self.kind)
    }

    /// kcal per minute counted against the debt.
    pub fn per_minute(&self, kg: f64) -> f64 {
        let net = self.met - 1.;
        if net <= 0. {
            0.
        } else {
            net * 3.5 * kg / 200. * ALREADY_IN_TARGET
        }
    }

    /// `BurnedKcal`.
    pub fn burned(&self, minutes: u32, kg: f64) -> i64 {
        (self.per_minute(kg) * minutes as f64).round() as i64
    }

    /// `MinutesFor`: how long it has to last to cover `kcal`.
    pub fn minutes_for(&self, kcal: i64, kg: f64) -> u32 {
        let pm = self.per_minute(kg);
        if kcal <= 0 || pm <= 0. {
            0
        } else {
            (kcal as f64 / pm).ceil() as u32
        }
    }

    /// `MinutesForDistance`.
    pub fn minutes_for_km(&self, km: f64) -> u32 {
        if self.speed_kmh <= 0. || km <= 0. {
            0
        } else {
            (km / self.speed_kmh * 60.).round() as u32
        }
    }

    /// The ground covered in `minutes` at the kind's pace.
    pub fn km_for_minutes(&self, minutes: u32) -> f64 {
        if self.speed_kmh <= 0. {
            0.
        } else {
            minutes as f64 / 60. * self.speed_kmh
        }
    }

    /// `FloorsPerMinute`: flights of 3 m at 23 % efficiency.
    pub fn floors_per_minute(&self) -> f64 {
        if !self.floors || self.met <= 1. {
            return 0.;
        }
        let watts_per_kg = (self.met - 1.) * 3.5 / 200. * 4184. / 60.;
        watts_per_kg * 0.23 / 9.81 * 60. / 3.
    }

    pub fn minutes_for_floors(&self, floors: u32) -> u32 {
        let r = self.floors_per_minute();
        if r <= 0. {
            0
        } else {
            (floors as f64 / r).round() as u32
        }
    }

    pub fn floors_for_minutes(&self, minutes: u32) -> u32 {
        (self.floors_per_minute() * minutes as f64).round() as u32
    }

    /// The word of a credit in sentences and in the formula line: «прогулка», «пробежка», «велосипед».
    pub fn credit_word(&self) -> (&'static str, Gender) {
        credit_word(&self.kind)
    }
}

/// The icon of an activity kind (§6): walks `footprints`, running `person-standing`, the bike, swimming
/// `waves`, the rest `activity`.
pub fn kind_icon(kind: &str) -> Ic {
    match kind {
        "walk" | "walk_fast" => Ic::Footprints,
        "run" => Ic::PersonStanding,
        "bike" => Ic::Bike,
        "swim" => Ic::Waves,
        _ => Ic::Activity,
    }
}

/// The credit word of `kind` in the current language: «прогулка» / «walk».
pub fn credit_word(kind: &str) -> (&'static str, Gender) {
    credit_word_in(crate::i18n::current(), kind)
}

/// The credit word of `kind` in `l` (the gender is the Russian word's; English has none).
pub fn credit_word_in(l: crate::i18n::Locale, kind: &str) -> (&'static str, Gender) {
    let (ru, en, g) = match kind {
        "walk" | "walk_fast" => ("прогулка", "walk", Gender::Feminine),
        "run" => ("пробежка", "run", Gender::Feminine),
        "bike" => ("велосипед", "bike ride", Gender::Masculine),
        "swim" => ("плавание", "swim", Gender::Neuter),
        "stairs" => ("лестница", "stairs", Gender::Feminine),
        "elliptical" => ("эллипс", "elliptical", Gender::Masculine),
        _ => ("тренировка", "workout", Gender::Feminine),
    };
    (l.pick(ru, en), g)
}

/// The activity kinds of the bot (`ListActivityKinds`), named as the chips of S28 name them.
pub fn activity_kinds() -> Vec<ActivityKind> {
    vec![
        ActivityKind::new("walk", t!("Ходьба", "Walking"), 3.5, 5., false),
        ActivityKind::new(
            "walk_fast",
            t!("Быстрая ходьба", "Brisk walking"),
            5.,
            6.5,
            false,
        ),
        ActivityKind::new("run", t!("Бег", "Running"), 9., 9., false),
        ActivityKind::new("bike", t!("Велосипед", "Cycling"), 6.8, 18., false),
        ActivityKind::new("swim", t!("Плавание", "Swimming"), 7., 2., false),
        ActivityKind::new("stairs", t!("Лестница", "Stairs"), 9., 0., true),
        ActivityKind::new("elliptical", t!("Эллипс", "Elliptical"), 5., 0., false),
        ActivityKind::new("strength", t!("Силовая", "Strength"), 5., 0., false),
    ]
}

/// `x` rounded to one decimal on its exact value (7,949… → 7,9): `(x × 10).round()` would round the product,
/// which a binary 7,949… can make 79,5.
pub fn round1(x: f64) -> f64 {
    format!("{x:.1}").parse().unwrap_or(x)
}

/// Distance as the bank rows print it: one decimal under 10 km, whole kilometres from 10 (data.py `km`).
pub fn km_label(km: f64) -> String {
    let n = if km < 10. {
        fmt::decimal(round1(km), 1)
    } else {
        fmt::int(km.round() as i64)
    };
    format!("{n}{NBSP}{}", fmt::units::km())
}

/// «2 ч 50 мин», «53 мин».
pub fn duration(minutes: u32) -> String {
    hz_core::format::duration_min(minutes as i64)
}

/// «этаж» / «floor».
pub const FLOORS: fmt::Forms = fmt::forms(["этаж", "этажа", "этажей"], ["floor", "floors"]);

/// «20 этажей» / «20 floors».
pub fn floors_label(n: u32) -> String {
    fmt::count(n as i64, FLOORS)
}

/// One day the bank touches (`BankDay`).
#[derive(Clone, Debug, PartialEq)]
pub struct BankDay {
    pub date: Date,
    /// The base norm of the day.
    pub base: i64,
    /// What a carry or a spread put on the day: negative = a cut, positive = the bank added.
    pub carried: i64,
    /// What workouts repaid of the cut: («прогулка», 72).
    pub credits: Vec<(String, i64)>,
}

impl BankDay {
    pub fn effective(&self) -> i64 {
        self.base + self.carried + self.credits.iter().map(|c| c.1).sum::<i64>()
    }

    /// The cut still standing on the day (≥ 0).
    pub fn owing(&self) -> i64 {
        (self.base - self.effective()).max(0)
    }

    pub fn adjusted(&self) -> bool {
        self.carried != 0 || !self.credits.is_empty()
    }

    /// «Воскресенье, 27 декабря: норма 1 900, банк минус 200».
    pub fn a11y(&self, today: Date) -> String {
        let day = format!(
            "{}, {}",
            fmt::capitalize(fmt::weekday_full(self.date.weekday())),
            fmt::date_long(self.date, today.year())
        );
        let norm = fmt::int(self.effective());
        let mut s = tf!("{day}: норма {norm}", "{day}: target {norm}");
        if self.carried < 0 {
            let v = fmt::int(-self.carried);
            s.push_str(&tf!(", банк минус {v}", ", bank minus {v}"));
        } else if self.carried > 0 {
            let v = fmt::int(self.carried);
            s.push_str(&tf!(", банк плюс {v}", ", bank plus {v}"));
        }
        for (t, k) in &self.credits {
            let verb = Gender::gave_back(t);
            s.push_str(&format!(", {t} {verb} {}", fmt::int(*k)));
        }
        s
    }

    /// The row's label: «сегодня», «вс, 27 дек».
    pub fn label(&self, today: Date) -> String {
        bank_label(self.date, today)
    }
}

/// One span of «Разложить заново» (`SpreadOption`): the per-day share, negative for a debt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpreadOption {
    pub days: u32,
    pub per_day: i64,
}

impl SpreadOption {
    /// («5 дней», «−106»).
    pub fn labels(&self) -> (String, String) {
        (
            fmt::count(self.days as i64, fmt::words::DAYS),
            fmt::signed(self.per_day),
        )
    }

    /// «Разложить на 5 дней · −106 в день» / «Spread over 5 days · −106 a day».
    pub fn action(&self) -> String {
        let (days, per) = (
            fmt::count(self.days as i64, fmt::words::DAYS),
            fmt::signed(self.per_day),
        );
        tf!(
            "Разложить на {days} · {per} в день",
            "Spread over {days} · {per} a day"
        )
    }
}

/// What clears the debt by moving (`BurnEquivalent`).
#[derive(Clone, Debug, PartialEq)]
pub struct BurnEquivalent {
    pub kind: String,
    pub name: String,
    pub minutes: u32,
    pub km: f64,
    pub floors: u32,
}

/// Where a counted workout came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreditSource {
    Health,
    Manual,
}

/// A workout the bank counted: «Прогулка 25 мин · 2,1 км · −72».
#[derive(Clone, Debug, PartialEq)]
pub struct Credit {
    pub id: i64,
    pub kind: String,
    /// «Прогулка 25 мин».
    pub title: String,
    pub km: f64,
    /// What it repaid of the debt.
    pub repaid: i64,
    pub source: CreditSource,
    /// The health store's id: a removed workout must not come back with the next import.
    pub external_id: Option<String>,
    pub at: Clock,
}

impl Credit {
    /// «2,1 км · из Здоровья, 10:05».
    pub fn sub(&self) -> String {
        let mut parts = vec![];
        if self.km > 0. {
            parts.push(km_label(self.km));
        }
        let at = self.at.list();
        parts.push(match self.source {
            CreditSource::Health => tf!("из Здоровья, {at}", "from Health, {at}"),
            CreditSource::Manual => tf!("вручную, {at}", "added by hand, {at}"),
        });
        parts.join(" · ")
    }
}

/// The bank as S27 shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Bank {
    /// The base norm.
    pub norm: i64,
    /// Today first, then every day with a correction, in order.
    pub days: Vec<BankDay>,
    pub credits: Vec<Credit>,
    /// The app's voice about how the bank got here: «Вчера перебор 600 — бывает. …».
    pub story: Option<String>,
    /// A line instead of a card: «Вчера одна запись — похоже, день записан не полностью: недобор не переношу.»
    pub note: Option<String>,
}

impl Bank {
    /// An empty bank of `norm` for today.
    pub fn empty(today: Date, norm: i64) -> Self {
        Self {
            norm,
            days: vec![BankDay {
                date: today,
                base: norm,
                carried: 0,
                credits: vec![],
            }],
            credits: vec![],
            story: None,
            note: None,
        }
    }

    /// Σ of the corrections from today on: negative = a debt to work off.
    pub fn total(&self) -> i64 {
        self.days
            .iter()
            .map(|d| d.carried + d.credits.iter().map(|c| c.1).sum::<i64>())
            .sum()
    }

    /// The cuts still standing (≥ 0).
    pub fn debt(&self) -> i64 {
        self.days.iter().map(|d| d.owing()).sum()
    }

    pub fn is_empty(&self) -> bool {
        !self.days.iter().any(|d| d.adjusted())
    }

    /// The adjusted days, then the first day back at the norm («вт, 29 дек · обычная норма · 2 100»).
    pub fn rows(&self, today: Date) -> (Vec<&BankDay>, Option<Date>) {
        let adjusted: Vec<&BankDay> = self
            .days
            .iter()
            .filter(|d| d.date == today || d.adjusted())
            .collect();
        let after = adjusted
            .last()
            .filter(|d| d.adjusted())
            .and_then(|d| d.date.tomorrow().ok());
        (adjusted, after)
    }

    /// «Разложить заново» from today (`PreviewSpread`): round(total / n) for 3, 5, 7, 14 days.
    pub fn spread_options(&self) -> Vec<SpreadOption> {
        let total = self.total();
        SPREAD_DAYS
            .iter()
            .map(|&n| SpreadOption {
                days: n,
                per_day: (total as f64 / n as f64).round() as i64,
            })
            .collect()
    }

    /// The span of the current spread: the adjusted days from today on.
    pub fn spread_days(&self) -> u32 {
        self.days.iter().filter(|d| d.carried != 0).count() as u32
    }

    /// The option the screen preselects: the first span longer than the current one.
    pub fn default_spread(&self) -> Option<SpreadOption> {
        let opts = self.spread_options();
        let now = self.spread_days();
        opts.iter().find(|o| o.days > now).or(opts.last()).copied()
    }

    /// `SpreadBank(n)`: the total over n days from today, evenly (the first `rem` days one kcal more), the
    /// credits already counted stay with the debt they repaid.
    pub fn respread(&mut self, days: u32, today: Date) {
        let total = self.total();
        let n = days.max(1) as i64;
        let (base, rem) = (total.abs() / n, total.abs() % n);
        let sign = total.signum();
        let norm = self.norm;
        self.days = (0..n)
            .filter_map(|k| {
                let date = today.checked_add(jiff::Span::new().days(k)).ok()?;
                Some(BankDay {
                    date,
                    base: norm,
                    carried: sign * (base + i64::from(k < rem)),
                    credits: vec![],
                })
            })
            .collect();
        // The per-day figure the option showed (`EvenSharePreview`: round(total / n)).
        self.story = Some(tf!(
            "Разложили поровну на {}: по {} в день.",
            "Spread evenly over {}: {} a day.",
            fmt::count(n, fmt::words::DAYS),
            fmt::signed((total as f64 / n as f64).round() as i64)
        ));
    }

    /// `ApplyCarry`: the rows of a carry from today on.
    pub fn carry(&mut self, rows: &[i64], today: Date) {
        for (k, v) in rows.iter().enumerate() {
            let Ok(date) = today.checked_add(jiff::Span::new().days(k as i64)) else {
                continue;
            };
            match self.days.iter_mut().find(|d| d.date == date) {
                Some(d) => d.carried += v,
                None => self.days.push(BankDay {
                    date,
                    base: self.norm,
                    carried: *v,
                    credits: vec![],
                }),
            }
        }
        self.days.sort_by_key(|d| d.date);
    }

    /// A workout of `kcal` repays the nearest owing days first; returns what it repaid per day.
    pub fn repay(&mut self, kcal: i64, word: &str) -> Vec<(Date, i64)> {
        let mut left = kcal.max(0);
        let mut out = vec![];
        for d in self.days.iter_mut() {
            if left == 0 {
                break;
            }
            let take = d.owing().min(left);
            if take > 0 {
                d.credits.push((word.to_string(), take));
                out.push((d.date, take));
                left -= take;
            }
        }
        out
    }

    /// What clears the debt by moving, for the kinds the screen lists (walk, run, bike).
    pub fn equivalents(&self, kinds: &[ActivityKind], kg: f64) -> Vec<BurnEquivalent> {
        let debt = self.debt();
        if debt <= 0 {
            return vec![];
        }
        ["walk", "run", "bike"]
            .iter()
            .filter_map(|k| kinds.iter().find(|a| a.kind == *k))
            .filter_map(|a| {
                let minutes = a.minutes_for(debt, kg);
                (minutes > 0).then(|| BurnEquivalent {
                    kind: a.kind.clone(),
                    name: a.name.clone(),
                    minutes,
                    km: a.km_for_minutes(minutes),
                    floors: a.floors_for_minutes(minutes),
                })
            })
            .collect()
    }
}

/// The story of a carry: «Вчера перебор 600 — бывает. Разложили на 3 дня по −200, прогулка из Здоровья уже
/// вернула 72.»
pub fn carry_story(
    amount: i64,
    deficit: bool,
    days: u32,
    per_day: i64,
    credits: &[Credit],
) -> String {
    let span = fmt::count(days as i64, fmt::words::DAYS);
    let (amount, per) = (fmt::int(amount), fmt::int(per_day));
    let minus = fmt::MINUS;
    let mut s = if deficit {
        tf!(
            "Вчера недобор {amount} — добавили на {span} по +{per}",
            "Yesterday you were {amount} under — added +{per} a day for {span}"
        )
    } else {
        tf!(
            "Вчера перебор {amount} — бывает. Разложили на {span} по {minus}{per}",
            "Yesterday you went {amount} over — it happens. Spread over {span} at {minus}{per} a day"
        )
    };
    let repaid: i64 = credits.iter().map(|c| c.repaid).sum();
    if repaid > 0 {
        let (word, health) = match credits {
            [one] => (credit_word(&one.kind).0, one.source == CreditSource::Health),
            many => (
                t!("движение", "activity"),
                many.iter().all(|c| c.source == CreditSource::Health),
            ),
        };
        let repaid = fmt::int(repaid);
        s.push_str(&match (crate::i18n::current(), health) {
            (crate::i18n::Locale::Ru, _) => {
                let verb = Gender::gave_back(word);
                let from = if health { " из Здоровья" } else { "" };
                format!(", {word}{from} уже {verb} {repaid}")
            }
            (crate::i18n::Locale::En, true) => {
                format!(", and a {word} from Health already gave back {repaid}")
            }
            (crate::i18n::Locale::En, false) => {
                format!(", and a {word} already gave back {repaid}")
            }
        });
    }
    s.push('.');
    s
}

/// The answer to a logged workout in the bot's words (`views.ActivityMessage`, without the emoji).
pub fn activity_message(earned: i64, repaid: i64, debt_before: i64) -> String {
    let earned_kcal = fmt::kcal(earned as f64);
    if debt_before <= 0 {
        return tf!(
            "Записал {earned_kcal} движения. Долга нет, так что норма не меняется, но в расчёт веса это войдёт.",
            "Logged {earned_kcal} of activity. No debt, so the target stays the same, but it counts toward your weight estimate."
        );
    }
    let left = debt_before - repaid;
    // DESIGN.md §10 S28: «−330 долга. Осталось долга 198 ккал.» (the bot's message has the unit twice).
    let (minus, repaid_n) = (fmt::MINUS, fmt::int(repaid));
    let mut msg = tf!("{minus}{repaid_n} долга.", "{minus}{repaid_n} of debt.");
    if repaid < earned {
        let repaid_kcal = fmt::kcal(repaid as f64);
        msg.push_str(&tf!(
            " Насчитал {earned_kcal}, но долга оставалось только {repaid_kcal} — остальное в норму не добавляю, в расчёт веса оно войдёт.",
            " Counted {earned_kcal}, but only {repaid_kcal} of debt was left — the rest doesn't go into the target, it counts toward your weight estimate."
        ));
    }
    if left > 0 {
        let left = fmt::kcal(left as f64);
        msg.push_str(&tf!(" Осталось долга {left}.", " {left} of debt left."));
    } else {
        msg.push_str(t!(" Долг закрыт.", " Debt cleared."));
    }
    msg
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn kind(k: &str) -> ActivityKind {
        activity_kinds().into_iter().find(|a| a.kind == k).unwrap()
    }

    fn mock_bank() -> Bank {
        let today = date(2026, 12, 26);
        let day = |d: i8, carried, credits: Vec<(String, i64)>| BankDay {
            date: date(2026, 12, d),
            base: 2100,
            carried,
            credits,
        };
        Bank {
            norm: 2100,
            days: vec![
                day(26, -200, vec![("прогулка".into(), 72)]),
                day(27, -200, vec![]),
                day(28, -200, vec![]),
            ],
            credits: vec![],
            story: None,
            note: None,
        }
        .tap(|b| assert_eq!(b.days[0].date, today))
    }

    trait Tap: Sized {
        fn tap(self, f: impl FnOnce(&Self)) -> Self {
            f(&self);
            self
        }
    }
    impl Tap for Bank {}

    #[test]
    fn the_bot_maths_reproduce_the_board() {
        let kg = 84.;
        let run = kind("run");
        assert_eq!(run.minutes_for_km(5.), 33);
        assert_eq!(run.burned(33, kg), 330);
        let debt = 528;
        let m = run.minutes_for(debt, kg);
        assert_eq!(m, 53);
        assert_eq!(km_label(run.km_for_minutes(m)), "7,9\u{00A0}км");
        let walk = kind("walk");
        assert_eq!(walk.minutes_for(debt, kg), 170);
        assert_eq!(duration(170), "2\u{00A0}ч 50\u{00A0}мин");
        assert_eq!(km_label(walk.km_for_minutes(170)), "14\u{00A0}км");
        let bike = kind("bike");
        assert_eq!(bike.minutes_for(debt, kg), 73);
        assert_eq!(km_label(bike.km_for_minutes(73)), "22\u{00A0}км");
        assert!((kind("stairs").floors_per_minute() - 4.578).abs() < 0.01);
        assert_eq!(kind("walk").icon(), Ic::Footprints);
        assert_eq!(kind("swim").icon(), Ic::Waves);
    }

    #[test]
    fn the_schedule_and_the_spread() {
        let today = date(2026, 12, 26);
        let mut b = mock_bank();
        assert_eq!(b.total(), -528);
        assert_eq!(b.debt(), 528);
        assert_eq!(b.days[0].effective(), 1972);
        assert_eq!(b.days[1].effective(), 1900);
        let opts: Vec<i64> = b.spread_options().iter().map(|o| o.per_day).collect();
        assert_eq!(opts, vec![-176, -106, -75, -38]);
        assert_eq!(b.default_spread().unwrap().days, 5);
        assert_eq!(
            b.default_spread().unwrap().action(),
            "Разложить на 5\u{00A0}дней · \u{2212}106 в день"
        );
        let (rows, after) = b.rows(today);
        assert_eq!(rows.len(), 3);
        assert_eq!(after, Some(date(2026, 12, 29)));
        assert_eq!(
            b.days[1].a11y(today),
            "Воскресенье, 27\u{00A0}декабря: норма 1\u{202F}900, банк минус 200"
        );
        let eq = b.equivalents(&activity_kinds(), 84.);
        assert_eq!(
            eq.iter().map(|e| e.minutes).collect::<Vec<_>>(),
            vec![170, 53, 73]
        );
        b.respread(5, today);
        assert_eq!(b.total(), -528);
        assert_eq!(
            b.days.iter().map(|d| d.carried).collect::<Vec<_>>(),
            vec![-106, -106, -106, -105, -105]
        );
        assert_eq!(
            b.story.as_deref(),
            Some("Разложили поровну на 5\u{00A0}дней: по \u{2212}106 в день.")
        );
        b.respread(7, today);
        assert_eq!(
            b.story.as_deref(),
            Some("Разложили поровну на 7\u{00A0}дней: по \u{2212}75 в день."),
            "the option's round(528 / 7), not the first day's 76"
        );
    }

    #[test]
    fn workouts_repay_the_nearest_days_first() {
        let mut b = mock_bank();
        let paid = b.repay(330, "пробежка");
        assert_eq!(
            paid,
            vec![
                (date(2026, 12, 26), 128),
                (date(2026, 12, 27), 200),
                (date(2026, 12, 28), 2)
            ]
        );
        assert_eq!(b.debt(), 198);
        assert_eq!(
            activity_message(330, 330, 528),
            "\u{2212}330 долга. Осталось долга 198\u{00A0}ккал."
        );
        assert_eq!(
            activity_message(530, 528, 528),
            "\u{2212}528 долга. Насчитал 530\u{00A0}ккал, но долга оставалось только 528\u{00A0}ккал — остальное в норму не добавляю, в расчёт веса оно войдёт. Долг закрыт."
        );
    }

    #[test]
    fn the_story_names_the_walk() {
        let walk = Credit {
            id: 1,
            kind: "walk".into(),
            title: "Прогулка 25\u{00A0}мин".into(),
            km: 2.1,
            repaid: 72,
            source: CreditSource::Health,
            external_id: Some("hk-1".into()),
            at: Clock::hm(10, 5),
        };
        assert_eq!(
            carry_story(600, false, 3, 200, std::slice::from_ref(&walk)),
            "Вчера перебор 600 — бывает. Разложили на 3\u{00A0}дня по \u{2212}200, прогулка из Здоровья уже вернула 72."
        );
        assert_eq!(walk.sub(), "2,1\u{00A0}км · из Здоровья, 10:05");
    }

    #[test]
    fn the_bank_reads_in_english() {
        use crate::i18n::{Locale, with_locale};
        with_locale(Locale::En, || {
            let today = date(2026, 12, 26);
            let b = mock_bank();
            assert_eq!(
                b.default_spread().unwrap().action(),
                "Spread over 5\u{00A0}days · \u{2212}106 a day"
            );
            assert_eq!(
                b.days[1].a11y(today),
                "Sunday, December\u{00A0}27: target 1,900, bank minus 200"
            );
            assert_eq!(kind("run").name, "Running");
            assert_eq!(km_label(7.94), "7.9\u{00A0}km");
            assert_eq!(floors_label(1), "1\u{00A0}floor");
            assert_eq!(
                activity_message(330, 330, 528),
                "\u{2212}330 of debt. 198\u{00A0}kcal of debt left."
            );
            assert_eq!(
                activity_message(90, 0, 0),
                "Logged 90\u{00A0}kcal of activity. No debt, so the target stays the same, but it counts toward your weight estimate."
            );
            let walk = Credit {
                id: 1,
                kind: "walk".into(),
                title: "Walk 25\u{00A0}min".into(),
                km: 2.1,
                repaid: 72,
                source: CreditSource::Health,
                external_id: None,
                at: Clock::hm(10, 5),
            };
            assert_eq!(
                carry_story(600, false, 3, 200, std::slice::from_ref(&walk)),
                "Yesterday you went 600 over — it happens. Spread over 3\u{00A0}days at \u{2212}200 a day, and a walk from Health already gave back 72."
            );
            assert_eq!(
                carry_story(300, true, 2, 150, &[]),
                "Yesterday you were 300 under — added +150 a day for 2\u{00A0}days."
            );
            assert_eq!(walk.sub(), "2.1\u{00A0}km · from Health, 10:05");
            assert_eq!(credit_word("bike").0, "bike ride");
        });
    }
}
