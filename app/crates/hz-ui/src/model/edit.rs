//! Instant edits of a draft (docs/app/ADR-0004-instant-edits.md): a refinement chip or an answer that carries
//! its correction, and every edit by hand (grams, name, kcal and macros, remove, add, time, title). The app
//! shows the result at once ([`apply`], the same engine as the server's: `hz_core::patch`), sends it, and the
//! server's answer replaces the guess; a failure puts the card back.

use hz_core::{
    patch::{self, PatchError},
    pb,
};
use jiff::civil::Date;

use super::{
    MealType,
    draft::{Draft, Proposal, Status},
};
use crate::fmt::Clock;

/// What the person did to a draft.
#[derive(Clone, Debug, PartialEq)]
pub enum DraftEdit {
    /// A refinement chip with its patch («Со сметаной +50 г»).
    Chip {
        label: String,
        patch: pb::DraftPatch,
    },
    /// Answer `option` of the AI's question, with its patch («Все 8 (~790 ккал)»).
    Answer {
        option: usize,
        label: String,
        patch: pb::DraftPatch,
    },
    /// An edit by hand: the ops, and the same in words for a server without instant edits (they go to the AI).
    Ops {
        ops: Vec<pb::PatchOp>,
        words: String,
    },
    /// «Изменить время»: the local day and time (the wiring turns it into `set_eaten_at`).
    Time { day: Date, at: Clock },
    /// «Отменить» of the last instant edit (`UndoDraftPatch`).
    Undo,
}

impl DraftEdit {
    /// A name for logs (never the person's words).
    pub fn name(&self) -> &'static str {
        match self {
            DraftEdit::Chip { .. } => "chip",
            DraftEdit::Answer { .. } => "answer",
            DraftEdit::Ops { .. } => "ops",
            DraftEdit::Time { .. } => "time",
            DraftEdit::Undo => "undo",
        }
    }
}

/// The proposal of a meal after a patch, as the card shows it (the lines' footnotes kept by key).
pub fn proposal_of(meal: &pb::Meal, before: Option<&Proposal>) -> Proposal {
    let mut p = crate::live::map::proposal(meal);
    if let Some(b) = before {
        for it in &mut p.items {
            // By key; the mock's lines have none: by name.
            let old = b
                .item(&it.key)
                .filter(|o| !o.key.is_empty())
                .or_else(|| b.items.iter().find(|o| o.name == it.name));
            if let Some(old) = old {
                it.footnote = old.footnote;
                it.unit = old.unit;
            }
        }
    }
    p
}

/// The draft's water after a patch on its proposal (the server's answer replaces it): its amount, whether it is
/// still all the draft is, none when the patch took the water away (food written over a water-only draft).
fn water_after(out: &mut Draft, meal: &pb::Meal, still: bool) {
    if let Some(w) = out.water.as_mut() {
        w.ml = meal.water_ml;
        w.water_only = still;
        if w.ml == 0 {
            out.water = None;
        }
    }
}

/// A draft without a proposal (NEEDS_ANSWER, NOT_FOOD, FAILED) filled by hand: the meal its ops start from. No
/// title of its own (the server's rule): unless the ops name one, the items' names make it.
fn empty_meal(_: &Draft) -> pb::Meal {
    pb::Meal {
        confidence: pb::Confidence::Medium as i32,
        ..Default::default()
    }
}

