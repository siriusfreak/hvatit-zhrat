//! The design's month (`tools/data.py` MONTH, the same rows as [`crate::mock::MONTH`]) as the history store
//! holds it: summaries of 27 November – 26 December, the week 19–25 December (avg 2 090, 5 of 6 within, one
//! day without entries, water 2,3 l, three workouts), and the finished days S24 opens, Friday 25 December
//! with the dinner at friends' first.

use gpui::App;
use jiff::civil::{Date, date};

use super::model::{CarryNote, DaySummary, PastDay};
use crate::{
    fmt::Clock,
    mock::{MONTH, Moment, NORM, TODAY},
    model::{
        Macros, MealType,
        charts::BarState,
        day::{MealRow, Plate},
    },
    photo::mock_key,
    stores::{Intent, Stores, WeakStores},
};

/// Water per day of the week 20–25 December (2,3 l on average) and before it.
fn water_of(d: Date) -> i64 {
    match (d.month(), d.day()) {
        (12, 20) => 2300,
        (12, 21) => 2400,
        (12, 22) => 2200,
        (12, 23) => 2300,
        (12, 24) => 2300,
        (12, 25) => 2100,
        (12, 26) => 1250,
        (_, day) => 1900 + (day as i64 * 37) % 600,
    }
}

/// Workouts: the walk of today, and three in the week before it.
fn workouts_of(d: Date) -> u32 {
    match (d.month(), d.day()) {
        (12, 20) | (12, 22) | (12, 24) | (12, 26) => 1,
        (12, day) if day < 19 && day % 6 == 1 => 1,
        _ => 0,
    }
}

/// The summaries of the mock month.
pub fn days() -> Vec<DaySummary> {
    MONTH
        .iter()
        .map(|&(m, d, eaten, target, state)| {
            let day = date(2026, m, d);
            let entries = match state {
                BarState::Empty => 0,
                BarState::Partial => 1,
                BarState::Today => 3,
                BarState::Counted if (m, d) == (12, 25) => 4,
                BarState::Counted => 3,
            };
            DaySummary {
                date: day,
                eaten,
                target,
                entries,
                water_ml: if entries > 0 { water_of(day) } else { 0 },
                workouts: workouts_of(day),
            }
        })
        .collect()
}

/// Friday 25 December (S24): 2 700 of 2 100, the dinner at friends', carried over three days at −200.
pub fn friday() -> PastDay {
    let meal = |id, title: &str, h, m, meal, kcal, photo: &str| MealRow {
        id,
        title: title.into(),
        at: Clock::hm(h, m),
        meal,
        kcal,
        photo: Some(mock_key(photo)),
    };
    PastDay {
        date: date(2026, 12, 25),
        plate: Plate {
            base: NORM,
            effective: NORM,
            eaten: 2700,
        },
        macros: Macros::new(132., 118., 270., 24.),
        meals: vec![
            meal(
                201,
                t!(
                    "Овсянка с черникой и кофе",
                    "Oatmeal with blueberries and coffee"
                ),
                8,
                20,
                MealType::Breakfast,
                376,
                "oatmeal",
            ),
            meal(
                202,
                t!(
                    "Гречка с курицей и огурцом",
                    "Buckwheat with chicken and cucumber"
                ),
                13,
                10,
                MealType::Lunch,
                612,
                "buckwheat",
            ),
            meal(
                203,
                t!("Эклер и чай", "Eclair and tea"),
                16,
                30,
                MealType::Snack,
                290,
                "eclair",
            ),
            meal(
                204,
                t!(
                    "Ужин у друзей: утка, салаты, торт",
                    "Dinner at friends': duck, salads, cake"
                ),
                20,
                15,
                MealType::Dinner,
                1422,
                "borscht",
            ),
        ],
        water_ml: 2100,
        steps: 8120,
        carry: Some(CarryNote {
            surplus: true,
            days: vec![
                (date(2026, 12, 26), -200),
                (date(2026, 12, 27), -200),
                (date(2026, 12, 28), -200),
            ],
        }),
    }
}

