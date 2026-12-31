//! The design's mock (DESIGN.md §10, `tools/data.py`): Saturday 26 December 2026, Berlin. Саша, 41, 180 cm,
//! 84 kg, «лёгкий» ×1,4, «похудеть» −15 % → BMR 1 765, расход 2 471, норма 2 100 (Б 151 · Ж 63 · У 232,
//! клетчатка 29 г, вода 2,7 л). Yesterday 2 700 → перебор 600, carried over 3 days at −200; a 25-minute walk from
//! Apple Health repaid 72 → today's target 1 972; eaten 1 067 → 905 left; debt in the bank 528.
//!
//! [`MockStores`] builds the stores of one moment of that day (the screens' clocks differ: the inbox at 13:24,
//! «Сегодня» at 13:40, the evening inbox at 20:10…); [`MockBackend`] answers intents the way the server would,
//! closely enough to click through the screens on the desktop.

use std::{rc::Rc, time::Duration};

use gpui::{App, Entity};
use jiff::civil::{Date, date};

use crate::{
    fmt::Clock,
    model::{
        Confidence, Macros, MealType,
        charts::{BarState, CaloriesChart, DayBar, WeightChart},
        day::{DayDraft, Formula, MacroKind, MacroMeter, MealRow, Movement, Plate, Today, Water},
        draft::{Draft, Item, Proposal, Question, Status},
    },
    photo::mock_key,
    shell::{nav::Nav, routes::ScreenId},
    stores::{self, Backend, Gate, InboxBanner, Intent, Stores, WeakStores},
};

pub const TODAY: Date = date(2026, 12, 26);
/// The mock person: «Саша» / «Sasha».
pub fn name() -> &'static str {
    t!("Саша", "Sasha")
}

// The bot's formulas (data.py).
pub const NORM: i64 = 2100;
pub const MAINTENANCE: i64 = 2471;
pub const PROTEIN: f64 = 151.;
pub const FAT: f64 = 63.;
pub const CARBS: f64 = 232.;
pub const FIBER: f64 = 29.;
pub const WATER_GOAL: i64 = 2700;
pub const CUT: i64 = 200;
pub const WALK_CREDIT: i64 = 72;
pub const TARGET: i64 = NORM - CUT + WALK_CREDIT; // 1 972

/// ((name in Russian, in English), grams, kcal, protein, fat, carbs, fiber): the gallery shows Russian food in
/// Russian and English food in English.
type Row = ((&'static str, &'static str), f64, i64, f64, f64, f64, f64);

const BREAKFAST: [Row; 3] = [
    (("Сырники", "Syrniki"), 180., 364, 25., 17., 28., 1.),
    (
        ("Сметана 15\u{00A0}%", "Sour cream 15%"),
        30.,
        48,
        1.,
        4.5,
        1.,
        0.,
    ),
    (("Малина", "Raspberries"), 40., 18, 0.5, 0.3, 2., 1.5),
];
const COFFEE: [Row; 1] = [(("Капучино", "Cappuccino"), 300., 120, 6., 6., 10., 0.)];
const LUNCH: [Row; 5] = [
    (
        ("Борщ с говядиной", "Beef borscht"),
        350.,
        245,
        14.,
        11.,
        22.,
        4.,
    ),
    (
        ("Сметана 15\u{00A0}%", "Sour cream 15%"),
        30.,
        48,
        1.,
        4.5,
        1.,
        0.,
    ),
    (
        ("Хлеб бородинский", "Borodinsky rye bread"),
        60.,
        125,
        4.,
        1.,
        24.,
        3.5,
    ),
    (
        ("Индейка запечённая", "Roast turkey"),
        50.,
        72,
        13.,
        2.,
        0.,
        0.,
    ),
    (
        ("Огурцы и помидоры", "Cucumbers and tomatoes"),
        140.,
        27,
        1.,
        0.,
        5.,
        2.,
    ),
];
const HERRING: Row = (
    ("Сельдь слабосолёная", "Lightly salted herring"),
    50.,
    108,
    9.5,
    7.5,
    0.,
    0.,
);

fn items(rows: &[Row]) -> Vec<Item> {
    rows.iter()
        .enumerate()
        .map(|(i, r)| {
            let mut it = Item::new(crate::i18n::current().pick(r.0.0, r.0.1), r.1, r.2);
            it.macros = Macros::new(r.3, r.4, r.5, r.6);
            it.key = format!("i{}", i + 1);
            it
        })
        .collect()
}

