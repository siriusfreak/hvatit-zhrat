//! Numbers, units, plurals, dates and durations of the current language ([`crate::i18n`]), shared by the UI,
//! notifications and progress messages.
//!
//! Russian: thousands grouped with U+202F NARROW NO-BREAK SPACE («1 840»), decimals with a comma («1,5 л»),
//! «24 дек», «чт, 24 дек». English (US, metric): thousands with a comma («1,840»), decimals with a point
//! («1.5 L»), «Dec 24», «Thu, Dec 24», «Dec 24, 2025». In both a number and its unit are joined by U+00A0 NO-BREAK
//! SPACE («1 840 ккал», «1,840 kcal», never broken across lines; English «42%» has none), negative numbers take
//! the minus sign U+2212, and times of day are 24-hour («13:05», ADR-0003). The UI fonts must carry U+202F and
//! U+2212.
use jiff::{
    Timestamp,
    civil::{Date, Weekday},
    tz::TimeZone,
};

use crate::i18n::{Locale, current};

/// Thousands separator of Russian.
pub const THIN: char = '\u{202F}';
/// Between a number and its unit.
pub const NBSP: char = '\u{00A0}';
pub const MINUS: char = '\u{2212}';

/// The thousands separator of the current language: U+202F in Russian, «,» in English.
pub fn group_sep() -> char {
    current().pick(THIN, ',')
}

/// The decimal separator of the current language: «,» in Russian, «.» in English.
pub fn decimal_sep() -> char {
    current().pick(',', '.')
}

/// Groups an integer by thousands: 1840 → «1 840» / «1,840», −12500 → «−12 500» / «−12,500».
pub fn int(v: i64) -> String {
    let sep = group_sep();
    let digits = v.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + 8);
    if v < 0 {
        out.push(MINUS);
    }
    let len = digits.len();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(ch);
    }
    out
}

/// Rounds to an integer and groups it; NaN and infinities become «—».
pub fn number(v: f64) -> String {
    if !v.is_finite() {
        return "—".to_string();
    }
    int(v.round() as i64)
}

/// At most `max_frac` fraction digits, trailing zeros dropped: 1.5 → «1,5» / «1.5», 2.0 → «2»,
/// 1234.56 (1) → «1 234,6» / «1,234.6».
pub fn decimal(v: f64, max_frac: u32) -> String {
    if !v.is_finite() {
        return "—".to_string();
    }
    let scale = 10i64.pow(max_frac.min(6));
    let r = (v * scale as f64).round() as i64;
    let (ip, fp) = (
        r.unsigned_abs() / scale as u64,
        r.unsigned_abs() % scale as u64,
    );
    let mut out = int(ip as i64);
    if r < 0 {
        out.insert(0, MINUS);
    }
    if fp > 0 {
        let frac = format!("{fp:0width$}", width = max_frac as usize);
        out.push(decimal_sep());
        out.push_str(frac.trim_end_matches('0'));
    }
    out
}

fn with_unit(n: String, unit: &str) -> String {
    format!("{n}{NBSP}{unit}")
}

/// The units of the current language: kcal, g, ml, L, kg, km.
pub mod units {
    pub fn kcal() -> &'static str {
        t!("ккал", "kcal")
    }
    pub fn g() -> &'static str {
        t!("г", "g")
    }
    pub fn ml() -> &'static str {
        t!("мл", "ml")
    }
    pub fn l() -> &'static str {
        t!("л", "L")
    }
    pub fn kg() -> &'static str {
        t!("кг", "kg")
    }
    pub fn km() -> &'static str {
        t!("км", "km")
    }
    /// «мин» / «min».
    pub fn min() -> &'static str {
        t!("мин", "min")
    }
    /// «ч» / «h».
    pub fn h() -> &'static str {
        t!("ч", "h")
    }
    /// «с» / «s».
    pub fn s() -> &'static str {
        t!("с", "s")
    }
}

/// «1 840 ккал» / «1,840 kcal».
pub fn kcal(v: f64) -> String {
    with_unit(number(v), units::kcal())
}

