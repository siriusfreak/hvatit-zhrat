//! The meals the person opens (S21) and edits (S22), keyed by the meal id of «Сегодня» and the day screens.
//! The core fills it from `GetMeal` / `ConfirmDraft`; edits go out as [`Intent`]s and show at once.
//!
//! Deleting a meal has an undo window (DESIGN.md S21: re-creating is not in the API): the row leaves «Сегодня»
//! while its toast is on screen (6 s; a toast queued behind another starts its window when it shows) and
//! `DeleteMeal` goes out when the toast ends, unless «Вернуть» brings it back. Each deletion has its own window;
//! [`MealsStore::flush`] sends them all when the app goes to the background. A `GetMeal` that failed leaves S21
//! with the reason and «Повторить» ([`MealsStore::load_failed`], [`MealsStore::retry`]) instead of a skeleton.

use std::{collections::HashMap, rc::Rc};

use gpui::{App, Context, Entity};
use jiff::civil::Date;

use super::model::{Meal, MealItem};
use crate::{
    design::{TOAST_INFO, UNDO_ONE},
    fmt::{self, Clock},
    icons::Ic,
    model::day::MealRow,
    stores::{Backend, Intent, LoadError, ToastAction, Toasts, TodayStore},
};

struct HeldDelete {
    id: i64,
    /// The row of «Сегодня» and its place, put back by «Вернуть».
    row: Option<(usize, MealRow)>,
    /// The undo toast: the window is the time it is on screen.
    toast: u64,
}

/// S42 «Добавить продукт»: the query and what the server found for it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FoodSearch {
    pub query: String,
    /// The newest search asked; an older answer is dropped.
    pub seq: u64,
    pub foods: Vec<super::model::Food>,
    pub loading: bool,
    /// The search failed (the reason); the sheet still offers «Ввести вручную».
    pub error: Option<String>,
    /// The server has no search (older than ADR-0004): only «Ввести вручную».
    pub unavailable: bool,
}

pub struct MealsStore {
    meals: Vec<Meal>,
    /// S42's search.
    pub foods: FoodSearch,
    /// The item S22 «Новый продукт» starts from (picked in S42, or a name typed there).
    pub new_item: Option<super::model::MealItem>,
    /// The item sheet opens «вручную» for this (the gallery's S22b).
    pub open_by_hand: Option<super::grams::GramsOf>,
    /// The weight the grams sheet is at, for (what it edits): it survives the sheet being built again.
    pub choosing: Option<(super::grams::GramsOf, f64)>,
    /// `EditMealWithText` in flight or answered: meal id → its EDIT draft (when it is known).
    edits: HashMap<i64, Option<i64>>,
    loading: Vec<i64>,
    /// `GetMeal` failed: S21 says why, with «Повторить».
    failed: HashMap<i64, LoadError>,
    held: Vec<HeldDelete>,
    /// S21's «…» offers «Разбить на дни». The server splits only drafts (`SetDraftSplit` refuses an EDIT draft:
    /// «Сохранённый приём на дни не разбивается»), so the live app turns it off; the board shows it.
    pub can_split: bool,
    backend: Rc<dyn Backend>,
    toasts: Entity<Toasts>,
}

impl MealsStore {
    pub fn new(backend: Rc<dyn Backend>, toasts: Entity<Toasts>) -> Self {
        Self {
            meals: vec![],
            foods: FoodSearch::default(),
            new_item: None,
            open_by_hand: None,
            choosing: None,
            edits: HashMap::new(),
            loading: vec![],
            failed: HashMap::new(),
            held: vec![],
            can_split: true,
            backend,
            toasts,
        }
    }

    pub fn meal(&self, id: i64) -> Option<&Meal> {
        self.meals.iter().find(|m| m.id == id)
    }

    /// The meal is in its undo window of deletion.
    pub fn deleting(&self, id: i64) -> bool {
        self.held.iter().any(|h| h.id == id)
    }

