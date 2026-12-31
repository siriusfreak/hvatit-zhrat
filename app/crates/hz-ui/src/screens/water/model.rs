//! Water of the day (DESIGN.md §9.17, §10 S31): the entries (`GetWater`) with where each came from, and the
//! pace: the goal spread evenly over the waking day 07:00–22:00, measured at the next full hour.

use crate::{
    fmt::{self, Clock},
    icons::Ic,
};

/// The waking day the plan spreads the goal over.
pub const DAY_START: u16 = 7;
pub const DAY_END: u16 = 22;
/// Behind the plan by more than this the line says so (the water reminder's threshold).
pub const BEHIND_ML: i64 = 150;

/// Where a water entry came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaterSource {
    /// Typed in the app or the bot.
    Manual,
    /// Came with a meal (soup, tea in a photo): deleted with it.
    Meal,
    /// Read from Apple Health / Health Connect.
    Health,
}

/// One entry of «Сегодня выпито».
#[derive(Clone, Debug, PartialEq)]
pub struct WaterEntry {
    pub id: i64,
    pub at: Clock,
    pub ml: i64,
    /// «Стакан воды», «С борщом», «Бутылка».
    pub title: String,
    pub source: WaterSource,
    /// The meal it came with (`WaterSource::Meal`).
    pub meal: Option<crate::model::MealType>,
    /// Drunk from one of the person's containers (ADR-0005): the entry is named after it.
    pub poured: Option<Poured>,
}

/// The container of a water entry (`WaterEntry.container_id`, `container_name`, `fraction`).
#[derive(Clone, Debug, PartialEq)]
pub struct Poured {
    pub container_id: i64,
    pub name: String,
    /// 1 = a full one, 0.5 = half; 0 = not said.
    pub fraction: f64,
}

impl WaterEntry {
    /// «13:05 · из обеда», «11:15 · вручную», «09:40 · из Здоровья» / «13:05 · from lunch», «11:15 · by hand»,
    /// «09:40 · from Health».
    pub fn sub(&self) -> String {
        let from = match self.source {
            WaterSource::Manual => t!("вручную", "by hand").to_string(),
            WaterSource::Meal => match crate::i18n::current() {
                crate::i18n::Locale::Ru => format!(
                    "из {}",
                    self.meal.map(meal_genitive).unwrap_or("приёма пищи")
                ),
                crate::i18n::Locale::En => match self.meal {
                    Some(m) => format!("from {}", m.word()),
                    None => "from a meal".to_string(),
                },
            },
            WaterSource::Health => t!("из Здоровья", "from Health").to_string(),
        };
        // From a container: «13:05 · половина»; a full one or an unknown share says where it came from.
        if let Some(w) = self.poured.as_ref().and_then(|p| fraction_word(p.fraction)) {
            return format!("{} · {w}", self.at.list());
        }
        format!("{} · {from}", self.at.list())
    }

    pub fn icon(&self) -> Ic {
        match self.source {
            WaterSource::Manual => Ic::GlassWater,
            WaterSource::Meal => Ic::Utensils,
            WaterSource::Health => Ic::Heart,
        }
    }

    /// Water that came with a meal is deleted with the meal, not here.
    pub fn removable(&self) -> bool {
        self.source != WaterSource::Meal
    }
}

/// The share of a container in words: «половина», «треть», «две» / «half», «a third», «two»; None for a full one
/// or an unknown share.
pub fn fraction_word(f: f64) -> Option<String> {
    let near = |v: f64| (f - v).abs() < 0.02;
    let w = if f <= 0. || near(1.) {
        return None;
    } else if near(0.25) {
        t!("четверть", "a quarter")
    } else if near(1. / 3.) {
        t!("треть", "a third")
    } else if near(0.5) {
        t!("половина", "half")
    } else if near(2. / 3.) {
        t!("две трети", "two thirds")
    } else if near(0.75) {
        t!("три четверти", "three quarters")
    } else if near(2.) {
        t!("две", "two")
    } else if near(3.) {
        t!("три", "three")
    } else {
        return Some(format!("×{}", crate::fmt::decimal(f, 2)));
    };
    Some(w.to_string())
}

/// The name of an entry added by hand, by its size.
pub fn manual_title(ml: i64) -> String {
    match ml {
        0..=300 => t!("Стакан воды", "Glass of water"),
        301..=400 => t!("Банка", "Can"),
        401..=750 => t!("Бутылка", "Bottle"),
        _ => t!("Вода", "Water"),
    }
    .into()
}

/// «обеда» for the entry's meal word (the genitive after «из»): Russian only, English says «from lunch».
pub fn meal_genitive(meal: crate::model::MealType) -> &'static str {
    use crate::model::MealType::*;
    match meal {
        Breakfast => "завтрака",
        Lunch => "обеда",
        Dinner => "ужина",
        Snack => "перекуса",
    }
}

/// The plan at the next full hour of `now`: (that hour, the ml planned by then); None before 07:00.
pub fn planned(goal: i64, now: Clock) -> Option<(Clock, i64)> {
    if goal <= 0 || now.hour() < DAY_START {
        return None;
    }
    let next = if now.minute() == 0 {
        now.hour()
    } else {
        now.hour() + 1
    }
    .clamp(DAY_START, DAY_END);
    let share = (next - DAY_START) as f64 / (DAY_END - DAY_START) as f64;
    let ml = ((goal as f64 * share) / 10.).round() as i64 * 10;
    Some((Clock::hm(next, 0), ml))
}