/// A chip or an answer of the mock that applies at once (ADR-0004): its patch on `pr` and the total after it.
pub fn instant(
    pr: &Proposal,
    id: &str,
    label: &str,
    ops: Vec<hz_core::pb::PatchOp>,
) -> Option<crate::model::draft::Instant> {
    let meal = pr.meal_pb();
    let kcal_after = if ops.is_empty() {
        pr.kcal
    } else {
        hz_core::patch::apply_ops(&meal, &ops)
            .ok()?
            .totals
            .map(|t| t.kcal.round() as i64)?
    };
    Some(crate::model::draft::Instant {
        patch: hz_core::pb::DraftPatch {
            id: id.into(),
            label: label.into(),
            ops,
            totals: None,
        },
        kcal_after,
    })
}

fn kcal(rows: &[Row]) -> i64 {
    rows.iter().map(|r| r.2).sum()
}

fn macros(rows: &[Row]) -> Macros {
    rows.iter().fold(Macros::default(), |m, r| {
        m + Macros::new(r.3, r.4, r.5, r.6)
    })
}

fn lunch_draft() -> Vec<Row> {
    vec![LUNCH[0], LUNCH[1], LUNCH[2], HERRING, LUNCH[4]]
}

fn base(id: i64, status: Status, meal: MealType, from: Clock, to: Clock, photos: &[&str]) -> Draft {
    Draft {
        id,
        version: 3,
        status,
        day: TODAY,
        meal,
        from,
        to,
        split_days: 0,
        just_now: false,
        photos: photos.iter().map(|p| mock_key(p)).collect(),
        photo_count: photos.len() as u32,
        proposal: None,
        headline: None,
        refinements: vec![],
        question: None,
        auto_confirm_at: None,
        stale_before: None,
        added_photos: 0,
        recounted: false,
        confirm_error: None,
        refinement_patches: vec![],
        joins: vec![],
        can_undo: false,
        water: None,
    }
}

/// «Сырники со сметаной и малиной», 08:40, «примерно», ≈ 430 ±90, the oil-or-oven question.
pub fn syrniki() -> Draft {
    let mut d = base(
        101,
        Status::Ready,
        MealType::Breakfast,
        Clock::hm(8, 40),
        Clock::hm(8, 40),
        &["syrniki"],
    );
    d.proposal = Some(Proposal {
        raw: None,
        title: t!(
            "Сырники со сметаной и\u{00A0}малиной",
            "Syrniki with sour cream and\u{00A0}raspberries"
        )
        .into(),
        items: items(&BREAKFAST),
        kcal: kcal(&BREAKFAST),
        kcal_pm: Some(90),
        macros: macros(&BREAKFAST),
        confidence: Confidence::Medium,
    });
    d.question = Some(Question {
        text: t!(
            "Сырники жарили на масле или пекли в\u{00A0}духовке? От этого ±90\u{00A0}ккал.",
            "Were the syrniki pan-fried in oil or baked in the\u{00A0}oven? That's ±90\u{00A0}kcal."
        )
        .into(),
        options: vec![
            t!("На масле", "Pan-fried").into(),
            t!("В духовке", "Baked").into(),
        ],
        default_option: Some(0),
        chosen: None,
        option_patches: vec![],
    });
    // «В духовке»: the syrniki without the oil they would have soaked up, at once.
    let pr = d.proposal.clone().expect("set above");
    let q = d.question.as_mut().expect("set above");
    q.option_patches = vec![
        instant(&pr, "q0", &q.options[0], vec![]),
        instant(
            &pr,
            "q1",
            &q.options[1],
            vec![hz_core::patch::op(hz_core::pb::patch_op::Op::Scale(
                hz_core::pb::ItemScale {
                    keys: vec!["i1".into()],
                    factor: 0.75,
                },
            ))],
        ),
    ];
    d
}

/// «Борщ, бутерброд с сельдью, салат», 13:05–13:20, 3 photos, «уверенно», 553.
pub fn lunch() -> Draft {
    let rows = lunch_draft();
    let mut d = base(
        102,
        Status::Ready,
        MealType::Lunch,
        Clock::hm(13, 5),
        Clock::hm(13, 20),
        &["borscht", "bread", "salad"],
    );
    d.proposal = Some(Proposal {
        raw: None,
        title: t!(
            "Борщ, бутерброд с\u{00A0}сельдью, салат",
            "Borscht, herring\u{00A0}sandwich, salad"
        )
        .into(),
        items: items(&rows),
        kcal: kcal(&rows),
        kcal_pm: None,
        macros: macros(&rows),
        confidence: Confidence::High,
    });
    d
}