    /// The meals in their undo window of deletion: a fresh «Сегодня» leaves them out until it ends.
    pub fn held_deletions(&self) -> Vec<i64> {
        self.held.iter().map(|h| h.id).collect()
    }

    /// Why meal `id` could not be read (S21).
    pub fn failure(&self, id: i64) -> Option<&LoadError> {
        self.failed.get(&id)
    }

    pub fn loading(&self, id: i64) -> bool {
        self.loading.contains(&id)
    }

    /// The core's copy of a meal (`GetMeal`, `UpdateMeal`, a confirmed draft).
    pub fn set_meal(&mut self, meal: Meal, cx: &mut Context<Self>) {
        self.loading.retain(|i| *i != meal.id);
        self.failed.remove(&meal.id);
        match self.meals.iter_mut().find(|m| m.id == meal.id) {
            Some(m) => *m = meal,
            None => self.meals.push(meal),
        }
        cx.notify();
    }

    pub fn set_meals(&mut self, meals: Vec<Meal>, cx: &mut Context<Self>) {
        self.meals = meals;
        self.choosing = None;
        self.loading.clear();
        self.failed.clear();
        self.edits.clear();
        self.held.clear();
        cx.notify();
    }

    /// A meal opened before its data is here: `GetMeal`, once (after a failure only by [`MealsStore::retry`]).
    pub fn request(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.meal(id).is_none() && !self.loading.contains(&id) && !self.failed.contains_key(&id)
        {
            self.loading.push(id);
            self.backend.send(Intent::LoadMeal { id }, cx);
        }
    }

    /// `GetMeal` failed: S21 shows `error` with «Повторить».
    pub fn load_failed(&mut self, id: i64, error: LoadError, cx: &mut Context<Self>) {
        self.loading.retain(|i| *i != id);
        self.failed.insert(id, error);
        cx.notify();
    }

    /// S21's «Повторить» (also: the network is back).
    pub fn retry(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.failed.remove(&id).is_some() {
            cx.notify();
        }
        self.request(id, cx);
    }

    /// Every failed `GetMeal` is asked again (the network is back).
    pub fn retry_all(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<i64> = self.failed.keys().copied().collect();
        for id in ids {
            self.retry(id, cx);
        }
    }

    fn update_items(&mut self, next: Meal, cx: &mut Context<Self>) {
        let items = next
            .items
            .iter()
            .map(|i| (i.name.clone(), i.grams))
            .collect();
        let id = next.id;
        self.set_meal(next, cx);
        self.backend.send(Intent::UpdateMealItems { id, items }, cx);
    }

    /// S22 «Сохранить»: item `index` weighs `grams` now.
    pub fn save_grams(&mut self, id: i64, index: usize, grams: f64, cx: &mut Context<Self>) {
        let Some(m) = self.meal(id).cloned() else {
            return;
        };
        if m.items.get(index).is_some_and(|i| i.grams != grams) {
            self.update_items(m.with_grams(index, grams), cx);
        }
    }

    /// S22 «Сохранить» with the whole item (a new name, kcal or macros typed by hand).
    pub fn save_item(&mut self, id: i64, index: usize, item: MealItem, cx: &mut Context<Self>) {
        let Some(m) = self.meal(id).cloned() else {
            return;
        };
        if m.items.get(index).is_some_and(|i| *i != item) {
            self.update_items(m.with_item(index, item), cx);
        }
    }

    /// S22 «Добавить» (from S42): a new item of the saved meal.
    pub fn add_item(&mut self, id: i64, item: MealItem, cx: &mut Context<Self>) {
        let Some(m) = self.meal(id).cloned() else {
            return;
        };
        let name = item.name.to_lowercase();
        let next = m.with_new(item);
        let kcal = next.kcal();
        self.set_meal(next, cx);
        self.backend.send(Intent::AddMealItem { id }, cx);
        self.toasts.update(cx, |t, cx| {
            t.show(
                Ic::Check,
                tf!(
                    "Добавил: {name} · {}",
                    "Added: {name} · {}",
                    fmt::kcal(kcal as f64)
                ),
                None,
                Some(TOAST_INFO),
                false,
                cx,
            );
        });
    }

