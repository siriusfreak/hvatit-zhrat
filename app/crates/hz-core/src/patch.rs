//! Instant edits of a draft's proposal (docs/app/ADR-0004-instant-edits.md): the same engine as the server's
//! `internal/domain/patch.go`, so the app shows the result of a chip or an edit by hand at once and the server's
//! answer agrees with it. Both are tested against one file, `internal/domain/testdata/patches.json`.
//!
//! A [`pb::DraftPatch`] is an ordered list of operations on the proposal's items, named by `MealItem.key`
//! («i1», «i2», …). `set_grams` and `scale` round every number of the item to 0.1 (halves away from zero, as Go's
//! `math.Round`); the totals are the plain sum of the items. An error leaves nothing applied.

use std::fmt;

use crate::pb::{self, patch_op::Op};

/// The bounds of a patch and of the items it writes (the same as `DiaryService.UpdateMeal`'s).
pub const MAX_ITEMS: usize = 50;
pub const MAX_GRAMS: f64 = 5000.;
pub const MAX_KCAL: f64 = 10000.;
pub const MAX_MACRO: f64 = 1000.;
pub const MAX_FIBER: f64 = 500.;
pub const MAX_NAME: usize = 120;
pub const MAX_DESCRIPTION: usize = 300;
pub const MAX_WATER_ML: i32 = 5000;
/// The smallest pour of water (`AddWater`'s 10 ml), ADR-0005 `WaterPour.ml`.
pub const MIN_POUR_ML: i32 = 10;
pub const MIN_FACTOR: f64 = 0.1;
pub const MAX_FACTOR: f64 = 5.;

/// Why a patch does not fit a proposal (the codes of the server's `PatchError`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchError {
    UnknownKey,
    NoMass,
    Bounds,
    LastItem,
    TooManyItems,
    Empty,
}

impl PatchError {
    pub fn code(self) -> &'static str {
        match self {
            PatchError::UnknownKey => "unknown_key",
            PatchError::NoMass => "no_mass",
            PatchError::Bounds => "bounds",
            PatchError::LastItem => "last_item",
            PatchError::TooManyItems => "too_many_items",
            PatchError::Empty => "empty",
        }
    }
}

impl fmt::Display for PatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "patch: {}", self.code())
    }
}

impl std::error::Error for PatchError {}

/// One decimal, halves away from zero (Go: `math.Round(x*10) / 10`).
pub fn round1(x: f64) -> f64 {
    (x * 10.).round() / 10.
}

/// N of a key «i<N>» (0 for any other key).
fn key_number(k: &str) -> u64 {
    let Some(n) = k.strip_prefix('i') else {
        return 0;
    };
    match n.parse::<u64>() {
        Ok(v) if v > 0 && v.to_string() == n => v,
        _ => 0,
    }
}

fn next_key_number(items: &[pb::MealItem]) -> u64 {
    items.iter().map(|i| key_number(&i.key)).max().unwrap_or(0) + 1
}

/// Gives every item without a key (or with one another item already has) the next free «i<N>», in order: a
/// proposal without keys gets i1..iN, the same on every read. `next_item_key` ends one past every key there is
/// and never below what it was: the key of a removed item is never given to a new one (a chip's stored patch
/// that names it must not hit the newcomer).
pub fn ensure_keys(m: &mut pb::Meal) {
    let mut seen = std::collections::HashSet::new();
    let mut next = next_key_number(&m.items).max(u64::try_from(m.next_item_key).unwrap_or(0));
    for it in &mut m.items {
        if it.key.is_empty() || seen.contains(&it.key) {
            it.key = format!("i{next}");
            next += 1;
        }
        seen.insert(it.key.clone());
    }
    m.next_item_key = i32::try_from(next).unwrap_or(i32::MAX);
}

fn macros_of(it: &pb::MealItem) -> pb::Macros {
    it.macros.unwrap_or_default()
}

/// An item a patch writes is within the bounds of a meal item: a name of 1..120 characters, nothing negative or
/// not a number, grams ≤ 5000, kcal ≤ 10000, macros ≤ 1000, fibre ≤ 500.
pub fn check_item(it: &pb::MealItem) -> bool {
    let n = it.name.trim().chars().count();
    if n == 0 || n > MAX_NAME {
        return false;
    }
    numbers_fit(it)
}