/// The dessert being recognised: «только что · 13:22», «Смотрю фото 2 из 2…», ≈ 40 s.
pub fn eclair_processing() -> Draft {
    let mut d = base(
        103,
        Status::Processing {
            status_line: t!(
                "Смотрю фото 2 из\u{00A0}2…",
                "Looking at photo 2 of\u{00A0}2…"
            )
            .into(),
            eta_s: 40,
        },
        MealType::Snack,
        Clock::hm(13, 22),
        Clock::hm(13, 22),
        &["eclair"],
    );
    d.photo_count = 2;
    d.just_now = true;
    d
}

/// S14: «Что в кружке?» at 16:40, no default.
pub fn mug_needs_answer() -> Draft {
    let mut d = base(
        104,
        Status::NeedsAnswer,
        MealType::Snack,
        Clock::hm(16, 40),
        Clock::hm(16, 40),
        &["mug"],
    );
    d.headline = Some(t!("Что в кружке?", "What's in the mug?").into());
    d.question = Some(Question {
        text: t!("По фото не понять: кофе с\u{00A0}молоком или какао? Без ответа не\u{00A0}посчитаю.", "Can't tell from the photo: coffee with\u{00A0}milk or cocoa? I won't count it without\u{00A0}an answer.")
            .into(),
        options: vec![t!("Кофе с молоком", "Coffee with milk").into(), t!("Какао", "Cocoa").into()],
        default_option: None,
        chosen: None,
        option_patches: vec![],
    });
    d
}

/// S14: dinner at 19:30 that failed three times on the server.
pub fn dinner_failed() -> Draft {
    let mut d = base(
        105,
        Status::Failed,
        MealType::Dinner,
        Clock::hm(19, 30),
        Clock::hm(19, 30),
        &["buckwheat"],
    );
    d.photo_count = 2;
    d
}

/// S15: the dinner that was the last to be saved.
pub fn dinner() -> Draft {
    let mut d = lunch();
    d.id = 119;
    d.meal = MealType::Dinner;
    (d.from, d.to) = (Clock::hm(19, 52), Clock::hm(19, 52));
    if let Some(p) = d.proposal.as_mut() {
        p.kcal = 640;
        p.kcal_pm = None;
    }
    d
}

/// S14: a group still collecting: «Собираю ужин · 2 фото · через 14 мин».
pub fn dinner_collecting() -> Draft {
    let mut d = base(
        106,
        Status::Collecting { send_in_min: 14 },
        MealType::Dinner,
        Clock::hm(19, 58),
        Clock::hm(20, 2),
        &["buckwheat"],
    );
    d.photo_count = 2;
    d
}

/// S14: three photos waiting for the network.
pub fn waiting_network() -> Draft {
    let mut d = base(
        107,
        Status::WaitingNetwork,
        MealType::Dinner,
        Clock::hm(20, 5),
        Clock::hm(20, 6),
        &["eclair"],
    );
    d.photo_count = 3;
    d
}

/// S14c: the REWE receipt and the restaurant menu.
pub fn receipt() -> Draft {
    let mut d = base(
        108,
        Status::Receipt {
            store: "REWE".into(),
            positions: 23,
            total: "41,80\u{00A0}€".into(),
            when: t!("вчера, 18:12", "yesterday, 18:12").into(),
        },
        MealType::Dinner,
        Clock::hm(18, 12),
        Clock::hm(18, 12),
        &["receipt"],
    );
    d.day = date(2026, 12, 25);
    d
}

pub fn not_food() -> Draft {
    base(
        109,
        Status::NotFood {
            agent_text: t!(
                "На фото меню ресторана, а не блюдо",
                "That's a restaurant menu, not a dish"
            )
            .into(),
        },
        MealType::Dinner,
        Clock::hm(20, 15),
        Clock::hm(20, 15),
        &["menu"],
    )
}

