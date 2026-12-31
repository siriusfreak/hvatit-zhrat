//! The receipts of the design's mock (S29, S30): REWE of 24 December with its 23 lines (21 edible, 18 with figures:
//! the database 11, product sites 4, the person 1, estimates 2), Mix Markt of 22 December (the «Бородинский» of the
//! lunch's footnote), a Lidl PDF and Пятёрочка «в гостях у мамы».

use jiff::civil::date;

use super::model::{LineSource, Per100g, Receipt, ReceiptLine, ReceiptSource};
use crate::{
    fmt::{self, Clock},
    i18n::current,
    photo::mock_key,
};

/// (raw, name in Russian and English, quantity, unit (the server's word), price, kcal per 100 g or 0, source,
/// not food)
type Row = (
    &'static str,
    (&'static str, &'static str),
    f64,
    &'static str,
    f64,
    f64,
    LineSource,
    bool,
);

/// The server's unit word in the current language (as the live mapping shows it).
fn unit(u: &str) -> &'static str {
    match u {
        "кг" => fmt::units::kg(),
        "уп" => t!("уп", "pk"),
        _ => t!("шт", "pc"),
    }
}

fn lines(rows: &[Row]) -> Vec<ReceiptLine> {
    rows.iter()
        .enumerate()
        .map(|(i, r)| ReceiptLine {
            no: i as i32 + 1,
            raw: r.0.into(),
            name: current().pick(r.1.0, r.1.1).into(),
            quantity: r.2,
            unit: unit(r.3),
            price: r.4,
            not_food: r.7,
            per_100g: (r.5 > 0.).then_some(Per100g {
                kcal: r.5,
                ..Per100g::default()
            }),
            source: r.6,
            was: None,
        })
        .collect()
}

use LineSource::{Model as Est, OpenFoodFacts as Off, Pending as Wait, User as You, Web};

const REWE: [Row; 23] = [
    (
        "Brot Borodinski",
        (
            "Хлеб «Бородинский» 400\u{00A0}г",
            "Borodinsky rye bread, 400\u{00A0}g",
        ),
        1.,
        "шт",
        2.49,
        208.,
        Off,
        false,
    ),
    (
        "Putenbrust geräuch.",
        ("Индейка, грудка копчёная", "Smoked turkey breast"),
        0.18,
        "кг",
        3.29,
        110.,
        You,
        false,
    ),
    (
        "Griech. Joghurt 2%",
        ("Йогурт греческий 2\u{00A0}%", "Greek yogurt, 2%"),
        2.,
        "шт",
        1.98,
        73.,
        Web,
        false,
    ),
    (
        "Gurken Mini",
        ("Огурцы мини", "Mini cucumbers"),
        1.,
        "уп",
        1.49,
        15.,
        Est,
        false,
    ),
    (
        "Tragetasche",
        ("Пакет", "Bag"),
        1.,
        "шт",
        0.30,
        0.,
        Wait,
        true,
    ),
    (
        "Bio Eier 10er",
        ("Яйца, 10\u{00A0}шт", "Eggs, 10-pack"),
        1.,
        "уп",
        3.49,
        143.,
        Off,
        false,
    ),
    (
        "H-Milch 1,5%",
        ("Молоко 1,5\u{00A0}%", "Milk, 1.5%"),
        1.,
        "шт",
        1.05,
        47.,
        Off,
        false,
    ),
    (
        "Butter",
        ("Масло сливочное", "Butter"),
        1.,
        "шт",
        2.39,
        741.,
        Off,
        false,
    ),
    (
        "Gouda jung",
        ("Сыр гауда", "Young gouda"),
        0.25,
        "кг",
        2.79,
        356.,
        Off,
        false,
    ),
    (
        "Bananen",
        ("Бананы", "Bananas"),
        1.05,
        "кг",
        1.99,
        89.,
        Off,
        false,
    ),
    (
        "Äpfel Elstar",
        ("Яблоки", "Apples"),
        1.2,
        "кг",
        2.99,
        52.,
        Off,
        false,
    ),
    (
        "Cherrytomaten",
        ("Помидоры черри", "Cherry tomatoes"),
        1.,
        "уп",
        1.99,
        20.,
        Off,
        false,
    ),
    (
        "Haferflocken",
        ("Овсяные хлопья", "Rolled oats"),
        1.,
        "шт",
        0.89,
        372.,
        Off,
        false,
    ),
    (
        "Buchweizen",
        ("Гречка", "Buckwheat"),
        1.,
        "шт",
        2.49,
        343.,
        Off,
        false,
    ),
    (
        "Kefir 1,5%",
        ("Кефир 1,5\u{00A0}%", "Kefir, 1.5%"),
        1.,
        "шт",
        1.29,
        46.,
        Off,
        false,
    ),
    (
        "Rote Bete gekocht",
        ("Свёкла варёная", "Cooked beets"),
        1.,
        "уп",
        1.29,
        43.,
        Web,
        false,
    ),
    (
        "Blattsalat",
        ("Салат листовой", "Leaf lettuce"),
        1.,
        "шт",
        1.49,
        15.,
        Web,
        false,
    ),
    ("Dill", ("Укроп", "Dill"), 1., "шт", 0.99, 43., Web, false),
    (
        "Schmand 24%",
        ("Сметана 24\u{00A0}%", "Sour cream, 24%"),
        1.,
        "шт",
        0.95,
        240.,
        Est,
        false,
    ),
    (
        "Laugenbrezel",
        ("Брецель", "Pretzel"),
        2.,
        "шт",
        1.38,
        0.,
        Wait,
        false,
    ),
    (
        "Schoko Kekse",
        ("Печенье шоколадное", "Chocolate cookies"),
        1.,
        "шт",
        1.79,
        0.,
        Wait,
        false,
    ),
    (
        "Mineralwasser 6x1,5l",
        ("Минеральная вода", "Mineral water"),
        1.,
        "уп",
        1.50,
        0.,
        Wait,
        false,
    ),
    (
        "Pfand",
        ("Залог за бутылки", "Bottle deposit"),
        1.,
        "шт",
        1.50,
        0.,
        Wait,
        true,
    ),
];

