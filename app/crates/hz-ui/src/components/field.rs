//! Fields (DESIGN.md §9.8) and the composer (§9.9). Both own a gpui-component `InputState` and draw their own
//! chrome; the soft keyboard and its layout follow the focus (`crate::keyboard`).

use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use hz_core::platform::KeyboardKind;

use super::{col, row, text};
use crate::{
    design::{BODY, LABEL, Look, NUM_M, R_LG, look, sh_focus},
    icons::{Ic, icon, icon_w},
    keyboard::{KeepsKeyboard as _, SoftField as _, field_with_note, show_field},
};

/// What the person sees under a field.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldNote {
    None,
    /// `circle-x` in the field, a `bad_ink` message under it (empty: the words are elsewhere, over the button).
    Error(SharedString),
    /// `circle-check` 18 + a `good_ink` message under it.
    Success(SharedString),
}

/// Emitted by [`TextField`] and [`Composer`].
#[derive(Clone, Debug, PartialEq)]
pub enum FieldEvent {
    Changed(String),
    Submit(String),
}

type Trailing = Box<dyn Fn(&Look, &mut Window, &mut Context<TextField>) -> gpui::AnyElement>;

/// A text or number field: 56 tall (52 in the wizard), radius 18, `surface`, 1,5 px `field` edge, value in
/// `NUM_M` for codes and numbers, a unit in `LABEL` `ink3` at the right. Focus: 2 px `focus` (cobalt)
/// + a 4 px `rim_tint` halo. Error: 2 px `bad`.
pub struct TextField {
    pub input: Entity<InputState>,
    kind: KeyboardKind,
    numeric_value: bool,
    unit: Option<SharedString>,
    height: f32,
    note: FieldNote,
    trailing: Option<Trailing>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<FieldEvent> for TextField {}

impl TextField {
    pub fn new(
        placeholder: &str,
        kind: KeyboardKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = placeholder.to_string();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe_in(
            &input,
            window,
            |_, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Focus | InputEvent::Blur => {}
                InputEvent::Change => {
                    let v = input.read(cx).value().to_string();
                    cx.emit(FieldEvent::Changed(v));
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let v = input.read(cx).value().to_string();
                    cx.emit(FieldEvent::Submit(v));
                    // Enter of a hardware keyboard or Android's «Готово»: the field is done with.
                    window.blur(cx);
                }
            },
        );
        Self {
            input,
            kind,
            numeric_value: !matches!(kind, KeyboardKind::Default | KeyboardKind::Email),
            unit: None,
            height: 56.,
            note: FieldNote::None,
            trailing: None,
            _subs: vec![sub],
        }
    }

    /// «лет», «см», «кг» at the right.
    pub fn with_unit(mut self, unit: &str) -> Self {
        self.unit = Some(unit.to_string().into());
        self
    }

    /// 52 in the targets wizard.
    pub fn with_height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }

    /// An element inside the field at the right («Вставить»).
    pub fn with_trailing(
        mut self,
        f: impl Fn(&Look, &mut Window, &mut Context<TextField>) -> gpui::AnyElement + 'static,
    ) -> Self {
        self.trailing = Some(Box::new(f));
        self
    }

    pub fn set_note(&mut self, note: FieldNote, cx: &mut Context<Self>) {
        if self.note != note {
            self.note = note;
            cx.notify();
        }
    }

    /// Gives the field the focus and brings it into view with its message: what a failed save calls on the first
    /// field that is wrong.
    pub fn show(&self, window: &mut Window, cx: &mut App) {
        show_field(&self.input, window, cx);
    }

    pub fn value(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    pub fn set_value(&mut self, v: &str, window: &mut Window, cx: &mut Context<Self>) {
        let v = v.to_string();
        self.input.update(cx, |s, cx| s.set_value(v, window, cx));
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let focus = self.input.read(cx).focus_handle(cx);
        let focused = focus.is_focused(window);
        let (edge_w, edge_c) = match (&self.note, focused) {
            (FieldNote::Error(_), _) => (2.0, p.bad),
            (_, true) => (2.0, p.focus),
            _ => (1.5, p.field),
        };
        let bare = matches!(&self.note, FieldNote::Error(m) if m.is_empty());
        let trailing = self.trailing.as_ref().map(|f| f(&l, window, cx));
        let value_role = if self.numeric_value { NUM_M } else { BODY };
        let field = l
            .role(row(), value_role)
            .h(px(self.height))
            .pl(px(16. - edge_w))
            .pr(px(8. - edge_w).max(px(2.)))
            .gap(px(10.))
            .rounded(px(R_LG))
            .bg(p.surface)
            .border(px(edge_w))
            .border_color(edge_c)
            .text_color(p.ink)
            .when(focused && !matches!(self.note, FieldNote::Error(_)), |d| {
                d.shadow(sh_focus(&p))
            })
            // The input's own size presets come first; the role, the colours and no padding override them.
            .child(
                div().flex_1().min_w_0().child(
                    l.role(Input::new(&self.input).appearance(false), value_role)
                        .px_0()
                        .py_0()
                        .text_color(p.ink),
                ),
            )
            // A narrow field marked wrong without words gives the unit's room to the number being fixed.
            .when_some(self.unit.clone().filter(|_| !bare), |d, u| {
                d.child(text(&l, LABEL, p.ink3, u).mr(px(8.)))
            })
            .when(matches!(self.note, FieldNote::Error(_)), |d| {
                d.child(div().mr(px(8.)).child(icon(Ic::CircleX, 20., p.bad_ink)))
            })
            .children(trailing)
            .soft_field(&self.input, self.kind);
        let note = match &self.note {
            FieldNote::None => None,
            // The edge alone: the words are elsewhere (a rule of several fields).
            FieldNote::Error(m) if m.is_empty() => None,
            FieldNote::Error(m) => Some(text(&l, LABEL, p.bad_ink, m.clone()).mt(px(6.))),
            FieldNote::Success(m) => Some(
                row()
                    .items_start()
                    .gap(px(6.))
                    .mt(px(6.))
                    .child(
                        div()
                            .pt(px(1.))
                            .child(icon(Ic::CircleCheck, 18., p.good_ink)),
                    )
                    .child(text(&l, LABEL, p.good_ink, m.clone())),
            ),
        };
        col()
            .relative()
            .w_full()
            .child(field)
            .children(note)
            .child(field_with_note(&self.input))
    }
}

