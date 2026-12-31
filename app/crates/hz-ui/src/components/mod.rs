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
pub mod pull;
pub mod ring;
pub mod surface;
pub mod thread;

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, Div, Hsla, IntoElement, ParentElement, SharedString, Styled,
    Transformation, div, percentage, px,
};
use gpui_component::Icon;

use crate::{
    design::{CAPTION, Look, Role, SECTION, sentence},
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

/// The line over a title: `CAPTION` in `ink3`, sentence case («Обед · 13:05–13:20 · 3 фото»; the models give it in
/// lower case).
pub fn dateline(l: &Look, s: &str) -> Div {
    l.role(div(), CAPTION)
        .min_w_0()
        .whitespace_nowrap()
        .overflow_hidden()
        .text_ellipsis()
        .text_color(l.p.ink3)
        .child(sentence(s))
}

/// A dateline that keeps its whole width in a wrapping row (`flex_wrap`): a tag next to it moves to the next
/// line instead of cutting the dateline to «обе…»; alone it still ends with an ellipsis at the row's width.
pub fn dateline_full(l: &Look, s: &str) -> Div {
    l.role(div(), CAPTION)
        .flex_none()
        .max_w_full()
        .whitespace_nowrap()
        .overflow_hidden()
        .text_ellipsis()
        .text_color(l.p.ink3)
        .child(sentence(s))
}

/// A dateline that wraps onto a second line instead of an ellipsis (heads next to a photo).
pub fn dateline_wrap(l: &Look, s: &str) -> Div {
    l.role(div(), CAPTION)
        .min_w_0()
        .text_color(l.p.ink3)
        .child(sentence(s))
}

/// The round place of a photo when a meal has none (typed or said): white enamel with the rim and `utensils`, as big
/// as [`PhotoTile::round`](crate::photo::PhotoTile::round) of the same size with its rim outside the box.
pub fn meal_plate(l: &Look, size: f32) -> gpui::AnyElement {
    use crate::design::{RIM_GAP, RIM_PIC};
    let p = l.p;
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(
            div()
                .absolute()
                .inset(px(-(RIM_GAP + RIM_PIC)))
                .rounded_full()
                .bg(p.surface)
                .border(px(RIM_PIC))
                .border_color(p.rim)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(Ic::Utensils, (size * 0.42).round(), p.ink3)),
        )
        .into_any_element()
}

/// Text that keeps its intrinsic width on one line (numbers, short labels next to a flexible column): never
/// squeezed to a column one letter wide.
pub fn nowrap(l: &Look, role: Role, color: Hsla, s: impl Into<SharedString>) -> Div {
    l.role(div(), role)
        .flex_none()
        .whitespace_nowrap()
        .text_color(color)
        .child(s.into())
}

/// A section header («Вчера», «Напоминания»): `SECTION` in `ink2`, sentence case.
pub fn section_title(l: &Look, s: &str) -> Div {
    text(l, SECTION, l.p.ink2, sentence(s))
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
