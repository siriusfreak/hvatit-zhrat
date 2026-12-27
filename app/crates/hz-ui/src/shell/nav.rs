//! Navigation state (DESIGN.md §2): the selected tab, a stack of pushed screens over it, one sheet over all of
//! that. The gate of the session (login, access, consent) overrides everything.

use gpui::{Context, EventEmitter};

use super::routes::{Route, Sheet, Tab};
use crate::stores::Gate;

/// Emitted when the visible route changes: held undo actions are flushed on navigation away (§9.12).
#[derive(Clone, Debug, PartialEq)]
pub struct Navigated {
    pub from: Route,
    pub to: Route,
}

pub struct Nav {
    tab: Tab,
    stack: Vec<Route>,
    sheet: Option<Sheet>,
}

impl EventEmitter<Navigated> for Nav {}

impl Default for Nav {
    fn default() -> Self {
        Self::new(Tab::Today)
    }
}

impl Nav {
    pub fn new(tab: Tab) -> Self {
        Self {
            tab,
            stack: vec![],
            sheet: None,
        }
    }

    pub fn tab(&self) -> Tab {
        self.tab
    }

    pub fn sheet(&self) -> Option<&Sheet> {
        self.sheet.as_ref()
    }

    pub fn stack(&self) -> &[Route] {
        &self.stack
    }

    /// The screen under `route` in the stack, which «‹ back» returns to: the tab's root under the first pushed
    /// screen. None when `route` is not pushed.
    pub fn parent_of(&self, route: &Route) -> Option<Route> {
        let i = self.stack.iter().rposition(|r| r == route)?;
        Some(match i {
            0 => self.tab.root(),
            i => self.stack[i - 1].clone(),
        })
    }

    /// Whether `route` is pushed over another pushed screen (not straight over a tab root).
    pub fn pushed_over_another(&self, route: &Route) -> bool {
        matches!(self.stack.iter().rposition(|r| r == route), Some(i) if i > 0)
    }

    /// The «‹ <parent>» of a pushed screen: the name of the screen it returns to (S30 opened from a receipt card
    /// in «Нашлось» says «‹ Нашлось», from S29 «‹ Чеки»); the route's usual parent when it is not on the stack.
    pub fn back_label(&self, route: &Route) -> &'static str {
        self.parent_of(route)
            .map(|p| p.short_title())
            .unwrap_or_else(|| route.back_label())
    }

    /// What is on screen for a session in `gate`.
    pub fn current(&self, gate: Gate) -> Route {
        match gate {
            Gate::Restoring => Route::Splash,
            Gate::SignedOut => Route::Login,
            Gate::Pending => self
                .stack
                .last()
                .filter(|r| matches!(r, Route::Telegram { .. }))
                .cloned()
                .unwrap_or(Route::AccessPending),
            Gate::Blocked => Route::AccessBlocked,
            Gate::Consent => Route::Consent,
            Gate::Ready => self
                .stack
                .last()
                .cloned()
                .unwrap_or_else(|| self.tab.root()),
        }
    }

    fn changed(&mut self, before: Route, cx: &mut Context<Self>) {
        let now = self
            .stack
            .last()
            .cloned()
            .unwrap_or_else(|| self.tab.root());
        if now != before {
            cx.emit(Navigated {
                from: before,
                to: now,
            });
        }
        cx.notify();
    }

    fn top(&self) -> Route {
        self.stack
            .last()
            .cloned()
            .unwrap_or_else(|| self.tab.root())
    }

    /// A tab: its root, the stack cleared. Tapping the active tab also returns to its root.
    pub fn select(&mut self, tab: Tab, cx: &mut Context<Self>) {
        let before = self.top();
        self.tab = tab;
        self.stack.clear();
        self.sheet = None;
        self.changed(before, cx);
    }

    /// Pushes a second-level screen over the tab bar.
    pub fn push(&mut self, route: Route, cx: &mut Context<Self>) {
        let before = self.top();
        if let Some(tab) = route.tab() {
            self.tab = tab;
            self.stack.clear();
        } else if self.stack.last() != Some(&route) {
            self.stack.push(route);
        }
        self.sheet = None;
        self.changed(before, cx);
    }

    /// Back (top bar, iOS edge swipe, Android back): closes the sheet first, then pops. False at a tab root.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        if self.sheet.take().is_some() {
            cx.notify();
            return true;
        }
        let before = self.top();
        if self.stack.pop().is_some() {
            self.changed(before, cx);
            return true;
        }
        false
    }

    pub fn open_sheet(&mut self, sheet: Sheet, cx: &mut Context<Self>) {
        self.sheet = Some(sheet);
        cx.notify();
    }

    pub fn close_sheet(&mut self, cx: &mut Context<Self>) {
        if self.sheet.take().is_some() {
            cx.notify();
        }
    }

    /// Replaces the whole state (deep links, the gallery).
    pub fn reset(
        &mut self,
        tab: Tab,
        stack: Vec<Route>,
        sheet: Option<Sheet>,
        cx: &mut Context<Self>,
    ) {
        let before = self.top();
        self.tab = tab;
        self.stack = stack;
        self.sheet = sheet;
        self.changed(before, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gate_overrides_the_stack() {
        let mut n = Nav::new(Tab::Inbox);
        n.stack.push(Route::Draft { id: 1 });
        assert_eq!(n.current(Gate::Ready), Route::Draft { id: 1 });
        assert_eq!(n.current(Gate::SignedOut), Route::Login);
        assert_eq!(n.current(Gate::Restoring), Route::Splash);
        assert_eq!(n.current(Gate::Pending), Route::AccessPending);
        n.stack.push(Route::Telegram { code: None });
        assert_eq!(n.current(Gate::Pending), Route::Telegram { code: None });
        n.stack.clear();
        assert_eq!(n.current(Gate::Ready), Route::Inbox);
    }

    #[test]
    fn the_back_label_names_the_real_parent() {
        let mut n = Nav::new(Tab::Inbox);
        n.stack.push(Route::Receipt { id: 1 });
        assert_eq!(n.back_label(&Route::Receipt { id: 1 }), "Нашлось");
        let mut n = Nav::new(Tab::Today);
        n.stack = vec![Route::Settings, Route::Receipts, Route::Receipt { id: 1 }];
        assert_eq!(n.back_label(&Route::Receipt { id: 1 }), "Чеки");
        assert_eq!(n.back_label(&Route::Receipts), "Настройки");
        n.stack = vec![Route::Draft { id: 7 }];
        assert_eq!(n.back_label(&Route::Draft { id: 7 }), "Сегодня");
        assert_eq!(
            Nav::new(Tab::Today).back_label(&Route::Draft { id: 7 }),
            "Нашлось",
            "not pushed: the usual parent"
        );
    }

    #[test]
    fn a_screen_knows_whether_another_is_under_it() {
        let mut n = Nav::new(Tab::Today);
        let telegram = Route::Telegram { code: None };
        assert!(!n.pushed_over_another(&telegram), "not pushed");
        n.stack = vec![telegram.clone()];
        assert!(!n.pushed_over_another(&telegram), "straight over the tab");
        n.stack = vec![telegram.clone(), Route::PhotosAuto];
        assert!(n.pushed_over_another(&Route::PhotosAuto));
        assert!(!n.pushed_over_another(&telegram));
    }
}
