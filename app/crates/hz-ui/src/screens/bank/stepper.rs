//! The round − / + of a stepper (DESIGN.md §9.7) as the board draws it in sheets (56, `subtle`, the icon 24
//! stroke 2,4 in `ink`), and its value for screen readers. Used by the workout sheet (S28), its time sheet, the
//! water amount sheet (S31) and the weight sheet (S26).
//!
//! A tap (or a click, or the screen reader's Click) is one step. Holding repeats: on a touch screen gpui's long
//! press claims the touch, so the release is not also a tap; with a mouse the button repeats while it is held.
//! The repeat steps every 120 ms (five at a time after 1 s) and stops on the release, a cancelled touch, the
//! pointer leaving the button, the window losing focus, or after 10 s at the latest.

use std::time::Duration;

use gpui::{
    AccessibleAction, Context, Div, ElementId, HitboxBehavior, InteractiveElement as _,
    IntoElement, LongPressEvent, MouseButton, ParentElement as _, Role, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TouchPhase, WeakEntity,
    Window, canvas, div, px,
};

use crate::{
    design::Look,
    icons::{Ic, icon_w},
    keyboard::KeepsKeyboard as _,
    marks,
};

/// The delay before a held button repeats, the repeat interval, when it speeds up and when it gives up.
const DELAY: Duration = Duration::from_millis(400);
const TICK: Duration = Duration::from_millis(120);
const FAST_AFTER: Duration = Duration::from_secs(1);
const MAX_HOLD: Duration = Duration::from_secs(10);

/// The long press of one stepper: the repeat task, the button it belongs to, and whether it stepped (then the
/// release is not also a click).
#[derive(Default)]
pub struct Repeat {
    task: Option<Task<()>>,
    sign: Option<f64>,
    stepped: bool,
}

/// A view that owns a stepper.
pub trait Stepping: Sized + 'static {
    /// `times` steps in the direction of `sign` (−1 / +1).
    fn step(&mut self, sign: f64, times: f64, cx: &mut Context<Self>);
    /// Where the repeat of the pressed button lives.
    fn repeat(&mut self) -> &mut Repeat;
}

/// The steps of one tick of a button held for `held`: one, five after a second; None once it held too long.
fn times_at(held: Duration) -> Option<f64> {
    if held >= MAX_HOLD {
        None
    } else if held >= FAST_AFTER {
        Some(5.)
    } else {
        Some(1.)
    }
}

/// Starts repeating `sign` after `delay` (the long press of a touch screen has waited already).
fn start<V: Stepping>(v: &mut V, sign: f64, delay: Duration, cx: &mut Context<V>) {
    let task = cx.spawn(async move |this, cx| {
        cx.background_executor().timer(delay).await;
        let mut held = delay;
        while let Some(times) = times_at(held) {
            let stepped = this.update(cx, |s, cx| {
                s.step(sign, times, cx);
                s.repeat().stepped = true;
            });
            if stepped.is_err() {
                return;
            }
            cx.background_executor().timer(TICK).await;
            held += TICK;
        }
        let _ = this.update(cx, |s, _| {
            let r = s.repeat();
            r.task = None;
            r.sign = None;
        });
    });
    let r = v.repeat();
    r.task = Some(task);
    r.sign = Some(sign);
    r.stepped = false;
}

/// Stops the repeat of `sign` (any repeat with None).
fn stop<V: Stepping>(v: &mut V, sign: Option<f64>) {
    let r = v.repeat();
    if sign.is_none() || r.sign == sign {
        r.task = None;
        r.sign = None;
    }
}

/// Stops a running repeat when the window loses focus (a call or the app switcher takes the touch away).
pub fn stop_on_blur<V: Stepping>(window: &mut Window, cx: &mut Context<V>) -> Subscription {
    cx.observe_window_activation(window, |v: &mut V, window, _| {
        if !window.is_window_active() {
            stop(v, None);
        }
    })
}

