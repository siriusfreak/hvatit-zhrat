//! The design's bank (`tools/data.py`): yesterday's surplus 600 carried this morning over three days at −200,
//! the 25-minute walk from Apple Health (85 × 0,85 = 72) repaid 72 of today's cut → today 1 972, debt 528.
//! Before the carry (the morning of S18) the bank is empty.

use gpui::App;
use jiff::civil::date;

use super::{
    model::{Bank, BankDay, Credit, CreditSource, Unit, carry_story},
    store::Workout,
};
use crate::{
    fmt::Clock,
    mock::{CUT, Moment, NORM, TODAY, WALK_CREDIT},
    stores::{Intent, Stores, WeakStores},
};

/// The walk from Health at 10:05.
pub fn walk() -> Credit {
    Credit {
        id: 301,
        kind: "walk".into(),
        title: t!("Прогулка 25\u{00A0}мин", "Walk 25\u{00A0}min").into(),
        km: 2.1,
        repaid: WALK_CREDIT,
        source: CreditSource::Health,
        external_id: Some("HK-8F2A-walk-1005".into()),
        at: Clock::hm(10, 5),
    }
}

/// The bank at 13:45.
pub fn afternoon() -> Bank {
    let day = |d: i8, credits: Vec<(String, i64)>| BankDay {
        date: date(2026, 12, d),
        base: NORM,
        carried: -CUT,
        credits,
    };
    let credits = vec![walk()];
    Bank {
        norm: NORM,
        days: vec![
            day(26, vec![(t!("прогулка", "walk").into(), WALK_CREDIT)]),
            day(27, vec![]),
            day(28, vec![]),
        ],
        story: Some(carry_story(600, false, 3, CUT, &credits)),
        credits,
        note: None,
    }
}

pub fn apply(moment: Moment, stores: &Stores, cx: &mut App) {
    let bank = match moment {
        Moment::Morning => Bank::empty(TODAY, NORM),
        _ => afternoon(),
    };
    stores.bank.update(cx, |b, cx| {
        b.set_kinds(super::model::activity_kinds(), cx);
        b.set_bank(TODAY, bank, 84., cx);
        b.set_last(
            Workout {
                kind: "run".into(),
                unit: Unit::Km,
                km: 5.,
                minutes: 30,
                floors: 20,
                ended: None,
            },
            cx,
        );
    });
}

/// The mock server's answers to «Банк»: the bank of the day after a moment (carried this morning when today's
/// target is cut, else empty), with the bot's kinds and the profile's 84 kg; the spread, workouts and «Не
/// засчитывать» the store already did.
pub fn answer(intent: &Intent, stores: &WeakStores, cx: &mut App) -> bool {
    match intent {
        Intent::LoadBank => {
            let (bank, today) = (stores.bank.clone(), stores.today.clone());
            crate::screens::history::mock::later(cx, move |cx| {
                let carried = today
                    .read_with(cx, |t, _| t.day.plate.effective != t.day.plate.base)
                    .unwrap_or(false);
                let b = if carried {
                    afternoon()
                } else {
                    Bank::empty(TODAY, NORM)
                };
                let _ = bank.update(cx, |s, cx| {
                    s.set_kinds(super::model::activity_kinds(), cx);
                    s.set_bank(TODAY, b, 84., cx);
                });
            });
            true
        }
        Intent::SpreadBank { .. } | Intent::LogActivity { .. } | Intent::DeleteActivity { .. } => {
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mock_bank_is_the_boards() {
        let b = afternoon();
        assert_eq!(b.total(), -528);
        assert_eq!(b.days[0].effective(), 1972);
        assert_eq!(
            b.story.as_deref(),
            Some(
                "Вчера перебор 600 — бывает. Разложили на 3\u{00A0}дня по \u{2212}200, прогулка из Здоровья уже вернула 72."
            )
        );
    }
}