/// Any other finished day of the mock month: its total split over the usual meals.
pub fn ordinary(s: &DaySummary) -> PastDay {
    let menu: [(&str, u16, u16, MealType, f64, &str); 4] = [
        (
            t!("Сырники со сметаной", "Syrniki with sour cream"),
            8,
            40,
            MealType::Breakfast,
            0.22,
            "syrniki",
        ),
        (
            t!(
                "Борщ, бутерброд с индейкой, салат",
                "Borscht, turkey sandwich, salad"
            ),
            13,
            5,
            MealType::Lunch,
            0.34,
            "borscht",
        ),
        (
            t!("Капучино", "Cappuccino"),
            16,
            10,
            MealType::Snack,
            0.06,
            "cappuccino",
        ),
        (
            t!(
                "Гречка с курицей и огурцом",
                "Buckwheat with chicken and cucumber"
            ),
            19,
            30,
            MealType::Dinner,
            0.38,
            "buckwheat",
        ),
    ];
    let n = (s.entries as usize).min(menu.len());
    let picked: Vec<_> = if n == 1 {
        vec![menu[1]]
    } else {
        menu.iter().take(n).copied().collect()
    };
    let share: f64 = picked.iter().map(|m| m.4).sum();
    let mut left = s.eaten;
    let meals: Vec<MealRow> = picked
        .iter()
        .enumerate()
        .map(|(i, &(title, h, m, meal, w, photo))| {
            let kcal = if i + 1 == picked.len() {
                left
            } else {
                ((s.eaten as f64 * w / share / 10.).round() * 10.) as i64
            };
            left -= kcal;
            MealRow {
                id: 1000 + s.date.day() as i64 * 10 + i as i64,
                title: title.into(),
                at: Clock::hm(h, m),
                meal,
                kcal,
                photo: Some(mock_key(photo)),
            }
        })
        .collect();
    let e = s.eaten as f64;
    PastDay {
        date: s.date,
        plate: Plate {
            base: NORM,
            effective: s.target,
            eaten: s.eaten,
        },
        macros: Macros::new(
            (e * 0.22 / 4.).round(),
            (e * 0.32 / 9.).round(),
            (e * 0.46 / 4.).round(),
            (e / 90.).round(),
        ),
        meals,
        water_ml: s.water_ml,
        steps: 5200 + (s.date.day() as i64 * 613) % 4000,
        carry: None,
    }
}

/// The first day of the mock: nothing was logged before it.
pub const FIRST: Date = date(2026, 11, 27);

/// A finished day of the mock as `GetDay(date)` returns it (None: nothing was logged that day).
pub fn past_day(d: Date) -> Option<PastDay> {
    if d == date(2026, 12, 25) {
        return Some(friday());
    }
    days()
        .into_iter()
        .find(|s| s.date == d && s.date < TODAY && s.entries > 0)
        .map(|s| ordinary(&s))
}

/// Puts the mock month into the history store: the summaries from a year before the first day of the mock to
/// today, as the screens' first `ListDays` would have brought them, and the finished days opened so far.
pub fn apply(_moment: Moment, stores: &Stores, cx: &mut App) {
    let days = days();
    stores.history.update(cx, |h, cx| {
        h.reset(TODAY, cx);
        for d in days.iter().filter(|d| d.date < TODAY && d.entries > 0) {
            if let Some(day) = past_day(d.date) {
                h.set_day(day, cx);
            }
        }
        // A year before the first day is known empty: the feed under «Сегодня» knows where the diary begins.
        let before = FIRST
            .checked_sub(jiff::Span::new().days(365))
            .unwrap_or(FIRST);
        h.set_days(before, TODAY, days.clone(), cx);
        h.feed_jump = Some(crate::screens::history::store::FeedJump::Top);
    });
}

/// The mock server's answers to «История» and «День».
pub fn answer(intent: &Intent, stores: &WeakStores, cx: &mut App) -> bool {
    match intent {
        Intent::LoadDays { from, to } => {
            let (from, to) = (*from, *to);
            let found: Vec<DaySummary> = days()
                .into_iter()
                .filter(|d| d.date >= from && d.date <= to)
                .collect();
            let history = stores.history.clone();
            later(cx, move |cx| {
                let _ = history.update(cx, |h, cx| h.set_days(from, to, found, cx));
            });
            true
        }
        Intent::LoadDay { date } => {
            let date = *date;
            let history = stores.history.clone();
            let empty = PastDay {
                date,
                plate: Plate {
                    base: NORM,
                    effective: NORM,
                    eaten: 0,
                },
                macros: Macros::default(),
                meals: vec![],
                water_ml: 0,
                steps: 0,
                carry: None,
            };
            let day = past_day(date).unwrap_or(empty);
            later(cx, move |cx| {
                let _ = history.update(cx, |h, cx| h.set_day(day, cx));
            });
            true
        }
        _ => false,
    }
}

/// The mock answers after a moment, as a server does (the screens show their skeletons meanwhile).
pub fn later(cx: &mut App, f: impl FnOnce(&mut App) + 'static) {
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_millis(250))
            .await;
        cx.update(f);
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::history::model::WeekSummary;

    #[test]
    fn the_mock_week_is_the_boards() {
        let s = WeekSummary::of(&days(), date(2026, 12, 19), date(2026, 12, 25), TODAY);
        assert_eq!(s.avg, Some(2090));
        assert_eq!((s.within, s.counted, s.empty, s.partial), (5, 6, 1, 0));
        assert_eq!(s.water_avg_ml, Some(2267));
        assert_eq!(
            s.line(),
            "В норме 5 из 6\u{00A0}дней · 1\u{00A0}день без записей · вода 2,3\u{00A0}л в день · движение 3\u{00A0}раза"
        );
    }

    #[test]
    fn friday_adds_up() {
        let f = friday();
        assert_eq!(f.meals.iter().map(|m| m.kcal).sum::<i64>(), 2700);
        assert_eq!(
            f.macros.line(),
            "Б\u{00A0}132 · Ж\u{00A0}118 · У\u{00A0}270 · Кл\u{00A0}24"
        );
        let d = days();
        let other = ordinary(d.iter().find(|x| x.date == date(2026, 12, 24)).unwrap());
        assert_eq!(other.meals.iter().map(|m| m.kcal).sum::<i64>(), 1960);
    }
}