/// «32 г», with a tenth when there is one: «20,5 г» / «20.5 g» (a weight typed by hand reads back as typed).
pub fn grams(v: f64) -> String {
    with_unit(decimal(v, 1), units::g())
}

/// «250 мл» / «250 ml».
pub fn ml(v: i64) -> String {
    with_unit(int(v), units::ml())
}

/// «1,5 л» / «1.5 L», «2,25 л».
pub fn liters(ml: i64) -> String {
    with_unit(decimal(ml as f64 / 1000.0, 2), units::l())
}

/// Water as people say it: «750 мл» below a litre, «1,5 л» from a litre on.
pub fn water(ml_value: i64) -> String {
    if ml_value.abs() < 1000 {
        ml(ml_value)
    } else {
        liters(ml_value)
    }
}

/// «81,2 кг» / «81.2 kg».
pub fn kg(v: f64) -> String {
    with_unit(decimal(v, 1), units::kg())
}

/// «5,1 км» / «5.1 km».
pub fn km(v: f64) -> String {
    with_unit(decimal(v, 1), units::km())
}

/// «42 %» / «42%».
pub fn percent(v: f64) -> String {
    match current() {
        Locale::Ru => with_unit(number(v), "%"),
        Locale::En => format!("{}%", number(v)),
    }
}

/// A word that agrees with a count, in both languages: Russian one (1, 21, 101), few (2–4, 22–24), many (0,
/// 5–20, 25–30, 11–14); English one (1) and other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Forms {
    pub one: &'static str,
    pub few: &'static str,
    pub many: &'static str,
    pub en_one: &'static str,
    pub en_other: &'static str,
}

/// `forms(["приём", "приёма", "приёмов"], ["meal", "meals"])`.
pub const fn forms(ru: [&'static str; 3], en: [&'static str; 2]) -> Forms {
    Forms {
        one: ru[0],
        few: ru[1],
        many: ru[2],
        en_one: en[0],
        en_other: en[1],
    }
}

/// The plural category of `n`, for words that must agree with a count (a verb: «ждёт» / «ждут», «is» / «are»).
/// English has two: [`Plural::One`] and [`Plural::Many`] (its «other»); `Few` is Russian only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plural {
    One,
    Few,
    Many,
}

/// The category of `n` in the current language.
pub fn plural_of(n: i64) -> Plural {
    plural_in(current(), n)
}

/// The category of `n` in `l`.
pub fn plural_in(l: Locale, n: i64) -> Plural {
    let n = n.unsigned_abs();
    if l == Locale::En {
        return if n == 1 { Plural::One } else { Plural::Many };
    }
    let (d10, d100) = (n % 10, n % 100);
    if d10 == 1 && d100 != 11 {
        Plural::One
    } else if (2..=4).contains(&d10) && !(12..=14).contains(&d100) {
        Plural::Few
    } else {
        Plural::Many
    }
}

impl Forms {
    /// The form for `n` in the current language.
    pub fn of(&self, n: i64) -> &'static str {
        match (current(), plural_of(n)) {
            (Locale::En, Plural::One) => self.en_one,
            (Locale::En, _) => self.en_other,
            (Locale::Ru, Plural::One) => self.one,
            (Locale::Ru, Plural::Few) => self.few,
            (Locale::Ru, Plural::Many) => self.many,
        }
    }
}

/// The form of a word for `n`: plural(3, MEALS) → «приёма» / «meals».
pub fn plural(n: i64, f: Forms) -> &'static str {
    f.of(n)
}

/// A count with its word: «3 приёма» / «3 meals», «1 840 шагов» / «1,840 steps».
pub fn count(n: i64, f: Forms) -> String {
    format!("{}{NBSP}{}", int(n), plural(n, f))
}

/// Ready-made word forms.
pub mod words {
    use super::{Forms, forms};