/// The Telegram key as typed (§9.8): upper-cased, spaces and dashes ignored, Crockford aliases folded
/// (O→0, I/L→1), letters outside Crockford's alphabet dropped, a dash after 4; at most 8 symbols.
pub fn normalize_key(raw: &str) -> String {
    let mut out = String::with_capacity(9);
    let mut n = 0;
    for c in raw.chars() {
        let c = match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        let ok = c.is_ascii_digit() || (c.is_ascii_uppercase() && c != 'U');
        if !ok || n == 8 {
            continue;
        }
        if n == 4 {
            out.push('-');
        }
        out.push(c);
        n += 1;
    }
    out
}

/// A complete key («7K3M-Q9PX»): eight Crockford symbols.
pub fn key_complete(normalized: &str) -> bool {
    normalized.chars().filter(|c| *c != '-').count() == 8
}

/// The composer's mode.
#[derive(Clone, Debug, PartialEq)]
pub enum ComposerMode {
    /// Empty: the mic.
    Idle,
    /// Text typed: the mic becomes a 40 round `accent` send.
    Typing,
    /// Recording: 2 px `accent` edge, a red dot, the timer and live level bars, the send.
    Recording { seconds: u32, levels: Vec<f32> },
}

/// A request of the composer to its owner.
#[derive(Clone, Debug, PartialEq)]
pub enum ComposerEvent {
    /// Send the typed text (`AmendDraft`, `SubmitText`).
    SendText(String),
    /// Start voice input.
    StartVoice,
    /// Stop and send the recording (`Transcribe` / `SubmitVoice`).
    SendVoice,
}

/// The composer of every screen one writes the AI on: a `subtle` pill, min 48, radius 24, with the placeholder
/// «Поправить словами…», and the round button (48) at its right: the mic, `accent` with the arrow once there is
/// something to send.
pub struct Composer {
    pub input: Entity<InputState>,
    mode: ComposerMode,
    /// The e2e mark of its mic / send button: `<mark>-send`.
    mark: Option<SharedString>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ComposerEvent> for Composer {}

impl Composer {
    pub fn new(placeholder: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholder = placeholder.to_string();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Focus | InputEvent::Blur => {}
                InputEvent::Change => {
                    let empty = input.read(cx).value().trim().is_empty();
                    if !matches!(this.mode, ComposerMode::Recording { .. }) {
                        this.mode = if empty {
                            ComposerMode::Idle
                        } else {
                            ComposerMode::Typing
                        };
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.send(window, cx),
            },
        );
        Self {
            input,
            mode: ComposerMode::Idle,
            mark: None,
            _subs: vec![sub],
        }
    }

    /// Names the composer for the e2e driver: its mic / send button is marked `<name>-send`.
    pub fn with_mark(mut self, name: &str) -> Self {
        self.mark = Some(format!("{name}-send").into());
        self
    }

    pub fn mode(&self) -> &ComposerMode {
        &self.mode
    }

