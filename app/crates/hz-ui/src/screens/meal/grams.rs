//! S22 · Позиция — the sheet of one item over S21 (a meal) and over S16 (a draft), and «Новый продукт» from S42
//! (DESIGN.md §10 S22, ADR-0004 §6).
//!
//! The name is the title (a tap edits it) over «144 ккал на 100 г · Б 26 · Ж 4 · оценка ИИ». The weight is a field
//! as large as `NUM_PLATE` between the round − and + (5 g a step, holding repeats, 25 g a step after a second); the
//! sheet opens with it selected and the number keyboard up, and everything down to «Сохранить» is over that
//! keyboard. Under it what it comes to, rolling: «144 ккал, весь обед 589», the macros and what was before; four usual
//! portions; by weight the grams scale kcal and macros (the item's own density), after «Ввести цифры вручную» the five figures (kcal · Б · Ж · У · Кл) are typed; «Убрать из приёма». «Сохранить» («Добавить» for a
//! new item) stays in place.
//!
//! A meal's item is saved with `UpdateMeal(items)`; a draft's is an instant edit (`set_grams` when only the
//! weight changed by weight, else `set_item`; `remove`; `add`), shown at once with «Отменить». A server without
//! instant edits gets the change in words, for the AI, as before.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    TextRun, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use hz_core::{patch, pb, platform::KeyboardKind};

use super::model::{ItemSource, MealItem, presets, short_macros};
use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize,
        chips::choice_chip,
        col,
        controls::{Amount, UNIT, fitted, number_ems, unit_beside},
        field::{FieldEvent, FieldNote, TextField},
        nowrap, row, text,
    },
    design::{BODY, CAPTION, COLUMN_W, H2, LABEL, Look, NUM_PLATE, NUM_S, look},
    fmt::{self, NBSP},
    icons::{Ic, icon},
    keyboard::{SoftField as _, pinned_sheet},
    marks,
    model::{Macros, MealType, edit::DraftEdit},
    motion::Odometer,
    screens::capture::{
        parts::{HeaderEnd, close_button, sheet_header},
        stepper::{Repeater, Steps, framed, stop_on_blur},
    },
    shell::Env,
};

/// Grams per step, and per step after a second of holding.
const STEP: f64 = 5.;
const BIG_STEP: f64 = 25.;
const MIN_G: f64 = 1.;
const MAX_G: f64 = patch::MAX_GRAMS;

/// What the sheet edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GramsOf {
    Meal {
        meal: i64,
        item: usize,
    },
    Draft {
        draft: i64,
        item: usize,
    },
    /// «Новый продукт» of a meal (from S42).
    NewMeal {
        meal: i64,
    },
    /// «Новый продукт» of a draft (from S42).
    NewDraft {
        draft: i64,
    },
}

impl GramsOf {
    fn screen(self) -> &'static str {
        match self {
            GramsOf::Meal { .. } => "S22",
            GramsOf::Draft { .. } => "S16-grams",
            GramsOf::NewMeal { .. } => "S21-new",
            GramsOf::NewDraft { .. } => "S16-new",
        }
    }

    fn is_new(self) -> bool {
        matches!(self, GramsOf::NewMeal { .. } | GramsOf::NewDraft { .. })
    }
}

/// The item, the meal word and the meal's total without this item.
#[derive(Clone)]
struct Subject {
    item: MealItem,
    /// The item's key in a draft's proposal.
    key: String,
    meal: MealType,
    rest_kcal: i64,
    version: i32,
}

/// A figure as typed: «12,5» or «12.5»; an empty field is 0. None: not a number (or below zero).
pub fn parse(s: &str) -> Option<f64> {
    let t = s.trim().replace(',', ".");
    if t.is_empty() {
        return Some(0.);
    }
    t.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.)
}

/// The first of kcal, protein, fat, carbs, fiber that is not a number or over what an item may have.
fn wrong_figure(typed: [Option<f64>; 5]) -> Option<usize> {
    let max = [
        patch::MAX_KCAL,
        patch::MAX_MACRO,
        patch::MAX_MACRO,
        patch::MAX_MACRO,
        patch::MAX_FIBER,
    ];
    typed
        .iter()
        .zip(max)
        .position(|(v, max)| v.is_none_or(|v| v > max))
}

fn figure_text(v: f64) -> String {
    if v > 0. {
        fmt::decimal(v, 1)
    } else {
        String::new()
    }
}

