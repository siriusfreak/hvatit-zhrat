//! S42 · Добавить продукт — a sheet over S16 (a draft) and S21 (a meal) (ADR-0004 §6).
//!
//! `H2` «Добавить продукт» and the close button; the search field with the focus («Что добавить? Творог, хлеб…»);
//! without a query «Часто» (`SearchFoods("")`: the person's most used items); rows 56: the source's icon 16
//! (`history` — your meals, `receipt` — a purchase, `globe` — Open Food Facts), the name in `BODY_M`, «150 г · 180
//! ккал · REWE, 22 дек» in `CAPTION` `ink3`. The search waits 300 ms after the last key. The last row is «Ввести
//! вручную: «творог»». A product opens S22 «Новый продукт» at its usual portion; «Ввести вручную» opens it with the
//! name and empty figures. A server without the search offers «Ввести вручную» only.

use std::{rc::Rc, time::Duration};

use gpui::{
    AppContext as _, Context, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription,
    Task, Window, div, prelude::FluentBuilder as _, px,
};
use hz_core::platform::KeyboardKind;

use super::model::{Food, FoodSource, ItemSource, MealItem};
use crate::{
    components::{
        Action, col,
        field::{FieldEvent, TextField},
        row, text,
    },
    design::{BODY_M, CAPTION, LABEL, Look, look},
    icons::{Ic, icon},
    marks,
    model::Macros,
    screens::capture::parts::{HeaderEnd, screen_of, sheet_header},
    shell::{
        Env,
        routes::{Sheet, SheetTarget},
    },
};

/// The wait after the last key before the search goes out.
const DEBOUNCE: Duration = Duration::from_millis(300);

pub struct FoodSheet {
    env: Env,
    target: SheetTarget,
    query: Entity<TextField>,
    _debounce: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl FoodSheet {
    pub fn new(env: Env, target: SheetTarget, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| {
            TextField::new(
                t!(
                    "Что добавить? Творог, хлеб…",
                    "What to add? Cottage cheese, bread…"
                ),
                KeyboardKind::Default,
                window,
                cx,
            )
            .with_height(48.)
        });
        let subs = vec![
            cx.observe(&env.stores.meals, |_, _, cx| cx.notify()),
            cx.subscribe(&query, |this, _, ev: &FieldEvent, cx| match ev {
                FieldEvent::Changed(q) => this.typed(q.clone(), cx),
                FieldEvent::Submit(q) => this.search(q, cx),
            }),
        ];
        // The frequent ones first; the field takes the focus.
        env.stores.meals.update(cx, |m, cx| m.search_foods("", cx));
        let input = query.read(cx).input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |i, cx| i.focus(window, cx));
        });
        Self {
            env,
            target,
            query,
            _debounce: None,
            _subs: subs,
        }
    }

    fn typed(&mut self, q: String, cx: &mut Context<Self>) {
        self._debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let _ = this.update(cx, |s, cx| s.search(&q, cx));
        }));
    }

    fn search(&mut self, q: &str, cx: &mut Context<Self>) {
        let q = q.trim().to_string();
        if self.env.stores.meals.read(cx).foods.query == q {
            return;
        }
        self.env
            .stores
            .meals
            .update(cx, |m, cx| m.search_foods(&q, cx));
    }

    /// S22 «Новый продукт» with this item.
    fn open_item(&self, item: MealItem, cx: &mut gpui::App) {
        let target = self.target;
        self.env.stores.meals.update(cx, |m, _| {
            m.new_item = Some(item);
            m.choosing = None;
        });
        self.env
            .nav
            .update(cx, |n, cx| n.open_sheet(Sheet::NewItem { target }, cx));
    }
}

/// The item «Ввести вручную: «творог»» starts with: the name, 100 g, the figures to type.
pub fn typed_item(name: &str) -> MealItem {
    MealItem {
        name: crate::fmt::capitalize(name.trim()),
        grams: 100.,
        unit: crate::fmt::units::g(),
        kcal: 0.,
        macros: Macros::default(),
        source: ItemSource::User,
        footnote: false,
    }
}

fn source_icon(s: FoodSource) -> (Ic, &'static str) {
    match s {
        FoodSource::History => (Ic::History, t!("из твоих приёмов", "from your meals")),
        FoodSource::Purchase => (Ic::Receipt, t!("из чека", "from a receipt")),
        FoodSource::OpenFoodFacts => (Ic::Globe, "Open Food Facts"),
    }
}