/// S14b: a photo of the green bottle the gallery search found (ADR-0005 §6.5): water only, 750 ml, with the
/// chips «Половина · 375 мл» and «Это «Синий стакан» · 250 мл».
pub fn water_bottle() -> Draft {
    let mut d = base(
        110,
        Status::Ready,
        MealType::Snack,
        Clock::hm(13, 10),
        Clock::hm(13, 10),
        &["bottle"],
    );
    let green = t!("Зелёная бутылка", "Green bottle");
    let item = tf!("Вода · {}", "Water · {}", green);
    let mut it = Item::new(&item, 750., 0).ml();
    it.key = "i1".into();
    d.proposal = Some(Proposal {
        raw: None,
        title: tf!(
            "Вода · {} · 750\u{00A0}мл",
            "Water · {} · 750\u{00A0}ml",
            green
        ),
        items: vec![it],
        kcal: 0,
        kcal_pm: None,
        macros: Macros::new(0., 0., 0., 0.),
        confidence: Confidence::High,
    });
    d.water = Some(crate::model::draft::DraftWater {
        container_id: crate::screens::water::mock::GREEN,
        name: green.into(),
        ml: 750,
        water_only: true,
    });
    let pour = |id: i64, f: f64, ml: i32| {
        vec![hz_core::patch::op(hz_core::pb::patch_op::Op::SetWater(
            hz_core::pb::WaterPour {
                container_id: id,
                fraction: f,
                ml,
            },
        ))]
    };
    d.refinements = vec![
        t!("Половина · 375\u{00A0}мл", "Half · 375\u{00A0}ml").into(),
        tf!(
            "Это «{}» · 250\u{00A0}мл",
            "It's “{}” · 250\u{00A0}ml",
            t!("Синий стакан", "Blue glass")
        ),
    ];
    let pr = d.proposal.clone().expect("set above");
    d.refinement_patches = vec![
        instant(
            &pr,
            "r0",
            &d.refinements[0],
            pour(crate::screens::water::mock::GREEN, 0.5, 375),
        ),
        instant(
            &pr,
            "r1",
            &d.refinements[1],
            pour(crate::screens::water::mock::BLUE, 1., 250),
        ),
    ];
    d
}

/// «Сегодня» at 13:40: the plate 905 left of 1 972, the eclair draft, three meals.
pub fn today() -> Today {
    let pace = 400. / 900.; // 13:40 in 07:00–22:00
    let eaten: Vec<Row> = BREAKFAST
        .iter()
        .chain(COFFEE.iter())
        .chain(LUNCH.iter())
        .copied()
        .collect();
    let m = macros(&eaten);
    Today {
        date_label: t!("сб, 26 декабря", "Sat, December 26").into(),
        letter: t!("С", "S").into(),
        announcement: None,
        plate: Plate {
            base: NORM,
            effective: TARGET,
            eaten: kcal(&eaten),
        },
        formula: Some(Formula {
            base: NORM,
            bank_cut: CUT,
            credits: vec![(t!("прогулка", "walk").into(), WALK_CREDIT)],
            result: TARGET,
        }),
        drafts: vec![DayDraft {
            id: 103,
            version: 4,
            meal: MealType::Snack,
            at: Clock::hm(13, 25),
            title: t!("Эклер и чай с лимоном", "Eclair and tea with lemon").into(),
            kcal: 290,
            approximate: true,
            needs_answer: false,
            photo: Some(mock_key("eclair")),
            days: 1,
            macros: Macros::new(4., 14., 33., 1.),
        }],
        more_drafts: 0,
        macros: vec![
            MacroMeter::new(MacroKind::Protein, m.protein, PROTEIN, pace),
            MacroMeter::new(MacroKind::Fat, m.fat, FAT, pace),
            MacroMeter::new(MacroKind::Carbs, m.carbs, CARBS, pace),
            MacroMeter::new(MacroKind::Fiber, m.fiber, FIBER, pace),
        ],
        water: Water {
            ml: 1250,
            goal_ml: WATER_GOAL,
        },
        movement: Some(Movement {
            steps: 6480,
            credit: Some((
                t!("Прогулка 25\u{00A0}мин", "Walk 25\u{00A0}min").into(),
                WALK_CREDIT,
            )),
            source: t!("из Здоровья, 10:05", "from Health, 10:05").into(),
        }),
        meals: vec![
            MealRow {
                id: 1,
                title: t!("Сырники со сметаной", "Syrniki with sour cream").into(),
                at: Clock::hm(8, 40),
                meal: MealType::Breakfast,
                kcal: kcal(&BREAKFAST),
                photo: Some(mock_key("syrniki")),
            },
            MealRow {
                id: 2,
                title: t!("Капучино", "Cappuccino").into(),
                at: Clock::hm(11, 15),
                meal: MealType::Snack,
                kcal: kcal(&COFFEE),
                photo: Some(mock_key("cappuccino")),
            },
            MealRow {
                id: 3,
                title: t!(
                    "Борщ, бутерброд с индейкой, салат",
                    "Borscht, turkey sandwich, salad"
                )
                .into(),
                at: Clock::hm(13, 5),
                meal: MealType::Lunch,
                kcal: kcal(&LUNCH),
                photo: Some(mock_key("borscht")),
            },
        ],
        day_progress: pace,
    }
}

