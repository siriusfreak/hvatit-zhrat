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
            ItemSource::Model => "оценка ИИ",
            ItemSource::OpenFoodFacts => "Open Food Facts",
            ItemSource::User => "поправлено тобой",
        }
    }
}

/// One item of a meal: its weight and the totals at that weight.
#[derive(Clone, Debug, PartialEq)]
pub struct MealItem {
    pub name: String,
    pub grams: f64,
    /// «г», or «мл» for drinks.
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
            unit: "г",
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

    /// «350 г».
    pub fn amount_text(&self) -> String {
        format!("{}{NBSP}{}", fmt::number(self.grams), self.unit)
    }

    /// «Б 26 · Ж 4»: protein, fat and carbs that are there (the grams sheet's short line).
    pub fn short_macros(&self) -> String {
        short_macros(&self.macros)
    }
}

/// «Б 26 · Ж 4 · У 6»: the macros that round to more than zero.
pub fn short_macros(m: &Macros) -> String {
    let mut parts = vec![];
    for (letter, v) in [("Б", m.protein), ("Ж", m.fat), ("У", m.carbs)] {
        if v.round() > 0. {
            parts.push(format!("{letter}{NBSP}{}", fmt::number(v)));
        }
    }
    parts.join(" · ")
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

    /// The meal without item `index`.
    pub fn without(&self, index: usize) -> Meal {
        let mut m = self.clone();
        if index < m.items.len() {
            m.items.remove(index);
        }
        m
    }
}

/// The preset weights of the grams sheet: five steps of a ladder of usual portions around the item's weight
/// (30 / 50 / 75 / 100 / 150 г for a 50 g item).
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
    let start = nearest.saturating_sub(1).min(LADDER.len() - 5);
    LADDER[start..start + 5].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turkey() -> MealItem {
        MealItem::new("Индейка запечённая", 50., 72., Macros::new(13., 2., 0., 0.))
    }

    #[test]
    fn an_item_scales_with_its_weight() {
        let t = turkey();
        assert_eq!(t.kcal_per_100(), 144.);
        let at100 = t.at(100.);
        assert_eq!(at100.kcal_i(), 144);
        assert_eq!(at100.short_macros(), "Б\u{00A0}26 · Ж\u{00A0}4");
        assert_eq!(t.amount_text(), "50\u{00A0}г");
        assert_eq!(t.macros_per_100().protein, 26.);
    }

    #[test]
    fn presets_surround_the_weight() {
        assert_eq!(presets(50.), vec![30., 50., 75., 100., 150.]);
        assert_eq!(presets(350.), vec![250., 350., 500., 750., 1000.]);
        assert_eq!(presets(10.), vec![10., 20., 30., 50., 75.]);
        assert_eq!(presets(5000.), vec![350., 500., 750., 1000., 1500.]);
    }
}
