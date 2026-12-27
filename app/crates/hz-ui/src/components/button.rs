//! Buttons (DESIGN.md §9.1): primary, secondary, tertiary, tint, water, danger outline and danger text, the
//! icon button and the tab bar's «+» key; pressed, disabled and busy states. A destructive action never sits
//! next to a tint button, is the last item of its group and always carries the trash icon.

use std::rc::Rc;

use gpui::{
    App, ClickEvent, ElementId, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use super::{hit_pad, row, spinner};
use crate::{
    design::{BUTTON_L, BUTTON_M, BUTTON_S, Look, look, sh_btn},
    icons::{Ic, icon_w},
    marks,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BtnKind {
    /// `accent` fill: the screen's main action.
    Primary,
    /// `surface` with a 1,5 px `line_strong` edge: «Поправить», «Повторить», «Открыть».
    Secondary,
    /// No fill, `ink2`: «Не еда», «Не сейчас».
    Tertiary,
    /// `accent_tint` / `accent_ink`: «Вставить», «Ввести ключ», «✓ ≈ 290».
    Tint,
    /// `water_tint` / `water_ink`: «+250 мл».
    Water,
    /// `bad_ink` outline with the trash icon.
    DangerOutline,
    /// `bad_ink` text with the trash icon.
    DangerText,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BtnSize {
    /// 56 / radius 16 / 17 pt.
    L,
    /// 48 / 14 / 16 pt.
    M,
    /// 40 / 12 / 15 pt (44 tall inside cards: see [`Btn::height`]).
    S,
    /// The dock's full-width primary: 52 / 16 / 17 pt.
    Dock,
}

impl BtnSize {
    fn metrics(self) -> (f32, f32, crate::design::Role, f32, f32, f32) {
        // (height, radius, role, padding x, icon size, gap)
        match self {
            BtnSize::L => (56., 16., BUTTON_L, 20., 20., 8.),
            BtnSize::M => (48., 14., BUTTON_M, 20., 20., 8.),
            BtnSize::S => (40., 12., BUTTON_S, 14., 18., 6.),
            BtnSize::Dock => (52., 16., BUTTON_L, 20., 20., 8.),
        }
    }
}

type Handler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A button. `Btn::new("confirm", BtnKind::Primary, BtnSize::S).label("Подтвердить").icon(Ic::Check)`.
#[derive(IntoElement)]
pub struct Btn {
    id: ElementId,
    kind: BtnKind,
    size: BtnSize,
    label: Option<SharedString>,
    icon: Option<(Ic, f32)>,
    busy: bool,
    disabled: bool,
    pressed: bool,
    block: bool,
    grow: bool,
    height: Option<f32>,
    pad_x: Option<f32>,
    color: Option<Hsla>,
    a11y: Option<SharedString>,
    mark: Option<String>,
    on_click: Option<Handler>,
}

impl Btn {
    pub fn new(id: impl Into<ElementId>, kind: BtnKind, size: BtnSize) -> Self {
        Self {
            id: id.into(),
            kind,
            size,
            label: None,
            icon: None,
            busy: false,
            disabled: false,
            pressed: false,
            block: false,
            grow: false,
            height: None,
            pad_x: None,
            color: None,
            a11y: None,
            mark: None,
            on_click: None,
        }
    }

    pub fn label(mut self, s: impl Into<SharedString>) -> Self {
        self.label = Some(s.into());
        self
    }

    /// The leading icon, stroke 2,2 as on the board (2,4 for checks).
    pub fn icon(mut self, ic: Ic) -> Self {
        let w = if matches!(ic, Ic::Check | Ic::CheckCheck | Ic::Plus) {
            2.4
        } else {
            2.2
        };
        self.icon = Some((ic, w));
        self
    }

    pub fn icon_stroke(mut self, ic: Ic, stroke: f32) -> Self {
        self.icon = Some((ic, stroke));
        self
    }

    /// The label is replaced by a spinning `loader-circle`; the width stays.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    /// `subtle` + `ink_disabled`, no shadow, no clicks.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Drawn as under the finger (the component sheet shows the state).
    pub fn pressed(mut self, pressed: bool) -> Self {
        self.pressed = pressed;
        self
    }

    /// Full width.
    pub fn block(mut self) -> Self {
        self.block = true;
        self
    }

    /// Takes the free space of its row.
    pub fn grow(mut self) -> Self {
        self.grow = true;
        self
    }

    /// Another height for the same size (S buttons are 44 tall inside cards).
    pub fn height(mut self, h: f32) -> Self {
        self.height = Some(h);
        self
    }

    pub fn pad_x(mut self, p: f32) -> Self {
        self.pad_x = Some(p);
        self
    }

    /// Text and icon colour (a tertiary in `accent_ink`: «Повторить», «Это еда»).
    pub fn color(mut self, c: Hsla) -> Self {
        self.color = Some(c);
        self
    }

    /// The accessible name when the visible label is not enough (icon buttons).
    pub fn a11y(mut self, s: impl Into<SharedString>) -> Self {
        self.a11y = Some(s.into());
        self
    }

    /// An e2e mark (`marks::bounds(name)`).
    pub fn mark(mut self, name: impl Into<String>) -> Self {
        self.mark = Some(name.into());
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

/// (fill, pressed fill, text, edge)
fn colours(l: &Look, kind: BtnKind) -> (Option<Hsla>, Hsla, Hsla, Option<Hsla>) {
    let p = &l.p;
    match kind {
        BtnKind::Primary => (Some(p.accent), p.accent_pressed, p.accent_on, None),
        BtnKind::Secondary => (Some(p.surface), p.subtle_strong, p.ink, Some(p.line_strong)),
        BtnKind::Tertiary => (None, p.subtle_strong, p.ink2, None),
        BtnKind::Tint => (
            Some(p.accent_tint),
            p.accent_tint_strong,
            p.accent_ink,
            None,
        ),
        BtnKind::Water => (Some(p.water_tint), p.subtle_strong, p.water_ink, None),
        BtnKind::DangerOutline => (None, p.bad_tint, p.bad_ink, Some(p.bad_ink)),
        BtnKind::DangerText => (None, p.bad_tint, p.bad_ink, None),
    }
}

impl RenderOnce for Btn {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let l = look(cx);
        let (h0, radius, role, pad0, icon_size, gap) = self.size.metrics();
        let h = self.height.unwrap_or(h0);
        let pad = self.pad_x.unwrap_or(match self.kind {
            BtnKind::Tertiary | BtnKind::DangerText => 12.,
            _ => pad0,
        });
        let (fill, pressed, fg, edge) = colours(&l, self.kind);
        let disabled = self.disabled;
        let fg = if disabled {
            l.p.ink_disabled
        } else {
            self.color.unwrap_or(fg)
        };
        let icon = match self.kind {
            BtnKind::DangerOutline | BtnKind::DangerText => {
                Some(self.icon.unwrap_or((crate::icons::Ic::Trash, 2.2)))
            }
            _ => self.icon,
        };
        // §4.4: a label wider than the space it gets wraps (centred) and the button grows with it; the height of
        // the size stays the minimum. In a button whose width comes from its row (grow, block) the label may use
        // the padding down to 8 at each side before it wraps, as the board's labels do («+500 мл» in a quarter
        // of a row); a button as wide as its label keeps its padding (its width is the label's).
        let bleed = if self.block || self.grow {
            (pad - 8.).max(0.)
        } else {
            0.
        };
        let content = row()
            .min_w_0()
            .mx(px(-bleed))
            .gap(px(gap))
            .justify_center()
            .when(self.busy, |d| d.invisible())
            .when_some(icon, |d, (ic, w)| {
                d.child(div().flex_none().child(icon_w(ic, icon_size, w, fg)))
            })
            .when_some(self.label.clone(), |d, s| {
                d.child(div().min_w_0().text_center().child(s))
            });
        let v_pad = hit_pad(h);
        let id = self.id.clone();
        let visual = l
            .role(row(), role)
            .id(ElementId::from((id.clone(), "visual")))
            .relative()
            .justify_center()
            .min_h(px(h))
            .py(px(6.))
            // The board's edge is an inset shadow that takes no space; a gpui border does.
            .px(px(if edge.is_some() && !disabled {
                pad - 1.5
            } else {
                pad
            }))
            .rounded(px(radius))
            .text_color(fg)
            .when(disabled, |d| d.bg(l.p.subtle))
            .when(!disabled, |d| {
                d.when_some(fill, |d, f| d.bg(f))
                    .when(self.pressed, |d| d.bg(pressed))
                    .when_some(edge, |d, e| d.border(px(1.5)).border_color(e))
                    .when(self.kind == BtnKind::Primary, |d| d.shadow(sh_btn(&l.p)))
                    .when(!self.busy, |d| d.active(move |s| s.bg(pressed)))
            })
            .child(content)
            .when(self.busy, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(spinner(
                            &l,
                            ElementId::from((id.clone(), "spin")),
                            icon_size,
                            fg,
                        )),
                )
            });
        let a11y = self.a11y.or(self.label).unwrap_or_default();
        let on_click = self.on_click;
        div()
            .id(self.id)
            .relative()
            .flex_grow_0()
            .flex_shrink_1()
            .when(self.block, |d| d.w_full())
            .when(self.grow, |d| d.flex_1().min_w_0())
            .py(px(v_pad))
            .my(px(-v_pad))
            .role(Role::Button)
            .aria_label(a11y)
            .child(visual.when(self.block || self.grow, |d| d.w_full()))
            .when(!disabled && !self.busy, |d| {
                d.cursor_pointer().when_some(on_click, |d, f| {
                    d.on_click(move |ev, window, cx| f(ev, window, cx))
                })
            })
            .when_some(self.mark, |d, m| d.child(marks::mark(m)))
    }
}

/// An icon button: 44 × 44 round, transparent or `subtle`, icon 22 in `ink2` (mic, «…», close).
pub fn icon_button(
    l: &Look,
    id: impl Into<ElementId>,
    ic: Ic,
    filled: bool,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let p = l.p;
    div()
        .id(id)
        .size(px(44.))
        .flex_none()
        .rounded(px(22.))
        .flex()
        .items_center()
        .justify_center()
        .when(filled, |d| d.bg(p.subtle))
        .cursor_pointer()
        .active(move |s| s.bg(p.subtle_strong))
        .role(Role::Button)
        .aria_label(label.into())
        .child(crate::icons::icon(ic, 22., p.ink2))
        .on_click(on_click)
}

/// The flat «+» key of the tab bar: 56 × 40, radius 14, `accent`, `plus` 24 stroke 2,4.
pub fn add_key(
    l: &Look,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let p = l.p;
    div()
        .id("tab-add")
        .relative()
        .w(px(56.))
        .h(px(40.))
        .rounded(px(14.))
        .bg(p.accent)
        .shadow(sh_btn(&p))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .active(move |s| s.bg(p.accent_pressed))
        .role(Role::Button)
        .aria_label("Добавить")
        .child(icon_w(Ic::Plus, 24., 2.4, p.accent_on))
        .child(marks::mark("tab-add"))
        .on_click(on_click)
}