fn food_row(l: &Look, i: usize, f: &Food, on: Action) -> gpui::Stateful<gpui::Div> {
    let p = l.p;
    let (ic, word) = source_icon(f.source);
    row()
        .id(ElementId::Name(format!("S42-food-{i}").into()))
        .relative()
        .min_h(px(56.))
        .px(px(4.))
        .gap(px(12.))
        .when(i > 0, |d| d.border_t_1().border_color(p.line))
        .cursor_pointer()
        .role(Role::Button)
        .aria_label(format!("{}, {}, {word}", f.name, f.line()))
        .child(div().flex_none().child(icon(ic, 16., p.ink3)))
        .child(
            col()
                .flex_1()
                .min_w_0()
                .py(px(8.))
                .child(
                    text(l, BODY_M, p.ink, f.name.clone())
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis(),
                )
                .child(
                    text(l, CAPTION, p.ink3, f.line())
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis(),
                ),
        )
        .child(icon(Ic::ChevronRight, 16., p.ink3))
        .child(marks::mark(format!("S42-food-{i}")))
        .on_click(move |_, w, cx| on(w, cx))
}

impl Render for FoodSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let me = cx.entity().downgrade();
        let nav = self.env.nav.clone();
        let close: Action = Rc::new(move |_, cx| nav.update(cx, |n, cx| n.close_sheet(cx)));
        let search = self.env.stores.meals.read(cx).foods.clone();
        let typed = self.query.read(cx).value(cx).trim().to_string();
        let mut list = col();
        let heading = if typed.is_empty() {
            t!("Часто", "Frequent")
        } else {
            t!("Нашлось", "Found")
        };
        let status = if search.unavailable {
            Some(
                t!(
                    "Поиск продуктов на этом сервере пока недоступен — введи вручную.",
                    "This server can't search products yet — enter it by hand."
                )
                .to_string(),
            )
        } else if search.loading && search.foods.is_empty() {
            Some(t!("Ищу…", "Searching…").to_string())
        } else if let Some(e) = &search.error {
            Some(e.clone())
        } else if search.foods.is_empty() && !typed.is_empty() {
            Some(t!("Ничего не нашёл.", "Nothing found.").to_string())
        } else if search.foods.is_empty() {
            Some(
                t!(
                    "Здесь появится то, что ты ешь чаще всего.",
                    "What you eat most often will show up here."
                )
                .to_string(),
            )
        } else {
            None
        };
        for (i, f) in search.foods.iter().enumerate() {
            let me = me.clone();
            let item = f.item();
            list = list.child(food_row(
                &l,
                i,
                f,
                Rc::new(move |_, cx| {
                    let item = item.clone();
                    let _ = me.update(cx, |s, cx| s.open_item(item, cx));
                }),
            ));
        }
        let manual_label = if typed.is_empty() {
            t!("Ввести вручную", "Enter by hand").to_string()
        } else {
            tf!("Ввести вручную: «{typed}»", "Enter by hand: “{typed}”")
        };
        let manual_me = me.clone();
        let manual = row()
            .id("S42-manual")
            .relative()
            .min_h(px(52.))
            .mt(px(4.))
            .px(px(4.))
            .gap(px(12.))
            .border_t_1()
            .border_color(p.line)
            .cursor_pointer()
            .role(Role::Button)
            .aria_label(manual_label.clone())
            .child(icon(Ic::Pencil, 16., p.accent_ink))
            .child(
                text(&l, LABEL, p.accent_ink, manual_label)
                    .flex_1()
                    .min_w_0()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis(),
            )
            .child(marks::mark("S42-manual"))
            .on_click(move |_, _, cx| {
                let _ = manual_me.update(cx, |s, cx| {
                    let name = s.query.read(cx).value(cx);
                    s.open_item(typed_item(&name), cx)
                });
            });
        let screen = screen_of(self.target);
        col()
            .child(sheet_header(
                &l,
                &format!("{screen}-food"),
                t!("Добавить продукт", "Add food"),
                HeaderEnd::Close(close),
                10.,
            ))
            .child(
                div()
                    .relative()
                    .child(self.query.clone())
                    .child(marks::mark("S42-query")),
            )
            .child(
                crate::components::section_title(&l, heading)
                    .mt(px(14.))
                    .mb(px(4.))
                    .px(px(4.)),
            )
            .child(list)
            .children(status.map(|s| text(&l, CAPTION, p.ink3, s).px(px(4.)).py(px(8.))))
            .child(manual)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};

    #[test]
    fn a_product_is_offered_at_its_usual_portion() {
        with_locale(Locale::Ru, || {
            let f = Food {
                name: "Творог 5%".into(),
                brand: String::new(),
                kcal_100: 121.,
                macros_100: Macros::new(17., 5., 3., 0.),
                grams: 150.,
                source: FoodSource::History,
                detail: "5 раз · последний 150 г".into(),
            };
            let it = f.item();
            assert_eq!(it.grams, 150.);
            assert!((it.kcal - 181.5).abs() < 1e-9);
            assert_eq!(
                f.line(),
                "150\u{00A0}г · 182\u{00A0}ккал · 5 раз · последний 150 г"
            );
            let typed = typed_item("  гречка ");
            assert_eq!(typed.name, "Гречка");
            assert_eq!(typed.kcal, 0.);
        });
    }
}