/// «К 14:00 по плану 1 260 — ты в графике.» or «… — отстаёшь на 300 мл.» / «Plan for 14:00 is 1,260 — on
/// track.», «… — 300 ml behind.»; true when on track.
pub fn pace_line(ml: i64, goal: i64, now: Clock) -> Option<(bool, String)> {
    let (at, plan) = planned(goal, now)?;
    let behind = plan - ml;
    let (at, plan) = (at.sentence(), fmt::int(plan));
    let head = tf!("К {at} по плану {plan}", "Plan for {at} is {plan}");
    Some(if behind > BEHIND_ML {
        let behind = fmt::ml(behind);
        (
            false,
            tf!(
                "{head} — отстаёшь на {behind}.",
                "{head} — {behind} behind."
            ),
        )
    } else {
        (true, tf!("{head} — ты в графике.", "{head} — on track."))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};

    #[test]
    fn the_pace_of_the_board() {
        with_locale(Locale::Ru, the_pace_in_russian)
    }

    fn the_pace_in_russian() {
        assert_eq!(
            planned(2700, Clock::hm(13, 46)),
            Some((Clock::hm(14, 0), 1260))
        );
        assert_eq!(
            pace_line(1250, 2700, Clock::hm(13, 46)),
            Some((true, "К 14:00 по плану 1\u{202F}260 — ты в графике.".into()))
        );
        assert_eq!(
            pace_line(960, 2700, Clock::hm(13, 46)),
            Some((
                false,
                "К 14:00 по плану 1\u{202F}260 — отстаёшь на 300\u{00A0}мл.".into()
            ))
        );
        assert_eq!(planned(2700, Clock::hm(6, 30)), None);
        assert_eq!(
            planned(2700, Clock::hm(23, 10)),
            Some((Clock::hm(22, 0), 2700))
        );
        assert_eq!(
            pace_line(0, 2700, Clock::hm(9, 0)).unwrap().1,
            "К 9:00 по плану 360 — отстаёшь на 360\u{00A0}мл."
        );
    }

    #[test]
    fn entries() {
        with_locale(Locale::Ru, entries_in_russian)
    }

    #[test]
    fn the_water_reads_in_english() {
        with_locale(Locale::En, || {
            assert_eq!(
                pace_line(1250, 2700, Clock::hm(13, 46)),
                Some((true, "Plan for 14:00 is 1,260 — on track.".into()))
            );
            assert_eq!(
                pace_line(960, 2700, Clock::hm(13, 46)).unwrap().1,
                "Plan for 14:00 is 1,260 — 300\u{00A0}ml behind."
            );
            let mut e = WaterEntry {
                id: 1,
                at: Clock::hm(13, 5),
                ml: 250,
                title: "With the borscht".into(),
                source: WaterSource::Meal,
                meal: Some(crate::model::MealType::Lunch),
                poured: None,
            };
            assert_eq!(e.sub(), "13:05 · from lunch");
            e.meal = None;
            assert_eq!(e.sub(), "13:05 · from a meal");
            e.source = WaterSource::Manual;
            assert_eq!(e.sub(), "13:05 · by hand");
            e.source = WaterSource::Health;
            assert_eq!(e.sub(), "13:05 · from Health");
            assert_eq!(manual_title(250), "Glass of water");
            assert_eq!(manual_title(330), "Can");
            assert_eq!(manual_title(500), "Bottle");
            assert_eq!(manual_title(1000), "Water");
            e.poured = Some(Poured {
                container_id: 12,
                name: "Green bottle".into(),
                fraction: 0.5,
            });
            assert_eq!(e.sub(), "13:05 · half");
            e.poured.as_mut().unwrap().fraction = 1.;
            assert_eq!(
                e.sub(),
                "13:05 · from Health",
                "a full one says where it came from"
            );
            assert_eq!(fraction_word(2.).as_deref(), Some("two"));
            assert_eq!(fraction_word(0.333).as_deref(), Some("a third"));
        })
    }

    fn entries_in_russian() {
        let e = WaterEntry {
            id: 1,
            at: Clock::hm(13, 5),
            ml: 250,
            title: "С борщом".into(),
            source: WaterSource::Meal,
            meal: Some(crate::model::MealType::Lunch),
            poured: None,
        };
        assert_eq!(e.sub(), "13:05 · из обеда");
        let bottle = WaterEntry {
            source: WaterSource::Manual,
            meal: None,
            poured: Some(Poured {
                container_id: 12,
                name: "Зелёная бутылка".into(),
                fraction: 0.5,
            }),
            ..e.clone()
        };
        assert_eq!(bottle.sub(), "13:05 · половина");
        assert_eq!(fraction_word(0.25).as_deref(), Some("четверть"));
        assert_eq!(fraction_word(1.), None);
        assert_eq!(fraction_word(1.4).as_deref(), Some("×1,4"));
        assert!(!e.removable());
        assert_eq!(e.icon(), Ic::Utensils);
        assert_eq!(manual_title(250), "Стакан воды");
        assert_eq!(manual_title(500), "Бутылка");
    }
}
