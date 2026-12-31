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
pub fn bread_footnote() -> &'static str {
    t!(
        "по чеку «Mix Markt», 22 дек — «Бородинский», 400\u{00A0}г",
        "from the “Mix Markt” receipt, Dec 22 — “Borodinsky”, 400\u{00A0}g"
    )
}

/// What the person said (board S16).
pub fn me_turkey() -> &'static str {
    t!(
        "Это была индейка, а не сельдь",
        "It was turkey, not herring"
    )
}

/// What the AI answered (board S16).
pub fn ai_turkey() -> &'static str {
    t!(
        "Понял, индейка. Бутерброд теперь 72 вместо 108, весь обед — 517 вместо 553, белка на 4\u{00A0}г больше.",
        "Got it, turkey. The sandwich is now 72 instead of 108, the whole lunch 517 instead of 553, 4\u{00A0}g more protein."
    )
}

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
        p.title = t!(
            "Борщ, бутерброд с\u{00A0}индейкой, салат",
            "Borscht, turkey\u{00A0}sandwich, salad"
        )
        .into();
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
            turkey.was = Some((
                t!("сельдь слабосолёная", "lightly salted herring").into(),
                108,
            ));
        }
        p.kcal = meal.kcal();
        p.macros = meal.macros();
    }
    d
}

/// S16b (ADR-0004): the lunch after the chip «Сметаны 50 г» was applied at once; «Без хлеба» still applies at
/// once, «Борща больше» asks the AI; the tea the person photographed by hand joined it.
pub fn lunch_instant() -> Draft {
    use hz_core::patch;
    let mut d = lunch();
    d.photos = vec![
        crate::photo::mock_key("borscht"),
        crate::photo::mock_key("salad"),
        crate::photo::mock_key("mug"),
    ];
    d.photo_count = 3;
    d.joins = vec![crate::model::draft::Join {
        id: "mock-join".into(),
        photos: vec![crate::photo::mock_key("mug")],
        at: Some(crate::fmt::Clock::hm(13, 28)),
    }];
    let pr = d.proposal.clone().expect("the lunch has a proposal");
    let sour = t!("Сметаны 50\u{00A0}г", "Sour cream 50\u{00A0}g");
    let chip =
        mock::instant(&pr, "r0", sour, vec![patch::set_grams("i2", 50.)]).expect("the patch fits");
    let after = crate::model::edit::apply(
        &d,
        &crate::model::edit::DraftEdit::Chip {
            label: sour.into(),
            patch: chip.patch,
        },
        None,
    )
    .expect("the chip fits");
    d = after;
    let pr = d.proposal.clone().expect("still there");
    let no_bread = t!("Без хлеба", "No bread");
    d.refinements = vec![no_bread.into(), t!("Борща больше", "More borscht").into()];
    d.refinement_patches = vec![
        mock::instant(&pr, "r0", no_bread, vec![patch::remove("i3")]),
        None,
    ];
    d.can_undo = true;
    d
}

/// S16's detail at 13:31: the voice correction and the AI's reply.
pub fn corrected_detail() -> DraftDetail {
    DraftDetail {
        thread: vec![
            Turn::Me {
                text: me_turkey().into(),
                voice_secs: Some(3),
            },
            Turn::Ai {
                text: ai_turkey().into(),
            },
        ],
        footnote: Some(bread_footnote().into()),
        split_days: 0,
        eaten_at: None,
        recounting: false,
    }
}

/// Before the correction: only the footnote.
pub fn first_detail() -> DraftDetail {
    DraftDetail {
        footnote: Some(bread_footnote().into()),
        ..DraftDetail::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};

    #[test]
    fn the_correction_makes_the_lunch_517() {
        with_locale(Locale::Ru, || {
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
        });
    }

    #[test]
    fn the_correction_reads_in_english() {
        with_locale(Locale::En, || {
            let after = lunch_corrected().proposal.unwrap();
            assert_eq!(after.kcal, 517);
            assert_eq!(after.title, "Borscht, turkey\u{00A0}sandwich, salad");
            assert_eq!(
                after.macros.line(),
                "P\u{00A0}33 · F\u{00A0}19 · C\u{00A0}52 · Fib\u{00A0}10"
            );
            assert_eq!(
                after.items[3].was,
                Some(("lightly salted herring".into(), 108))
            );
            let detail = corrected_detail();
            assert_eq!(detail.footnote.as_deref(), Some(bread_footnote()));
            for s in [bread_footnote(), me_turkey(), ai_turkey()] {
                assert!(
                    !s.chars().any(|c| matches!(c, 'А'..='я' | 'Ё' | 'ё')),
                    "{s}"
                );
            }
        });
    }
}