/// The five figures typed by hand.
struct Figures {
    kcal: Entity<TextField>,
    protein: Entity<TextField>,
    fat: Entity<TextField>,
    carbs: Entity<TextField>,
    fiber: Entity<TextField>,
}

pub struct GramsSheet {
    env: Env,
    of: GramsOf,
    grams: Option<f64>,
    /// «вручную»: the figures are typed (by weight they follow the grams).
    by_hand: bool,
    name: Entity<TextField>,
    /// The name is being edited (a tap on the title).
    naming: bool,
    /// The grams as typed; steps and presets write them here ([`Self::sync_amount`]).
    amount: Entity<InputState>,
    /// What is typed there is not a weight.
    amount_wrong: bool,
    figures: Figures,
    /// Why «Сохранить» did not go (over it).
    wrong: Option<String>,
    repeat: Repeater,
    _subs: Vec<Subscription>,
}

impl GramsSheet {
    pub fn new(env: Env, of: GramsOf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = |placeholder: &str,
                     unit: &str,
                     kind: KeyboardKind,
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            let (placeholder, unit) = (placeholder.to_string(), unit.to_string());
            cx.new(|cx| {
                let mut f = TextField::new(&placeholder, kind, window, cx).with_height(48.);
                if !unit.is_empty() {
                    f = f.with_unit(&unit);
                }
                f
            })
        };
        let name = field(
            t!("Название", "Name"),
            "",
            KeyboardKind::Default,
            window,
            cx,
        );
        let g = fmt::units::g();
        let figures = Figures {
            // The label says «Ккал»: no unit inside, the number keeps the narrow field.
            kcal: field("0", "", KeyboardKind::Decimal, window, cx),
            protein: field("0", g, KeyboardKind::Decimal, window, cx),
            fat: field("0", g, KeyboardKind::Decimal, window, cx),
            carbs: field("0", g, KeyboardKind::Decimal, window, cx),
            fiber: field("0", g, KeyboardKind::Decimal, window, cx),
        };
        let amount = cx.new(|cx| InputState::new(window, cx).placeholder("0"));
        // Typing redraws the before/after card and takes the old message away.
        let changed =
            |this: &mut Self, f: Entity<TextField>, ev: &FieldEvent, cx: &mut Context<Self>| {
                if matches!(ev, FieldEvent::Changed(_)) {
                    f.update(cx, |f, cx| f.set_note(FieldNote::None, cx));
                    this.wrong = None;
                    cx.notify();
                }
            };
        let mut subs = vec![stop_on_blur(window, cx), cx.subscribe(&name, changed)];
        for f in [
            &figures.kcal,
            &figures.protein,
            &figures.fat,
            &figures.carbs,
            &figures.fiber,
        ] {
            subs.push(cx.subscribe(f, changed));
        }
        subs.push(cx.subscribe_in(
            &amount,
            window,
            |this: &mut Self, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    let v = input.read(cx).value().to_string();
                    this.typed(&v, cx);
                }
                InputEvent::PressEnter { .. } => window.blur(cx),
                InputEvent::Focus | InputEvent::Blur => {}
            },
        ));
        let mut s = Self {
            env,
            of,
            grams: None,
            by_hand: false,
            name,
            naming: false,
            amount: amount.clone(),
            amount_wrong: false,
            figures,
            wrong: None,
            repeat: Repeater::default(),
            _subs: subs,
        };
        let chosen = s
            .env
            .stores
            .meals
            .read(cx)
            .choosing
            .filter(|(o, _)| *o == of)
            .map(|(_, g)| g);
        if let Some(subj) = s.subject(cx) {
            s.grams = chosen.or(Some(subj.item.grams));
            let item_name = subj.item.name.clone();
            s.name
                .update(cx, |f, cx| f.set_value(&item_name, window, cx));
            // Nothing to scale by (a product typed by hand, an item without weight): the figures are typed.
            let by_hand = s.env.stores.meals.read(cx).open_by_hand == Some(of);
            if subj.item.kcal <= 0. || subj.item.grams <= 0. || by_hand {
                s.fill_figures(&subj.item, window, cx);
                s.by_hand = true;
            } else {
                // The sheet is for the weight: it is selected, the first digit typed replaces it.
                let g = s.grams.unwrap_or(subj.item.grams);
                s.sync_amount(g, window, cx);
                s.amount.update(cx, |f, cx| {
                    let end = f.value().len();
                    f.focus(window, cx);
                    f.set_selected_range(0..end, cx);
                });
            }
        }
        s
    }

    /// The weight as typed: any number is shown as it goes, what cannot be saved is said at «Сохранить».
    fn typed(&mut self, v: &str, cx: &mut Context<Self>) {
        self.wrong = None;
        let g = parse(v).filter(|g| *g <= MAX_G);
        self.amount_wrong = g.is_none();
        if let Some(g) = g {
            self.grams = Some(g);
            let of = self.of;
            if g >= MIN_G {
                self.env
                    .stores
                    .meals
                    .update(cx, |m, _| m.choosing = Some((of, g)));
            }
        }
        cx.notify();
    }

    /// The field shows `g` unless it already says so («12,» while typing is 12).
    fn sync_amount(&mut self, g: f64, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.amount.read(cx).value().to_string();
        if self.amount_wrong || (parse(&now) == Some(g) && !(now.is_empty() && g > 0.)) {
            return;
        }
        let v = if g > 0. {
            fmt::decimal(g, 1)
        } else {
            String::new()
        };
        self.amount.update(cx, |f, cx| {
            let end = v.len();
            f.set_value(v, window, cx);
            f.set_selected_range(end..end, cx);
        });
    }

    fn subject(&self, cx: &App) -> Option<Subject> {
        match self.of {
            GramsOf::Meal { meal, item } => {
                let m = self.env.stores.meals.read(cx).meal(meal)?.clone();
                let it = m.items.get(item)?.clone();
                Some(Subject {
                    rest_kcal: m.kcal() - it.kcal_i(),
                    item: it,
                    key: String::new(),
                    meal: m.meal,
                    version: 0,
                })
            }
            GramsOf::Draft { draft, item } => {
                let d = self.env.stores.inbox.read(cx).shown_draft(draft)?;
                let pr = d.proposal.as_ref()?;
                let it = pr.items.get(item)?;
                // The mock's lines carry kcal only: their macros are the totals' shared by kcal.
                let exact = pr
                    .meal_pb()
                    .items
                    .into_iter()
                    .find(|i| i.key == it.key || it.key.is_empty())
                    .and_then(|i| i.macros);
                let m = exact.unwrap_or_default();
                Some(Subject {
                    item: MealItem {
                        name: it.name.clone(),
                        grams: it.amount,
                        unit: it.unit,
                        kcal: it.kcal_exact,
                        macros: Macros::new(m.protein_g, m.fat_g, m.carbs_g, m.fiber_g),
                        source: it.source,
                        footnote: it.footnote,
                    },
                    key: if it.key.is_empty() {
                        format!("i{}", item + 1)
                    } else {
                        it.key.clone()
                    },
                    meal: d.meal,
                    rest_kcal: pr.kcal - it.kcal,
                    version: d.version,
                })
            }
            GramsOf::NewMeal { meal } => {
                let m = self.env.stores.meals.read(cx).meal(meal)?.clone();
                let it = self.env.stores.meals.read(cx).new_item.clone()?;
                Some(Subject {
                    item: it,
                    key: String::new(),
                    meal: m.meal,
                    rest_kcal: m.kcal(),
                    version: 0,
                })
            }
            GramsOf::NewDraft { draft } => {
                let d = self.env.stores.inbox.read(cx).shown_draft(draft)?;
                let it = self.env.stores.meals.read(cx).new_item.clone()?;
                Some(Subject {
                    item: it,
                    key: String::new(),
                    meal: d.meal,
                    rest_kcal: d.proposal.as_ref().map(|p| p.kcal).unwrap_or(0),
                    version: d.version,
                })
            }
        }
    }

    /// The figures of `item` into the fields (switching to «вручную»).
    fn fill_figures(&mut self, item: &MealItem, window: &mut Window, cx: &mut Context<Self>) {
        let pairs = [
            (&self.figures.kcal, item.kcal),
            (&self.figures.protein, item.macros.protein),
            (&self.figures.fat, item.macros.fat),
            (&self.figures.carbs, item.macros.carbs),
            (&self.figures.fiber, item.macros.fiber),
        ];
        for (f, v) in pairs {
            let v = figure_text(patch::round1(v));
            f.update(cx, |f, cx| f.set_value(&v, window, cx));
        }
    }

    fn set(&mut self, g: f64, cx: &mut Context<Self>) {
        let g = g.clamp(MIN_G, MAX_G);
        self.wrong = None;
        if std::mem::take(&mut self.amount_wrong) {
            cx.notify();
        }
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

    fn set_mode(&mut self, by_hand: bool, window: &mut Window, cx: &mut Context<Self>) {
        if by_hand == self.by_hand {
            return;
        }
        if by_hand && let Some(next) = self.next_by_weight(cx) {
            self.fill_figures(&next, window, cx);
        }
        self.by_hand = by_hand;
        self.wrong = None;
        cx.notify();
    }

    /// The item at the chosen weight, its figures scaled by its own density.
    fn next_by_weight(&self, cx: &App) -> Option<MealItem> {
        let s = self.subject(cx)?;
        let g = self.grams.unwrap_or(s.item.grams);
        let mut next = s.item.at(g);
        next.name = self.name_now(cx).unwrap_or(s.item.name);
        Some(next)
    }

    fn name_now(&self, cx: &App) -> Option<String> {
        let n = self.name.read(cx).value(cx).trim().to_string();
        (!n.is_empty()).then_some(n)
    }

    /// The item as it will be saved: by weight, or with the figures typed (None: a field is not a number).
    fn next(&self, cx: &App) -> Option<MealItem> {
        let s = self.subject(cx)?;
        if !self.by_hand {
            return self.next_by_weight(cx);
        }
        let read = |f: &Entity<TextField>| parse(&f.read(cx).value(cx));
        let f = &self.figures;
        Some(MealItem {
            name: self.name_now(cx).unwrap_or(s.item.name.clone()),
            grams: self.grams.unwrap_or(s.item.grams),
            kcal: read(&f.kcal)?,
            macros: Macros::new(
                read(&f.protein)?,
                read(&f.fat)?,
                read(&f.carbs)?,
                read(&f.fiber)?,
            ),
            source: ItemSource::User,
            ..s.item.clone()
        })
    }

    fn close(&self, cx: &mut App) {
        self.env.stores.meals.update(cx, |m, _| {
            m.choosing = None;
            m.new_item = None;
        });
        self.env.nav.update(cx, |n, cx| n.close_sheet(cx));
    }

    /// The item as a `pb::MealItem` (figures rounded to 0,1, as the server keeps them).
    fn item_pb(item: &MealItem, key: &str) -> pb::MealItem {
        crate::model::edit::NewItem {
            name: item.name.clone(),
            grams: item.grams,
            kcal: item.kcal,
            macros: item.macros,
        }
        .pb(key)
    }

    /// The first field a save would fail on, and why: the name, then the figures typed by hand.
    fn first_wrong(&self, cx: &App) -> Option<(Entity<TextField>, Option<String>)> {
        let why = match self.name_now(cx) {
            None => Some(t!("Как это называется?", "What is it called?").to_string()),
            Some(n) if n.chars().count() > patch::MAX_NAME => {
                let max = patch::MAX_NAME;
                Some(tf!("Не длиннее {max} знаков.", "At most {max} characters."))
            }
            Some(_) => None,
        };
        if why.is_some() {
            return Some((self.name.clone(), why));
        }
        let f = &self.figures;
        let i = self
            .by_hand
            .then(|| {
                let typed = [&f.kcal, &f.protein, &f.fat, &f.carbs, &f.fiber]
                    .map(|f| parse(&f.read(cx).value(cx)));
                wrong_figure(typed)
            })
            .flatten()?;
        let field = [&f.kcal, &f.protein, &f.fat, &f.carbs, &f.fiber][i];
        Some((field.clone(), None))
    }

    /// Marks the first wrong field and brings it to the person: «Сохранить» stays in place while the fields scroll.
    fn show_wrong(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.naming |= self
            .name_now(cx)
            .is_none_or(|n| n.chars().count() > patch::MAX_NAME);
        if let Some((field, why)) = self.first_wrong(cx) {
            if why.is_some() {
                self.wrong = None;
            }
            field.update(cx, |f, cx| {
                f.set_note(FieldNote::Error(why.unwrap_or_default().into()), cx);
                f.show(window, cx)
            });
        }
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.subject(cx) else {
            return self.close(cx);
        };
        if self.amount_wrong || self.grams.is_some_and(|g| g < MIN_G) {
            self.wrong = Some(
                t!(
                    "Сколько это весит? Нужно число от 1.",
                    "How much is it? A number from 1."
                )
                .into(),
            );
            crate::keyboard::show_field(&self.amount, window, cx);
            return cx.notify();
        }
        let Some(next) = self.next(cx) else {
            self.wrong =
                Some(t!("Нужно число, например 12,5.", "Enter a number, like 12.5.").into());
            return self.show_wrong(window, cx);
        };
        if self.name_now(cx).is_none() {
            return self.show_wrong(window, cx);
        }
        if !patch::check_item(&Self::item_pb(&next, "")) {
            self.wrong = Some(
                t!(
                    "Так не получится: проверь граммы и числа.",
                    "That won't work: check the grams and numbers."
                )
                .into(),
            );
            return self.show_wrong(window, cx);
        }
        let renamed = next.name != s.item.name;
        let regrams = (next.grams - s.item.grams).abs() >= 0.05;
        let refigured = self.by_hand
            && ((next.kcal - s.item.kcal).abs() >= 0.05 || next.macros != s.item.macros);
        let changed = renamed || regrams || refigured;
        match self.of {
            GramsOf::Meal { meal, item } => {
                if changed {
                    if !renamed && !refigured {
                        self.env
                            .stores
                            .meals
                            .update(cx, |m, cx| m.save_grams(meal, item, next.grams, cx));
                    } else {
                        let mut it = next.clone();
                        it.source = ItemSource::User;
                        self.env
                            .stores
                            .meals
                            .update(cx, |m, cx| m.save_item(meal, item, it, cx));
                    }
                }
            }
            GramsOf::NewMeal { meal } => {
                let mut it = next.clone();
                it.source = ItemSource::User;
                self.env
                    .stores
                    .meals
                    .update(cx, |m, cx| m.add_item(meal, it, cx));
            }
            GramsOf::Draft { draft, .. } => {
                if changed {
                    let (was, now) = (fmt::grams(s.item.grams), fmt::grams(next.grams));
                    let name = &next.name;
                    let ops = if !renamed && !refigured {
                        vec![patch::set_grams(&s.key, next.grams)]
                    } else {
                        vec![patch::set_item(Self::item_pb(&next, &s.key))]
                    };
                    let words = if !renamed && !refigured {
                        tf!("{name} — {now}, а не {was}", "{name} — {now}, not {was}")
                    } else {
                        let old = &s.item.name;
                        let figures = figures_words(&next);
                        if renamed {
                            tf!(
                                "{old} — это {name}: {figures}",
                                "{old} is actually {name}: {figures}"
                            )
                        } else {
                            format!("{name}: {figures}")
                        }
                    };
                    let what = format!("{} {now}", next.name.to_lowercase());
                    self.instant_or_words(draft, s.version, ops, words, &what, cx);
                }
            }
            GramsOf::NewDraft { draft } => {
                let ops = vec![patch::add(Self::item_pb(&next, ""))];
                let (name, figures) = (&next.name, figures_words(&next));
                let words = tf!("Добавь: {name}, {figures}", "Add: {name}, {figures}");
                let what = format!("{} {}", next.name.to_lowercase(), fmt::grams(next.grams));
                self.instant_or_words(draft, s.version, ops, words, &what, cx);
            }
        }
        self.close(cx);
    }

    /// An edit of a draft: instant when the server takes them, else in words for the AI.
    fn instant_or_words(
        &self,
        draft: i64,
        version: i32,
        ops: Vec<pb::PatchOp>,
        words: String,
        what: &str,
        cx: &mut App,
    ) {
        let instant = self.env.stores.inbox.read(cx).instant;
        let done = instant
            && self.env.stores.inbox.update(cx, |s, cx| {
                s.edit(
                    draft,
                    DraftEdit::Ops {
                        ops,
                        words: words.clone(),
                    },
                    what,
                    cx,
                )
            });
        if !instant {
            self.env
                .stores
                .capture
                .update(cx, |c, cx| c.amend(draft, version, words, None, cx));
        } else if !done {
            log::info!("grams: the edit did not fit the proposal");
        }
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
                let name = s.item.name.to_lowercase();
                let words = tf!(
                    "Убери «{name}»: этого не было",
                    "Remove “{name}”: I didn't have that"
                );
                let what = tf!("без «{name}»", "without “{name}”");
                self.instant_or_words(
                    draft,
                    s.version,
                    vec![patch::remove(&s.key)],
                    words,
                    &what,
                    cx,
                );
            }
            GramsOf::NewMeal { .. } | GramsOf::NewDraft { .. } => {}
        }
        self.close(cx);
    }
}

