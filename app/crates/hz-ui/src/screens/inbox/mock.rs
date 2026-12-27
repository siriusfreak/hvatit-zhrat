//! The drafts of S16 in the design's mock: the lunch after «Это была индейка, а не сельдь» (13:31: 517 instead of
//! 553, «ИИ пересчитал»), its thread and the receipt footnote; and the turns the mock AI answers with.

use crate::{
    mock,
    model::draft::{Draft, Item},
    screens::capture::store::{DraftDetail, Turn},
};

/// The id of the lunch draft (S13, S16).
pub const LUNCH: i64 = 102;

/// The receipt footnote of the bread.
pub const BREAD_FOOTNOTE: &str = "по чеку «Mix Markt», 22 дек — «Бородинский», 400\u{00A0}г";

/// What the person said and what the AI answered (board S16).
pub const ME_TURKEY: &str = "Это была индейка, а не сельдь";
pub const AI_TURKEY: &str = "Понял, индейка. Бутерброд теперь 72 вместо 108, весь обед — 517 вместо 553, белка на 4\u{00A0}г больше.";

/// The lunch as the AI first proposed it, with the bread marked from the purchase log.
pub fn lunch() -> Draft {
    let mut d = mock::lunch();
    if let Some(p) = d.proposal.as_mut()
        && let Some(bread) = p.items.get_mut(2)
    {
        bread.footnote = true;
    }
    d
}

/// The lunch after the correction: turkey instead of herring, 517, recounted.
pub fn lunch_corrected() -> Draft {
    let mut d = lunch();
    d.version += 1;
    d.recounted = true;
    let meal = crate::screens::meal::mock::lunch();
    if let Some(p) = d.proposal.as_mut() {
        p.title = "Борщ, бутерброд с\u{00A0}индейкой, салат".into();
        p.items = meal
            .items
            .iter()
            .map(|it| {
                let mut i = Item::new(&it.name, it.grams, it.kcal_i());
                i.footnote = it.footnote;
                i
            })
            .collect();
        if let Some(turkey) = p.items.get_mut(3) {
            turkey.was = Some(("сельдь слабосолёная".into(), 108));
        }
        p.kcal = meal.kcal();
        p.macros = meal.macros();
    }
    d
}

/// S16's detail at 13:31: the voice correction and the AI's reply.
pub fn corrected_detail() -> DraftDetail {
    DraftDetail {
        thread: vec![
            Turn::Me {
                text: ME_TURKEY.into(),
                voice_secs: Some(3),
            },
            Turn::Ai {
                text: AI_TURKEY.into(),
            },
        ],
        footnote: Some(BREAD_FOOTNOTE.into()),
        split_days: 0,
        eaten_at: None,
        recounting: false,
    }
}

/// Before the correction: only the footnote.
pub fn first_detail() -> DraftDetail {
    DraftDetail {
        footnote: Some(BREAD_FOOTNOTE.into()),
        ..DraftDetail::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_correction_makes_the_lunch_517() {
        let before = lunch().proposal.unwrap();
        let after = lunch_corrected().proposal.unwrap();
        assert_eq!(before.kcal, 553);
        assert_eq!(after.kcal, 517);
        assert_eq!(
            after.macros.line(),
            "Б\u{00A0}33 · Ж\u{00A0}19 · У\u{00A0}52 · Кл\u{00A0}10"
        );
        assert_eq!(
            after.items[3].was,
            Some(("сельдь слабосолёная".into(), 108))
        );
        assert!(after.items[2].footnote);
    }
}
