//! Back (Android's button and gesture, Escape on a computer): what is on top goes first. A menu or a dialog of a
//! screen ([`layer`]), the shake's question, the sheet, the pushed screen, the other tabs; on «Сегодня» Android puts
//! the app away.

use std::cell::RefCell;

use gpui::{App, Canvas, Styled as _, Window, canvas};

use super::{Env, routes::Tab};
use crate::{components::Action, stores::Gate};

thread_local! {
    /// The layers of the last frame, the topmost last.
    static LAYERS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
}

/// A new frame: its layers say so again.
pub(crate) fn frame() {
    LAYERS.with(|l| l.borrow_mut().clear());
}

/// The child of a menu or a dialog: Back does `close` while it is drawn.
pub fn layer(close: Action) -> Canvas<()> {
    canvas(
        move |_, _, _| LAYERS.with(|l| l.borrow_mut().push(close)),
        |_, _, _, _| {},
    )
    .absolute()
    .size_0()
}

pub fn press(env: &Env, window: &mut Window, cx: &mut App) {
    let top = LAYERS.with(|l| l.borrow_mut().pop());
    if let Some(close) = top {
        close(window, cx);
        window.refresh();
        return;
    }
    if env.stores.feedback.read(cx).asking.is_some() {
        env.stores.feedback.update(cx, |s, cx| s.dismiss_ask(cx));
        return;
    }
    let gate = env.stores.session.read(cx).gate;
    let nav = env.nav.read(cx);
    // The first screen of a running onboarding has nothing under it that the person should see yet
    // (`onboarding::kit::back`).
    let first_step = gate == Gate::Ready
        && nav.sheet().is_none()
        && nav.stack().len() == 1
        && env.stores.account.read(cx).onboarding.active;
    let away = first_step
        || env.nav.update(cx, |n, cx| {
            if n.back(cx) {
                return false;
            }
            if gate == Gate::Ready && n.tab() != Tab::Today {
                n.select(Tab::Today, cx);
                return false;
            }
            true
        });
    if away && let Some(p) = crate::platform::platform(cx) {
        p.system.to_background();
    }
}
