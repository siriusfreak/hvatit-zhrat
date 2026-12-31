//! S43 · Ёмкости — `/settings/containers` (ADR-0005 §6.2; DESIGN.md S43), and what the container screens share:
//! the thumbnail, the long press.
//!
//! Top bar «‹ Настройки» · «Ёмкости»; a group of rows 56: the thumbnail 44, the name, «750 мл · по умолчанию», the
//! grip and the chevron (→ S44). The grip picks a row up: it gets the `accent` edge and «Выше» / «Ниже» instead of
//! the grip (each a `ReorderContainers`), a tap on the grip again puts it down. Under the group «Добавить ёмкость»
//! (off at 30: «Не больше 30») and what the default one is for. No containers: the empty state.

use std::rc::Rc;

use gpui::{
    AnyElement, Context, Div, ElementId, HitboxBehavior, InteractiveElement as _, IntoElement,
    LongPressEvent, MouseButton, ParentElement as _, Render, Role, StatefulInteractiveElement as _,
    Styled as _, Subscription, TouchPhase, Window, canvas, div, prelude::FluentBuilder as _, px,
};
use hz_core::containers::{Container, MAX_CONTAINERS, Ref};

use super::containers::{kind_icon, thumb_key, volume_line};
use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize, col, row,
        surface::{empty_state, group, ringed, skeleton_line},
        text,
    },
    design::{BODY, CAPTION, Look, R_CARD, look},
    icons::{Ic, icon},
    marks,
    photo::PhotoTile,
    shell::{
        Env,
        routes::{Route, Sheet},
    },
};

/// A container's picture: its photo in a circle, or the kind's icon in a `water_tint` circle.
pub fn thumb(l: &Look, c: &Container, size: f32) -> AnyElement {
    let key = thumb_key(c);
    if key.is_empty() {
        let p = l.p;
        return div()
            .size(px(size))
            .flex_none()
            .rounded(px(size / 2.))
            .bg(p.water_tint)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(kind_icon(c.kind), (size * 0.5).round(), p.water_ink))
            .into_any_element();
    }
    PhotoTile::new(key, size)
        .radius(size / 2.)
        .edge(160)
        .into_any_element()
}

/// The container of S31's tray: [`thumb`] with the cobalt rim (4,5 outside the box).
pub fn pic(l: &Look, c: &Container, size: f32) -> AnyElement {
    let key = thumb_key(c);
    if key.is_empty() {
        return kind_pic(l, kind_icon(c.kind), size);
    }
    PhotoTile::round(key, size).edge(160).into_any_element()
}

/// A vessel without a photo in the same rim.
pub fn kind_pic(l: &Look, ic: Ic, size: f32) -> AnyElement {
    let p = l.p;
    ringed(
        l,
        size,
        p.water_tint,
        icon(ic, (size * 0.42).round(), p.water_ink),
    )
    .into_any_element()
}

/// The long press of a touch screen (and the right click of a mouse) over an element: `on` runs once.
pub fn long_press(on: Action) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            let on = on.clone();
            window.on_mouse_event(move |e: &LongPressEvent, phase, window, cx| {
                if !phase.bubble()
                    || e.phase != TouchPhase::Started
                    || window.default_prevented()
                    || !hitbox.is_hovered(window)
                {
                    return;
                }
                window.prevent_default();
                cx.stop_propagation();
                crate::platform::haptic(cx, hz_core::platform::Haptic::Medium);
                on(window, cx);
            });
        },
    )
    .absolute()
    .inset_0()
}

/// The right click of a mouse on `d` runs `on` (the desktop's long press).
pub fn on_secondary(d: gpui::Stateful<Div>, on: Action) -> gpui::Stateful<Div> {
    d.on_mouse_down(MouseButton::Right, move |_, window, cx| on(window, cx))
}

/// Opens S45 over the current screen for `c` (the long press of a tile or a button).
pub fn amount_action(env: &Env, c: &Container) -> Action {
    let (nav, store, r) = (
        env.nav.clone(),
        env.stores.containers.clone(),
        c.reference(),
    );
    Rc::new(move |_, cx| {
        store.update(cx, |s, _| s.held());
        let target = r.clone();
        nav.update(cx, |n, cx| {
            n.open_sheet(Sheet::ContainerAmount { target }, cx)
        });
    })
}

/// Opens S44 for a new container (`None`) or one of the list.
pub fn editor_action(env: &Env, target: Option<Ref>) -> Action {
    let (nav, store) = (env.nav.clone(), env.stores.containers.clone());
    Rc::new(move |_, cx| {
        let t = target.clone();
        store.update(cx, |s, cx| s.open_editor(t.as_ref(), cx));
        nav.update(cx, |n, cx| n.open_sheet(Sheet::Container { target: t }, cx));
    })
}

pub struct ContainersScreen {
    env: Env,
    _subs: Vec<Subscription>,
}

