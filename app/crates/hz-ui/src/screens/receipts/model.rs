//! Receipts as S29 and S30 show them (`Receipt`, `ReceiptItem` of the API): the store, the total as printed, the
//! lines with their readable names and where their figures per 100 g came from.

use gpui::SharedString;
use jiff::civil::Date;

use crate::{
    components::chips::TagKind,
    fmt::{self, Clock, NBSP},
    i18n::{Locale, current},
};

/// How the receipt arrived (`ReceiptSource`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiptSource {
    Photo,
    Pdf,
    Text,
}

impl ReceiptSource {
    pub fn word(self) -> &'static str {
        match self {
            ReceiptSource::Photo => t!("фото", "photo"),
            ReceiptSource::Pdf => "PDF",
            ReceiptSource::Text => t!("список", "list"),
        }
    }
}

/// Where a line's figures came from (`ReceiptItem.enrich_source`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineSource {
    /// The product database.
    OpenFoodFacts,
    /// A similar product of the database.
    Similar,
    /// The product's page on the web.
    Web,
    /// The AI's estimate: worth a look.
    Model,
    /// The person's correction.
    User,
    /// Not found yet.
    Pending,
}

impl LineSource {
    /// The tag of a line in S30.
    pub fn tag(self) -> (&'static str, TagKind) {
        match self {
            LineSource::OpenFoodFacts => ("Open Food Facts", TagKind::Plain),
            LineSource::Similar => (t!("похожий товар", "similar product"), TagKind::Plain),
            LineSource::Web => (t!("сайт товара", "product page"), TagKind::Plain),
            LineSource::Model => (t!("оценка — проверь", "estimate, check it"), TagKind::Warn),
            LineSource::User => (t!("поправлено тобой", "fixed by you"), TagKind::Accent),
            LineSource::Pending => (t!("ещё ищу", "still looking"), TagKind::Plain),
        }
    }
}

/// Figures per 100 g.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Per100g {
    pub kcal: f64,
    pub protein: f64,
    pub fat: f64,
    pub carbs: f64,
}

/// One line of a receipt.
#[derive(Clone, Debug, PartialEq)]
pub struct ReceiptLine {
    pub no: i32,
    /// Exactly as printed: «Putenbrust geräuch.».
    pub raw: String,
    /// The readable Russian name: «Индейка, грудка копчёная».
    pub name: String,
    pub quantity: f64,
    /// шт | кг | г | л | мл | уп
    pub unit: &'static str,
    pub price: f64,
    pub not_food: bool,
    pub per_100g: Option<Per100g>,
    pub source: LineSource,
    /// The name before the person's correction («Сельдь в масле»), struck out.
    pub was: Option<String>,
}

impl ReceiptLine {
    pub fn edible(&self) -> bool {
        !self.not_food
    }

    /// Has figures per 100 g.
    pub fn enriched(&self) -> bool {
        self.edible() && self.per_100g.is_some()
    }

    /// «0,18 кг · 3,29 € · «Putenbrust geräuch.»» / «0.18 kg · €3.29 · “Putenbrust geräuch.”».
    pub fn sub(&self, currency: &str) -> String {
        let (q, unit, price, raw) = (
            fmt::decimal(self.quantity, 3),
            self.unit,
            money(self.price, currency),
            &self.raw,
        );
        tf!(
            "{q}{NBSP}{unit} · {price} · «{raw}»",
            "{q}{NBSP}{unit} · {price} · “{raw}”"
        )
    }
}

/// A receipt.
#[derive(Clone, Debug, PartialEq)]
pub struct Receipt {
    pub id: i64,
    pub store: String,
    pub day: Date,
    pub at: Clock,
    pub total: f64,
    /// «EUR», «RUB»: the total is shown in the currency it was printed in.
    pub currency: String,
    pub source: ReceiptSource,
    pub photo: Option<SharedString>,
    /// The person's note («в гостях у мамы»): replaces the source word in the list.
    pub note: Option<String>,
    /// The lines the server has; `positions` may be more while they are still being read.
    pub lines: Vec<ReceiptLine>,
    pub positions: u32,
}

impl Receipt {
    pub fn edible(&self) -> u32 {
        self.lines.iter().filter(|l| l.edible()).count() as u32
    }

    pub fn enriched(&self) -> u32 {
        self.lines.iter().filter(|l| l.enriched()).count() as u32
    }

    /// «41,80 €».
    pub fn total_text(&self) -> String {
        money(self.total, &self.currency)
    }

    /// «REWE · 41,80 €».
    pub fn title(&self) -> String {
        format!("{} · {}", self.store, self.total_text())
    }

