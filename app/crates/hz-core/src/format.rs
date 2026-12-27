//! Russian formatting shared by the UI, notifications and progress messages.
//!
//! Typography: thousands are grouped with U+202F NARROW NO-BREAK SPACE («1 840»), a number and its unit are
//! joined by U+00A0 NO-BREAK SPACE («1 840 ккал», never broken across lines), decimals use a comma («1,5 л»),
//! negative numbers the minus sign U+2212 («−120 ккал»). The UI fonts must carry U+202F and U+2212.
use jiff::{
    Timestamp,
    civil::{Date, Weekday},
    tz::TimeZone,
};

/// Thousands separator.
pub const THIN: char = '\u{202F}';
/// Between a number and its unit.
pub const NBSP: char = '\u{00A0}';
pub const MINUS: char = '\u{2212}';

/// Groups an integer by thousands: 1840 → «1 840», −12500 → «−12 500».
pub fn int(v: i64) -> String {
    let digits = v.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + 8);
    if v < 0 {
        out.push(MINUS);
    }
    let len = digits.len();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(THIN);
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

/// At most `max_frac` fraction digits, trailing zeros dropped: 1.5 → «1,5», 2.0 → «2», 1234.56 (1) → «1 234,6».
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
        out.push(',');
        out.push_str(frac.trim_end_matches('0'));
    }
    out
}

fn with_unit(n: String, unit: &str) -> String {
    format!("{n}{NBSP}{unit}")
}

/// «1 840 ккал».
pub fn kcal(v: f64) -> String {
    with_unit(number(v), "ккал")
}

/// «32 г»; below 10 g one decimal: «2,5 г».
pub fn grams(v: f64) -> String {
    let n = if v.abs() < 10.0 {
        decimal(v, 1)
    } else {
        number(v)
    };
    with_unit(n, "г")
}

/// «250 мл».
pub fn ml(v: i64) -> String {
    with_unit(int(v), "мл")
}

/// «1,5 л», «2,25 л».
pub fn liters(ml: i64) -> String {
    with_unit(decimal(ml as f64 / 1000.0, 2), "л")
}

/// Water as people say it: «750 мл» below a litre, «1,5 л» from a litre on.
pub fn water(ml_value: i64) -> String {
    if ml_value.abs() < 1000 {
        ml(ml_value)
    } else {
        liters(ml_value)
    }
}

/// «81,2 кг».
pub fn kg(v: f64) -> String {
    with_unit(decimal(v, 1), "кг")
}

/// «5,1 км».
pub fn km(v: f64) -> String {
    with_unit(decimal(v, 1), "км")
}

/// «42 %».
pub fn percent(v: f64) -> String {
    with_unit(number(v), "%")
}

/// Russian plural forms: one (1, 21, 101), few (2–4, 22–24), many (0, 5–20, 25–30, 11–14).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Forms {
    pub one: &'static str,
    pub few: &'static str,
    pub many: &'static str,
}

pub const fn forms(one: &'static str, few: &'static str, many: &'static str) -> Forms {
    Forms { one, few, many }
}

/// The plural category of `n`, for words that must agree with a count (a verb: «ждёт» / «ждут»).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plural {
    One,
    Few,
    Many,
}

pub fn plural_of(n: i64) -> Plural {
    let n = n.unsigned_abs();
    let (d10, d100) = (n % 10, n % 100);
    if d10 == 1 && d100 != 11 {
        Plural::One
    } else if (2..=4).contains(&d10) && !(12..=14).contains(&d100) {
        Plural::Few
    } else {
        Plural::Many
    }
}

/// The form of a word for `n`: plural(3, MEALS) → «приёма».
pub fn plural(n: i64, f: Forms) -> &'static str {
    match plural_of(n) {
        Plural::One => f.one,
        Plural::Few => f.few,
        Plural::Many => f.many,
    }
}

/// A count with its word: «3 приёма», «1 840 шагов».
pub fn count(n: i64, f: Forms) -> String {
    format!("{}{NBSP}{}", int(n), plural(n, f))
}

/// Ready-made word forms.
pub mod words {
    use super::{Forms, forms};

