//! Toggle, segmented control, stepper and radio row (DESIGN.md §9.7).

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, InteractiveElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Toggled, Window, div,
    prelude::FluentBuilder as _, px,
};

use super::{col, row, text};
use crate::{
    design::{BODY, CAPTION, LABEL, Look, NUM_HERO, sh_knob, sh1},
    icons::{Ic, icon_w},
};

/// A toggle 50 × 30. On: `accent` fill, knob 24 `toggle_knob` at x 23. Off: `surface`, 1,5 px `field` edge,
/// knob 18 `field` at x 6 — the state reads without colour (position and knob size). Disabled: 40 %.
pub fn toggle(
    l: &Look,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let track = div()
        .relative()
        .w(px(50.))
        .h(px(30.))
        .rounded(px(15.))
        .flex_none();
    let track = if on {
        track.bg(p.accent).child(
            div()
                .absolute()
                .left(px(23.))
                .top(px(3.))
                .size(px(24.))
                .rounded(px(12.))
                .bg(p.toggle_knob)
                .shadow(sh_knob()),
        )
    } else {
        // The 1,5 px edge sits inside the 50 × 30 box, so the knob's offsets are inside the border.
        track
            .bg(p.surface)
            .border(px(1.5))
            .border_color(p.field)
            .child(
                div()
                    .absolute()
                    .left(px(6. - 1.5))
                    .top(px(6. - 1.5))
                    .size(px(18.))
                    .rounded(px(9.))
                    .bg(p.field),
            )
    };
    div()
        .id(id)
        .flex_none()
        .py(px(7.))
        .my(px(-7.))
        .when(disabled, |d| d.opacity(0.4))
        .role(Role::Switch)
        .aria_label(label.into())
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .child(track)
        .when(!disabled, |d| d.cursor_pointer().on_click(on_click))
}

/// A segmented control: `subtle` track radius 12, padding 3, gap 2; segments 36 tall radius 9, 14/18 Medium
/// `ink2`; the selected one `surface` + SH1 + `ink`.
pub fn segmented(
    l: &Look,
    id: &str,
    options: &[&str],
    selected: usize,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let on_select = Rc::new(on_select);
    row()
        .id(ElementId::Name(format!("seg-{id}").into()))
        .p(px(3.))
        .gap(px(2.))
        .rounded(px(12.))
        .bg(p.subtle)
        .role(Role::TabList)
        .children(options.iter().enumerate().map(|(i, o)| {
            let on = i == selected;
            let f = on_select.clone();
            l.role(row(), LABEL)
                .id(ElementId::Name(format!("seg-{id}-{i}").into()))
                .relative()
                .flex_1()
                .min_w_0()
                .h(px(36.))
                .px(px(4.))
                .justify_center()
                .rounded(px(9.))
                .whitespace_nowrap()
                .text_color(if on { p.ink } else { p.ink2 })
                .when(on, |d| d.bg(p.surface).shadow(sh1(&p)))
                .cursor_pointer()
                .role(Role::Tab)
                .aria_label(o.to_string())
                .aria_selected(on)
                .child(o.to_string())
                // The e2e mark of a segment: `<id>-<index>` («charts-period-1»).
                .child(crate::marks::mark(format!("{id}-{i}")))
                .on_click(move |_, window, cx| f(i, window, cx))
        }))
}

/// The stepper (grams, km): two 56 × 56 round `subtle` buttons (`minus` / `plus` 26, stroke 2,4) around a
/// 150-wide value (`NUM_HERO` + `LABEL` unit).
pub fn stepper(
    l: &Look,
    id: &str,
    value: &str,
    unit: &str,
    on_minus: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_plus: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let p = l.p;
    let round = |which: &str, ic: Ic, label: &'static str| {
        div()
            .id(ElementId::Name(format!("{id}-{which}").into()))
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
    };
    row()
        .justify_center()
        .gap(px(16.))
        .child(round("minus", Ic::Minus, "Меньше").on_click(on_minus))
        .child(
            col()
                .w(px(150.))
                .items_center()
                .child(text(l, NUM_HERO, p.ink, value.to_string()))
                .child(text(l, LABEL, p.ink2, unit.to_string())),
        )
        .child(round("plus", Ic::Plus, "Больше").on_click(on_plus))
}

/// A radio row (PAL): 50 tall with a 22 radio (off: 2 px `field` edge; on: `accent` with a 6 px inner ring of
/// `accent_tint`); the selected row tinted `accent_tint`.
pub fn radio_row(
    l: &Look,
    id: impl Into<ElementId>,
    title: AnyElement,
    sub: Option<&str>,
    selected: bool,
    first: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let radio = if selected {
        div()
            .size(px(22.))
            .rounded(px(11.))
            .bg(p.accent)
            .border(px(6.))
            .border_color(p.accent_tint)
    } else {
        div()
            .size(px(22.))
            .rounded(px(11.))
            .border_2()
            .border_color(p.field)
    };
    row()
        .id(id)
        .min_h(px(50.))
        .px(px(16.))
        .py(px(6.))
        .gap(px(12.))
        .when(!first, |d| d.border_t_1().border_color(p.line))
        .when(selected, |d| d.bg(p.accent_tint))
        .cursor_pointer()
        .role(Role::RadioButton)
        .aria_selected(selected)
        .child(radio.flex_none())
        .child(
            col()
                .flex_1()
                .min_w_0()
                .child(l.role(div(), BODY).text_color(p.ink).child(title))
                .children(sub.map(|s| text(l, CAPTION, p.ink3, s.to_string()))),
        )
        .on_click(on_click)
}
