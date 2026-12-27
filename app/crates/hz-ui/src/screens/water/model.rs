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
}

impl WaterEntry {
    /// «13:05 · из обеда», «11:15 · вручную», «09:40 · из Здоровья».
    pub fn sub(&self) -> String {
        let from = match self.source {
            WaterSource::Manual => "вручную".to_string(),
            WaterSource::Meal => format!(
                "из {}",
                self.meal.map(meal_genitive).unwrap_or("приёма пищи")
            ),
            WaterSource::Health => "из Здоровья".to_string(),
        };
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

/// The name of an entry added by hand, by its size.
pub fn manual_title(ml: i64) -> String {
    match ml {
        0..=300 => "Стакан воды",
        301..=400 => "Банка",
        401..=750 => "Бутылка",
        _ => "Вода",
    }
    .into()
}

/// «обеда» for the entry's meal word (the genitive after «из»).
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

/// «К 14:00 по плану 1 260 — ты в графике.» or «… — отстаёшь на 300 мл.»; true when on track.
pub fn pace_line(ml: i64, goal: i64, now: Clock) -> Option<(bool, String)> {
    let (at, plan) = planned(goal, now)?;
    let head = format!("К {} по плану {}", at.sentence(), fmt::int(plan));
    let behind = plan - ml;
    Some(if behind > BEHIND_ML {
        (false, format!("{head} — отстаёшь на {}.", fmt::ml(behind)))
    } else {
        (true, format!("{head} — ты в графике."))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pace_of_the_board() {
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
        let e = WaterEntry {
            id: 1,
            at: Clock::hm(13, 5),
            ml: 250,
            title: "С борщом".into(),
            source: WaterSource::Meal,
            meal: Some(crate::model::MealType::Lunch),
        };
        assert_eq!(e.sub(), "13:05 · из обеда");
        assert!(!e.removable());
        assert_eq!(e.icon(), Ic::Utensils);
        assert_eq!(manual_title(250), "Стакан воды");
        assert_eq!(manual_title(500), "Бутылка");
    }
}
