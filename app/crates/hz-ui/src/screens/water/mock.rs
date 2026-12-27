//! The water of the design's afternoon (S31 at 13:46): 1 250 of 2 700 мл — tea at 08:40, a bottle from Apple
//! Health at 09:40, a glass at 11:15, the borscht's water at 13:05. The morning of S18 has none yet.

use gpui::App;

use super::model::{WaterEntry, WaterSource, manual_title};
use crate::{
    fmt::Clock,
    mock::Moment,
    model::MealType,
    stores::{Intent, Stores, WeakStores},
};

pub fn afternoon() -> Vec<WaterEntry> {
    let e = |id, h, m, ml, title: &str, source, meal| WaterEntry {
        id,
        at: Clock::hm(h, m),
        ml,
        title: title.into(),
        source,
        meal,
    };
    vec![
        e(
            404,
            13,
            5,
            250,
            "С борщом",
            WaterSource::Meal,
            Some(MealType::Lunch),
        ),
        e(403, 11, 15, 250, "Стакан воды", WaterSource::Manual, None),
        e(402, 9, 40, 500, "Бутылка", WaterSource::Health, None),
        e(401, 8, 40, 250, "Чай", WaterSource::Manual, None),
    ]
}

pub fn apply(moment: Moment, stores: &Stores, cx: &mut App) {
    let (entries, now) = match moment {
        Moment::Morning => (vec![], Clock::hm(8, 5)),
        _ => (afternoon(), Clock::hm(13, 46)),
    };
    stores
        .water
        .update(cx, |w, cx| w.set_entries(entries, now, cx));
}

/// The mock server's `GetWater`: what the app holds, with server ids, and what came from elsewhere since
/// (`total` above the entries: a Health import at the time of the answer; below: the newest removable ones
/// went away), the way the real list would read.
pub fn server_list(mut entries: Vec<WaterEntry>, total: i64, now: Clock) -> Vec<WaterEntry> {
    let mut next = entries.iter().map(|e| e.id).max().unwrap_or(400).max(400) + 1;
    for e in entries.iter_mut().filter(|e| e.id < 0) {
        e.id = next;
        next += 1;
    }
    let known: i64 = entries.iter().map(|e| e.ml).sum();
    if total > known {
        let ml = total - known;
        entries.push(WaterEntry {
            id: next,
            at: now,
            ml,
            title: manual_title(ml),
            source: WaterSource::Health,
            meal: None,
        });
    } else if total < known {
        let mut over = known - total;
        entries.sort_by(|a, b| b.at.cmp(&a.at).then(b.id.cmp(&a.id)));
        let mut kept = vec![];
        for mut e in entries {
            if over > 0 && e.removable() {
                let take = e.ml.min(over);
                e.ml -= take;
                over -= take;
            }
            if e.ml > 0 {
                kept.push(e);
            }
        }
        entries = kept;
    }
    entries
}

/// The mock server's answers to «Вода».
pub fn answer(intent: &Intent, stores: &WeakStores, cx: &mut App) -> bool {
    match intent {
        Intent::LoadWater => {
            let (water, today) = (stores.water.clone(), stores.today.clone());
            crate::screens::history::mock::later(cx, move |cx| {
                let total = today.read_with(cx, |t, _| t.day.water.ml).unwrap_or(0);
                let _ = water.update(cx, |w, cx| {
                    let list = server_list(w.entries(), total, w.now);
                    let now = w.now;
                    w.set_entries(list, now, cx)
                });
            });
            true
        }
        Intent::UndoLastWater => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entries_add_up_to_the_card() {
        let total: i64 = afternoon().iter().map(|e| e.ml).sum();
        assert_eq!(total, 1250);
    }

    #[test]
    fn the_server_tells_what_came_from_elsewhere() {
        let now = Clock::hm(14, 10);
        let more = server_list(afternoon(), 2750, now);
        assert_eq!(more.iter().map(|e| e.ml).sum::<i64>(), 2750);
        let health = more.last().unwrap();
        assert_eq!(
            (health.source, health.ml, health.at),
            (WaterSource::Health, 1500, now)
        );
        let less = server_list(afternoon(), 1000, now);
        assert_eq!(less.iter().map(|e| e.ml).sum::<i64>(), 1000);
        assert!(
            less.iter()
                .any(|e| e.source == WaterSource::Meal && e.ml == 250),
            "a meal's water stays"
        );
    }
}