/// The long press of a touch screen over the button: claimed at its start (one step now, then the repeat),
/// stopped when the finger leaves the button, lifts or the system cancels the touch.
fn long_press<V: Stepping>(view: WeakEntity<V>, sign: f64) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            window.on_mouse_event(move |e: &LongPressEvent, phase, window, cx| {
                if !phase.bubble() {
                    return;
                }
                match e.phase {
                    TouchPhase::Started if hitbox.is_hovered(window) => {
                        window.prevent_default();
                        cx.stop_propagation();
                        let _ = view.update(cx, |v, cx| {
                            v.step(sign, 1., cx);
                            start(v, sign, TICK, cx);
                            v.repeat().stepped = true;
                        });
                    }
                    TouchPhase::Moved if !bounds.contains(&e.position) => {
                        let _ = view.update(cx, |v, _| stop(v, Some(sign)));
                    }
                    TouchPhase::Ended | TouchPhase::Cancelled => {
                        let _ = view.update(cx, |v, _| stop(v, Some(sign)));
                    }
                    _ => {}
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

/// The round button; `id` is also its e2e mark.
pub fn round_button<V: Stepping>(
    l: &Look,
    id: &'static str,
    ic: Ic,
    label: &'static str,
    sign: f64,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let p = l.p;
    div()
        .id(ElementId::Name(id.into()))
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
        .child(long_press(cx.entity().downgrade(), sign))
        .child(marks::mark(id))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |s, _, _, cx| start(s, sign, DELAY, cx)),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |s: &mut V, _, _, _| stop(s, Some(sign))),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(move |s: &mut V, _, _, _| stop(s, Some(sign))),
        )
        .on_hover(cx.listener(move |s: &mut V, hovered: &bool, _, _| {
            if !*hovered {
                stop(s, Some(sign));
            }
        }))
        // A tap, a click, the screen reader's Click: one step, unless the hold already stepped.
        .on_click(cx.listener(move |s: &mut V, _, _, cx| {
            let r = s.repeat();
            let held = std::mem::take(&mut r.stepped);
            if !held {
                s.step(sign, 1., cx);
            }
        }))
}

/// The value between the buttons as a screen reader's spin button: its number and bounds, Increment and
/// Decrement step it.
#[allow(clippy::too_many_arguments)]
pub fn spin_value<V: Stepping>(
    el: Stateful<Div>,
    label: String,
    value: f64,
    min: f64,
    max: f64,
    step: f64,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let (up, down) = (cx.entity().downgrade(), cx.entity().downgrade());
    el.role(Role::SpinButton)
        .aria_label(label)
        .aria_numeric_value(value)
        .aria_min_numeric_value(min)
        .aria_max_numeric_value(max)
        .aria_numeric_value_step(step)
        .on_a11y_action(AccessibleAction::Increment, move |_, _, cx| {
            let _ = up.update(cx, |v, cx| v.step(1., 1., cx));
        })
        .on_a11y_action(AccessibleAction::Decrement, move |_, _, cx| {
            let _ = down.update(cx, |v, cx| v.step(-1., 1., cx));
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Held {
        repeat: Repeat,
    }

    impl Stepping for Held {
        fn step(&mut self, _sign: f64, _times: f64, _cx: &mut Context<Self>) {}

        fn repeat(&mut self) -> &mut Repeat {
            &mut self.repeat
        }
    }

    #[test]
    fn a_hold_speeds_up_and_gives_up() {
        assert_eq!(times_at(DELAY), Some(1.));
        assert_eq!(times_at(Duration::from_millis(1000)), Some(5.));
        assert_eq!(times_at(Duration::from_millis(9_999)), Some(5.));
        assert_eq!(
            times_at(MAX_HOLD),
            None,
            "a touch the system swallowed stops by itself"
        );
    }

    #[test]
    fn only_its_own_button_stops_a_repeat() {
        let mut h = Held {
            repeat: Repeat {
                task: None,
                sign: Some(1.),
                stepped: true,
            },
        };
        stop(&mut h, Some(-1.));
        assert_eq!(
            h.repeat.sign,
            Some(1.),
            "the minus leaving does not stop the plus"
        );
        stop(&mut h, Some(1.));
        assert_eq!(h.repeat.sign, None);
        h.repeat.sign = Some(-1.);
        stop(&mut h, None);
        assert_eq!(h.repeat.sign, None, "the window's blur stops any");
    }
}