/// «150 г, 180 ккал, Б 25, Ж 7, У 4» (for the AI when the server has no instant edits).
fn figures_words(it: &MealItem) -> String {
    let m = &it.macros;
    let [p, f, c] = [t!("Б", "P"), t!("Ж", "F"), t!("У", "C")];
    format!(
        "{}, {}, {p} {}, {f} {}, {c} {}",
        fmt::grams(it.grams),
        fmt::kcal(it.kcal),
        fmt::number(m.protein),
        fmt::number(m.fat),
        fmt::number(m.carbs)
    )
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
    let (n, kcal, unit) = (
        fmt::number(item.kcal_per_100()),
        fmt::units::kcal(),
        item.unit_text(),
    );
    let mut parts = vec![tf!(
        "{n}{NBSP}{kcal} на 100{NBSP}{unit}",
        "{n}{NBSP}{kcal} per 100{NBSP}{unit}"
    )];
    let macros = short_macros(&item.macros_per_100());
    if with_macros && !macros.is_empty() {
        parts.push(macros);
    }
    parts.push(item.source.word().to_string());
    parts.join(" · ")
}

/// «весь обед» / «whole lunch», before the meal's new total.
fn whole_meal(meal: MealType) -> String {
    let word = meal.word();
    tf!("весь {word}", "whole {word}")
}