/// The month of «Графики» (data.py MONTH): 27 November – 26 December, the target with the bank per day.
pub const MONTH: [(i8, i8, i64, i64, BarState); 30] = {
    use BarState::{Counted as C, Empty as E, Partial as P, Today as T};
    [
        (11, 27, 1990, 2100, C),
        (11, 28, 1880, 2100, C),
        (11, 29, 2050, 2100, C),
        (11, 30, 2280, 2100, C),
        (12, 1, 2280, 2100, C),
        (12, 2, 2290, 2100, C),
        (12, 3, 1720, 2100, C),
        (12, 4, 0, 2100, E),
        (12, 5, 2030, 2100, C),
        (12, 6, 2470, 2100, C),
        (12, 7, 1920, 2100, C),
        (12, 8, 2470, 2100, C),
        (12, 9, 820, 2100, P),
        (12, 10, 1850, 2100, C),
        (12, 11, 2260, 2100, C),
        (12, 12, 2170, 1960, C),
        (12, 13, 1820, 1960, C),
        (12, 14, 1700, 1960, C),
        (12, 15, 2060, 2100, C),
        (12, 16, 2080, 2100, C),
        (12, 17, 1700, 2100, C),
        (12, 18, 2020, 2100, C),
        (12, 19, 0, 2100, E),
        (12, 20, 1890, 2100, C),
        (12, 21, 2070, 2100, C),
        (12, 22, 1950, 2100, C),
        (12, 23, 1970, 2100, C),
        (12, 24, 1960, 2100, C),
        (12, 25, 2700, 2100, C),
        (12, 26, 1067, 1972, T),
    ]
};

/// Weigh-ins of the month: (day index, kg).
pub const WEIGH_INS: [(usize, f64); 8] = [
    (0, 85.6),
    (4, 85.3),
    (8, 85.4),
    (12, 84.9),
    (16, 84.8),
    (20, 84.5),
    (24, 84.4),
    (28, 84.1),
];

fn month_label(m: i8, d: i8) -> String {
    let day = date(2026, m, d);
    format!(
        "{}, {}",
        crate::fmt::weekday_short(day.weekday()),
        crate::fmt::date_short(day)
    )
}

/// Calories by day for S25.
pub fn calories_month() -> CaloriesChart {
    CaloriesChart {
        days: MONTH
            .iter()
            .map(|&(m, d, eaten, target, state)| DayBar {
                label: month_label(m, d),
                eaten,
                target,
                state,
            })
            .collect(),
        maintenance: MAINTENANCE,
        norm: NORM,
        ticks: vec![
            (0, t!("27 ноя", "Nov 27").into()),
            (7, t!("4 дек", "Dec 4").into()),
            (14, t!("11 дек", "Dec 11").into()),
            (21, t!("18 дек", "Dec 18").into()),
            (29, t!("сегодня", "today").into()),
        ],
    }
}

/// The weight estimate for S26: the cumulative balance of counted days from the first weigh-in, ±10 % of
/// maintenance accumulated.
pub fn weight_month() -> WeightChart {
    let start = WEIGH_INS[0].1;
    let counted = MONTH.iter().filter(|d| d.4 == BarState::Counted).count() as f64;
    let total_spread = 0.1 * MAINTENANCE as f64 * counted / 7700.;
    let mut cum = 0.;
    let mut estimate = vec![];
    for d in MONTH {
        if d.4 == BarState::Counted {
            cum += (d.2 - MAINTENANCE) as f64 / 7700.;
        }
        estimate.push(start + cum);
    }
    let n = MONTH.len() as f64;
    WeightChart {
        spread: (0..MONTH.len())
            .map(|i| total_spread * (i as f64 + 1.) / n)
            .collect(),
        estimate,
        weigh_ins: WEIGH_INS.to_vec(),
        y_ticks: vec![84., 85., 86.],
        ticks: vec![
            (0, t!("27 ноя", "Nov 27").into()),
            (14, t!("11 дек", "Dec 11").into()),
            (29, t!("сегодня", "today").into()),
        ],
    }
}

