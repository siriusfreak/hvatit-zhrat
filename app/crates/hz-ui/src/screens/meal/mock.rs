//! The meals of the design's mock day (`tools/data.py`): breakfast, the cappuccino and lunch of Saturday
//! 26 December, with the ids of «Сегодня»'s rows (1, 2, 3).

use crate::{
    fmt::Clock,
    mock::TODAY,
    model::{Confidence, Macros, MealType},
    photo::mock_key,
};

use super::model::{ItemSource, Meal, MealItem, MealWater};

/// ((name in Russian, in English), grams, kcal, protein, fat, carbs, fiber), as `crate::mock` names them.
type Row = ((&'static str, &'static str), f64, f64, f64, f64, f64, f64);

const SOUR_CREAM: (&str, &str) = ("Сметана 15\u{00A0}%", "Sour cream 15%");

const BREAKFAST: [Row; 3] = [
    (("Сырники", "Syrniki"), 180., 364., 25., 17., 28., 1.),
    (SOUR_CREAM, 30., 48., 1., 4.5, 1., 0.),
    (("Малина", "Raspberries"), 40., 18., 0.5, 0.3, 2., 1.5),
];
const COFFEE: [Row; 1] = [(("Капучино", "Cappuccino"), 300., 120., 6., 6., 10., 0.)];
const LUNCH: [Row; 5] = [
    (
        ("Борщ с говядиной", "Beef borscht"),
        350.,
        245.,
        14.,
        11.,
        22.,
        4.,
    ),
    (SOUR_CREAM, 30., 48., 1., 4.5, 1., 0.),
    (
        ("Хлеб бородинский", "Borodinsky rye bread"),
        60.,
        125.,
        4.,
        1.,
        24.,
        3.5,
    ),
    (
        ("Индейка запечённая", "Roast turkey"),
        50.,
        72.,
        13.,
        2.,
        0.,
        0.,
    ),
    (
        ("Огурцы и помидоры", "Cucumbers and tomatoes"),
        140.,
        27.,
        1.,
        0.,
        5.,
        2.,
    ),
];

fn items(rows: &[Row]) -> Vec<MealItem> {
    let l = crate::i18n::current();
    rows.iter()
        .map(|r| {
            MealItem::new(
                l.pick(r.0.0, r.0.1),
                r.1,
                r.2,
                Macros::new(r.3, r.4, r.5, r.6),
            )
        })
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
        title: t!(
            "Борщ, бутерброд с\u{00A0}индейкой, салат",
            "Borscht, turkey sandwich, salad"
        )
        .into(),
        items: it,
        confidence: Confidence::High,
        photos: vec![mock_key("borscht"), mock_key("bread"), mock_key("salad")],
        footnote: Some(
            t!(
                "по чеку «Mix Markt» от 22 декабря — «Бородинский», 400\u{00A0}г",
                "from the Mix Markt receipt of December 22 — Borodinsky, 400\u{00A0}g"
            )
            .into(),
        ),
        water: Some(MealWater {
            with: t!("с борщом", "with the borscht").into(),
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
        title: t!("Сырники со сметаной", "Syrniki with sour cream").into(),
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
    it[0].unit = crate::fmt::units::ml();
    Meal {
        id: 2,
        meal: MealType::Snack,
        day: TODAY,
        at: Clock::hm(11, 15),
        title: t!("Капучино", "Cappuccino").into(),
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

/// S42's products: the person's history (the frequent ones without a query), a purchase, Open Food Facts.
pub fn foods(query: &str) -> Vec<super::model::Food> {
    use super::model::{Food, FoodSource};
    let pick = |ru: &'static str, en: &'static str| crate::i18n::current().pick(ru, en).to_string();
    let all = vec![
        Food {
            name: pick("Сметана 15\u{00A0}%", "Sour cream 15%"),
            brand: String::new(),
            kcal_100: 160.,
            macros_100: Macros::new(2.6, 15., 3., 0.),
            grams: 30.,
            source: FoodSource::History,
            detail: pick("12 раз · последний 30 г", "12 times · last 30 g"),
        },
        Food {
            name: pick("Хлеб бородинский", "Borodinsky bread"),
            brand: String::new(),
            kcal_100: 208.,
            macros_100: Macros::new(6.8, 1.3, 40.7, 5.8),
            grams: 60.,
            source: FoodSource::History,
            detail: pick("9 раз · последний 60 г", "9 times · last 60 g"),
        },
        Food {
            name: pick("Творог 5\u{00A0}%", "Cottage cheese 5%"),
            brand: String::new(),
            kcal_100: 121.,
            macros_100: Macros::new(17., 5., 3., 0.),
            grams: 150.,
            source: FoodSource::History,
            detail: pick("5 раз · последний 150 г", "5 times · last 150 g"),
        },
        Food {
            name: pick("Сыр гауда", "Gouda cheese"),
            brand: String::new(),
            kcal_100: 356.,
            macros_100: Macros::new(25., 27., 2.2, 0.),
            grams: 200.,
            source: FoodSource::Purchase,
            detail: pick("REWE, 22 дек", "REWE, Dec 22"),
        },
        Food {
            name: pick("Творожок ванильный", "Vanilla curd snack"),
            brand: "Danone".into(),
            kcal_100: 140.,
            macros_100: Macros::new(7., 5., 17., 0.),
            grams: 100.,
            source: FoodSource::OpenFoodFacts,
            detail: String::new(),
        },
    ];
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return all
            .into_iter()
            .filter(|f| f.source == FoodSource::History)
            .collect();
    }
    all.into_iter()
        .filter(|f| {
            let n = f.name.to_lowercase();
            q.split_whitespace().all(|w| n.contains(w))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};

    #[test]
    fn the_mock_meals_have_the_designs_numbers() {
        with_locale(Locale::Ru, || {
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
        })
    }

    #[test]
    fn the_mock_meals_in_english() {
        with_locale(Locale::En, || {
            let l = lunch();
            assert_eq!(l.kcal(), 517);
            assert_eq!(l.dateline(TODAY), "lunch · Sat, December\u{00A0}26, 13:05");
            assert_eq!(l.label(), "lunch 13:05");
            for m in meals() {
                for s in [m.title.as_str(), m.footnote.as_deref().unwrap_or("")]
                    .into_iter()
                    .chain(m.items.iter().map(|i| i.name.as_str()))
                    .chain(m.water.as_ref().map(|w| w.with.as_str()))
                {
                    assert!(
                        !s.chars().any(|c| ('\u{400}'..='\u{4FF}').contains(&c)),
                        "Russian in the English mock: {s}"
                    );
                }
            }
            assert_eq!(coffee().items[0].amount_text(), "300\u{00A0}ml");
        })
    }
}