/// The numeric half of [`check_item`]: what `set_grams` and `scale` must leave within bounds.
fn numbers_fit(it: &pb::MealItem) -> bool {
    let m = macros_of(it);
    let all = [it.grams, m.kcal, m.protein_g, m.fat_g, m.carbs_g, m.fiber_g];
    if all.iter().any(|v| !v.is_finite() || *v < 0.) {
        return false;
    }
    it.grams <= MAX_GRAMS
        && m.kcal <= MAX_KCAL
        && m.protein_g <= MAX_MACRO
        && m.fat_g <= MAX_MACRO
        && m.carbs_g <= MAX_MACRO
        && m.fiber_g <= MAX_FIBER
}

fn scale_item(it: &mut pb::MealItem, f: f64) {
    it.grams = round1(it.grams * f);
    let m = macros_of(it);
    it.macros = Some(pb::Macros {
        kcal: round1(m.kcal * f),
        protein_g: round1(m.protein_g * f),
        fat_g: round1(m.fat_g * f),
        carbs_g: round1(m.carbs_g * f),
        fiber_g: round1(m.fiber_g * f),
    });
}

/// The totals of a meal: the plain sum of its items.
pub fn sum_totals(items: &[pb::MealItem]) -> pb::Macros {
    let mut t = pb::Macros::default();
    for it in items {
        let m = macros_of(it);
        t.kcal += m.kcal;
        t.protein_g += m.protein_g;
        t.fat_g += m.fat_g;
        t.carbs_g += m.carbs_g;
        t.fiber_g += m.fiber_g;
    }
    t
}

/// An item the person or the model wrote: the name trimmed, its source USER unless one is given.
fn written(item: &pb::MealItem, key: String) -> pb::MealItem {
    let mut it = item.clone();
    it.name = it.name.trim().to_string();
    it.key = key;
    if it.source == pb::ItemSource::Unspecified as i32 {
        it.source = pb::ItemSource::User as i32;
    }
    it.macros = Some(macros_of(&it));
    it
}

/// Runs the patch's operations in order on a copy of `meal` and returns it with the totals summed from the
/// items. An error names the first op that does not fit; nothing of the patch is applied then.
pub fn apply(meal: &pb::Meal, patch: &pb::DraftPatch) -> Result<pb::Meal, PatchError> {
    apply_ops(meal, &patch.ops)
}

/// [`apply`] of bare operations.
pub fn apply_ops(meal: &pb::Meal, ops: &[pb::PatchOp]) -> Result<pb::Meal, PatchError> {
    apply_draft_ops(meal, false, ops).map(|(m, _)| m)
}

/// [`apply`] on the proposal of a draft that may be water-only (ADR-0005 `Draft.water.water_only`); also says
/// whether it still is after the patch. On a water-only proposal (one item, the water):
/// - `set_grams` of the water item, `scale` of it (or of everything) and `set_item` that keeps it without energy
///   set the amount of water, 10..5000 ml; the item keeps the water's name;
/// - `add_item` makes it a meal: the water item goes, the water stays as the meal's;
/// - `set_item` with energy over the water item makes it that item: it was not water, the water goes.
///
/// Leaving water-only, the title becomes the items' names unless the patch sets one; while water-only, the item's
/// grams follow the water (`set_water_ml`, `set_water`). The server's `domain.ApplyPatch` does the same.
pub fn apply_draft(
    meal: &pb::Meal,
    water_only: bool,
    patch: &pb::DraftPatch,
) -> Result<(pb::Meal, bool), PatchError> {
    apply_draft_ops(meal, water_only, &patch.ops)
}

/// What [`water_edit`] did with an op of a water-only proposal.
enum WaterStep {
    /// Applied: the amount of water.
    Done,
    /// Not the water's: applied as usual.
    Usual,
    /// Applied as usual, and the proposal is a meal now.
    Left,
}