    pub const MEALS: Forms = forms("приём", "приёма", "приёмов");
    pub const MEALS_FOOD: Forms = forms("приём пищи", "приёма пищи", "приёмов пищи");
    pub const DRAFTS: Forms = forms("черновик", "черновика", "черновиков");
    pub const PHOTOS: Forms = forms("фото", "фото", "фото");
    pub const RECEIPTS: Forms = forms("чек", "чека", "чеков");
    pub const DAYS: Forms = forms("день", "дня", "дней");
    pub const HOURS: Forms = forms("час", "часа", "часов");
    pub const MINUTES: Forms = forms("минута", "минуты", "минут");
    pub const GLASSES: Forms = forms("стакан", "стакана", "стаканов");
    pub const WORKOUTS: Forms = forms("тренировка", "тренировки", "тренировок");
    pub const STEPS: Forms = forms("шаг", "шага", "шагов");
    pub const ITEMS: Forms = forms("позиция", "позиции", "позиций");
    pub const QUESTIONS: Forms = forms("вопрос", "вопроса", "вопросов");
    pub const ENTRIES: Forms = forms("запись", "записи", "записей");
}

pub fn weekday_short(w: Weekday) -> &'static str {
    match w {
        Weekday::Monday => "пн",
        Weekday::Tuesday => "вт",
        Weekday::Wednesday => "ср",
        Weekday::Thursday => "чт",
        Weekday::Friday => "пт",
        Weekday::Saturday => "сб",
        Weekday::Sunday => "вс",
    }
}

pub fn weekday_full(w: Weekday) -> &'static str {
    match w {
        Weekday::Monday => "понедельник",
        Weekday::Tuesday => "вторник",
        Weekday::Wednesday => "среда",
        Weekday::Thursday => "четверг",
        Weekday::Friday => "пятница",
        Weekday::Saturday => "суббота",
        Weekday::Sunday => "воскресенье",
    }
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

/// Abbreviated month in the genitive: 12 → «дек».
pub fn month_short(month: i8) -> &'static str {
    MONTHS_SHORT[(month.clamp(1, 12) - 1) as usize]
}

/// Month in the genitive: 12 → «декабря».
pub fn month_genitive(month: i8) -> &'static str {
    MONTHS_GEN[(month.clamp(1, 12) - 1) as usize]
}

/// «24 дек».
pub fn date_short(d: Date) -> String {
    format!("{}{NBSP}{}", d.day(), month_short(d.month()))
}

/// «24 декабря», with the year when it is not `this_year`: «24 декабря 2025».
pub fn date_long(d: Date, this_year: i16) -> String {
    if d.year() == this_year {
        format!("{}{NBSP}{}", d.day(), month_genitive(d.month()))
    } else {
        format!(
            "{}{NBSP}{} {}",
            d.day(),
            month_genitive(d.month()),
            d.year()
        )
    }
}