    /// S42: a search for `query` (empty: the frequent ones).
    pub fn search_foods(&mut self, query: &str, cx: &mut Context<Self>) {
        self.foods.seq += 1;
        self.foods.query = query.to_string();
        self.foods.loading = !self.foods.unavailable;
        self.foods.error = None;
        cx.notify();
        let seq = self.foods.seq;
        self.backend.send(
            Intent::SearchFoods {
                query: query.to_string(),
                seq,
            },
            cx,
        );
    }

    /// The answer to search `seq`: the products, or why not (None: the server has no search).
    pub fn set_foods(
        &mut self,
        seq: u64,
        res: Result<Vec<super::model::Food>, Option<String>>,
        cx: &mut Context<Self>,
    ) {
        if seq != self.foods.seq {
            return;
        }
        self.foods.loading = false;
        match res {
            Ok(f) => self.foods.foods = f,
            Err(None) => {
                self.foods.unavailable = true;
                self.foods.foods.clear();
            }
            Err(Some(e)) => {
                self.foods.error = Some(e);
                self.foods.foods.clear();
            }
        }
        cx.notify();
    }

    /// S22 «Убрать из приёма». The last item cannot go: the meal itself is deleted then.
    pub fn remove_item(
        &mut self,
        id: i64,
        index: usize,
        today: &Entity<TodayStore>,
        cx: &mut Context<Self>,
    ) {
        let Some(m) = self.meal(id).cloned() else {
            return;
        };
        if m.items.len() <= 1 {
            self.delete(id, today, cx);
            return;
        }
        let name = m
            .items
            .get(index)
            .map(|i| i.name.clone())
            .unwrap_or_default();
        self.update_items(m.without(index), cx);
        self.toasts.update(cx, |t, cx| {
            t.show(
                Ic::Trash,
                {
                    let name = name.to_lowercase();
                    tf!("Убрал из приёма: {name}", "Removed from the meal: {name}")
                },
                None,
                Some(TOAST_INFO),
                false,
                cx,
            );
        });
    }

