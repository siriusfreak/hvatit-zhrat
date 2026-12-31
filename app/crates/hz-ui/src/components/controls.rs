//! Toggle, segmented control, stepper and radio row (DESIGN.md §9.7).

use std::rc::Rc;

use gpui::{
    App, ClickEvent, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Toggled, Window,
    div, prelude::FluentBuilder as _, px,
};

use super::{col, nowrap, row, text};
use crate::{
    design::{LABEL, Look, NUM_PLATE, look, sh_knob, sh1},
    icons::{Ic, icon_w},
    keyboard::KeepsKeyboard as _,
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
        .keeps_keyboard()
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

/// A segmented control: `subtle` track, a pill, padding 3, gap 2; segments 36 tall, 14/18 Medium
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
        .rounded(px(21.))
        .bg(p.subtle)
        .role(Role::TabList)
        .children(options.iter().enumerate().map(|(i, o)| {
            let on = i == selected;
            let f = on_select.clone();
            l.role(row(), LABEL)
                .id(ElementId::Name(format!("seg-{id}-{i}").into()))
                .keeps_keyboard()
                .relative()
                .flex_1()
                .min_w_0()
                .h(px(36.))
                .px(px(4.))
                .justify_center()
                .rounded(px(18.))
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

/// The two round buttons of an amount at the edges of the sheet, what it is between them.
pub fn amount_row(minus: impl IntoElement, value: impl IntoElement, plus: impl IntoElement) -> Div {
    row()
        .justify_between()
        .gap(px(8.))
        .px(px(4.))
        .child(minus)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .justify_center()
                .child(value),
        )
        .child(plus)
}

/// `role`, smaller when `ems` of text do not fit `room` (the text scale counted in).
pub fn fitted(l: &Look, role: crate::design::Role, ems: f32, room: f32) -> crate::design::Role {
    let fit = room / ems.max(0.1) / l.text_scale;
    if fit >= role.size {
        role
    } else {
        role.sized(fit.floor(), (fit * 1.08).ceil())
    }
}

/// How wide a number is in ems of a bold tabular role: a digit is 0,663, anything else at most 0,35.
pub fn number_ems(s: &str) -> f32 {
    s.chars()
        .map(|c| if c.is_ascii_digit() { 0.663 } else { 0.35 })
        .sum()
}

/// The amount between them: `NUM_PLATE` with a short unit beside it («152 г»), or with words under it («5» «км · ≈
/// 33 мин»); smaller where a narrow phone or a large text leaves no room.
#[derive(IntoElement)]
pub struct Amount {
    value: SharedString,
    unit: Option<SharedString>,
    under: Option<SharedString>,
}

impl Amount {
    pub fn new(value: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            unit: None,
            under: None,
        }
    }

    pub fn unit(mut self, s: impl Into<SharedString>) -> Self {
        self.unit = Some(s.into());
        self
    }

    pub fn under(mut self, s: impl Into<SharedString>) -> Self {
        self.under = Some(s.into());
        self
    }

    /// The room between the buttons in a window of this width.
    pub fn room(window: &Window) -> f32 {
        let w = f32::from(window.viewport_size().width).min(crate::design::COLUMN_W);
        w - 32. - 8. - 2. * 56. - 16.
    }
}

impl RenderOnce for Amount {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let unit_ems = self
            .unit
            .as_ref()
            .map_or(0., |u| u.chars().count() as f32 * 0.62);
        let beside = if self.unit.is_some() {
            6. + unit_ems * UNIT.size * l.text_scale
        } else {
            0.
        };
        let role = fitted(
            &l,
            NUM_PLATE,
            number_ems(&self.value),
            Self::room(window) - beside,
        );
        col()
            .items_center()
            .child(
                row()
                    .items_baseline()
                    .gap(px(6.))
                    .child(nowrap(&l, role, p.ink, self.value))
                    .children(self.unit.map(|u| unit_beside(&l, role, u))),
            )
            .children(self.under.map(|u| text(&l, LABEL, p.ink2, u).text_center()))
    }
}

/// The unit beside digits of `role`, on their baseline. A line of its own kind of box is laid by its bottom edge, so
/// the difference of the two descents is put under the smaller one.
pub fn unit_beside(l: &Look, role: crate::design::Role, unit: impl Into<SharedString>) -> Div {
    let below =
        |r: crate::design::Role| ((r.line - 1.185 * r.size) / 2. + 0.25 * r.size) * l.text_scale;
    let lift = (below(role) - below(UNIT)).max(0.);
    div()
        .flex_none()
        .pb(px(lift))
        .child(nowrap(l, UNIT, l.p.ink3, unit))
}

/// The unit beside a big amount.
pub const UNIT: crate::design::Role = crate::design::Role::new(crate::design::Face::Text, 22., 28.);

/// The stepper (grams, km): two 56 × 56 round `subtle` buttons (`minus` / `plus` 26, stroke 2,4) around an
/// [`Amount`].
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
            .keeps_keyboard()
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
    amount_row(
        round("minus", Ic::Minus, t!("Меньше", "Less")).on_click(on_minus),
        Amount::new(value.to_string()).unit(unit.to_string()),
        round("plus", Ic::Plus, t!("Больше", "More")).on_click(on_plus),
    )
}