const MIX_MARKT: [Row; 9] = [
    (
        "Хлеб Бородинский 400г",
        (
            "Хлеб «Бородинский» 400\u{00A0}г",
            "Borodinsky rye bread, 400\u{00A0}g",
        ),
        1.,
        "шт",
        1.99,
        208.,
        Off,
        false,
    ),
    (
        "Пельмени Сибирские 1кг",
        ("Пельмени «Сибирские»", "Sibirskie pelmeni"),
        1.,
        "шт",
        5.49,
        250.,
        Off,
        false,
    ),
    (
        "Сметана 20% 400г",
        ("Сметана 20\u{00A0}%", "Sour cream, 20%"),
        1.,
        "шт",
        2.29,
        206.,
        Off,
        false,
    ),
    (
        "Творог 9% 500г",
        ("Творог 9\u{00A0}%", "Tvorog, 9%"),
        1.,
        "шт",
        3.19,
        159.,
        Off,
        false,
    ),
    (
        "Гречка ядрица 900г",
        ("Гречка ядрица", "Buckwheat groats"),
        1.,
        "шт",
        2.99,
        313.,
        Off,
        false,
    ),
    (
        "Сельдь филе в масле",
        ("Сельдь, филе в масле", "Herring fillet in oil"),
        1.,
        "шт",
        3.49,
        220.,
        Off,
        false,
    ),
    (
        "Кефир 2,5% 1л",
        ("Кефир 2,5\u{00A0}%", "Kefir, 2.5%"),
        1.,
        "шт",
        1.89,
        53.,
        Off,
        false,
    ),
    (
        "Пряники мятные",
        ("Пряники мятные", "Mint gingerbread"),
        1.,
        "шт",
        2.49,
        364.,
        Web,
        false,
    ),
    (
        "Квас Очаковский 1,5л",
        ("Квас «Очаковский»", "Ochakovo kvass"),
        1.,
        "шт",
        3.53,
        27.,
        Web,
        false,
    ),
];

