//! S19's text sheet «Напиши, что съел» (DESIGN.md §10 S19): a multi-line composer (three lines visible) with the
//! placeholder «на обед тарелка борща и два куска хлеба»; the chips «сейчас» / «другое время» (the time sheet →
//! `SubmitText.eaten_at`); «Отправить». The words live in the capture store, so they survive the time sheet.

use std::rc::Rc;

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{InputEvent, Textarea, TextareaState};
use hz_core::platform::KeyboardKind;

use super::parts::{HeaderEnd, sheet_header};
use crate::{
    components::{Btn, BtnKind, BtnSize, chips::answer_chip, col, row},
    design::{BODY, Look, look},
    fmt,
    icons::{Ic, icon},
    marks,
    platform::{keyboard, keyboard_down_on_release},
    shell::{
        Env,
        routes::{Sheet, SheetTarget},
    },
};

pub struct TextSheet {
    env: Env,
    input: Entity<TextareaState>,
    focused: bool,
    _subs: Vec<Subscription>,
}

impl TextSheet {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let start = env.stores.capture.read(cx).text.clone();
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("на обед тарелка борща и два куска хлеба")
                .auto_grow(3, 6)
                .default_value(start)
        });
        let capture = env.stores.capture.clone();
        let subs = vec![
            cx.observe(&env.stores.capture, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &input,
                window,
                move |this, input, ev: &InputEvent, _, cx| match ev {
                    InputEvent::Change => {
                        let v = input.read(cx).value().to_string();
                        capture.update(cx, |c, cx| c.set_text(v, cx));
                    }
                    InputEvent::Focus => {
                        this.focused = true;
                        keyboard(cx, true, KeyboardKind::Default);
                        cx.notify();
                    }
                    InputEvent::Blur => {
                        this.focused = false;
                        keyboard(cx, false, KeyboardKind::Default);
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => {}
                },
            ),
        ];
        keyboard_down_on_release(cx, |this: &Self| this.focused);
        Self {
            env,
            input,
            focused: false,
            _subs: subs,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sent = self
            .env
            .stores
            .capture
            .update(cx, |c, cx| c.submit_text(cx));
        if sent {
            self.input.update(cx, |s, cx| s.set_value("", window, cx));
            self.env.nav.update(cx, |n, cx| n.close_sheet(cx));
        }
    }
}

/// «вчера, 21:40» / «сегодня, 9:00» for the time chip.
fn when_label(day: jiff::civil::Date, at: crate::fmt::Clock, today: jiff::civil::Date) -> String {
    format!("{}, {}", fmt::day_label(day, today), at.sentence())
}

impl Render for TextSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l: Look = look(cx);
        let p = l.p;
        let capture = self.env.stores.capture.read(cx);
        let when = capture.text_when;
        let empty = capture.text.trim().is_empty();
        let today = self.env.stores.inbox.read(cx).today;
        let nav = self.env.nav.clone();
        let close: crate::components::Action =
            Rc::new(move |_, cx| nav.update(cx, |n, cx| n.close_sheet(cx)));
        let (edge_w, edge_c) = if self.focused {
            (2.0, p.focus)
        } else {
            (1.5, p.field)
        };
        let env = self.env.clone();
        let field = row()
            .items_end()
            .min_h(px(48.))
            .pl(px(16. - edge_w))
            .pr(px(4. - edge_w).max(px(0.)))
            .py(px(10. - edge_w))
            .gap(px(8.))
            .rounded(px(20.))
            .bg(p.surface)
            .border(px(edge_w))
            .border_color(edge_c)
            .when(self.focused, |d| {
                d.shadow(vec![gpui::BoxShadow {
                    color: p.accent_tint,
                    offset: gpui::point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(4.),
                    inset: false,
                }])
            })
            .child(
                div().flex_1().min_w_0().py(px(1.)).child(
                    l.role(Textarea::new(&self.input).appearance(false), BODY)
                        .px_0()
                        .py_0()
                        .text_color(p.ink),
                ),
            )
            .child(
                div()
                    .id("S19-text-mic")
                    .relative()
                    .size(px(44.))
                    .my(px(-8.))
                    .rounded(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label("Наговорить")
                    .child(icon(Ic::Mic, 22., p.ink2))
                    .child(marks::mark("S19-text-mic"))
                    .on_click(move |_, _, cx| {
                        env.stores
                            .capture
                            .update(cx, |c, cx| c.open_new_draft_voice(cx));
                        env.nav.update(cx, |n, cx| n.open_sheet(Sheet::Voice, cx));
                    }),
            );
        let capture_now = self.env.stores.capture.clone();
        let nav_when = self.env.nav.clone();
        let other_label = match when {
            Some((day, at)) => when_label(day, at, today),
            None => "другое время".to_string(),
        };
        let chips = row()
            .mt(px(12.))
            .gap(px(6.))
            .flex_wrap()
            .child(answer_chip(
                &l,
                "S19-text-now",
                "сейчас",
                when.is_none(),
                move |_, _, cx| capture_now.update(cx, |c, cx| c.set_text_when(None, cx)),
            ))
            .child(answer_chip(
                &l,
                "S19-text-when",
                &other_label,
                when.is_some(),
                move |_, _, cx| {
                    nav_when.update(cx, |n, cx| {
                        n.open_sheet(
                            Sheet::When {
                                target: SheetTarget::Text,
                            },
                            cx,
                        )
                    })
                },
            ));
        let me = cx.entity().downgrade();
        col()
            .child(sheet_header(
                &l,
                "S19-text",
                Sheet::Text.title(),
                HeaderEnd::Close(close),
                12.,
            ))
            .child(
                div()
                    .relative()
                    .child(field)
                    .child(marks::mark("S19-text-field")),
            )
            .child(chips)
            .child(
                div().mt(px(16.)).child(
                    Btn::new("S19-text-send", BtnKind::Primary, BtnSize::L)
                        .label("Отправить")
                        .icon(Ic::ArrowUp)
                        .block()
                        .disabled(empty)
                        .mark("S19-text-send")
                        .on_click(move |_, window, cx| {
                            let _ = me.update(cx, |s, cx| s.submit(window, cx));
                        }),
                ),
            )
    }
}
