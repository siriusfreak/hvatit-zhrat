//! Numbers as the screens print them (DESIGN.md §4.3): everything goes through `hz_core::format` (U+202F
//! thousands, U+00A0 before units, U+2212 minus, decimal comma); this module adds the few shapes the screens need
//! on top of it — signed credits, approximations, the macro line, time spans — built from the same functions.

pub use hz_core::format::{
    Forms, MINUS, NBSP, Plural, THIN, capitalize, count, date_long, date_short, day_label, decimal,
    forms, grams, int, kcal, kg, km, liters, ml, month_genitive, number, percent, plural,
    plural_of, water, weekday_full, weekday_short, words,
};

/// «+72», «−128», «0»: credits carry a plus, cuts the minus sign.
pub fn signed(v: i64) -> String {
    if v > 0 {
        format!("+{}", int(v))
    } else {
        int(v)
    }
}

/// «≈ 430»: an approximate number.
pub fn approx(v: i64) -> String {
    format!("≈{NBSP}{}", int(v))
}

/// «±90»: the spread of an estimate (no space).
pub fn pm(v: i64) -> String {
    format!("±{}", int(v.abs()))
}

/// «±0,8»: a spread with one decimal.
pub fn pm_dec(v: f64) -> String {
    format!("±{}", decimal(v.abs(), 1))
}

/// «Б 30 · Ж 24 · У 52 · Кл 10»: the dense macro line (letters only here, full words everywhere else).
pub fn macro_line(protein: f64, fat: f64, carbs: f64, fiber: f64) -> String {
    format!(
        "Б{NBSP}{} · Ж{NBSP}{} · У{NBSP}{} · Кл{NBSP}{}",
        number(protein),
        number(fat),
        number(carbs),
        number(fiber)
    )
}

/// «66 / 151 г».
pub fn of_grams(value: f64, goal: f64) -> String {
    format!("{} / {}{NBSP}г", number(value), number(goal))
}

/// «1 067 из 1 972».
pub fn of(value: i64, goal: i64) -> String {
    format!("{} из {}", int(value), int(goal))
}

/// A local time of day, minutes since midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Clock(pub u16);

impl Clock {
    pub const fn hm(h: u16, m: u16) -> Self {
        Self(h * 60 + m)
    }

    pub fn hour(self) -> u16 {
        self.0 / 60
    }

    pub fn minute(self) -> u16 {
        self.0 % 60
    }

    /// «08:40» in lists and datelines.
    pub fn list(self) -> String {
        format!("{:02}:{:02}", self.hour(), self.minute())
    }

    /// «9:00» in settings and sentences.
    pub fn sentence(self) -> String {
        format!("{}:{:02}", self.hour(), self.minute())
    }
}

/// «13:05–13:20» (en dash, no spaces), or «08:40» when both ends are the same minute.
pub fn span(from: Clock, to: Clock) -> String {
    if from == to {
        from.list()
    } else {
        format!("{}–{}", from.list(), to.list())
    }
}

/// A water amount without its unit, as in «1,25 из 2,7 л»: litres with up to two decimals.
pub fn liters_number(ml: i64, max_frac: u32) -> String {
    decimal(ml as f64 / 1000.0, max_frac)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credits_and_cuts() {
        assert_eq!(signed(72), "+72");
        assert_eq!(signed(-128), "\u{2212}128");
        assert_eq!(signed(0), "0");
        assert_eq!(signed(-10_666), "\u{2212}10\u{202F}666");
    }

    #[test]
    fn approximations() {
        assert_eq!(approx(430), "≈\u{00A0}430");
        assert_eq!(approx(1983), "≈\u{00A0}1\u{202F}983");
        assert_eq!(pm(90), "±90");
        assert_eq!(pm(-90), "±90");
        assert_eq!(pm_dec(0.8), "±0,8");
    }

    #[test]
    fn macro_lines() {
        assert_eq!(
            macro_line(30.0, 24.0, 52.0, 10.0),
            "Б\u{00A0}30 · Ж\u{00A0}24 · У\u{00A0}52 · Кл\u{00A0}10"
        );
        assert_eq!(of_grams(66.0, 151.0), "66 / 151\u{00A0}г");
        assert_eq!(of(1067, 1972), "1\u{202F}067 из 1\u{202F}972");
    }

    #[test]
    fn clocks_and_spans() {
        assert_eq!(Clock::hm(8, 40).list(), "08:40");
        assert_eq!(Clock::hm(9, 0).sentence(), "9:00");
        assert_eq!(span(Clock::hm(13, 5), Clock::hm(13, 20)), "13:05–13:20");
        assert_eq!(span(Clock::hm(8, 40), Clock::hm(8, 40)), "08:40");
        assert_eq!(liters_number(1250, 2), "1,25");
        assert_eq!(liters_number(2700, 1), "2,7");
    }
}