const LIDL: [Row; 11] = [
    (
        "Haferflocken",
        ("Овсяные хлопья", "Rolled oats"),
        1.,
        "шт",
        0.79,
        372.,
        Off,
        false,
    ),
    (
        "Bananen",
        ("Бананы", "Bananas"),
        1.1,
        "кг",
        1.49,
        89.,
        Off,
        false,
    ),
    (
        "Heidelbeeren 125g",
        ("Черника", "Blueberries"),
        1.,
        "уп",
        2.29,
        57.,
        Off,
        false,
    ),
    (
        "Milch 1,5%",
        ("Молоко 1,5\u{00A0}%", "Milk, 1.5%"),
        1.,
        "шт",
        1.09,
        47.,
        Off,
        false,
    ),
    (
        "Skyr Natur",
        ("Скир натуральный", "Plain skyr"),
        1.,
        "шт",
        1.59,
        63.,
        Web,
        false,
    ),
    (
        "Hähnchenbrust",
        ("Куриная грудка", "Chicken breast"),
        0.6,
        "кг",
        5.49,
        110.,
        Off,
        false,
    ),
    (
        "Gurken",
        ("Огурцы", "Cucumbers"),
        1.,
        "шт",
        0.69,
        15.,
        Est,
        false,
    ),
    (
        "Kaffee Crema",
        ("Кофе в зёрнах", "Coffee beans"),
        1.,
        "шт",
        1.99,
        0.,
        Wait,
        false,
    ),
    (
        "Spülmittel",
        ("Средство для посуды", "Dish soap"),
        1.,
        "шт",
        0.95,
        0.,
        Wait,
        true,
    ),
    (
        "Küchenrolle",
        ("Бумажные полотенца", "Paper towels"),
        1.,
        "шт",
        1.39,
        0.,
        Wait,
        true,
    ),
    (
        "Pfand",
        ("Залог за бутылку", "Bottle deposit"),
        1.,
        "шт",
        0.51,
        0.,
        Wait,
        true,
    ),
];

const PYATEROCHKA: [Row; 14] = [
    (
        "Молоко Простоквашино 3,2%",
        ("Молоко 3,2\u{00A0}%", "Milk, 3.2%"),
        2.,
        "шт",
        179.98,
        58.,
        Off,
        false,
    ),
    (
        "Батон нарезной",
        ("Батон нарезной", "Sliced white loaf"),
        1.,
        "шт",
        54.99,
        264.,
        Off,
        false,
    ),
    (
        "Сыр Российский",
        ("Сыр «Российский»", "Rossiysky cheese"),
        0.32,
        "кг",
        287.68,
        364.,
        Off,
        false,
    ),
    (
        "Колбаса Докторская",
        ("Колбаса «Докторская»", "Doktorskaya sausage"),
        0.4,
        "кг",
        343.60,
        257.,
        Off,
        false,
    ),
    (
        "Яйца С1 10шт",
        ("Яйца, 10\u{00A0}шт", "Eggs, 10-pack"),
        1.,
        "уп",
        119.99,
        157.,
        Off,
        false,
    ),
    (
        "Картофель",
        ("Картофель", "Potatoes"),
        2.1,
        "кг",
        104.79,
        77.,
        Off,
        false,
    ),
    (
        "Морковь",
        ("Морковь", "Carrots"),
        0.8,
        "кг",
        47.92,
        35.,
        Off,
        false,
    ),
    (
        "Лук репчатый",
        ("Лук репчатый", "Onions"),
        0.6,
        "кг",
        29.94,
        41.,
        Off,
        false,
    ),
    (
        "Свекла",
        ("Свёкла", "Beets"),
        0.9,
        "кг",
        40.41,
        43.,
        Off,
        false,
    ),
    (
        "Капуста белокочанная",
        ("Капуста белокочанная", "White cabbage"),
        1.4,
        "кг",
        55.86,
        27.,
        Off,
        false,
    ),
    (
        "Говядина лопатка",
        ("Говядина, лопатка", "Beef shoulder"),
        0.9,
        "кг",
        701.10,
        187.,
        Web,
        false,
    ),
    (
        "Масло сливочное 82,5%",
        ("Масло сливочное 82,5\u{00A0}%", "Butter, 82.5%"),
        1.,
        "шт",
        189.99,
        748.,
        Off,
        false,
    ),
    (
        "Конфеты Мишка косолапый",
        ("Конфеты «Мишка косолапый»", "Mishka Kosolapy candies"),
        0.2,
        "кг",
        154.16,
        0.,
        Wait,
        false,
    ),
    (
        "Пакет майка",
        ("Пакет", "Bag"),
        1.,
        "шт",
        7.99,
        0.,
        Wait,
        true,
    ),
];

