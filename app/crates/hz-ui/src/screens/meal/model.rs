//! A saved meal as S21 and S22 show it (`Meal`, `MealItem` of the API), with the arithmetic of the grams sheet:
//! an item keeps its totals at the grams it was saved with, and a new weight scales them (the server recomputes
//! the meal from its items the same way).

use gpui::SharedString;
use jiff::civil::Date;

use crate::{
    fmt::{self, Clock, NBSP},
    model::{Confidence, Macros, MealType},
};

/// Where an item's numbers came from (`ItemSource`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemSource {
    /// The AI's estimate.
    Model,
    OpenFoodFacts,
    /// The person corrected it.
    User,
}

impl ItemSource {
    /// The end of the grams sheet's caption: «… · оценка ИИ».
    pub fn word(self) -> &'static str {
        match self {
            ItemSource::Model => t!("оценка ИИ", "AI estimate"),
            ItemSource::OpenFoodFacts => "Open Food Facts",
            ItemSource::User => t!("поправлено тобой", "fixed by you"),
        }
    }
}

/// One item of a meal: its weight and the totals at that weight.
#[derive(Clone, Debug, PartialEq)]
pub struct MealItem {
    pub name: String,
    pub grams: f64,
    /// «г», or «мл» for drinks (in the language it was made in: [`MealItem::unit_text`] shows it in the current
    /// one).
    pub unit: &'static str,
    pub kcal: f64,
    pub macros: Macros,
    pub source: ItemSource,
    /// From the purchase log: «¹» after the name.
    pub footnote: bool,
}

impl MealItem {
    pub fn new(name: &str, grams: f64, kcal: f64, macros: Macros) -> Self {
        Self {
            name: name.into(),
            grams,
            unit: crate::fmt::units::g(),
            kcal,
            macros,
            source: ItemSource::Model,
            footnote: false,
        }
    }

    pub fn kcal_i(&self) -> i64 {
        self.kcal.round() as i64
    }

    /// kcal per 100 g (0 for an item without weight).
    pub fn kcal_per_100(&self) -> f64 {
        if self.grams > 0. {
            self.kcal * 100. / self.grams
        } else {
            0.
        }
    }

    pub fn macros_per_100(&self) -> Macros {
        self.at(100.).macros
    }

    /// The same food at another weight.
    pub fn at(&self, grams: f64) -> MealItem {
        let k = if self.grams > 0. {
            grams / self.grams
        } else {
            0.
        };
        MealItem {
            grams,
            kcal: self.kcal * k,
            macros: Macros::new(
                self.macros.protein * k,
                self.macros.fat * k,
                self.macros.carbs * k,
                self.macros.fiber * k,
            ),
            ..self.clone()
        }
    }

    /// A drink, weighed in ml (`unit` is «мл» or «ml»).
    pub fn is_ml(&self) -> bool {
        matches!(self.unit, "мл" | "ml")
    }

    /// The unit in the current language: «г» / «g», «мл» / «ml» (another unit as it came).
    pub fn unit_text(&self) -> &'static str {
        match self.unit {
            "мл" | "ml" => fmt::units::ml(),
            "г" | "g" => fmt::units::g(),
            other => other,
        }
    }

    /// «350 г» / «350 g».
    pub fn amount_text(&self) -> String {
        format!("{}{NBSP}{}", fmt::decimal(self.grams, 1), self.unit_text())
    }

    /// «Б 26 · Ж 4»: protein, fat and carbs that are there (the grams sheet's short line).
    pub fn short_macros(&self) -> String {
        short_macros(&self.macros)
    }
}

/// «Б 26 · Ж 4 · У 6» / «P 26 · F 4 · C 6»: the macros that round to more than zero.
pub fn short_macros(m: &Macros) -> String {
    let mut parts = vec![];
    let letters = [t!("Б", "P"), t!("Ж", "F"), t!("У", "C")];
    for (letter, v) in letters.into_iter().zip([m.protein, m.fat, m.carbs]) {
        if v.round() > 0. {
            parts.push(format!("{letter}{NBSP}{}", fmt::number(v)));
        }
    }
    parts.join(" · ")
}

/// Where a suggestion of S42 «Добавить продукт» comes from (`FoodSource`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoodSource {
    /// The person's own meals.
    History,
    /// A receipt line with its figures.
    Purchase,
    OpenFoodFacts,
}

/// A product to add (`FoodSuggestion`): its figures per 100 g and a usual portion.
#[derive(Clone, Debug, PartialEq)]
pub struct Food {
    pub name: String,
    pub brand: String,
    /// kcal per 100 g.
    pub kcal_100: f64,
    pub macros_100: Macros,
    /// A usual portion: the person's last, the pack, else 100.
    pub grams: f64,
    pub source: FoodSource,
    /// «REWE, 22 дек», «5 раз · последний 150 г».
    pub detail: String,
}

impl Food {
    /// The product at its usual portion, as a new item of S22 («новый»).
    pub fn item(&self) -> MealItem {
        let g = if self.grams > 0. { self.grams } else { 100. };
        let per = MealItem {
            name: self.name.clone(),
            grams: 100.,
            unit: crate::fmt::units::g(),
            kcal: self.kcal_100,
            macros: self.macros_100,
            source: match self.source {
                FoodSource::OpenFoodFacts => ItemSource::OpenFoodFacts,
                _ => ItemSource::User,
            },
            footnote: false,
        };
        per.at(g)
    }