fn water_edit(out: &mut pb::Meal, op: &Op, water_key: &str) -> Result<WaterStep, PatchError> {
    let set_ml = |out: &mut pb::Meal, ml: f64| -> Result<(), PatchError> {
        let v = ml.round();
        if !ml.is_finite() || v < f64::from(MIN_POUR_ML) || v > f64::from(MAX_WATER_ML) {
            return Err(PatchError::Bounds);
        }
        out.water_ml = v as i32;
        Ok(())
    };
    match op {
        Op::SetGrams(g) => {
            if g.key != water_key {
                return Ok(WaterStep::Usual);
            }
            if !g.grams.is_finite() || round1(g.grams) <= 0. {
                return Err(PatchError::Bounds);
            }
            set_ml(out, g.grams)?;
            Ok(WaterStep::Done)
        }
        Op::Scale(s) => {
            if !s.factor.is_finite() || s.factor < MIN_FACTOR || s.factor > MAX_FACTOR {
                return Err(PatchError::Bounds);
            }
            if s.keys.iter().any(|k| k != water_key) {
                return Ok(WaterStep::Usual);
            }
            set_ml(out, f64::from(out.water_ml) * s.factor)?;
            Ok(WaterStep::Done)
        }
        Op::SetItem(it) => {
            if it.key != water_key || !check_item(it) {
                return Ok(WaterStep::Usual);
            }
            let m = macros_of(it);
            if [m.kcal, m.protein_g, m.fat_g, m.carbs_g, m.fiber_g]
                .iter()
                .all(|v| *v == 0.)
            {
                set_ml(out, it.grams)?;
                return Ok(WaterStep::Done);
            }
            out.water_ml = 0;
            Ok(WaterStep::Left)
        }
        Op::AddItem(it) => {
            if !check_item(it) {
                return Ok(WaterStep::Usual);
            }
            out.items.retain(|i| i.key != water_key);
            Ok(WaterStep::Left)
        }
        _ => Ok(WaterStep::Usual),
    }
}

