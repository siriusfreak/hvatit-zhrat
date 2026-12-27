//! Named element bounds for the e2e driver: an element carries `mark("tab-inbox")` as a child and the bounds it
//! was laid out at in the last frame are recorded, so a scripted run can click it the way a person would. Cheap
//! enough to stay on in every build (as in ll).

use std::cell::RefCell;
use std::collections::HashMap;

use gpui::{
    Bounds, Canvas, Div, IntoElement, ParentElement as _, Pixels, Styled as _, canvas, div,
};

thread_local! {
    static MARKS: RefCell<HashMap<String, Bounds<Pixels>>> = RefCell::new(HashMap::new());
}

/// An invisible full-size child that records its parent's bounds under `name` at every prepaint. The parent
/// must be `.relative()`.
pub fn mark(name: impl Into<String>) -> Canvas<()> {
    let name = name.into();
    canvas(
        move |bounds, _, _| {
            MARKS.with(|m| m.borrow_mut().insert(name, bounds));
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Wraps `el` in a relative box that records its bounds under `name`.
pub fn marked(name: impl Into<String>, el: impl IntoElement) -> Div {
    div().relative().child(el).child(mark(name))
}

/// Bounds of `name` in the last frame drawn since `clear`.
pub fn bounds(name: &str) -> Option<Bounds<Pixels>> {
    MARKS.with(|m| m.borrow().get(name).copied())
}

/// Forgets all marks; the next frame records what is on screen now.
pub fn clear() {
    MARKS.with(|m| m.borrow_mut().clear());
}

/// Names of all marks of the last frame, sorted.
pub fn names() -> Vec<String> {
    MARKS.with(|m| {
        let mut v: Vec<String> = m.borrow().keys().cloned().collect();
        v.sort();
        v
    })
}