/// REWE of Thursday 24 December, 18:12: the receipt of S30.
pub fn rewe() -> Receipt {
    let mut l = lines(&REWE);
    // The person's fix: the AI had read the turkey as herring in oil.
    l[1].was = Some(t!("Сельдь в масле", "Herring in oil").into());
    l[1].per_100g = Some(Per100g {
        kcal: 110.,
        protein: 22.,
        fat: 2.,
        carbs: 1.,
    });
    Receipt {
        id: 1,
        store: "REWE".into(),
        day: date(2026, 12, 24),
        at: Clock::hm(18, 12),
        total: 41.80,
        currency: "EUR".into(),
        source: ReceiptSource::Photo,
        photo: Some(mock_key("receipt")),
        note: None,
        positions: l.len() as u32,
        lines: l,
    }
}

pub fn receipts() -> Vec<Receipt> {
    let mix = lines(&MIX_MARKT);
    let lidl = lines(&LIDL);
    let five = lines(&PYATEROCHKA);
    vec![
        rewe(),
        Receipt {
            id: 2,
            store: "Mix Markt".into(),
            day: date(2026, 12, 22),
            at: Clock::hm(17, 40),
            total: 27.35,
            currency: "EUR".into(),
            source: ReceiptSource::Photo,
            photo: Some(mock_key("receipt")),
            note: None,
            positions: mix.len() as u32,
            lines: mix,
        },
        Receipt {
            id: 3,
            store: "Lidl".into(),
            day: date(2026, 12, 20),
            at: Clock::hm(11, 5),
            total: 18.27,
            currency: "EUR".into(),
            source: ReceiptSource::Pdf,
            photo: Some(mock_key("doc")),
            note: None,
            positions: lidl.len() as u32,
            lines: lidl,
        },
        Receipt {
            id: 4,
            store: "Пятёрочка".into(),
            day: date(2026, 12, 12),
            at: Clock::hm(12, 30),
            total: 2318.40,
            currency: "RUB".into(),
            source: ReceiptSource::Photo,
            photo: Some(mock_key("receipt")),
            note: Some(t!("в гостях у мамы", "at Mom's").into()),
            positions: five.len() as u32,
            lines: five,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};

    #[test]
    fn the_mock_receipts_add_up() {
        let all = receipts();
        let sum =
            |r: &Receipt| (r.lines.iter().map(|l| l.price).sum::<f64>() * 100.).round() / 100.;
        for r in &all {
            assert_eq!(sum(r), r.total, "{}", r.store);
        }
        let rewe = &all[0];
        assert_eq!(
            (rewe.positions, rewe.edible(), rewe.enriched()),
            (23, 21, 18)
        );
    }

    #[test]
    fn the_mock_reads_in_both_languages() {
        with_locale(Locale::Ru, || {
            let all = receipts();
            let rewe = &all[0];
            assert_eq!(rewe.enrichment(true), "КБЖУ нашёл: 18 из 21 съедобной");
            assert_eq!(all[1].enrichment(false), "КБЖУ: 9 из 9");
            assert_eq!(all[2].enrichment(false), "КБЖУ: 7 из 8");
            assert_eq!(all[3].enrichment(false), "КБЖУ: 12 из 13");
            assert_eq!(all[3].total_text(), "2\u{202F}318,40\u{00A0}₽");
            assert_eq!(
                all[3].meta(),
                "сб, 12\u{00A0}дек · 14\u{00A0}позиций · в гостях у мамы"
            );
            assert_eq!(all[2].meta(), "вс, 20\u{00A0}дек · 11\u{00A0}позиций · PDF");
            assert_eq!(
                rewe.lines[1].sub("EUR"),
                "0,18\u{00A0}кг · 3,29\u{00A0}€ · «Putenbrust geräuch.»"
            );
        });
        with_locale(Locale::En, || {
            let all = receipts();
            let rewe = &all[0];
            assert_eq!(
                rewe.enrichment(true),
                "Nutrition found: 18 of 21 food items"
            );
            assert_eq!(all[3].total_text(), "₽2,318.40");
            assert_eq!(
                all[3].meta(),
                "Sat, Dec\u{00A0}12 · 14\u{00A0}items · at Mom's"
            );
            assert_eq!(
                rewe.lines[1].sub("EUR"),
                "0.18\u{00A0}kg · €3.29 · “Putenbrust geräuch.”"
            );
            assert_eq!(rewe.lines[1].name, "Smoked turkey breast");
            assert_eq!(rewe.lines[1].was.as_deref(), Some("Herring in oil"));
        });
    }
}
