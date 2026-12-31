//! The purchase log of S29 and S30: receipts of the last 30 days (`ListReceipts`), fixes by text or line by line,
//! deletion. The core fills it ([`ReceiptsStore::set_receipts`], [`ReceiptsStore::set_receipt`]) and answers
//! fixes with [`ReceiptsStore::fixed`].

use std::{collections::HashSet, rc::Rc};

use gpui::{App, Context, Entity};

use super::model::{LineSource, Per100g, Receipt};
use crate::{
    design::TOAST_INFO,
    fmt,
    icons::Ic,
    stores::{Backend, Intent, Per100, Toasts},
};

/// A structured fix of one line (S30's line sheet).
#[derive(Clone, Debug, PartialEq)]
pub struct LineEdit {
    /// None: the name stays.
    pub name: Option<String>,
    pub not_food: bool,
    pub per_100g: Option<Per100g>,
}

pub struct ReceiptsStore {
    receipts: Vec<Receipt>,
    /// The list was asked for and has not come yet.
    pub loading: bool,
    /// Receipts whose every line is shown («Все 23 позиции»).
    expanded: HashSet<i64>,
    /// A fix by text is on its way.
    pub fixing: bool,
    backend: Rc<dyn Backend>,
    toasts: Entity<Toasts>,
}

impl ReceiptsStore {
    pub fn new(backend: Rc<dyn Backend>, toasts: Entity<Toasts>) -> Self {
        Self {
            receipts: vec![],
            loading: false,
            expanded: HashSet::new(),
            fixing: false,
            backend,
            toasts,
        }
    }

    /// Newest first.
    pub fn receipts(&self) -> &[Receipt] {
        &self.receipts
    }

    pub fn receipt(&self, id: i64) -> Option<&Receipt> {
        self.receipts.iter().find(|r| r.id == id)
    }

    pub fn set_receipts(&mut self, mut receipts: Vec<Receipt>, cx: &mut Context<Self>) {
        receipts.sort_by_key(|r| std::cmp::Reverse((r.day, r.at)));
        self.receipts = receipts;
        self.loading = false;
        cx.notify();
    }

    pub fn set_receipt(&mut self, r: Receipt, cx: &mut Context<Self>) {
        match self.receipts.iter_mut().find(|x| x.id == r.id) {
            Some(x) => *x = r,
            None => self.receipts.push(r),
        }
        self.receipts
            .sort_by_key(|r| std::cmp::Reverse((r.day, r.at)));
        cx.notify();
    }

    /// S29 opened: `ListReceipts` when nothing is here yet.
    pub fn request(&mut self, cx: &mut Context<Self>) {
        if self.receipts.is_empty() && !self.loading {
            self.loading = true;
            cx.notify();
            self.backend.send(Intent::LoadReceipts, cx);
        }
    }

    pub fn expanded(&self, id: i64) -> bool {
        self.expanded.contains(&id)
    }

    pub fn toggle_expanded(&mut self, id: i64, cx: &mut Context<Self>) {
        if !self.expanded.remove(&id) {
            self.expanded.insert(id);
        }
        cx.notify();
    }

    /// «Что не так? …»: `FixReceiptsByText` over `ids` (S30: its receipt; S29: all of them).
    pub fn fix_by_text(&mut self, ids: Vec<i64>, text: String, cx: &mut Context<Self>) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.fixing = true;
        cx.notify();
        self.backend
            .send(Intent::FixReceiptsByText { ids, text }, cx);
    }

    /// The core's answer to a fix by text: the lines it changed are in the receipts already; `message` is the
    /// server's sentence («Поправил 1 строку: …», or why nothing changed).
    pub fn fixed(&mut self, message: &str, cx: &mut Context<Self>) {
        self.fixing = false;
        cx.notify();
        let text = message.to_string();
        self.toasts.update(cx, |t, cx| {
            t.show(Ic::Check, text, None, Some(TOAST_INFO), false, cx);
        });
    }

    /// The line sheet's «Сохранить»: shows at once, `EditReceiptItem` goes out.
    pub fn edit_line(&mut self, id: i64, no: i32, edit: LineEdit, cx: &mut Context<Self>) {
        let Some(line) = self
            .receipts
            .iter_mut()
            .find(|r| r.id == id)
            .and_then(|r| r.lines.iter_mut().find(|l| l.no == no))
        else {
            return;
        };
        if let Some(n) = edit.name.as_ref().filter(|n| **n != line.name) {
            if line.was.is_none() {
                line.was = Some(line.name.clone());
            }
            line.name = n.clone();
        }
        line.not_food = edit.not_food;
        if edit.per_100g.is_some() {
            line.per_100g = edit.per_100g;
        }
        line.source = LineSource::User;
        cx.notify();
        self.backend.send(
            Intent::EditReceiptItem {
                id,
                line: no,
                name: edit.name,
                not_food: edit.not_food,
                per_100g: edit.per_100g.map(|p| Per100 {
                    kcal: p.kcal,
                    protein: p.protein,
                    fat: p.fat,
                    carbs: p.carbs,
                }),
            },
            cx,
        );
    }

    /// The dialog's «Удалить чек»: `DeleteReceipt`; «Чек удалён — 23 позиции из журнала покупок».
    pub fn delete(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(i) = self.receipts.iter().position(|r| r.id == id) else {
            return;
        };
        let r = self.receipts.remove(i);
        self.expanded.remove(&id);
        cx.notify();
        self.backend.send(Intent::DeleteReceipt { id }, cx);
        let items = fmt::count(r.positions as i64, fmt::words::ITEMS);
        let text = tf!(
            "Чек удалён — {items} из журнала покупок",
            "Receipt deleted: {items} gone from the purchase log"
        );
        self.toasts.update(cx, |t, cx| {
            t.show(Ic::Trash, text, None, Some(TOAST_INFO), false, cx);
        });
    }

    pub fn send(&mut self, intent: Intent, cx: &mut App) {
        self.backend.send(intent, cx);
    }
}