/// A moment of the mock day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    /// 13:24: S13.
    Noon,
    /// 13:40: S17 and everything else.
    Afternoon,
    /// 20:10: S14.
    Evening,
    /// 21:40: S15.
    Night,
    /// 08:12: signed out (S01).
    SignedOut,
    /// 08:05: S18, nothing eaten yet and yesterday not carried.
    Morning,
}

impl Moment {
    pub fn of(screen: ScreenId) -> Moment {
        match screen {
            ScreenId::S01
            | ScreenId::S01b
            | ScreenId::S01c
            | ScreenId::S01d
            | ScreenId::S01e
            | ScreenId::S01f
            | ScreenId::S01g
            | ScreenId::S01h
            | ScreenId::S01i
            | ScreenId::S01j
            | ScreenId::S01k
            | ScreenId::S01l
            | ScreenId::S01m => Moment::SignedOut,
            ScreenId::S13 => Moment::Noon,
            ScreenId::S14 | ScreenId::S14d => Moment::Evening,
            ScreenId::S14c | ScreenId::S15 => Moment::Night,
            ScreenId::S18 => Moment::Morning,
            // «Графики» at 21:05: the day's drafts are confirmed, nothing waits in «Нашлось».
            ScreenId::S25 | ScreenId::S26 => Moment::Night,
            _ => Moment::Afternoon,
        }
    }
}

/// The mock behind the stores: applies intents the way the server would, without a network.
pub struct MockBackend {
    stores: std::cell::RefCell<Option<WeakStores>>,
}

impl MockBackend {
    pub fn new() -> Rc<Self> {
        Rc::new(Self {
            stores: std::cell::RefCell::new(None),
        })
    }

    fn attach(&self, stores: &Stores) {
        *self.stores.borrow_mut() = Some(stores.downgrade());
    }
}

