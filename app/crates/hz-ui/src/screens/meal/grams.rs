//! S22 · Граммы — the sheet over S21 (a meal's item) and over S16 (a draft's item) (DESIGN.md §10 S22).
//!
//! `H2` the item's name and the close button; «144 ккал на 100 г · Б 26 · Ж 4 · оценка ИИ»; the stepper (5 g a
//! step, holding repeats, 25 g a step after a second); preset chips around the weight; the before/after card
//! «было 50 г · 72 ккал» → «станет 100 г · 144 ккал / Б 26 · Ж 4 · обед 589»; «Убрать из приёма» and «Сохранить».
//! For a meal «Сохранить» is `UpdateMeal(items)`; for a draft the change goes to the AI as a correction. A draft's
//! item carries only its kcal: its sheet names no Б/Ж/У rather than guess them.

use std::rc::Rc;

use gpui::{
    App, Context, ElementId, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Window, div, px,
};

use super::model::{ItemSource, MealItem, presets, short_macros};
use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize, chips::answer_chip, col, row, surface::card, text,
    },
    design::{BODY_M, CAPTION, LABEL, Look, look},
    fmt::{self, NBSP},
    icons::{Ic, icon},
    model::{Macros, MealType},
    screens::capture::{
        parts::{HeaderEnd, sheet_header},
        stepper::{Repeater, Steps, stepper, stop_on_blur},
    },
    shell::Env,
};

/// Grams per step, and per step after a second of holding.
const STEP: f64 = 5.;
const BIG_STEP: f64 = 25.;
const MIN_G: f64 = 5.;
const MAX_G: f64 = 3000.;

/// What the sheet edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GramsOf {
    Meal { meal: i64, item: usize },
    Draft { draft: i64, item: usize },
}

impl GramsOf {
    fn screen(self) -> &'static str {
        match self {
            GramsOf::Meal { .. } => "S22",
            GramsOf::Draft { .. } => "S16-grams",
        }
    }
}

/// The item, the meal word and the meal's total without this item.
struct Subject {
    item: MealItem,
    /// The item's Б/Ж/У are known (a saved meal's item; a draft's has its kcal only).
    macros: bool,
    meal: MealType,
    rest_kcal: i64,
    version: i32,
}

pub struct GramsSheet {
    env: Env,
    of: GramsOf,
    grams: Option<f64>,
    repeat: Repeater,
    _subs: Vec<Subscription>,
}

impl GramsSheet {
    pub fn new(env: Env, of: GramsOf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut s = Self {
            env,
            of,
            grams: None,
            repeat: Repeater::default(),
            _subs: vec![stop_on_blur(window, cx)],
        };
        let chosen = s
            .env
            .stores
            .meals
            .read(cx)
            .choosing
            .filter(|(o, _)| *o == of)
            .map(|(_, g)| g);
        s.grams = chosen.or_else(|| s.subject(cx).map(|x| x.item.grams));
        s
    }

    fn subject(&self, cx: &App) -> Option<Subject> {
        match self.of {
            GramsOf::Meal { meal, item } => {
                let m = self.env.stores.meals.read(cx).meal(meal)?.clone();
                let it = m.items.get(item)?.clone();
                Some(Subject {
                    rest_kcal: m.kcal() - it.kcal_i(),
                    item: it,
                    macros: true,
                    meal: m.meal,
                    version: 0,
                })
            }
            GramsOf::Draft { draft, item } => {
                let d = self
                    .env
                    .stores
                    .inbox
                    .read(cx)
                    .drafts
                    .iter()
                    .find(|d| d.id == draft)?
                    .clone();
                let pr = d.proposal.as_ref()?;
                let it = pr.items.get(item)?;
                // A draft's item carries its total only (`DraftItem` has no macros): none are shown.
                Some(Subject {
                    item: MealItem {
                        name: it.name.clone(),
                        grams: it.amount,
                        unit: it.unit,
                        kcal: it.kcal as f64,
                        macros: Macros::default(),
                        source: if it.was.is_some() {
                            ItemSource::User
                        } else {
                            ItemSource::Model
                        },
                        footnote: it.footnote,
                    },
                    macros: false,
                    meal: d.meal,
                    rest_kcal: pr.kcal - it.kcal,
                    version: d.version,
                })
            }
        }
    }

