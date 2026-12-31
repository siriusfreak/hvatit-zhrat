//! The stepper of DESIGN.md §9.7 with its long-press repeat: two 56 round `subtle` buttons (`minus` / `plus` 26,
//! stroke 2,4) around the value. A tap steps once; holding repeats every
//! 120 ms, with the big step after a second. With a mouse the hold starts on press (after 400 ms); on a touch
//! screen it is the long press, which the button claims so the list under it does not scroll.
//!
//! The hold lives in the view ([`Repeater`]): gpui registers the long-press listener anew every frame, and
//! whichever frame's listener gets the end of the press (lifted, cancelled by the system, or the finger leaving
//! the button) stops the repeat. It also stops when the window loses focus ([`stop_on_blur`]) and after 10 s at
//! the latest, for a touch whose end never arrives.

use std::time::{Duration, Instant};

use gpui::{
    Context, ElementId, HitboxBehavior, InteractiveElement as _, IntoElement, LongPressEvent,
    MouseButton, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, TouchPhase, WeakEntity, Window, canvas, div, px,
};

use crate::{
    components::controls::{Amount, amount_row},
    design::Look,
    icons::{Ic, icon_w},
    keyboard::KeepsKeyboard as _,
    marks,
};

/// Repeat period while held.
pub const REPEAT: Duration = Duration::from_millis(120);
/// After this long the step grows (×5 for grams).
pub const BIG_AFTER: Duration = Duration::from_secs(1);
/// A mouse press becomes a hold after this long (a click is a single step).
const MOUSE_HOLD: Duration = Duration::from_millis(400);
/// A hold that never reported its end stops by itself.
pub const MAX_HOLD: Duration = Duration::from_secs(10);

/// The running repeat of a view's stepper: its task, the button it belongs to, and whether it stepped (then the
/// release of a mouse hold is not one more step).
#[derive(Default)]
pub struct Repeater {
    task: Option<Task<()>>,
    /// The button that repeats: −1 or +1.
    dir: Option<i32>,
    stepped: bool,
}

impl Repeater {
    /// Stops the repeat of button `dir` (any repeat with None).
    pub fn stop(&mut self, dir: Option<i32>) {
        if dir.is_none() || self.dir == dir {
            // Dropping the task cancels it (from inside itself too: it ends after the step it is in).
            self.task = None;
            self.dir = None;
        }
    }

    /// A press ended without a click to follow (the long press of a touch screen, a mouse released outside):
    /// the next tap is a step again.
    fn end(&mut self, dir: i32) {
        if self.dir == Some(dir) || self.dir.is_none() {
            self.stop(Some(dir));
            self.stepped = false;
        }
    }

    pub fn stepped(&self) -> bool {
        self.stepped
    }
}

/// A view with a hold-to-repeat stepper.
pub trait Steps: 'static + Sized {
    fn repeater(&mut self) -> &mut Repeater;
    /// One step down (`dir` −1) or up (+1); `big` after a second of holding.
    fn step(&mut self, dir: i32, big: bool, cx: &mut Context<Self>);
}

/// The step of a tick of a hold that has lasted `held`: small, big after a second; None once it held too long.
fn tick_at(held: Duration) -> Option<bool> {
    if held >= MAX_HOLD {
        None
    } else {
        Some(held >= BIG_AFTER)
    }
}

/// Starts repeating button `dir` after `delay` (the long press of a touch screen has waited already).
fn start<V: Steps>(v: &mut V, dir: i32, delay: Duration, cx: &mut Context<V>) {
    let task = cx.spawn(async move |this, cx| {
        cx.background_executor().timer(delay).await;
        let began = Instant::now();
        while let Some(big) = tick_at(began.elapsed() + delay) {
            let stepped = this.update(cx, |v, cx| {
                v.repeater().stepped = true;
                v.step(dir, big, cx);
            });
            if stepped.is_err() {
                return;
            }
            cx.background_executor().timer(REPEAT).await;
        }
        let _ = this.update(cx, |v, _| v.repeater().stop(Some(dir)));
    });
    let r = v.repeater();
    r.stop(None);
    r.task = Some(task);
    r.dir = Some(dir);
    r.stepped = false;
}

/// Stops a running repeat when the window loses focus (a call or the app switcher takes the touch away).
pub fn stop_on_blur<V: Steps>(window: &mut Window, cx: &mut Context<V>) -> Subscription {
    cx.observe_window_activation(window, |v: &mut V, window, _| {
        if !window.is_window_active() {
            v.repeater().stop(None);
        }
    })
}