/// [`apply_draft`] of bare operations.
pub fn apply_draft_ops(
    meal: &pb::Meal,
    water_only: bool,
    ops: &[pb::PatchOp],
) -> Result<(pb::Meal, bool), PatchError> {
    if ops.is_empty() {
        return Err(PatchError::Empty);
    }
    let mut out = meal.clone();
    ensure_keys(&mut out);
    let find = |items: &[pb::MealItem], key: &str| -> Option<usize> {
        if key.is_empty() {
            return None;
        }
        items.iter().position(|i| i.key == key)
    };
    let mut water_key = match out.items.first() {
        Some(it) if water_only => Some(it.key.clone()),
        _ => None,
    };
    let mut left_water = false;
    for op in ops {
        let Some(op) = &op.op else {
            return Err(PatchError::Bounds);
        };
        if let Some(wk) = water_key.clone() {
            match water_edit(&mut out, op, &wk)? {
                WaterStep::Done => continue,
                WaterStep::Usual => {}
                WaterStep::Left => {
                    water_key = None;
                    left_water = true;
                }
            }
        }
        match op {
            Op::SetGrams(g) => {
                let i = find(&out.items, &g.key).ok_or(PatchError::UnknownKey)?;
                let grams = round1(g.grams);
                if !g.grams.is_finite() || grams <= 0. || grams > MAX_GRAMS {
                    return Err(PatchError::Bounds);
                }
                let it = &mut out.items[i];
                if it.grams <= 0. {
                    return Err(PatchError::NoMass);
                }
                let f = grams / it.grams;
                scale_item(it, f);
                it.grams = grams;
                it.source = pb::ItemSource::User as i32;
                if !numbers_fit(it) {
                    return Err(PatchError::Bounds);
                }
            }
            Op::Scale(s) => {
                if !s.factor.is_finite() || s.factor < MIN_FACTOR || s.factor > MAX_FACTOR {
                    return Err(PatchError::Bounds);
                }
                let mut idx: Vec<usize> = vec![];
                if s.keys.is_empty() {
                    idx.extend(0..out.items.len());
                } else {
                    for k in &s.keys {
                        let i = find(&out.items, k).ok_or(PatchError::UnknownKey)?;
                        if !idx.contains(&i) {
                            idx.push(i);
                        }
                    }
                }
                for i in idx {
                    scale_item(&mut out.items[i], s.factor);
                    if !numbers_fit(&out.items[i]) {
                        return Err(PatchError::Bounds);
                    }
                }
            }
            Op::SetItem(item) => {
                let i = find(&out.items, &item.key).ok_or(PatchError::UnknownKey)?;
                if !check_item(item) {
                    return Err(PatchError::Bounds);
                }
                let key = out.items[i].key.clone();
                out.items[i] = written(item, key);
            }
            Op::RemoveItem(key) => {
                let i = find(&out.items, key).ok_or(PatchError::UnknownKey)?;
                if out.items.len() == 1 {
                    return Err(PatchError::LastItem);
                }
                out.items.remove(i);
            }
            Op::AddItem(item) => {
                if !check_item(item) {
                    return Err(PatchError::Bounds);
                }
                if out.items.len() >= MAX_ITEMS {
                    return Err(PatchError::TooManyItems);
                }
                // Never a key the proposal had: `ensure_keys` above lifted the mark past them all.
                let key = format!("i{}", out.next_item_key);
                out.next_item_key += 1;
                out.items.push(written(item, key));
            }
            Op::SetWaterMl(ml) => {
                if *ml < 0 || *ml > MAX_WATER_ML {
                    return Err(PatchError::Bounds);
                }
                out.water_ml = *ml;
            }
            // Water from a container (ADR-0005). Only the amount is known here: a pour given by fraction alone
            // needs the container's volume (the server computes it), so it does not apply locally. The water item
            // of a water-only draft follows below.
            Op::SetWater(p) => {
                if p.ml < MIN_POUR_ML || p.ml > MAX_WATER_ML {
                    return Err(PatchError::Bounds);
                }
                out.water_ml = p.ml;
            }
            Op::SetEatenAt(t) => {
                if t.seconds == 0 && t.nanos == 0 {
                    return Err(PatchError::Bounds);
                }
                out.eaten_at = Some(*t);
            }
            Op::SetDescription(text) => {
                let t = text.trim();
                let n = t.chars().count();
                if n == 0 || n > MAX_DESCRIPTION {
                    return Err(PatchError::Bounds);
                }
                out.description = t.to_string();
            }
            Op::SetConfidence(c) => match pb::Confidence::try_from(*c) {
                Ok(pb::Confidence::High | pb::Confidence::Medium | pb::Confidence::Low) => {
                    out.confidence = *c
                }
                _ => return Err(PatchError::Bounds),
            },
        }
    }
    if left_water
        && !ops
            .iter()
            .any(|o| matches!(o.op, Some(Op::SetDescription(_))))
    {
        // The title was the water's («Вода · Зелёная бутылка · 750 мл»): the meal's is its items now.
        let names = out
            .items
            .iter()
            .map(|i| i.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let t: String = names.trim().chars().take(MAX_DESCRIPTION).collect();
        let t = t.trim();
        if !t.is_empty() {
            out.description = t.to_string();
        }
    }
    let still = water_key.is_some();
    if still && let Some(it) = out.items.first_mut() {
        it.grams = f64::from(out.water_ml);
        it.macros = Some(pb::Macros::default());
    }
    out.totals = Some(sum_totals(&out.items));
    Ok((out, still))
}

// ---------------------------------------------------------------- building patches

/// One op.
pub fn op(o: Op) -> pb::PatchOp {
    pb::PatchOp { op: Some(o) }
}

pub fn set_grams(key: &str, grams: f64) -> pb::PatchOp {
    op(Op::SetGrams(pb::ItemGrams {
        key: key.into(),
        grams,
    }))
}

pub fn set_item(item: pb::MealItem) -> pb::PatchOp {
    op(Op::SetItem(item))
}

pub fn remove(key: &str) -> pb::PatchOp {
    op(Op::RemoveItem(key.into()))
}

pub fn add(item: pb::MealItem) -> pb::PatchOp {
    op(Op::AddItem(item))
}

pub fn describe(text: &str) -> pb::PatchOp {
    op(Op::SetDescription(text.into()))
}

pub fn eaten_at(ms: i64) -> pb::PatchOp {
    op(Op::SetEatenAt(crate::time::to_proto(ms)))
}

/// A patch made by the app (no id, no label).
pub fn of(ops: Vec<pb::PatchOp>) -> pb::DraftPatch {
    pb::DraftPatch {
        ops,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests;