    /// The row's second line: «150 г · 180 ккал · REWE, 22 дек».
    pub fn line(&self) -> String {
        let it = self.item();
        let mut parts = vec![it.amount_text(), fmt::kcal(it.kcal)];
        if !self.brand.is_empty() && self.source == FoodSource::OpenFoodFacts {
            parts.push(self.brand.clone());
        }
        if !self.detail.is_empty() {
            parts.push(self.detail.clone());
        }
        parts.join(" · ")
    }
}

/// The water that came with a meal: «с борщом», 250 мл.
#[derive(Clone, Debug, PartialEq)]
pub struct MealWater {
    pub with: String,
    pub ml: i64,
}

/// A saved meal.
#[derive(Clone, Debug, PartialEq)]
pub struct Meal {
    pub id: i64,
    pub meal: MealType,
    pub day: Date,
    pub at: Clock,
    pub title: String,
    pub items: Vec<MealItem>,
    pub confidence: Confidence,
    pub photos: Vec<SharedString>,
    /// The footnote of the item marked ¹: «по чеку «Mix Markt» от 22 декабря — «Бородинский», 400 г».
    pub footnote: Option<String>,
    pub water: Option<MealWater>,
    /// Written to Apple Health / Health Connect.
    pub in_health: bool,
}

impl Meal {
    /// The total: the sum of the items as shown (each rounded), as the server totals them.
    pub fn kcal(&self) -> i64 {
        self.items.iter().map(|i| i.kcal_i()).sum()
    }

    pub fn macros(&self) -> Macros {
        self.items
            .iter()
            .fold(Macros::default(), |m, i| m + i.macros)
    }

    /// «обед · сб, 26 декабря, 13:05».
    pub fn dateline(&self, today: Date) -> String {
        let date = format!(
            "{}, {}",
            fmt::weekday_short(self.day.weekday()),
            fmt::date_long(self.day, today.year())
        );
        // «lunch · Sat, December 26, 13:05»: the same shape in both languages.
        format!("{} · {date}, {}", self.meal.word(), self.at.list())
    }

    /// «обед 13:05» (the overline of an edit of this meal).
    pub fn label(&self) -> String {
        format!("{} {}", self.meal.word(), self.at.list())
    }

    /// The meal with item `index` at `grams`.
    pub fn with_grams(&self, index: usize, grams: f64) -> Meal {
        let mut m = self.clone();
        if let Some(it) = m.items.get_mut(index) {
            let mut next = it.at(grams);
            next.source = ItemSource::User;
            *it = next;
        }
        m
    }

    /// The meal with item `index` replaced (S22 «Позиция»: name, weight, kcal and macros).
    pub fn with_item(&self, index: usize, item: MealItem) -> Meal {
        let mut m = self.clone();
        if let Some(it) = m.items.get_mut(index) {
            *it = item;
        }
        m
    }

    /// The meal with a new item at the end (S42 → S22 «новый»).
    pub fn with_new(&self, item: MealItem) -> Meal {
        let mut m = self.clone();
        m.items.push(item);
        m
    }

    /// The meal without item `index`.
    pub fn without(&self, index: usize) -> Meal {
        let mut m = self.clone();
        if index < m.items.len() {
            m.items.remove(index);
        }
        m
    }
}

/// The preset weights of the grams sheet: four steps of a ladder of usual portions around the item's weight
/// (30 / 50 / 75 / 100 г for a 50 g item).
pub fn presets(grams: f64) -> Vec<f64> {
    const LADDER: [f64; 14] = [
        10., 20., 30., 50., 75., 100., 150., 200., 250., 350., 500., 750., 1000., 1500.,
    ];
    let nearest = LADDER
        .iter()
        .enumerate()
        .min_by(|a, b| {
            (a.1 - grams)
                .abs()
                .partial_cmp(&(b.1 - grams).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _)| i)
        .unwrap_or(4);
    let start = nearest.saturating_sub(1).min(LADDER.len() - 4);
    LADDER[start..start + 4].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};

    fn turkey() -> MealItem {
        MealItem::new("Индейка запечённая", 50., 72., Macros::new(13., 2., 0., 0.))
    }

    #[test]
    fn an_item_scales_with_its_weight() {
        with_locale(Locale::Ru, || {
            let t = turkey();
            assert_eq!(t.kcal_per_100(), 144.);
            let at100 = t.at(100.);
            assert_eq!(at100.kcal_i(), 144);
            assert_eq!(at100.short_macros(), "Б\u{00A0}26 · Ж\u{00A0}4");
            assert_eq!(t.amount_text(), "50\u{00A0}г");
            assert_eq!(t.macros_per_100().protein, 26.);
        })
    }

    #[test]
    fn an_item_reads_in_english() {
        // Made in Russian, shown in English: the unit follows the language on display.
        let t = with_locale(Locale::Ru, turkey);
        with_locale(Locale::En, || {
            assert_eq!(t.at(100.).short_macros(), "P\u{00A0}26 · F\u{00A0}4");
            assert_eq!(t.amount_text(), "50\u{00A0}g");
            assert_eq!(t.source.word(), "AI estimate");
            assert_eq!(ItemSource::User.word(), "fixed by you");
            let mut drink = t.clone();
            drink.unit = "мл";
            assert!(drink.is_ml());
            assert_eq!(drink.amount_text(), "50\u{00A0}ml");
        })
    }

    #[test]
    fn presets_surround_the_weight() {
        assert_eq!(presets(50.), vec![30., 50., 75., 100.]);
        assert_eq!(presets(350.), vec![250., 350., 500., 750.]);
        assert_eq!(presets(10.), vec![10., 20., 30., 50.]);
        assert_eq!(presets(5000.), vec![500., 750., 1000., 1500.]);
    }
}