    pub const MEALS: Forms = forms(["приём", "приёма", "приёмов"], ["meal", "meals"]);
    pub const MEALS_FOOD: Forms = forms(
        ["приём пищи", "приёма пищи", "приёмов пищи"],
        ["meal", "meals"],
    );
    pub const DRAFTS: Forms = forms(["черновик", "черновика", "черновиков"], ["draft", "drafts"]);
    pub const PHOTOS: Forms = forms(["фото", "фото", "фото"], ["photo", "photos"]);
    pub const RECEIPTS: Forms = forms(["чек", "чека", "чеков"], ["receipt", "receipts"]);
    pub const DAYS: Forms = forms(["день", "дня", "дней"], ["day", "days"]);
    pub const HOURS: Forms = forms(["час", "часа", "часов"], ["hour", "hours"]);
    pub const MINUTES: Forms = forms(["минута", "минуты", "минут"], ["minute", "minutes"]);
    pub const GLASSES: Forms = forms(["стакан", "стакана", "стаканов"], ["glass", "glasses"]);
    pub const WORKOUTS: Forms = forms(
        ["тренировка", "тренировки", "тренировок"],
        ["workout", "workouts"],
    );
    pub const STEPS: Forms = forms(["шаг", "шага", "шагов"], ["step", "steps"]);
    pub const ITEMS: Forms = forms(["позиция", "позиции", "позиций"], ["item", "items"]);
    pub const QUESTIONS: Forms =
        forms(["вопрос", "вопроса", "вопросов"], ["question", "questions"]);
    pub const ENTRIES: Forms = forms(["запись", "записи", "записей"], ["entry", "entries"]);
}

/// «пн» / «Mon».
pub fn weekday_short(w: Weekday) -> &'static str {
    let i = w.to_monday_zero_offset() as usize;
    current().pick(
        ["пн", "вт", "ср", "чт", "пт", "сб", "вс"][i],
        ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][i],
    )
}

/// «понедельник» / «Monday» (Russian lower case inside a sentence, English always capitalised).
pub fn weekday_full(w: Weekday) -> &'static str {
    let i = w.to_monday_zero_offset() as usize;
    current().pick(
        [
            "понедельник",
            "вторник",
            "среда",
            "четверг",
            "пятница",
            "суббота",
            "воскресенье",
        ][i],
        [
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
            "Sunday",
        ][i],
    )
}

const MONTHS_SHORT: [&str; 12] = [
    "янв", "фев", "мар", "апр", "мая", "июн", "июл", "авг", "сен", "окт", "ноя", "дек",
];
const MONTHS_GEN: [&str; 12] = [
    "января",
    "февраля",
    "марта",
    "апреля",
    "мая",
    "июня",
    "июля",
    "августа",
    "сентября",
    "октября",
    "ноября",
    "декабря",
];
const MONTHS_SHORT_EN: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const MONTHS_EN: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn month_index(month: i8) -> usize {
    (month.clamp(1, 12) - 1) as usize
}

/// Abbreviated month: 12 → «дек» (genitive) / «Dec».
pub fn month_short(month: i8) -> &'static str {
    let i = month_index(month);
    current().pick(MONTHS_SHORT[i], MONTHS_SHORT_EN[i])
}

/// The month as a date names it: 12 → «декабря» (genitive) / «December».
pub fn month_genitive(month: i8) -> &'static str {
    let i = month_index(month);
    current().pick(MONTHS_GEN[i], MONTHS_EN[i])
}

/// «24 дек» / «Dec 24».
pub fn date_short(d: Date) -> String {
    match current() {
        Locale::Ru => format!("{}{NBSP}{}", d.day(), month_short(d.month())),
        Locale::En => format!("{}{NBSP}{}", month_short(d.month()), d.day()),
    }
}

/// «24 декабря» / «December 24», with the year when it is not `this_year`: «24 декабря 2025» /
/// «December 24, 2025».
pub fn date_long(d: Date, this_year: i16) -> String {
    let m = month_genitive(d.month());
    match (current(), d.year() == this_year) {
        (Locale::Ru, true) => format!("{}{NBSP}{m}", d.day()),
        (Locale::Ru, false) => format!("{}{NBSP}{m} {}", d.day(), d.year()),
        (Locale::En, true) => format!("{m}{NBSP}{}", d.day()),
        (Locale::En, false) => format!("{m}{NBSP}{}, {}", d.day(), d.year()),
    }
}

