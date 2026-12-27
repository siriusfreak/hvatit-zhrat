//! The morning of the design's Saturday (S18 at 08:05): nothing eaten, the norm 2 100 untouched, yesterday's
//! dinner at friends (2 700 of 2 100) waiting to be carried.

use gpui::App;
use jiff::civil::date;

use super::carry::CarryOffer;
use crate::{
    mock::{Moment, NORM, WATER_GOAL, today},
    model::day::{Formula, Plate, Today, Water},
    stores::{Intent, Stores, WeakStores},
};

/// «Сегодня» at 08:05.
pub fn morning() -> Today {
    let mut d = today();
    d.plate = Plate {
        base: NORM,
        effective: NORM,
        eaten: 0,
    };
    d.formula = Some(Formula {
        base: NORM,
        bank_cut: 0,
        credits: vec![],
        result: NORM,
    });
    d.drafts = vec![];
    d.more_drafts = 0;
    d.water = Water {
        ml: 0,
        goal_ml: WATER_GOAL,
    };
    d.movement = None;
    d.meals = vec![];
    d.day_progress = 65. / 900.;
    d
}

/// Yesterday's surplus.
pub fn offer() -> CarryOffer {
    CarryOffer {
        date: date(2026, 12, 25),
        eaten: 2700,
        target: NORM,
        amount: 600,
        deficit: false,
        capped_from: None,
        headline: Some("Ужин у друзей удался — бывает".into()),
    }
}

pub fn apply(moment: Moment, stores: &Stores, cx: &mut App) {
    let offer = (moment == Moment::Morning).then(offer);
    stores.carry.update(cx, |c, cx| c.set_offer(offer, cx));
}

/// The mock server's answers to «Сегодня» and its morning: the pull to refresh brings the same day back after
/// a moment; the rest (the carry, the news) the stores already did.
pub fn answer(intent: &Intent, stores: &WeakStores, cx: &mut App) -> bool {
    match intent {
        Intent::LoadToday => {
            let today = stores.today.clone();
            crate::screens::history::mock::later(cx, move |cx| {
                let _ = today.update(cx, |t, cx| {
                    let day = t.day.clone();
                    t.set_day(day, cx)
                });
            });
            true
        }
        Intent::DismissAnnouncement { .. }
        | Intent::ApplyCarry { .. }
        | Intent::SkipCarry { .. } => true,
        _ => false,
    }
}