    fn set(&mut self, g: f64, cx: &mut Context<Self>) {
        let g = g.clamp(MIN_G, MAX_G);
        if self.grams != Some(g) {
            self.grams = Some(g);
            let of = self.of;
            self.env
                .stores
                .meals
                .update(cx, |m, _| m.choosing = Some((of, g)));
            cx.notify();
        }
    }

    fn close(&self, cx: &mut App) {
        self.env.stores.meals.update(cx, |m, _| m.choosing = None);
        self.env.nav.update(cx, |n, cx| n.close_sheet(cx));
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(g)) = (self.subject(cx), self.grams) else {
            return self.close(cx);
        };
        match self.of {
            GramsOf::Meal { meal, item } => self
                .env
                .stores
                .meals
                .update(cx, |m, cx| m.save_grams(meal, item, g, cx)),
            GramsOf::Draft { draft, .. } => {
                if g != s.item.grams {
                    let text = format!(
                        "{} — {}, а не {}",
                        s.item.name,
                        fmt::grams(g),
                        fmt::grams(s.item.grams)
                    );
                    self.env
                        .stores
                        .capture
                        .update(cx, |c, cx| c.amend(draft, s.version, text, None, cx));
                }
            }
        }
        self.close(cx);
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.subject(cx) else {
            return self.close(cx);
        };
        match self.of {
            GramsOf::Meal { meal, item } => {
                let today = self.env.stores.today.clone();
                self.env
                    .stores
                    .meals
                    .update(cx, |m, cx| m.remove_item(meal, item, &today, cx));
            }
            GramsOf::Draft { draft, .. } => {
                let text = format!("Убери «{}»: этого не было", s.item.name.to_lowercase());
                self.env
                    .stores
                    .capture
                    .update(cx, |c, cx| c.amend(draft, s.version, text, None, cx));
            }
        }
        self.close(cx);
    }
}

impl Steps for GramsSheet {
    fn repeater(&mut self) -> &mut Repeater {
        &mut self.repeat
    }

    fn step(&mut self, dir: i32, big: bool, cx: &mut Context<Self>) {
        let step = if big { BIG_STEP } else { STEP };
        let now = self.grams.unwrap_or(100.);
        // Steps land on multiples of the step: 47 → 50 → 55.
        let next = if dir > 0 {
            ((now / step).floor() + 1.) * step
        } else {
            ((now / step).ceil() - 1.) * step
        };
        self.set(next, cx);
    }
}

/// «144 ккал на 100 г · Б 26 · Ж 4 · оценка ИИ» (without Б/Ж/У when they are not known).
pub fn per_100_line(item: &MealItem, with_macros: bool) -> String {
    let mut parts = vec![format!(
        "{}{NBSP}ккал на 100{NBSP}{}",
        fmt::number(item.kcal_per_100()),
        item.unit
    )];
    let macros = short_macros(&item.macros_per_100());
    if with_macros && !macros.is_empty() {
        parts.push(macros);
    }
    parts.push(item.source.word().to_string());
    parts.join(" · ")
}

/// The end of «станет …»: «Б 26 · Ж 4 · обед 589» (the meal word and its total do not break apart).
pub fn after_line(next: &MealItem, with_macros: bool, meal: MealType, total: i64) -> String {
    let mut parts = vec![];
    if with_macros {
        parts.push(short_macros(&next.macros));
    }
    parts.retain(|x| !x.is_empty());
    parts.push(format!("{}{NBSP}{}", meal.word(), fmt::int(total)));
    parts.join(" · ")
}

/// The unit under the stepper: «грамм» (as people say «100 грамм»), «мл» for drinks.
fn unit_word(item: &MealItem, grams: f64) -> &'static str {
    if item.unit == "мл" {
        return "миллилитров";
    }
    match fmt::plural_of(grams.round() as i64) {
        fmt::Plural::Few => "грамма",
        _ => "грамм",
    }
}

