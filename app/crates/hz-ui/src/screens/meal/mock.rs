//! The meals of the design's mock day (`tools/data.py`): breakfast, the cappuccino and lunch of Saturday
//! 26 December, with the ids of «Сегодня»'s rows (1, 2, 3).

use crate::{
    fmt::Clock,
    mock::TODAY,
    model::{Confidence, Macros, MealType},
    photo::mock_key,
};

use super::model::{ItemSource, Meal, MealItem, MealWater};

/// (name, grams, kcal, protein, fat, carbs, fiber)
type Row = (&'static str, f64, f64, f64, f64, f64, f64);

const BREAKFAST: [Row; 3] = [
    ("Сырники", 180., 364., 25., 17., 28., 1.),
    ("Сметана 15\u{00A0}%", 30., 48., 1., 4.5, 1., 0.),
    ("Малина", 40., 18., 0.5, 0.3, 2., 1.5),
];
const COFFEE: [Row; 1] = [("Капучино", 300., 120., 6., 6., 10., 0.)];
const LUNCH: [Row; 5] = [
    ("Борщ с говядиной", 350., 245., 14., 11., 22., 4.),
    ("Сметана 15\u{00A0}%", 30., 48., 1., 4.5, 1., 0.),
    ("Хлеб бородинский", 60., 125., 4., 1., 24., 3.5),
    ("Индейка запечённая", 50., 72., 13., 2., 0., 0.),
    ("Огурцы и помидоры", 140., 27., 1., 0., 5., 2.),
];

fn items(rows: &[Row]) -> Vec<MealItem> {
    rows.iter()
        .map(|r| MealItem::new(r.0, r.1, r.2, Macros::new(r.3, r.4, r.5, r.6)))
        .collect()
}

/// «Борщ, бутерброд с индейкой, салат», 13:05, 517 ккал: the meal of S21 and S22.
pub fn lunch() -> Meal {
    let mut it = items(&LUNCH);
    // The bread came from the purchase log (the Mix Markt receipt of 22 December).
    it[2].footnote = true;
    it[2].source = ItemSource::OpenFoodFacts;
    Meal {
        id: 3,
        meal: MealType::Lunch,
        day: TODAY,
        at: Clock::hm(13, 5),
        title: "Борщ, бутерброд с\u{00A0}индейкой, салат".into(),
        items: it,
        confidence: Confidence::High,
        photos: vec![mock_key("borscht"), mock_key("bread"), mock_key("salad")],
        footnote: Some("по чеку «Mix Markt» от 22 декабря — «Бородинский», 400\u{00A0}г".into()),
        water: Some(MealWater {
            with: "с борщом".into(),
            ml: 250,
        }),
        in_health: true,
    }
}

pub fn breakfast() -> Meal {
    Meal {
        id: 1,
        meal: MealType::Breakfast,
        day: TODAY,
        at: Clock::hm(8, 40),
        title: "Сырники со сметаной".into(),
        items: items(&BREAKFAST),
        confidence: Confidence::Medium,
        photos: vec![mock_key("syrniki")],
        footnote: None,
        water: None,
        in_health: true,
    }
}

pub fn coffee() -> Meal {
    let mut it = items(&COFFEE);
    it[0].unit = "мл";
    Meal {
        id: 2,
        meal: MealType::Snack,
        day: TODAY,
        at: Clock::hm(11, 15),
        title: "Капучино".into(),
        items: it,
        confidence: Confidence::High,
        photos: vec![mock_key("cappuccino")],
        footnote: None,
        water: None,
        in_health: true,
    }
}

pub fn meals() -> Vec<Meal> {
    vec![breakfast(), coffee(), lunch()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mock_meals_have_the_designs_numbers() {
        let l = lunch();
        assert_eq!(l.kcal(), 517);
        assert_eq!(
            l.macros().line(),
            "Б\u{00A0}33 · Ж\u{00A0}19 · У\u{00A0}52 · Кл\u{00A0}10"
        );
        assert_eq!(l.dateline(TODAY), "обед · сб, 26\u{00A0}декабря, 13:05");
        assert_eq!(breakfast().kcal(), 430);
        assert_eq!(coffee().kcal(), 120);
        // S22: 100 g of turkey instead of 50 makes the lunch 589.
        let after = l.with_grams(3, 100.);
        assert_eq!(after.kcal(), 589);
        assert_eq!(after.items[3].source, ItemSource::User);
    }
}