/// «сегодня», «вчера», «завтра», otherwise «чт, 24 дек» (and the year when it differs: «ср, 24 дек 2025»).
pub fn day_label(d: Date, today: Date) -> String {
    if d == today {
        return "сегодня".to_string();
    }
    if today.yesterday().ok() == Some(d) {
        return "вчера".to_string();
    }
    if today.tomorrow().ok() == Some(d) {
        return "завтра".to_string();
    }
    let base = format!("{}, {}", weekday_short(d.weekday()), date_short(d));
    if d.year() == today.year() {
        base
    } else {
        format!("{base} {}", d.year())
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

/// «09:05».
pub fn clock(hour: i8, minute: i8) -> String {
    format!("{hour:02}:{minute:02}")
}

/// Local time of an instant: «13:05».
pub fn time(ts: Timestamp, tz: &TimeZone) -> String {
    let z = ts.to_zoned(tz.clone());
    clock(z.hour(), z.minute())
}

pub fn time_ms(ms: i64, tz: &TimeZone) -> String {
    time(crate::time::timestamp(ms), tz)
}

/// «1 ч 10 мин», «45 мин», «2 ч», «0 мин».
pub fn duration_min(minutes: i64) -> String {
    let minutes = minutes.max(0);
    let (h, m) = (minutes / 60, minutes % 60);
    match (h, m) {
        (0, m) => format!("{m}{NBSP}мин"),
        (h, 0) => format!("{}{NBSP}ч", int(h)),
        (h, m) => format!("{}{NBSP}ч {m}{NBSP}мин", int(h)),
    }
}

/// A duration rounded to minutes; under a minute «меньше минуты».
pub fn duration(d: std::time::Duration) -> String {
    let secs = d.as_secs();
    if secs < 60 {
        return "меньше минуты".to_string();
    }
    duration_min(((secs + 30) / 60) as i64)
}

/// How long ago, as a status line says it: «только что», «5 мин назад», «2 ч назад», «вчера в 13:05», «24 дек в 13:05».
pub fn ago(now_ms: i64, then_ms: i64, tz: &TimeZone) -> String {
    let diff = now_ms - then_ms;
    if diff < 60_000 {
        return "только что".to_string();
    }
    if diff < 3_600_000 {
        return format!("{}{NBSP}мин назад", diff / 60_000);
    }
    let today = crate::time::local_date(now_ms, tz);
    let day = crate::time::local_date(then_ms, tz);
    if diff < 6 * 3_600_000 && day == today {
        return format!("{}{NBSP}ч назад", diff / 3_600_000);
    }
    let at = time_ms(then_ms, tz);
    if day == today {
        format!("сегодня в {at}")
    } else if today.yesterday().ok() == Some(day) {
        format!("вчера в {at}")
    } else {
        format!("{} в {at}", date_short(day))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    #[test]
    fn integers_are_grouped_with_a_narrow_space() {
        assert_eq!(int(0), "0");
        assert_eq!(int(999), "999");
        assert_eq!(int(1840), "1\u{202F}840");
        assert_eq!(int(1_000_000), "1\u{202F}000\u{202F}000");
        assert_eq!(int(-12500), "\u{2212}12\u{202F}500");
        assert_eq!(number(1839.6), "1\u{202F}840");
        assert_eq!(number(f64::NAN), "—");
    }

    #[test]
    fn decimals_use_a_comma() {
        assert_eq!(decimal(1.5, 1), "1,5");
        assert_eq!(decimal(2.0, 1), "2");
        assert_eq!(decimal(1234.56, 1), "1\u{202F}234,6");
        assert_eq!(decimal(2.25, 2), "2,25");
        assert_eq!(decimal(0.05, 2), "0,05");
        assert_eq!(decimal(-0.04, 1), "0");
        assert_eq!(decimal(-1.5, 1), "\u{2212}1,5");
    }

    #[test]
    fn units() {
        assert_eq!(kcal(1840.0), "1\u{202F}840\u{00A0}ккал");
        assert_eq!(kcal(-120.4), "\u{2212}120\u{00A0}ккал");
        assert_eq!(grams(32.4), "32\u{00A0}г");
        assert_eq!(grams(2.54), "2,5\u{00A0}г");
        assert_eq!(ml(250), "250\u{00A0}мл");
        assert_eq!(water(750), "750\u{00A0}мл");
        assert_eq!(water(1500), "1,5\u{00A0}л");
        assert_eq!(water(2000), "2\u{00A0}л");
        assert_eq!(kg(81.24), "81,2\u{00A0}кг");
        assert_eq!(km(5.1), "5,1\u{00A0}км");
        assert_eq!(percent(42.4), "42\u{00A0}%");
    }

    #[test]
    fn plurals() {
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
    }

    #[test]
    fn day_labels() {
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
    }

    #[test]
    fn times_and_durations() {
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
    }

    #[test]
    fn ago_reads_naturally() {
        let tz = crate::time::zone("Europe/Berlin");
        let now = 1_798_275_600_000; // 10:00 on the 26th
        assert_eq!(ago(now, now - 10_000, &tz), "только что");
        assert_eq!(ago(now, now - 5 * 60_000, &tz), "5\u{00A0}мин назад");
        assert_eq!(ago(now, now - 2 * 3_600_000, &tz), "2\u{00A0}ч назад");
        assert_eq!(ago(now, now - 14 * 3_600_000, &tz), "вчера в 20:00");
        assert_eq!(ago(now, now - 3 * 86_400_000, &tz), "23\u{00A0}дек в 10:00");
    }
}
