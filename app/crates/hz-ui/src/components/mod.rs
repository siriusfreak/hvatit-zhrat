//! Components of DESIGN.md §9: plain functions and `RenderOnce` builders returning elements, taking the
//! [`Look`](crate::design::Look) and data. Views stay declarative; every screen uses the same rhythm.

pub mod button;
pub mod charts;
pub mod chips;
pub mod chrome;
pub mod controls;
pub mod draft;
pub mod field;
pub mod meters;
pub mod overlay;
pub mod plate;
pub mod surface;
pub mod thread;

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, Div, Hsla, IntoElement, ParentElement, SharedString, Styled,
    Transformation, div, percentage, px,
};
use gpui_component::Icon;

use crate::{
    design::{Look, OVERLINE, Role},
    icons::{Ic, icon},
};

pub use button::{Btn, BtnKind, BtnSize};

/// A click handler handed to a component.
pub type OnClick = Box<dyn Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App)>;
/// A shared action without its event (back, close, a toast's «Отменить»).
pub type Action = std::rc::Rc<dyn Fn(&mut gpui::Window, &mut gpui::App)>;

/// A horizontal flex row, items centred.
pub fn row() -> Div {
    div().flex().flex_row().items_center()
}

/// A vertical flex column.
pub fn col() -> Div {
    div().flex().flex_col()
}

/// Text in a role and colour. `min_w_0` so it wraps inside rows instead of pushing its neighbours out.
pub fn text(l: &Look, role: Role, color: Hsla, s: impl Into<SharedString>) -> Div {
    l.role(div(), role)
        .min_w_0()
        .text_color(color)
        .child(s.into())
}

/// One line with an ellipsis.
pub fn line(l: &Look, role: Role, color: Hsla, s: impl Into<SharedString>) -> Div {
    text(l, role, color, s)
        .whitespace_nowrap()
        .overflow_hidden()
        .text_ellipsis()
}

/// Overline: Vollkorn SemiBold small caps in `ink3`, source text lower case («обед · 13:05–13:20 · 3 фото»).
pub fn overline(l: &Look, s: &str) -> Div {
    let r = l.resolve(OVERLINE);
    crate::design::apply(div(), &r)
        .min_w_0()
        .whitespace_nowrap()
        .overflow_hidden()
        .text_ellipsis()
        .text_color(l.p.ink3)
        .child(l.overline_text(s))
}

/// A 1 px hairline.
pub fn hairline(l: &Look) -> Div {
    div().w_full().h(px(1.)).flex_none().bg(l.p.line)
}

/// Pads the hit box of an element shorter than 44 px without taking more layout space (§5: every touch target
/// ≥ 44 × 44; 40-tall buttons and 36-tall chips get a 44 hit area).
pub fn hit_pad(visual_h: f32) -> f32 {
    ((crate::design::HIT - visual_h) / 2.).max(0.)
}

/// The busy spinner: `loader-circle`, one turn a second (static with reduce motion).
pub fn spinner(
    l: &Look,
    id: impl Into<gpui::ElementId>,
    size: f32,
    color: Hsla,
) -> gpui::AnyElement {
    let ic: Icon = icon(Ic::LoaderCircle, size, color);
    if l.reduce_motion {
        return ic.into_any_element();
    }
    ic.with_animation(
        id,
        Animation::new(Duration::from_millis(900)).repeat(),
        |ic, t| ic.transform(Transformation::rotate(percentage(t))),
    )
    .into_any_element()
}

/// The skeleton pulse of «ИИ считает» (§7 PULSE: opacity 1 → 0,5 → 1), static with reduce motion.
pub fn pulse(l: &Look, id: impl Into<gpui::ElementId>, el: Div) -> gpui::AnyElement {
    if l.reduce_motion {
        return el.into_any_element();
    }
    el.with_animation(
        id,
        Animation::new(crate::design::PULSE).repeat(),
        |el, t| {
            let x = (t * std::f32::consts::TAU).cos() * 0.5 + 0.5; // 1 → 0 → 1
            el.opacity(0.5 + 0.5 * x)
        },
    )
    .into_any_element()
}