impl Render for GramsSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let new = self.of.is_new();
        let Some(s) = self.subject(cx) else {
            return col().child(sheet_header(
                &l,
                screen,
                t!("Строки уже нет", "This line is gone"),
                HeaderEnd::Close(close),
                12.,
            ));
        };
        let g = self.grams.unwrap_or(s.item.grams);
        self.sync_amount(g, window, cx);
        let next = self.next(cx).unwrap_or_else(|| s.item.at(g));
        let unit = s.item.unit_text();
        let sheet_w = f32::from(window.viewport_size().width).min(COLUMN_W) - 32.;

        // The amount itself is the field: «152 г» between the round buttons, wide as its digits.
        let amount = {
            let typed = self.amount.read(cx).value().to_string();
            let shown = if typed.is_empty() {
                "0"
            } else {
                typed.as_str()
            };
            let unit_w = 6. + unit.chars().count() as f32 * 0.62 * UNIT.size * l.text_scale;
            let role = fitted(
                &l,
                NUM_PLATE,
                number_ems(shown),
                Amount::room(window) - unit_w - 6.,
            );
            let r = l.resolve(role);
            let run = TextRun {
                len: shown.len(),
                font: r.font(),
                color: p.ink,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let digits = window
                .text_system()
                .layout_line(shown, r.size, &[run], None)
                .width;
            let field = row()
                .id(ElementId::Name(format!("{screen}-amount").into()))
                .items_baseline()
                .justify_center()
                .gap(px(4.))
                .min_w(px(96.))
                .cursor_text()
                .child(
                    // Room for the caret after the last digit.
                    div().w(digits + px(6.)).child(
                        l.role(Input::new(&self.amount).appearance(false), role)
                            .h(r.line)
                            .px_0()
                            .py_0()
                            .text_right()
                            .text_color(if self.amount_wrong { p.bad_ink } else { p.ink }),
                    ),
                )
                .child(unit_beside(&l, role, unit))
                .child(marks::mark(format!("{screen}-amount")))
                .soft_field(&self.amount, KeyboardKind::Decimal);
            framed(&l, screen, field, me.clone())
        };

        // What it comes to, rolling as the amount changes.
        let total_after = s.rest_kcal + next.kcal_i();
        let result = row()
            .flex_wrap()
            .justify_center()
            .gap_x(px(5.))
            .child(
                row()
                    .items_baseline()
                    .gap(px(5.))
                    .child(Odometer::new(
                        format!("{screen}-kcal-now"),
                        fmt::int(next.kcal_i()),
                        NUM_S,
                        p.ink,
                    ))
                    .child(nowrap(&l, BODY, p.ink2, format!("{},", fmt::units::kcal()))),
            )
            .child(
                row()
                    .items_baseline()
                    .gap(px(5.))
                    .child(nowrap(&l, BODY, p.ink2, whole_meal(s.meal)))
                    .child(Odometer::new(
                        format!("{screen}-meal-now"),
                        fmt::int(total_after),
                        NUM_S,
                        p.ink,
                    )),
            );
        let before = (!new).then(|| {
            let (amount, kcal) = (s.item.amount_text(), fmt::kcal(s.item.kcal_i() as f64));
            tf!("было {amount}, {kcal}", "was {amount}, {kcal}")
        });
        let detail: Vec<String> = [Some(short_macros(&next.macros)), before]
            .into_iter()
            .flatten()
            .filter(|x| !x.is_empty())
            .collect();
        let result = col()
            .items_center()
            .mt(px(6.))
            .child(result)
            .child(text(&l, CAPTION, p.ink3, detail.join(" · ")).text_center());

        let set = |to: Box<dyn Fn(f64) -> f64>| {
            let me = me.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = me.update(cx, |sheet, cx| {
                    let to = to(sheet.grams.unwrap_or(100.));
                    sheet.set(to, cx)
                });
            }
        };
        // Four usual weights in a row; in twos where they do not fit.
        let list = presets(s.item.grams.max(1.));
        let per_row = if sheet_w / list.len().max(1) as f32 >= 62. * l.text_scale {
            list.len().max(1)
        } else {
            2
        };
        let presets = col().gap(px(8.)).children(list.chunks(per_row).map(|part| {
            row().gap(px(6.)).children(part.iter().map(|&v| {
                choice_chip(
                    &l,
                    ElementId::Name(format!("{screen}-preset-{v}").into()),
                    None,
                    &format!("{}{NBSP}{unit}", fmt::number(v)),
                    (g - v).abs() < 0.5,
                    set(Box::new(move |_| v)),
                )
                .flex_1()
                .min_w_0()
                .px(px(2.))
                .whitespace_nowrap()
                .child(marks::mark(format!("{screen}-preset-{v}")))
            }))
        }));
        let mode_me = me.clone();
        // Seldom needed: a line of text, not a control as loud as the weight.
        let by_hand = self.by_hand;
        let mode = row().justify_center().child(
            Btn::new(
                ElementId::Name(format!("{screen}-mode").into()),
                BtnKind::Tertiary,
                BtnSize::S,
            )
            .label(if by_hand {
                t!("Считать по массе", "Count by weight")
            } else {
                t!("Ввести цифры вручную", "Enter the figures by hand")
            })
            .height(44.)
            .nowrap()
            .mark(format!("{screen}-mode"))
            .on_click(move |_, window, cx| {
                let _ = mode_me.update(cx, |s, cx| s.set_mode(!by_hand, window, cx));
            }),
        );
        let label = |s: &str| text(&l, LABEL, p.ink2, s.to_string()).mb(px(6.));
        let cell = |s: &str, f: &Entity<TextField>, mark: &str| {
            col()
                .flex_1()
                .min_w_0()
                .child(label(s))
                .child(marks::marked(format!("{screen}-{mark}"), f.clone()))
        };
        let [protein, fat, carbs, fiber] = fmt::macro_names();
        let f = &self.figures;
        let figures = self.by_hand.then(|| {
            // Three and two: the kcal with protein and fat, then carbs and fibre (fits 320).
            col()
                .mt(px(12.))
                .gap(px(10.))
                .child(
                    row()
                        .items_start()
                        .gap(px(8.))
                        .child(cell(t!("Ккал", "Kcal"), &f.kcal, "kcal"))
                        .child(cell(protein, &f.protein, "protein"))
                        .child(cell(fat, &f.fat, "fat")),
                )
                .child(
                    row()
                        .items_start()
                        .gap(px(8.))
                        .child(cell(carbs, &f.carbs, "carbs"))
                        .child(cell(fiber, &f.fiber, "fiber"))
                        .child(div().flex_1()),
                )
        });
        let (remove, save) = (me.clone(), me.clone());
        let save_btn = Btn::new(
            ElementId::Name(format!("{screen}-save").into()),
            BtnKind::Primary,
            BtnSize::Dock,
        )
        .label(if new {
            t!("Добавить", "Add")
        } else {
            t!("Сохранить", "Save")
        })
        .block()
        .mark(format!("{screen}-save"))
        .on_click(move |_, window, cx| {
            let _ = save.update(cx, |s, cx| s.save(window, cx));
        });
        let remove_btn = (!new).then(|| {
            div().flex().justify_center().mt(px(6.)).child(
                Btn::new(
                    ElementId::Name(format!("{screen}-remove").into()),
                    BtnKind::DangerText,
                    BtnSize::S,
                )
                .label(t!("Убрать из приёма", "Remove from meal"))
                .height(44.)
                .mark(format!("{screen}-remove"))
                .on_click(move |_, _, cx| {
                    let _ = remove.update(cx, |s, cx| s.remove(cx));
                }),
            )
        });
        let naming = self.naming || self.name_now(cx).is_none();
        let header = if naming {
            col()
                .child(sheet_header(
                    &l,
                    screen,
                    if new {
                        t!("Новый продукт", "New item")
                    } else {
                        t!("Позиция", "Item")
                    },
                    HeaderEnd::Close(close),
                    8.,
                ))
                .child(marks::marked(format!("{screen}-name"), self.name.clone()))
                .child(
                    text(&l, CAPTION, p.ink3, per_100_line(&next, true))
                        .px(px(4.))
                        .mt(px(6.)),
                )
        } else {
            // The name is the title; a tap makes it a field.
            let rename = me.clone();
            let title = col()
                .id(ElementId::Name(format!("{screen}-rename").into()))
                .relative()
                .flex_1()
                .min_w_0()
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_label({
                    let name = &next.name;
                    tf!("{name}, изменить название", "{name}, rename")
                })
                .child(
                    row()
                        .items_start()
                        .gap(px(8.))
                        .child(text(&l, H2, p.ink, next.name.clone()))
                        .child(
                            div()
                                .flex_none()
                                .pt(px(4.))
                                .child(icon(Ic::Pencil, 17., p.ink3)),
                        ),
                )
                .child(text(&l, CAPTION, p.ink3, per_100_line(&next, true)))
                .child(marks::mark(format!("{screen}-name")))
                .on_click(move |_, window, cx| {
                    let _ = rename.update(cx, |s, cx| {
                        s.naming = true;
                        s.name.update(cx, |f, cx| f.show(window, cx));
                        cx.notify();
                    });
                });
            row()
                .items_start()
                .gap(px(12.))
                .pt(px(12.))
                .px(px(4.))
                .child(title)
                .child(close_button(&l, screen, close))
        };
        let body = col()
            .child(amount.mt(px(if l.large_text() { 24. } else { 12. })))
            .child(result)
            .when(!self.by_hand, |d| d.child(presets.mt(px(14.))))
            .child(mode.mt(px(if self.by_hand { 14. } else { 6. })))
            .children(figures)
            .children(remove_btn);
        // Why it did not go, right over the button: in view whatever the fields are scrolled to.
        let action = col()
            .pt(px(10.))
            .gap(px(8.))
            .children(
                self.wrong
                    .clone()
                    .map(|e| text(&l, LABEL, p.bad_ink, e).text_center()),
            )
            .child(save_btn);
        pinned_sheet(
            &l,
            "grams-body",
            Some(header.into_any_element()),
            body,
            action,
            window,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};

    #[test]
    fn the_first_wrong_figure_is_found() {
        let ok = Some(1.);
        assert_eq!(wrong_figure([ok; 5]), None);
        assert_eq!(wrong_figure([ok, None, ok, None, ok]), Some(1));
        assert_eq!(wrong_figure([Some(10_001.), None, ok, ok, ok]), Some(0));
        assert_eq!(wrong_figure([ok, ok, ok, ok, Some(501.)]), Some(4));
    }

    #[test]
    fn the_caption_names_the_figures_per_100_g_and_their_source() {
        with_locale(Locale::Ru, || {
            let t = MealItem::new("Индейка запечённая", 50., 72., Macros::new(13., 2., 0., 0.));
            assert_eq!(
                per_100_line(&t, true),
                "144\u{00A0}ккал на 100\u{00A0}г · Б\u{00A0}26 · Ж\u{00A0}4 · оценка ИИ"
            );
            assert_eq!(
                per_100_line(&t, false),
                "144\u{00A0}ккал на 100\u{00A0}г · оценка ИИ",
                "no macros when they are not known"
            );
            assert_eq!(whole_meal(MealType::Lunch), "весь обед");
            assert_eq!(whole_meal(MealType::Snack), "весь перекус");
            assert_eq!(
                figures_words(&t.at(100.)),
                "100\u{00A0}г, 144\u{00A0}ккал, Б 26, Ж 4, У 0"
            );
        })
    }

    #[test]
    fn the_caption_in_english() {
        with_locale(Locale::En, || {
            let t = MealItem::new("Roast turkey", 50., 72., Macros::new(13., 2., 0., 0.));
            assert_eq!(
                per_100_line(&t, true),
                "144\u{00A0}kcal per 100\u{00A0}g · P\u{00A0}26 · F\u{00A0}4 · AI estimate"
            );
            assert_eq!(whole_meal(MealType::Dinner), "whole dinner");
            assert_eq!(parse("12,5"), Some(12.5));
            assert_eq!(parse(""), Some(0.));
            assert_eq!(parse("x"), None);
        })
    }
}