/// The draft as it will be after `edit` (`undo_to`: what «Отменить» brings back). An edit that does not fit the
/// proposal is refused with the engine's reason, and nothing changes.
pub fn apply(d: &Draft, edit: &DraftEdit, undo_to: Option<&Draft>) -> Result<Draft, PatchError> {
    let mut out = d.clone();
    match edit {
        DraftEdit::Chip { label, patch } => {
            let pr = d.proposal.as_ref().ok_or(PatchError::Empty)?;
            let (meal, still) = patch::apply_draft(&pr.meal_pb(), d.water_only(), patch)?;
            water_after(&mut out, &meal, still);
            out.proposal = Some(proposal_of(&meal, Some(pr)));
            if let Some(i) = d.refinements.iter().position(|r| r == label) {
                out.refinements.remove(i);
                if i < out.refinement_patches.len() {
                    out.refinement_patches.remove(i);
                }
            }
        }
        DraftEdit::Answer { option, patch, .. } => {
            if let Some(pr) = d.proposal.as_ref()
                && !patch.ops.is_empty()
            {
                let (meal, still) = patch::apply_draft(&pr.meal_pb(), d.water_only(), patch)?;
                water_after(&mut out, &meal, still);
                out.proposal = Some(proposal_of(&meal, Some(pr)));
            }
            // The question is answered: its panel goes (the server clears it the same way).
            let _ = option;
            out.question = None;
        }
        DraftEdit::Ops { ops, .. } => {
            let base = match &d.proposal {
                Some(pr) => pr.meal_pb(),
                // Filled by hand: only new items (and a title, time or confidence).
                None => {
                    let adds = ops.iter().all(|o| {
                        !matches!(
                            o.op,
                            Some(
                                pb::patch_op::Op::SetItem(_)
                                    | pb::patch_op::Op::RemoveItem(_)
                                    | pb::patch_op::Op::SetGrams(_)
                                    | pb::patch_op::Op::Scale(_)
                            )
                        )
                    });
                    if !adds {
                        return Err(PatchError::UnknownKey);
                    }
                    empty_meal(d)
                }
            };
            let (mut meal, still) = patch::apply_draft_ops(&base, d.water_only(), ops)?;
            water_after(&mut out, &meal, still);
            if d.proposal.is_none() {
                if meal.items.is_empty() {
                    return Err(PatchError::Empty);
                }
                if meal.description.trim().is_empty() {
                    meal.description = meal
                        .items
                        .iter()
                        .map(|i| i.name.clone())
                        .collect::<Vec<_>>()
                        .join(", ")
                        .chars()
                        .take(patch::MAX_DESCRIPTION)
                        .collect();
                }
                out.status = Status::Ready;
                out.question = None;
                out.headline = None;
            }
            out.proposal = Some(proposal_of(&meal, d.proposal.as_ref()));
        }
        DraftEdit::Time { day, at } => {
            out.day = *day;
            out.from = *at;
            out.to = *at;
            out.just_now = false;
            if !matches!(d.status, Status::Edit { .. }) {
                out.meal = MealType::of_hour(at.hour());
            }
        }
        DraftEdit::Undo => {
            let back = undo_to.ok_or(PatchError::Empty)?;
            out = back.clone();
            out.version = d.version;
            out.can_undo = false;
            return Ok(out);
        }
    }
    out.can_undo = true;
    out.stale_before = None;
    out.confirm_error = None;
    Ok(out)
}

/// A new item as the person typed or picked it: the name, its weight and its figures at that weight.
#[derive(Clone, Debug, PartialEq)]
pub struct NewItem {
    pub name: String,
    pub grams: f64,
    pub kcal: f64,
    pub macros: super::Macros,
}