/// «сегодня» / «today», «вчера» / «yesterday», «завтра» / «tomorrow», otherwise «чт, 24 дек» / «Thu, Dec 24»
/// (and the year when it differs: «ср, 24 дек 2025» / «Wed, Dec 24, 2025»).
pub fn day_label(d: Date, today: Date) -> String {
    if d == today {
        return t!("сегодня", "today").to_string();
    }
    if today.yesterday().ok() == Some(d) {
        return t!("вчера", "yesterday").to_string();
    }
    if today.tomorrow().ok() == Some(d) {
        return t!("завтра", "tomorrow").to_string();
    }
    let base = format!("{}, {}", weekday_short(d.weekday()), date_short(d));
    if d.year() == today.year() {
        base
    } else {
        tf!("{base} {}", "{base}, {}", d.year())
    }
}

/// The first letter upper-cased: «Сегодня».
pub fn capitalize(s: &str) -> String {
    let mut it = s.chars();
    match it.next() {
        Some(c) => c.to_uppercase().chain(it).collect(),
        None => String::new(),
    }
}

/// «09:05» (24-hour in both languages).
pub fn clock(hour: i8, minute: i8) -> String {
    format!("{hour:02}:{minute:02}")
}

/// Local time of an instant: «13:05».
pub fn time(ts: Timestamp, tz: &TimeZone) -> String {
    let z = ts.to_zoned_datetime(tz.clone());
    clock(z.hour(), z.minute())
}

pub fn time_ms(ms: i64, tz: &TimeZone) -> String {
    time(crate::time::timestamp(ms), tz)
}

/// «1 ч 10 мин» / «1 h 10 min», «45 мин», «2 ч», «0 мин».
pub fn duration_min(minutes: i64) -> String {
    let minutes = minutes.max(0);
    let (h, m) = (minutes / 60, minutes % 60);
    let (uh, um) = (units::h(), units::min());
    match (h, m) {
        (0, m) => format!("{m}{NBSP}{um}"),
        (h, 0) => format!("{}{NBSP}{uh}", int(h)),
        (h, m) => format!("{}{NBSP}{uh} {m}{NBSP}{um}", int(h)),
    }
}

/// A duration rounded to minutes; under a minute «меньше минуты» / «less than a minute».
pub fn duration(d: std::time::Duration) -> String {
    let secs = d.as_secs();
    if secs < 60 {
        return t!("меньше минуты", "less than a minute").to_string();
    }
    duration_min(((secs + 30) / 60) as i64)
}