/// The long press of a touch screen over the button: claimed at its start (one step now, then the repeat), ended
/// when the finger leaves the button, lifts, or the system cancels the touch.
fn long_press<V: Steps>(view: WeakEntity<V>, dir: i32) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            window.on_mouse_event(move |e: &LongPressEvent, phase, window, cx| {
                if !phase.bubble() {
                    return;
                }
                match e.phase {
                    TouchPhase::Started
                        if !window.default_prevented() && hitbox.is_hovered(window) =>
                    {
                        window.prevent_default();
                        cx.stop_propagation();
                        let _ = view.update(cx, |v, cx| {
                            v.step(dir, false, cx);
                            start(v, dir, REPEAT, cx);
                            v.repeater().stepped = true;
                        });
                    }
                    TouchPhase::Moved if !bounds.contains(&e.position) => {
                        let _ = view.update(cx, |v, _| v.repeater().end(dir));
                    }
                    TouchPhase::Ended | TouchPhase::Cancelled => {
                        let _ = view.update(cx, |v, _| v.repeater().end(dir));
                    }
                    _ => {}
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

fn button<V: Steps>(
    l: &Look,
    id: &str,
    which: &str,
    ic: Ic,
    label: &'static str,
    dir: i32,
    this: &WeakEntity<V>,
) -> gpui::Stateful<gpui::Div> {
    let p = l.p;
    let name = format!("{id}-{which}");
    let (click, down, up, out, hover) = (
        this.clone(),
        this.clone(),
        this.clone(),
        this.clone(),
        this.clone(),
    );
    div()
        .id(ElementId::Name(name.clone().into()))
        .keeps_keyboard()
        .relative()
        .size(px(56.))
        .flex_none()
        .rounded(px(28.))
        .bg(p.subtle)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .active(move |s| s.bg(p.subtle_strong))
        .role(Role::Button)
        .aria_label(label)
        .child(icon_w(ic, 26., 2.4, p.ink))
        .child(long_press(this.clone(), dir))
        .child(marks::mark(name))
        // A tap, a click, the screen reader's Click: one step, unless a mouse hold already stepped.
        .on_click(move |_, _, cx| {
            let _ = click.update(cx, |v, cx| {
                let held = std::mem::take(&mut v.repeater().stepped);
                v.repeater().stop(Some(dir));
                if !held {
                    v.step(dir, false, cx);
                }
            });
        })
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            let _ = down.update(cx, |v, cx| start(v, dir, MOUSE_HOLD, cx));
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
            let _ = up.update(cx, |v, _| v.repeater().stop(Some(dir)));
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
            let _ = out.update(cx, |v, _| v.repeater().end(dir));
        })
        .on_hover(move |hovered, _, cx| {
            if !*hovered {
                let _ = hover.update(cx, |v, _| v.repeater().stop(Some(dir)));
            }
        })
}

/// The stepper: − / value with its unit / +.
pub fn stepper<V: Steps>(
    l: &Look,
    id: &str,
    value: &str,
    unit: &str,
    this: WeakEntity<V>,
) -> gpui::Div {
    framed(
        l,
        id,
        Amount::new(value.to_string()).under(unit.to_string()),
        this,
    )
}

/// The same buttons around another value (the typed grams of S22).
pub fn framed<V: Steps>(
    l: &Look,
    id: &str,
    value: impl IntoElement,
    this: WeakEntity<V>,
) -> gpui::Div {
    amount_row(
        button(l, id, "minus", Ic::Minus, t!("Меньше", "Less"), -1, &this),
        value,
        button(l, id, "plus", Ic::Plus, t!("Больше", "More"), 1, &this),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hold_grows_its_step_and_gives_up() {
        assert_eq!(tick_at(Duration::ZERO), Some(false));
        assert_eq!(tick_at(Duration::from_millis(999)), Some(false));
        assert_eq!(tick_at(BIG_AFTER), Some(true));
        assert_eq!(tick_at(Duration::from_millis(9_999)), Some(true));
        assert_eq!(tick_at(MAX_HOLD), None, "a touch whose end never came");
    }

    #[test]
    fn only_its_own_button_stops_a_repeat() {
        let mut r = Repeater {
            task: None,
            dir: Some(1),
            stepped: true,
        };
        r.end(-1);
        assert_eq!(r.dir, Some(1), "the minus lifting does not stop the plus");
        assert!(r.stepped);
        r.end(1);
        assert_eq!(r.dir, None);
        assert!(!r.stepped, "after a long press the next tap steps again");
        r.dir = Some(-1);
        r.stop(None);
        assert_eq!(r.dir, None, "the window's blur stops any");
    }
}