impl ContainersScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subs = vec![cx.observe(&env.stores.containers, |_, _, cx| cx.notify())];
        env.stores.containers.update(cx, |c, cx| c.ensure(cx));
        Self { env, _subs: subs }
    }

    fn row(&self, l: &Look, c: &Container, i: usize, n: usize, moving: bool) -> AnyElement {
        let p = l.p;
        let r = c.reference();
        let key = match &r {
            Ref::Id(id) => format!("S43-row-{id}"),
            Ref::Client(cid) => format!("S43-row-{cid}"),
        };
        let store = self.env.stores.containers.clone();
        let grip = {
            let (store, r) = (store.clone(), r.clone());
            let name = format!("{key}-grip");
            div()
                .id(ElementId::Name(name.clone().into()))
                .relative()
                .size(px(44.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .role(Role::Button)
                .aria_label(if moving {
                    t!("Готово", "Done")
                } else {
                    t!("Переместить", "Move")
                })
                .child(icon(
                    if moving { Ic::Check } else { Ic::GripVertical },
                    20.,
                    if moving { p.accent_ink } else { p.ink3 },
                ))
                .child(marks::mark(name))
                .on_click(move |_, _, cx| store.update(cx, |s, cx| s.toggle_moving(&r, cx)))
        };
        let arrow = |by: i32| {
            let (store, r) = (store.clone(), r.clone());
            let up = by < 0;
            let name = format!("{key}-{}", if up { "up" } else { "down" });
            let on = if up { i > 0 } else { i + 1 < n };
            div()
                .id(ElementId::Name(name.clone().into()))
                .relative()
                .size(px(44.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .role(Role::Button)
                .aria_label(if up {
                    t!("Выше", "Up")
                } else {
                    t!("Ниже", "Down")
                })
                .child(icon(
                    if up { Ic::ChevronUp } else { Ic::ChevronDown },
                    22.,
                    if on { p.ink } else { p.ink_disabled },
                ))
                .child(marks::mark(name))
                .when(on, |d| {
                    d.cursor_pointer()
                        .on_click(move |_, _, cx| store.update(cx, |s, cx| s.move_by(&r, by, cx)))
                })
        };
        let open = editor_action(&self.env, Some(r.clone()));
        let body = row()
            .id(ElementId::Name(format!("{key}-open").into()))
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(px(16.))
            .cursor_pointer()
            .role(Role::Button)
            .aria_label(format!("{}, {}", c.name, volume_line(c)))
            .child(pic(l, c, 44.))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        text(l, BODY, p.ink, c.name.clone())
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis(),
                    )
                    .child(text(l, CAPTION, p.ink3, volume_line(c))),
            )
            .when(!moving, |d| d.child(icon(Ic::ChevronRight, 20., p.ink3)))
            .child(marks::mark(key.clone()))
            .on_click(move |_, window, cx| open(window, cx));
        row()
            .min_h(px(68.))
            .pl(px(18.))
            .pr(px(4.))
            .gap(px(4.))
            .when(i > 0, |r| r.border_t_1().border_color(p.line))
            .when(moving, |r| {
                r.bg(p.accent_tint)
                    .border_2()
                    .border_color(p.accent)
                    .rounded(px(R_CARD))
            })
            .child(body)
            .when(moving, |d| d.child(arrow(-1)).child(arrow(1)))
            .child(grip)
            .into_any_element()
    }
}

impl Render for ContainersScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (list, loaded, moving, full) = {
            let s = self.env.stores.containers.read(cx);
            (s.list(), s.loaded(), s.moving.clone(), s.full())
        };
        let nav = self.env.nav.clone();
        let back: Action = Rc::new(move |_, cx| {
            nav.update(cx, |n, cx| {
                n.back(cx);
            })
        });
        let back_label = self.env.nav.read(cx).back_label(&Route::Containers);
        let n = list.len();
        let add = {
            let open = editor_action(&self.env, None);
            Btn::new("S43-add", BtnKind::Secondary, BtnSize::M)
                .icon(Ic::Plus)
                .label(t!("Добавить ёмкость", "Add a container"))
                .block()
                .disabled(full)
                .mark("S43-add")
                .on_click(move |_, window, cx| open(window, cx))
        };
        let body = col().px(px(16.)).pt(px(8.)).pb(px(24.)).gap(px(12.));
        let body = if !loaded {
            body.child(group(&l).p(px(16.)).gap(px(12.)).children((0..3).map(|i| {
                skeleton_line(
                    &l,
                    ElementId::Name(format!("S43-skeleton-{i}").into()),
                    0.6,
                    14.,
                )
            })))
        } else if n == 0 {
            body.child(empty_state(
                &l,
                Ic::Milk,
                120.,
                t!("Ёмкостей пока нет", "No containers yet"),
                t!(
                    "Сфотографируй бутылку, стакан или кружку — запомню объём",
                    "Take a photo of a bottle, a glass or a mug — I'll remember the volume"
                ),
                None,
            ))
            .child(add)
        } else {
            body.child(
                group(&l).children(list.iter().enumerate().map(|(i, c)| {
                    let m = moving.as_ref().is_some_and(|r| c.is(r));
                    self.row(&l, c, i, n, m)
                })),
            )
            .child(add)
            .when(full, |b| {
                b.child(
                    text(
                        &l,
                        CAPTION,
                        p.ink3,
                        tf!("Не больше {MAX_CONTAINERS}", "At most {MAX_CONTAINERS}"),
                    )
                    .px(px(4.)),
                )
            })
            .child(
                text(
                    &l,
                    CAPTION,
                    p.ink3,
                    t!(
                        "По умолчанию — та, что я беру, когда пишешь «выпил бутылку». Порядок — как на экране «Вода».",
                        "The default one is what I use when you write “drank a bottle”. The order is the one on the Water screen."
                    ),
                )
                .px(px(4.)),
            )
        };
        col()
            .size_full()
            .bg(p.bg)
            .child(crate::components::chrome::top_bar(
                &l,
                Some((back_label.into(), back)),
                t!("Ёмкости", "Containers"),
                None,
            ))
            .child(
                div()
                    .id("S43-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}