impl Backend for MockBackend {
    fn send(&self, intent: Intent, cx: &mut App) {
        log::info!("mock backend: {}", intent.name());
        let Some(stores) = self.stores.borrow().clone() else {
            return;
        };
        match intent {
            Intent::SignIn => {
                // The browser step takes a moment, then the session is open.
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(900))
                        .await;
                    let _ = stores
                        .session
                        .update(cx, |s, cx| s.finish_sign_in(Ok(Gate::Ready), cx));
                })
                .detach();
            }
            Intent::SignOut => {
                cx.defer(move |cx| {
                    let _ = stores
                        .session
                        .update(cx, |s, cx| s.set_gate(Gate::SignedOut, cx));
                });
            }
            Intent::AnswerQuestion { id, .. } | Intent::ApplyRefinement { id, .. } => {
                // The AI re-runs and the draft comes back ready.
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(1500))
                        .await;
                    let _ = stores.inbox.update(cx, |s, cx| {
                        if let Some(d) = s.drafts.iter_mut().find(|d| d.id == id) {
                            d.status = Status::Ready;
                            d.version += 1;
                            d.recounted = true;
                            if let Some(q) = d.question.as_mut() {
                                q.default_option = q.chosen;
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Intent::CheckAccess => crate::screens::settings::mock::check_access(&stores, cx),
            Intent::Server(s) => crate::screens::entry::mock::answer(s, &stores, cx),
            Intent::Account(a) => crate::screens::settings::mock::answer(a, &stores, cx),
            Intent::Feedback(f) => crate::screens::feedback::mock::answer(f, &stores, cx),
            // The day's numbers: «Сегодня», history, charts, the bank, water (S17/S18, S23–S28, S31).
            other if day_answers(&other, &stores, cx) => {}
            // Capture, drafts, meals and receipts (S16, S19–S22, S29, S30); it ignores the rest.
            other => crate::screens::capture::mock::answer(other, &stores, cx),
        }
    }
}

/// The mock server's answers to the intents of S17/S18, S23–S28 and S31; false: not one of them.
fn day_answers(intent: &Intent, stores: &WeakStores, cx: &mut App) -> bool {
    crate::screens::today::mock::answer(intent, stores, cx)
        || crate::screens::history::mock::answer(intent, stores, cx)
        || crate::screens::charts::mock::answer(intent, stores, cx)
        || crate::screens::bank::mock::answer(intent, stores, cx)
        || crate::screens::water::mock::answer(intent, stores, cx)
        || crate::screens::recipe::mock::answer_intent(intent, stores, cx)
}

/// The inbox of a moment.
struct InboxMock {
    drafts: Vec<Draft>,
    open: u32,
    scan: Option<(u32, u32)>,
    checked: Option<Clock>,
    banners: Vec<InboxBanner>,
}

/// The stores of the mock at `moment`.
pub struct MockStores;

impl MockStores {
    pub fn build(moment: Moment, cx: &mut App) -> Stores {
        let backend = MockBackend::new();
        let gate = if moment == Moment::SignedOut {
            Gate::SignedOut
        } else {
            Gate::Ready
        };
        let stores = stores::build(backend.clone(), gate, TODAY, today(), cx);
        backend.attach(&stores);
        stores.session.update(cx, |s, _| {
            s.name = name().into();
            s.account = "sasha@… · Google".into();
        });
        Self::apply(moment, &stores, cx);
        stores
    }

    /// Puts the data of `moment` into existing stores (the gallery reuses one window).
    pub fn apply(moment: Moment, stores: &Stores, cx: &mut App) {
        let inbox = match moment {
            Moment::Noon | Moment::SignedOut | Moment::Afternoon => InboxMock {
                drafts: vec![syrniki(), lunch(), eclair_processing()],
                open: 2,
                scan: Some((11, 6)),
                checked: None,
                banners: vec![],
            },
            Moment::Evening => InboxMock {
                drafts: vec![
                    mug_needs_answer(),
                    dinner_failed(),
                    dinner_collecting(),
                    waiting_network(),
                ],
                open: 2,
                scan: None,
                checked: None,
                banners: vec![],
            },
            Moment::Night => InboxMock {
                drafts: vec![receipt(), not_food()],
                open: 0,
                scan: None,
                checked: Some(Clock::hm(21, 38)),
                banners: vec![],
            },
            Moment::Morning => InboxMock {
                drafts: vec![],
                open: 0,
                scan: None,
                checked: None,
                banners: vec![],
            },
        };
        let InboxMock {
            drafts,
            open,
            scan,
            checked,
            banners,
        } = inbox;
        let afternoon = moment == Moment::Afternoon;
        stores.inbox.update(cx, |s, cx| {
            s.scan = scan;
            s.checked_at = checked;
            s.banners = banners;
            // At 13:40 the dessert is ready and the other two are confirmed: one waits.
            if afternoon {
                let mut eclair = eclair_processing();
                eclair.status = Status::Ready;
                eclair.just_now = false;
                eclair.proposal = Some(Proposal {
                    raw: None,
                    title: t!("Эклер и чай с лимоном", "Eclair and tea with lemon").into(),
                    items: vec![
                        Item::new(t!("Эклер", "Eclair"), 80., 262),
                        Item::new(t!("Чай с лимоном", "Tea with lemon"), 250., 28).ml(),
                    ],
                    kcal: 290,
                    kcal_pm: Some(40),
                    macros: Macros::new(4., 14., 33., 1.),
                    confidence: Confidence::Medium,
                });
                s.set_drafts(vec![eclair], 1, cx);
            } else {
                s.set_drafts(drafts, open, cx);
            }
        });
        let day = if moment == Moment::Morning {
            crate::screens::today::mock::morning()
        } else {
            today()
        };
        stores.today.update(cx, |s, cx| s.set_day(day, cx));
        crate::screens::entry::mock::apply(stores, cx);
        crate::screens::settings::mock::apply(stores, cx);
        crate::screens::today::mock::apply(moment, stores, cx);
        crate::screens::history::mock::apply(moment, stores, cx);
        crate::screens::charts::mock::apply(moment, stores, cx);
        crate::screens::bank::mock::apply(moment, stores, cx);
        crate::screens::water::mock::apply(moment, stores, cx);
        crate::screens::feedback::mock::apply(stores, cx);
        crate::screens::capture::mock::fill(moment, stores, cx);
        let gate = if moment == Moment::SignedOut {
            Gate::SignedOut
        } else {
            Gate::Ready
        };
        stores.session.update(cx, |s, cx| s.set_gate(gate, cx));
    }
}

/// Puts the stores, the navigation and the theme where the gallery shows `screen`.
pub fn stage(screen: ScreenId, stores: &Stores, nav: &Entity<Nav>, cx: &mut App) {
    MockStores::apply(Moment::of(screen), stores, cx);
    crate::screens::entry::mock::stage(screen, stores, cx);
    crate::screens::settings::mock::stage(screen, stores, cx);
    crate::screens::charts::mock::stage(screen, stores, cx);
    crate::screens::capture::mock::stage(screen, stores, cx);
    crate::screens::today::mock::stage(screen, stores, cx);
    crate::screens::recipe::mock::stage(screen, stores, cx);
    crate::screens::water::mock::stage(screen, stores, cx);
    crate::screens::feedback::mock::stage(screen, stores, cx);
    let (_, sheet) = screen.place();
    let (tab, stack) = screen.stack();
    nav.update(cx, |n, cx| n.reset(tab, stack, sheet, cx));
    let gate = match screen {
        ScreenId::S01
        | ScreenId::S01b
        | ScreenId::S01c
        | ScreenId::S01d
        | ScreenId::S01e
        | ScreenId::S01f
        | ScreenId::S01g
        | ScreenId::S01h
        | ScreenId::S01i
        | ScreenId::S01j
        | ScreenId::S01k
        | ScreenId::S01l
        | ScreenId::S01m => Gate::SignedOut,
        ScreenId::S02 => Gate::Pending,
        ScreenId::S02b => Gate::Blocked,
        ScreenId::S03 | ScreenId::S03b => Gate::Consent,
        ScreenId::S40 => Gate::Restoring,
        _ => Gate::Ready,
    };
    stores.session.update(cx, |s, cx| s.set_gate(gate, cx));
    stores.toasts.update(cx, |t, cx| {
        while let Some(id) = t.current().map(|c| c.id) {
            t.dismiss(id, cx);
        }
    });
    // What the toasts of the screen before sent does not count on this one's day.
    stores.today.update(cx, |t, _| t.forget_logged());
    stores.toasts.update(cx, |t, cx| {
        if screen == ScreenId::S16b {
            // The chip «Сметаны 50 г» was applied at once: its undo window.
            let act = crate::stores::ToastAction {
                label: t!("Отменить", "Undo").into(),
                run: Rc::new(|_, _| {}),
            };
            let kcal = crate::screens::inbox::mock::lunch_instant()
                .proposal
                .map(|p| p.kcal)
                .unwrap_or(0);
            t.show(
                crate::icons::Ic::Check,
                tf!(
                    "Учёл: сметаны 50\u{00A0}г · {}",
                    "Applied: sour cream 50\u{00A0}g · {}",
                    crate::fmt::kcal(kcal as f64)
                ),
                Some(act),
                Some(crate::design::UNDO_ONE),
                true,
                cx,
            );
        }
    });
    match screen {
        ScreenId::S14d => stores.inbox.update(cx, |s, cx| {
            s.set_drafts(vec![dinner_collecting(), waiting_network()], 0, cx)
        }),
        // The dinner was just saved, the last of them: its undo window is still open.
        ScreenId::S15 => stores.inbox.update(cx, |s, cx| {
            let dinner = dinner();
            let id = dinner.id;
            s.scan = Some((11, 6));
            s.set_drafts(vec![dinner], 1, cx);
            s.confirm(id, cx);
        }),
        _ => {}
    }
    cx.set_global(crate::platform::SimulatedChrome {
        time: screen.time().to_string(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::draft::confirm_all;

    #[test]
    fn the_mock_reproduces_the_designs_numbers() {
        let d = today();
        assert_eq!(d.plate.eaten, 1067);
        assert_eq!(d.plate.effective, 1972);
        assert_eq!(d.plate.effective - d.plate.eaten, 905);
        assert_eq!(d.plate.bank_delta(), -128);
        let m: Vec<String> = d.macros.iter().map(|m| m.value_text()).collect();
        assert_eq!(
            m,
            vec![
                "66 / 151\u{00A0}г",
                "46 / 63\u{00A0}г",
                "93 / 232\u{00A0}г",
                "12 / 29\u{00A0}г"
            ]
        );
        assert!(
            d.macros.iter().all(|m| !m.notable()),
            "all four within pace at 13:40"
        );
        assert_eq!(kcal(&LUNCH), 517);
        assert_eq!(kcal(&lunch_draft()), 553);
        assert_eq!(
            lunch().proposal.unwrap().macros.line(),
            "Б\u{00A0}30 · Ж\u{00A0}24 · У\u{00A0}52 · Кл\u{00A0}10"
        );
        assert_eq!(
            syrniki().proposal.unwrap().macros.line(),
            "Б\u{00A0}27 · Ж\u{00A0}22 · У\u{00A0}31 · Кл\u{00A0}3"
        );
        let all = confirm_all(&[syrniki(), lunch(), eclair_processing()]).unwrap();
        assert_eq!(all.kcal, 983);
        assert_eq!(all.items.len(), 2);
    }
}
