//! The morning of the design's Saturday (S18 at 08:05): nothing eaten, the norm 2 100 untouched, yesterday's
//! dinner at friends (2 700 of 2 100) waiting to be carried.

use gpui::App;
use jiff::civil::date;

use super::carry::CarryOffer;
use crate::{
    mock::{Moment, NORM, TODAY, WATER_GOAL, today},
    model::day::{Formula, Plate, Today, Water},
    screens::history::{mock::FIRST, store::FeedJump},
    shell::routes::ScreenId,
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
        headline: Some(
            t!(
                "Ужин у друзей удался — бывает",
                "Dinner with friends went well — it happens"
            )
            .into(),
        ),
    }
}

pub fn apply(moment: Moment, stores: &Stores, cx: &mut App) {
    let offer = (moment == Moment::Morning).then(offer);
    stores.carry.update(cx, |c, cx| c.set_offer(offer, cx));
}

/// The feed under «Сегодня» for the gallery: S17b scrolled to yesterday (a week of days), S17c at the end of two
/// weeks with the older days still on their way, S17d at the first day of the diary.
pub fn stage(screen: ScreenId, stores: &Stores, cx: &mut App) {
    let back = |days: i64| {
        TODAY
            .checked_sub(jiff::Span::new().days(days))
            .unwrap_or(TODAY)
    };
    stores.history.update(cx, |h, cx| match screen {
        ScreenId::S17b => h.feed_jump = Some(FeedJump::Feed),
        ScreenId::S17e => h.feed_jump = Some(FeedJump::TodayEnd),
        ScreenId::S17c => {
            h.hold_before(back(10), cx);
            h.set_feed_until(back(14), cx);
            h.feed_jump = Some(FeedJump::Bottom);
        }
        ScreenId::S17d => {
            h.set_feed_until(FIRST, cx);
            h.feed_jump = Some(FeedJump::Bottom);
        }
        _ => {}
    });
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
        // The drafts of today become meals; the rest of the answer (the inbox) is not the day's.
        Intent::ConfirmDraft { id, .. } => {
            log_meals(vec![*id], stores, cx);
            false
        }
        Intent::ConfirmDrafts { items } => {
            log_meals(items.iter().map(|i| i.0).collect(), stores, cx);
            true
        }
        Intent::DismissAnnouncement { .. }
        | Intent::ApplyCarry { .. }
        | Intent::SkipCarry { .. } => true,
        _ => false,
    }
}

/// The confirmed drafts `ids` of today are on the day as meals after a moment (the intent comes from inside the store's
/// own update).
fn log_meals(ids: Vec<i64>, stores: &WeakStores, cx: &mut App) {
    let today = stores.today.clone();
    crate::screens::history::mock::later(cx, move |cx| {
        let _ = today.update(cx, |t, cx| {
            for id in ids {
                let Some(draft) = t.logged().into_iter().find(|d| d.id == id) else {
                    continue;
                };
                let meal = crate::model::day::MealRow {
                    id: 1000 + id,
                    title: draft.title,
                    at: draft.at,
                    meal: draft.meal,
                    kcal: draft.kcal,
                    photo: draft.photo,
                };
                t.confirmed(id, vec![meal], cx)
            }
        });
    });
}