    /// «чт, 24 дек · 23 позиции · фото» / «Thu, Dec 24 · 23 items · photo» (the note instead of the source when
    /// there is one).
    pub fn meta(&self) -> String {
        format!(
            "{}, {} · {} · {}",
            fmt::weekday_short(self.day.weekday()),
            fmt::date_short(self.day),
            fmt::count(self.positions as i64, fmt::words::ITEMS),
            self.note
                .clone()
                .unwrap_or_else(|| self.source.word().to_string())
        )
    }

    /// «КБЖУ нашёл: 18 из 21 съедобной» / «Nutrition found: 18 of 21 food items» (long) or «КБЖУ: 9 из 9» /
    /// «Nutrition: 9 of 9».
    pub fn enrichment(&self, long: bool) -> String {
        let (n, of) = (self.enriched() as i64, self.edible() as i64);
        let (got, all) = (fmt::int(n), fmt::int(of));
        if long {
            let adj = fmt::plural(
                of,
                fmt::forms(
                    ["съедобной", "съедобных", "съедобных"],
                    ["food item", "food items"],
                ),
            );
            tf!(
                "КБЖУ нашёл: {got} из {all} {adj}",
                "Nutrition found: {got} of {all} {adj}"
            )
        } else {
            tf!("КБЖУ: {got} из {all}", "Nutrition: {got} of {all}")
        }
    }

    /// «чт, 24 декабря, 18:12 · 23 позиции, съедобных 21» / «Thu, December 24, 18:12 · 23 items, 21 edible».
    pub fn header_line(&self, this_year: i16) -> String {
        let (wd, day, at, items, food) = (
            fmt::weekday_short(self.day.weekday()),
            fmt::date_long(self.day, this_year),
            self.at.list(),
            fmt::count(self.positions as i64, fmt::words::ITEMS),
            fmt::int(self.edible() as i64),
        );
        tf!(
            "{wd}, {day}, {at} · {items}, съедобных{NBSP}{food}",
            "{wd}, {day}, {at} · {items}, {food} edible"
        )
    }

    /// «КБЖУ по реальным товарам — 18 из 21: база продуктов 11, сайты 4, поправлено тобой 1, оценка 2.» /
    /// «Nutrition from real products, 18 of 21: product database 11, websites 4, fixed by you 1, estimates 2.»
    pub fn enrichment_note(&self) -> String {
        let count = |f: &dyn Fn(LineSource) -> bool| {
            self.lines
                .iter()
                .filter(|l| l.enriched() && f(l.source))
                .count() as i64
        };
        let parts: Vec<String> = [
            (
                t!("база продуктов", "product database"),
                count(&|s| matches!(s, LineSource::OpenFoodFacts | LineSource::Similar)),
            ),
            (t!("сайты", "websites"), count(&|s| s == LineSource::Web)),
            (
                t!("поправлено тобой", "fixed by you"),
                count(&|s| s == LineSource::User),
            ),
            (
                t!("оценка", "estimates"),
                count(&|s| s == LineSource::Model),
            ),
        ]
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(w, n)| format!("{w} {}", fmt::int(n)))
        .collect();
        let (got, all) = (
            fmt::int(self.enriched() as i64),
            fmt::int(self.edible() as i64),
        );
        let head = tf!(
            "КБЖУ по реальным товарам — {got} из {all}",
            "Nutrition from real products, {got} of {all}"
        );
        if parts.is_empty() {
            format!("{head}.")
        } else {
            format!("{head}: {}.", parts.join(", "))
        }
    }
}

/// «41,80 €», «2 318,40 ₽» / «€41.80», «₽2,318.40»: two decimals always, thousands grouped per locale; in Russian
/// the sign after a no-break space, in English a known sign before the number (a bare code after it: «12.00 CHF»).
pub fn money(v: f64, currency: &str) -> String {
    let cents = (v.abs() * 100.).round() as i64;
    let sign = if v < 0. {
        fmt::MINUS.to_string()
    } else {
        String::new()
    };
    let known = match currency {
        "EUR" => Some("€"),
        "RUB" => Some("₽"),
        "USD" => Some("$"),
        _ => None,
    };
    let number = format!(
        "{}{}{:02}",
        fmt::int(cents / 100),
        fmt::decimal_sep(),
        cents % 100
    );
    match (current(), known) {
        (Locale::En, Some(symbol)) => format!("{sign}{symbol}{number}"),
        (_, symbol) => format!("{sign}{number}{NBSP}{}", symbol.unwrap_or(currency)),
    }
}