impl Render for GramsSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l: Look = look(cx);
        let p = l.p;
        let me = cx.entity().downgrade();
        let close: Action = {
            let me = me.clone();
            Rc::new(move |_, cx| {
                let _ = me.update(cx, |s, cx| s.close(cx));
            })
        };
        let screen = self.of.screen();
        let Some(s) = self.subject(cx) else {
            return col().child(sheet_header(
                &l,
                screen,
                "Строки уже нет",
                HeaderEnd::Close(close),
                12.,
            ));
        };
        let g = self.grams.unwrap_or(s.item.grams);
        let next = s.item.at(g);
        let presets = row().justify_center().gap(px(6.)).flex_wrap().children(
            presets(s.item.grams).into_iter().map(|v| {
                let me = me.clone();
                answer_chip(
                    &l,
                    ElementId::Name(format!("{screen}-preset-{v}").into()),
                    &format!("{}{NBSP}{}", fmt::number(v), s.item.unit),
                    (g - v).abs() < 0.5,
                    move |_, _, cx| {
                        let _ = me.update(cx, |sheet, cx| sheet.set(v, cx));
                    },
                )
            }),
        );
        let total_after = s.rest_kcal + next.kcal_i();
        let after = after_line(&next, s.macros, s.meal, total_after);
        let compare = card(&l).mt(px(16.)).px(px(14.)).py(px(12.)).child(
            row()
                .gap(px(12.))
                .child(
                    col()
                        .flex_1()
                        .child(text(&l, CAPTION, p.ink3, "было"))
                        .child(text(
                            &l,
                            LABEL,
                            p.ink2,
                            format!(
                                "{} · {}",
                                s.item.amount_text(),
                                fmt::kcal(s.item.kcal_i() as f64)
                            ),
                        )),
                )
                .child(icon(Ic::ArrowRight, 18., p.ink3))
                .child(
                    col()
                        .flex_1()
                        .items_end()
                        .child(text(&l, CAPTION, p.ink3, "станет"))
                        .child(text(
                            &l,
                            BODY_M,
                            p.ink,
                            format!(
                                "{} · {}",
                                next.amount_text(),
                                fmt::kcal(next.kcal_i() as f64)
                            ),
                        ))
                        .child(text(&l, CAPTION, p.ink3, after)),
                ),
        );
        let (remove, save) = (me.clone(), me.clone());
        col()
            .child(sheet_header(
                &l,
                screen,
                &s.item.name,
                HeaderEnd::Close(close),
                2.,
            ))
            .child(text(&l, CAPTION, p.ink3, per_100_line(&s.item, s.macros)).px(px(4.)))
            .child(div().mt(px(20.)).mb(px(12.)).child(stepper(
                &l,
                screen,
                &fmt::number(g),
                unit_word(&s.item, g),
                me.clone(),
            )))
            .child(presets)
            .child(compare)
            .child({
                let remove_btn = Btn::new(
                    ElementId::Name(format!("{screen}-remove").into()),
                    BtnKind::DangerText,
                    BtnSize::L,
                )
                .label("Убрать из приёма")
                .mark(format!("{screen}-remove"))
                .on_click(move |_, _, cx| {
                    let _ = remove.update(cx, |s, cx| s.remove(cx));
                });
                let save_btn = Btn::new(
                    ElementId::Name(format!("{screen}-save").into()),
                    BtnKind::Primary,
                    BtnSize::L,
                )
                .label("Сохранить")
                .mark(format!("{screen}-save"))
                .on_click(move |_, _, cx| {
                    let _ = save.update(cx, |s, cx| s.save(cx));
                });
                // From text scale 1,2 the two do not fit side by side: «Сохранить» first, the destructive last.
                if l.large_text() {
                    col()
                        .mt(px(16.))
                        .gap(px(8.))
                        .child(save_btn.block())
                        .child(remove_btn.block())
                } else {
                    row()
                        .mt(px(16.))
                        .gap(px(10.))
                        .child(remove_btn)
                        .child(save_btn.grow())
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caption_names_the_figures_per_100_g_and_their_source() {
        let t = MealItem::new("Индейка запечённая", 50., 72., Macros::new(13., 2., 0., 0.));
        assert_eq!(
            per_100_line(&t, true),
            "144\u{00A0}ккал на 100\u{00A0}г · Б\u{00A0}26 · Ж\u{00A0}4 · оценка ИИ"
        );
        assert_eq!(
            per_100_line(&t, false),
            "144\u{00A0}ккал на 100\u{00A0}г · оценка ИИ",
            "a draft's item: no guessed macros"
        );
        assert_eq!(
            after_line(&t.at(100.), true, MealType::Lunch, 589),
            "Б\u{00A0}26 · Ж\u{00A0}4 · обед\u{00A0}589"
        );
        assert_eq!(
            after_line(&t.at(55.), false, MealType::Lunch, 524),
            "обед\u{00A0}524"
        );
        assert_eq!(unit_word(&t, 100.), "грамм");
        assert_eq!(unit_word(&t, 2.), "грамма");
    }
}