/// How long ago, as a status line says it: «только что» / «just now», «5 мин назад» / «5 min ago», «2 ч назад»,
/// «вчера в 13:05» / «yesterday at 13:05», «24 дек в 13:05» / «Dec 24 at 13:05».
pub fn ago(now_ms: i64, then_ms: i64, tz: &TimeZone) -> String {
    let diff = now_ms - then_ms;
    if diff < 60_000 {
        return t!("только что", "just now").to_string();
    }
    if diff < 3_600_000 {
        let m = diff / 60_000;
        return tf!("{m}{NBSP}мин назад", "{m}{NBSP}min ago");
    }
    let today = crate::time::local_date(now_ms, tz);
    let day = crate::time::local_date(then_ms, tz);
    if diff < 6 * 3_600_000 && day == today {
        let h = diff / 3_600_000;
        return tf!("{h}{NBSP}ч назад", "{h}{NBSP}h ago");
    }
    let at = time_ms(then_ms, tz);
    if day == today {
        tf!("сегодня в {at}", "today at {at}")
    } else if today.yesterday().ok() == Some(day) {
        tf!("вчера в {at}", "yesterday at {at}")
    } else {
        let d = date_short(day);
        tf!("{d} в {at}", "{d} at {at}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};
    use jiff::civil::date;

    #[test]
    fn integers_are_grouped_with_a_narrow_space() {
        with_locale(Locale::Ru, || {
            assert_eq!(int(0), "0");
            assert_eq!(int(999), "999");
            assert_eq!(int(1840), "1\u{202F}840");
            assert_eq!(int(1_000_000), "1\u{202F}000\u{202F}000");
            assert_eq!(int(-12500), "\u{2212}12\u{202F}500");
            assert_eq!(number(1839.6), "1\u{202F}840");
            assert_eq!(number(f64::NAN), "—");
        })
    }

    #[test]
    fn decimals_use_a_comma() {
        with_locale(Locale::Ru, || {
            assert_eq!(decimal(1.5, 1), "1,5");
            assert_eq!(decimal(2.0, 1), "2");
            assert_eq!(decimal(1234.56, 1), "1\u{202F}234,6");
            assert_eq!(decimal(2.25, 2), "2,25");
            assert_eq!(decimal(0.05, 2), "0,05");
            assert_eq!(decimal(-0.04, 1), "0");
            assert_eq!(decimal(-1.5, 1), "\u{2212}1,5");
        })
    }

    #[test]
    fn units() {
        with_locale(Locale::Ru, || {
            assert_eq!(kcal(1840.0), "1\u{202F}840\u{00A0}ккал");
            assert_eq!(kcal(-120.4), "\u{2212}120\u{00A0}ккал");
            assert_eq!(grams(32.0), "32\u{00A0}г");
            assert_eq!(grams(20.5), "20,5\u{00A0}г");
            assert_eq!(grams(2.54), "2,5\u{00A0}г");
            assert_eq!(ml(250), "250\u{00A0}мл");
            assert_eq!(water(750), "750\u{00A0}мл");
            assert_eq!(water(1500), "1,5\u{00A0}л");
            assert_eq!(water(2000), "2\u{00A0}л");
            assert_eq!(kg(81.24), "81,2\u{00A0}кг");
            assert_eq!(km(5.1), "5,1\u{00A0}км");
            assert_eq!(percent(42.4), "42\u{00A0}%");
        })
    }

    #[test]
    fn plurals() {
        with_locale(Locale::Ru, || {
            let cases = [
                (0, "приёмов"),
                (1, "приём"),
                (2, "приёма"),
                (4, "приёма"),
                (5, "приёмов"),
                (11, "приёмов"),
                (12, "приёмов"),
                (14, "приёмов"),
                (21, "приём"),
                (22, "приёма"),
                (25, "приёмов"),
                (101, "приём"),
                (111, "приёмов"),
                (112, "приёмов"),
                (1001, "приём"),
                (-3, "приёма"),
            ];
            for (n, want) in cases {
                assert_eq!(plural(n, words::MEALS), want, "{n}");
            }
            assert_eq!(count(3, words::DRAFTS), "3\u{00A0}черновика");
            assert_eq!(count(1840, words::STEPS), "1\u{202F}840\u{00A0}шагов");
            assert_eq!(count(2, words::MEALS_FOOD), "2\u{00A0}приёма пищи");
            assert_eq!(plural_of(21), Plural::One);
        })
    }

    #[test]
    fn day_labels() {
        with_locale(Locale::Ru, || {
            let today = date(2026, 12, 26); // Saturday
            assert_eq!(day_label(today, today), "сегодня");
            assert_eq!(day_label(date(2026, 12, 25), today), "вчера");
            assert_eq!(day_label(date(2026, 12, 27), today), "завтра");
            assert_eq!(day_label(date(2026, 12, 24), today), "чт, 24\u{00A0}дек");
            assert_eq!(
                day_label(date(2025, 12, 24), today),
                "ср, 24\u{00A0}дек 2025"
            );
            assert_eq!(day_label(date(2026, 5, 9), today), "сб, 9\u{00A0}мая");
            // Across a year boundary «вчера» still works.
            assert_eq!(day_label(date(2026, 12, 31), date(2027, 1, 1)), "вчера");
            assert_eq!(capitalize("сегодня"), "Сегодня");
            assert_eq!(date_long(date(2026, 3, 8), 2026), "8\u{00A0}марта");
            assert_eq!(date_long(date(2025, 3, 8), 2026), "8\u{00A0}марта 2025");
        })
    }

    #[test]
    fn times_and_durations() {
        with_locale(Locale::Ru, || {
            let tz = crate::time::zone("Europe/Berlin");
            // 2026-12-26T10:00:00+01:00
            assert_eq!(time_ms(1_798_275_600_000, &tz), "10:00");
            assert_eq!(clock(9, 5), "09:05");
            assert_eq!(duration_min(70), "1\u{00A0}ч 10\u{00A0}мин");
            assert_eq!(duration_min(45), "45\u{00A0}мин");
            assert_eq!(duration_min(120), "2\u{00A0}ч");
            assert_eq!(duration_min(-5), "0\u{00A0}мин");
            assert_eq!(
                duration(std::time::Duration::from_secs(4210)),
                "1\u{00A0}ч 10\u{00A0}мин"
            );
            assert_eq!(
                duration(std::time::Duration::from_secs(20)),
                "меньше минуты"
            );
        })
    }

    #[test]
    fn ago_reads_naturally() {
        with_locale(Locale::Ru, || {
            let tz = crate::time::zone("Europe/Berlin");
            let now = 1_798_275_600_000; // 10:00 on the 26th
            assert_eq!(ago(now, now - 10_000, &tz), "только что");
            assert_eq!(ago(now, now - 5 * 60_000, &tz), "5\u{00A0}мин назад");
            assert_eq!(ago(now, now - 2 * 3_600_000, &tz), "2\u{00A0}ч назад");
            assert_eq!(ago(now, now - 14 * 3_600_000, &tz), "вчера в 20:00");
            assert_eq!(ago(now, now - 3 * 86_400_000, &tz), "23\u{00A0}дек в 10:00");
        })
    }

    #[test]
    fn english_numbers_units_and_dates() {
        with_locale(Locale::En, || {
            assert_eq!(int(1840), "1,840");
            assert_eq!(int(-12500), "\u{2212}12,500");
            assert_eq!(decimal(1234.56, 1), "1,234.6");
            assert_eq!(decimal(-1.5, 1), "\u{2212}1.5");
            assert_eq!(kcal(1840.0), "1,840\u{00A0}kcal");
            assert_eq!(grams(2.54), "2.5\u{00A0}g");
            assert_eq!(water(750), "750\u{00A0}ml");
            assert_eq!(water(1500), "1.5\u{00A0}L");
            assert_eq!(kg(81.24), "81.2\u{00A0}kg");
            assert_eq!(percent(42.4), "42%");
            assert_eq!(count(1, words::MEALS), "1\u{00A0}meal");
            assert_eq!(count(21, words::MEALS), "21\u{00A0}meals");
            assert_eq!(count(0, words::ENTRIES), "0\u{00A0}entries");
            assert_eq!(plural_of(1), Plural::One);
            assert_eq!(plural_of(3), Plural::Many);
            let today = date(2026, 12, 26);
            assert_eq!(day_label(today, today), "today");
            assert_eq!(day_label(date(2026, 12, 25), today), "yesterday");
            assert_eq!(day_label(date(2026, 12, 24), today), "Thu, Dec\u{00A0}24");
            assert_eq!(
                day_label(date(2025, 12, 24), today),
                "Wed, Dec\u{00A0}24, 2025"
            );
            assert_eq!(date_long(date(2026, 3, 8), 2026), "March\u{00A0}8");
            assert_eq!(date_long(date(2025, 3, 8), 2026), "March\u{00A0}8, 2025");
            assert_eq!(weekday_full(Weekday::Sunday), "Sunday");
            assert_eq!(duration_min(70), "1\u{00A0}h 10\u{00A0}min");
            assert_eq!(
                duration(std::time::Duration::from_secs(20)),
                "less than a minute"
            );
            let tz = crate::time::zone("Europe/Berlin");
            let now = 1_798_275_600_000;
            assert_eq!(ago(now, now - 10_000, &tz), "just now");
            assert_eq!(ago(now, now - 5 * 60_000, &tz), "5\u{00A0}min ago");
            assert_eq!(ago(now, now - 14 * 3_600_000, &tz), "yesterday at 20:00");
            assert_eq!(
                ago(now, now - 3 * 86_400_000, &tz),
                "Dec\u{00A0}23 at 10:00"
            );
        });
    }
}