/// The month of a section: «декабрь» / «December».
pub fn month_name(month: i8) -> &'static str {
    const MONTHS: [&str; 12] = [
        "январь",
        "февраль",
        "март",
        "апрель",
        "май",
        "июнь",
        "июль",
        "август",
        "сентябрь",
        "октябрь",
        "ноябрь",
        "декабрь",
    ];
    // English has no genitive: the date's month is the section's.
    current().pick(
        MONTHS[(month.clamp(1, 12) - 1) as usize],
        fmt::month_genitive(month),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::with_locale;
    use jiff::civil::date;

    fn line(no: i32, source: LineSource, not_food: bool) -> ReceiptLine {
        ReceiptLine {
            no,
            raw: "x".into(),
            name: "x".into(),
            quantity: 1.,
            unit: "шт",
            price: 1.,
            not_food,
            per_100g: (!not_food && source != LineSource::Pending).then(Per100g::default),
            source,
            was: None,
        }
    }

    #[test]
    fn money_keeps_two_decimals_and_groups_thousands() {
        with_locale(Locale::Ru, || {
            assert_eq!(money(41.8, "EUR"), "41,80\u{00A0}€");
            assert_eq!(money(2318.4, "RUB"), "2\u{202F}318,40\u{00A0}₽");
            assert_eq!(money(0.3, "EUR"), "0,30\u{00A0}€");
            assert_eq!(month_name(12), "декабрь");
        });
        with_locale(Locale::En, || {
            assert_eq!(money(41.8, "EUR"), "€41.80");
            assert_eq!(money(2318.4, "RUB"), "₽2,318.40");
            assert_eq!(money(-3.5, "USD"), "\u{2212}$3.50");
            assert_eq!(money(12., "CHF"), "12.00\u{00A0}CHF");
            assert_eq!(month_name(12), "December");
        });
    }

    #[test]
    fn the_enrichment_counts_by_source() {
        let mut lines = vec![];
        for i in 0..11 {
            lines.push(line(i, LineSource::OpenFoodFacts, false));
        }
        for i in 11..15 {
            lines.push(line(i, LineSource::Web, false));
        }
        lines.push(line(15, LineSource::User, false));
        lines.push(line(16, LineSource::Model, false));
        lines.push(line(17, LineSource::Model, false));
        for i in 18..21 {
            lines.push(line(i, LineSource::Pending, false));
        }
        lines.push(line(21, LineSource::Pending, true));
        lines.push(line(22, LineSource::Pending, true));
        let r = Receipt {
            id: 1,
            store: "REWE".into(),
            day: date(2026, 12, 24),
            at: Clock::hm(18, 12),
            total: 41.8,
            currency: "EUR".into(),
            source: ReceiptSource::Photo,
            photo: None,
            note: None,
            lines,
            positions: 23,
        };
        assert_eq!(r.edible(), 21);
        assert_eq!(r.enriched(), 18);
        with_locale(Locale::Ru, || {
            assert_eq!(r.enrichment(true), "КБЖУ нашёл: 18 из 21 съедобной");
            assert_eq!(r.enrichment(false), "КБЖУ: 18 из 21");
            assert_eq!(
                r.enrichment_note(),
                "КБЖУ по реальным товарам — 18 из 21: база продуктов 11, сайты 4, поправлено тобой 1, оценка 2."
            );
            assert_eq!(r.meta(), "чт, 24\u{00A0}дек · 23\u{00A0}позиции · фото");
            assert_eq!(
                r.header_line(2026),
                "чт, 24\u{00A0}декабря, 18:12 · 23\u{00A0}позиции, съедобных\u{00A0}21"
            );
            assert_eq!(r.title(), "REWE · 41,80\u{00A0}€");
        });
        with_locale(Locale::En, || {
            assert_eq!(r.enrichment(true), "Nutrition found: 18 of 21 food items");
            assert_eq!(r.enrichment(false), "Nutrition: 18 of 21");
            assert_eq!(
                r.enrichment_note(),
                "Nutrition from real products, 18 of 21: product database 11, websites 4, fixed by you 1, estimates 2."
            );
            assert_eq!(r.meta(), "Thu, Dec\u{00A0}24 · 23\u{00A0}items · photo");
            assert_eq!(
                r.header_line(2026),
                "Thu, December\u{00A0}24, 18:12 · 23\u{00A0}items, 21 edible"
            );
            assert_eq!(r.title(), "REWE · €41.80");
        });
    }

    #[test]
    fn every_tag_and_source_word_has_both_languages() {
        let sources = [
            LineSource::OpenFoodFacts,
            LineSource::Similar,
            LineSource::Web,
            LineSource::Model,
            LineSource::User,
            LineSource::Pending,
        ];
        let words = [
            ReceiptSource::Photo,
            ReceiptSource::Pdf,
            ReceiptSource::Text,
        ];
        let cyrillic = |s: &str| s.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
        with_locale(Locale::En, || {
            for s in sources {
                assert!(!cyrillic(s.tag().0), "{:?}", s);
            }
            for w in words {
                assert!(!cyrillic(w.word()), "{:?}", w);
            }
        });
        with_locale(Locale::Ru, || {
            assert_eq!(LineSource::Model.tag().0, "оценка — проверь");
            assert_eq!(ReceiptSource::Text.word(), "список");
        });
    }
}