impl NewItem {
    pub fn pb(&self, key: &str) -> pb::MealItem {
        pb::MealItem {
            name: self.name.trim().to_string(),
            grams: patch::round1(self.grams),
            macros: Some(pb::Macros {
                kcal: patch::round1(self.kcal),
                protein_g: patch::round1(self.macros.protein),
                fat_g: patch::round1(self.macros.fat),
                carbs_g: patch::round1(self.macros.carbs),
                fiber_g: patch::round1(self.macros.fiber),
            }),
            source: pb::ItemSource::User as i32,
            key: key.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Confidence, Macros, draft::Item};

    fn draft() -> Draft {
        let mut d = crate::mock::lunch();
        d.refinement_patches = vec![];
        d
    }

    #[test]
    fn a_chip_changes_the_total_at_once_and_leaves_the_row() {
        let mut d = draft();
        let pr = d.proposal.clone().unwrap();
        let before = pr.kcal;
        let key = pr.meal_pb().items[1].key.clone();
        d.refinements = vec!["Сметаны больше".into(), "Без хлеба".into()];
        let patch = patch::of(vec![patch::set_grams(&key, pr.items[1].amount * 2.)]);
        let e = DraftEdit::Chip {
            label: "Сметаны больше".into(),
            patch,
        };
        let out = apply(&d, &e, None).unwrap();
        let after = out.proposal.as_ref().unwrap();
        assert!(after.kcal > before);
        assert_eq!(out.refinements, vec!["Без хлеба".to_string()]);
        assert!(out.can_undo);
        // Undo brings back what was shown.
        let back = apply(&out, &DraftEdit::Undo, Some(&d)).unwrap();
        assert_eq!(back.proposal.unwrap().kcal, before);
    }

    #[test]
    fn a_draft_without_a_proposal_is_filled_by_hand() {
        let mut d = draft();
        d.proposal = None;
        d.status = Status::NeedsAnswer;
        let item = NewItem {
            name: "Творог 5%".into(),
            grams: 150.,
            kcal: 181.5,
            macros: Macros::new(25.5, 7.5, 4.5, 0.),
        };
        let e = DraftEdit::Ops {
            ops: vec![patch::add(item.pb(""))],
            words: String::new(),
        };
        let out = apply(&d, &e, None).unwrap();
        assert_eq!(out.status, Status::Ready);
        let pr = out.proposal.unwrap();
        assert_eq!(pr.title, "Творог 5%");
        assert_eq!(pr.kcal, 182);
        assert_eq!(pr.items[0].key, "i1");
        // Removing from nothing is refused.
        let e = DraftEdit::Ops {
            ops: vec![patch::remove("i1")],
            words: String::new(),
        };
        assert!(apply(&d, &e, None).is_err());
    }

    /// A water-only draft (ADR-0005) as the server sends it: one zero-kcal item, the water.
    fn water_draft() -> Draft {
        let meal = pb::Meal {
            description: "Вода · Зелёная бутылка · 750 мл".into(),
            items: vec![pb::MealItem {
                name: "Вода · Зелёная бутылка".into(),
                grams: 750.,
                macros: Some(pb::Macros::default()),
                source: pb::ItemSource::Model as i32,
                key: "i1".into(),
            }],
            water_ml: 750,
            confidence: pb::Confidence::High as i32,
            ..Default::default()
        };
        let mut d = crate::mock::water_bottle();
        d.proposal = Some(crate::live::map::proposal(&meal));
        d
    }

    #[test]
    fn the_grams_of_a_water_draft_are_its_water_and_food_makes_it_a_meal() {
        let d = water_draft();
        assert!(d.water_only());
        let less = DraftEdit::Ops {
            ops: vec![patch::set_grams("i1", 500.)],
            words: String::new(),
        };
        let out = apply(&d, &less, None).unwrap();
        assert!(out.water_only());
        assert_eq!(out.water.as_ref().unwrap().ml, 500);
        assert_eq!(out.proposal.as_ref().unwrap().items[0].amount, 500.);

        let cookie = NewItem {
            name: "Печенье".into(),
            grams: 30.,
            kcal: 135.,
            macros: Macros::new(2., 6., 19., 0.5),
        };
        let more = DraftEdit::Ops {
            ops: vec![patch::add(cookie.pb(""))],
            words: String::new(),
        };
        let out = apply(&d, &more, None).unwrap();
        let w = out.water.as_ref().expect("the water stays the meal's");
        assert!(!w.water_only);
        assert_eq!(w.ml, 750);
        let pr = out.proposal.as_ref().unwrap();
        assert_eq!(pr.title, "Печенье");
        assert_eq!(pr.items.len(), 1);
        assert_eq!(pr.kcal, 135);
    }

    #[test]
    fn the_mocks_lines_get_macros_by_their_share() {
        let pr = Proposal {
            title: "x".into(),
            items: vec![Item::new("a", 100., 300), Item::new("b", 50., 100)],
            kcal: 400,
            kcal_pm: None,
            macros: Macros::new(20., 8., 40., 4.),
            confidence: Confidence::High,
            raw: None,
        };
        let m = pr.meal_pb();
        assert_eq!(m.items[0].key, "i1");
        assert_eq!(m.items[0].macros.unwrap().protein_g, 15.);
        assert_eq!(m.totals.unwrap().kcal, 400.);
    }
}