    /// The composer: `EditMealWithText`; an EDIT draft comes back.
    pub fn edit_with_text(&mut self, id: i64, text: String, cx: &mut Context<Self>) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.edits.insert(id, None);
        cx.notify();
        self.backend.send(Intent::EditMealWithText { id, text }, cx);
    }

    /// The EDIT draft of meal `id`, once the core has it (`EditMealWithTextResponse.draft`).
    pub fn set_edit_draft(&mut self, id: i64, draft: Option<i64>, cx: &mut Context<Self>) {
        match draft {
            Some(d) => {
                self.edits.insert(id, Some(d));
            }
            None => {
                self.edits.remove(&id);
            }
        }
        cx.notify();
    }

    /// An edit of meal `id` is on its way (None) or waits as draft `Some(id)`.
    pub fn edit_draft(&self, id: i64) -> Option<Option<i64>> {
        self.edits.get(&id).copied()
    }

    /// «Изменить время»: `UpdateMeal(eaten_at)`.
    pub fn set_time(&mut self, id: i64, day: Date, at: Clock, cx: &mut Context<Self>) {
        if let Some(m) = self.meals.iter_mut().find(|m| m.id == id) {
            m.day = day;
            m.at = at;
        }
        cx.notify();
        self.backend
            .send(Intent::UpdateMealTime { id, day, at }, cx);
    }

    /// «Разбить на дни»: the core makes an EDIT draft split over `days`; it waits in «Нашлось».
    pub fn split(&mut self, id: i64, days: u32, cx: &mut Context<Self>) {
        let word = self
            .meal(id)
            .map(|m| m.meal.word())
            .unwrap_or(t!("приём", "the meal"));
        self.backend.send(Intent::SplitMeal { id, days }, cx);
        let span = fmt::count(days as i64, fmt::words::DAYS);
        let text = tf!(
            "Разложу {word} на {span} — черновик появится в «Нашлось»",
            "I'll spread {word} over {span} — the draft will show up in Found"
        );
        self.toasts.update(cx, |t, cx| {
            t.show(Ic::Check, text, None, Some(TOAST_INFO), false, cx);
        });
    }

    /// «Удалить приём»: the row leaves «Сегодня» at once; `DeleteMeal` goes out when the toast ends.
    pub fn delete(&mut self, id: i64, today: &Entity<TodayStore>, cx: &mut Context<Self>) {
        let Some(m) = self.meal(id).cloned() else {
            return;
        };
        if self.deleting(id) {
            return;
        }
        let row = today.update(cx, |t, cx| {
            let i = t.day.meals.iter().position(|r| r.id == id)?;
            let row = t.day.meals.remove(i);
            t.day.plate.eaten = (t.day.plate.eaten - row.kcal).max(0);
            cx.notify();
            Some((i, row))
        });
        let toast = self.toasts.update(cx, |t, _| t.reserve());
        self.held.push(HeldDelete { id, row, toast });
        cx.notify();
        let this = cx.entity().downgrade();
        let undo = this.clone();
        let today = today.downgrade();
        let act = ToastAction {
            label: t!("Вернуть", "Undo").into(),
            run: Rc::new(move |_, cx| {
                let today = today.clone();
                let _ = undo.update(cx, |s, cx| s.undo_delete(id, &today, cx));
            }),
        };
        let (word, kcal) = (m.meal.word(), fmt::kcal(m.kcal() as f64));
        let text = tf!("Удалил {word} · {kcal}", "Deleted {word} · {kcal}");
        self.toasts.update(cx, |t, cx| {
            t.on_end(toast, move |cx| {
                let _ = this.update(cx, |s, cx| s.commit_delete(id, cx));
            });
            t.show_as(toast, Ic::Trash, text, Some(act), Some(UNDO_ONE), true, cx)
        });
    }

    /// «Вернуть»: the row comes back to «Сегодня», nothing was sent; the toast goes.
    fn undo_delete(
        &mut self,
        id: i64,
        today: &gpui::WeakEntity<TodayStore>,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.held.iter().position(|h| h.id == id) else {
            return;
        };
        let h = self.held.remove(i);
        if let Some((i, row)) = h.row {
            let _ = today.update(cx, |t, cx| {
                // A fresh «Сегодня» may have brought it back meanwhile: never twice, never counted twice.
                if t.day.meals.iter().any(|r| r.id == row.id) {
                    return;
                }
                t.day.plate.eaten += row.kcal;
                let i = i.min(t.day.meals.len());
                t.day.meals.insert(i, row);
                cx.notify();
            });
        }
        cx.notify();
        self.toasts.update(cx, |t, cx| t.dismiss(h.toast, cx));
    }

    /// Sends the deletion of meal `id` waiting in its window: its toast ended, or [`MealsStore::flush`].
    fn commit_delete(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(i) = self.held.iter().position(|h| h.id == id) else {
            return;
        };
        let h = self.held.remove(i);
        // The day is read before the meal leaves the list: the history refreshes it after the deletion.
        let day = self.meal(h.id).map(|m| m.day);
        self.meals.retain(|m| m.id != h.id);
        self.edits.remove(&h.id);
        self.backend.send(Intent::DeleteMeal { id: h.id, day }, cx);
        cx.notify();
        // Sent before its toast ended: «Вернуть» has nothing left to bring back.
        self.toasts.update(cx, |t, cx| t.dismiss(h.toast, cx));
    }

    /// Sends every deletion still in its window and takes their toasts away (the app goes to the background).
    pub fn flush(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<i64> = self.held.iter().map(|h| h.id).collect();
        for id in ids {
            self.commit_delete(id, cx);
        }
    }

    pub fn send(&mut self, intent: Intent, cx: &mut App) {
        self.backend.send(intent, cx);
    }
}