    /// The recorder's state, from the owner (timer and levels while recording).
    pub fn set_recording(&mut self, rec: Option<(u32, Vec<f32>)>, cx: &mut Context<Self>) {
        self.mode = match rec {
            Some((seconds, levels)) => ComposerMode::Recording { seconds, levels },
            None if self.input.read(cx).value().trim().is_empty() => ComposerMode::Idle,
            None => ComposerMode::Typing,
        };
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            ComposerMode::Recording { .. } => cx.emit(ComposerEvent::SendVoice),
            _ => {
                let text = self.input.read(cx).value().trim().to_string();
                if text.is_empty() {
                    return;
                }
                cx.emit(ComposerEvent::SendText(text));
                self.input.update(cx, |s, cx| s.set_value("", window, cx));
                self.mode = ComposerMode::Idle;
                cx.notify();
            }
        }
    }

    fn on_trailing(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            ComposerMode::Idle => cx.emit(ComposerEvent::StartVoice),
            _ => self.send(window, cx),
        }
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let focus = self.input.read(cx).focus_handle(cx);
        let recording = matches!(self.mode, ComposerMode::Recording { .. });
        let (edge_w, edge_c) = if recording {
            (2.0, p.accent)
        } else if focus.is_focused(window) {
            (2.0, p.focus)
        } else {
            (1.5, p.field)
        };
        let trailing = match self.mode {
            ComposerMode::Idle => div()
                .size(px(48.))
                .rounded_full()
                .bg(p.subtle)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(Ic::Mic, 22., p.ink)),
            _ => div()
                .size(px(48.))
                .rounded_full()
                .bg(p.accent)
                .flex()
                .items_center()
                .justify_center()
                .child(icon_w(Ic::ArrowUp, 22., 2.4, p.accent_on)),
        };
        let label = match self.mode {
            ComposerMode::Idle => t!("Голосом", "Voice"),
            _ => t!("Отправить", "Send"),
        };
        let middle = match &self.mode {
            ComposerMode::Recording { seconds, levels } => row()
                .flex_1()
                .gap(px(8.))
                .child(div().size(px(9.)).rounded(px(4.5)).bg(p.bad))
                .child(text(
                    &l,
                    LABEL,
                    p.ink,
                    format!("{}:{:02}", seconds / 60, seconds % 60),
                ))
                .child(row().gap(px(2.)).children(levels.iter().map(|v| {
                    div()
                        .w(px(3.))
                        .h(px(4. + 18. * v.clamp(0., 1.)))
                        .rounded(px(1.5))
                        .bg(p.accent)
                })))
                .into_any_element(),
            _ => div()
                .flex_1()
                .min_w_0()
                .child(
                    l.role(Input::new(&self.input).appearance(false), BODY)
                        .px_0()
                        .py_0()
                        .text_color(p.ink),
                )
                .into_any_element(),
        };
        let button = div()
            .id("composer-send")
            .relative()
            .flex_none()
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label(label)
            .child(trailing)
            .children(self.mark.clone().map(crate::marks::mark))
            .keeps_keyboard()
            .on_click(cx.listener(Self::on_trailing));
        let pill = row()
            .min_h(px(48.))
            .pl(px(16. - edge_w))
            .gap(px(8.))
            .rounded(px(24.))
            .bg(p.subtle)
            .border(px(edge_w))
            .border_color(edge_c)
            .child(middle);
        // At rest the pill has no edge of its own.
        let edge_c = if edge_w < 2. { p.subtle } else { edge_c };
        row()
            .gap(px(8.))
            .child(
                pill.flex_1()
                    .min_w_0()
                    .pr(px(16. - edge_w))
                    .border_color(edge_c)
                    .soft_field(&self.input, KeyboardKind::Default),
            )
            .child(button)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_normalised_as_typed() {
        assert_eq!(normalize_key("7k3m"), "7K3M");
        assert_eq!(normalize_key("7k3mq"), "7K3M-Q");
        assert_eq!(normalize_key("7K3M-Q9PX"), "7K3M-Q9PX");
        assert_eq!(normalize_key(" 7k3m q9px "), "7K3M-Q9PX");
        assert_eq!(normalize_key("hz7k-3mq9"), "HZ7K-3MQ9");
        // Crockford aliases and the excluded U; extra symbols are dropped.
        assert_eq!(normalize_key("o1il-uu0q9px"), "0111-0Q9P");
        assert_eq!(normalize_key("7K3M-Q9PX-EXTRA"), "7K3M-Q9PX");
        assert!(key_complete(&normalize_key("7k3mq9px")));
        assert!(!key_complete(&normalize_key("7k3mq9p")));
    }
}
