//! S20 · Наговорить — the sheet (DESIGN.md §10 S20, §9.9).
//!
//! `H2` «Наговори, что съел» and «Отмена»; the transcript panel (`subtle`, radius 14, min 96) with the live text
//! and its caret, «расшифровываю на сервере, текст можно поправить»; the recording row: a red dot, «0:06» and the
//! level bars; «Можно назвать время: «вчера в восемь вечера».»; «Заново» and «Отправить» (`SubmitVoice`, or
//! `SubmitText` when the transcript was corrected). On first use the microphone primer takes the panel's place.
//! A tap on the transcript stops the recording and lets the person correct the text. The panel holds six lines and
//! scrolls, following the live text, so the buttons stay in view through a long recording.
//!
//! Leaving the sheet any other way than «Отправить» (the scrim, a drag, another sheet) is «Отмена»: the recorder
//! stops and nothing goes out.

use std::rc::Rc;

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{InputEvent, Textarea, TextareaState};
use hz_core::platform::KeyboardKind;

use super::{
    parts::{HeaderEnd, sheet_header},
    store::VoicePhase,
};
use crate::{
    components::{Action, Btn, BtnKind, BtnSize, col, row, text},
    design::{BODY, CAPTION, LABEL, Look, R_LG, look},
    icons::{Ic, icon, icon_w},
    marks,
    platform::{keyboard, keyboard_down_on_release},
    shell::{Env, routes::Sheet},
    stores::VoiceFor,
};

/// Bars of the meter (3 wide, gap 3): the last levels, then dim slots for what is still to come.
pub const BARS: usize = 36;
/// Lines of the live transcript before it scrolls (the editor grows to as many).
const TRANSCRIPT_LINES: f32 = 6.;

pub struct VoiceSheet {
    env: Env,
    editor: Entity<TextareaState>,
    /// The transcript editor has the focus (and raised the keyboard).
    editor_focused: bool,
    editing_shown: bool,
    sending: bool,
    /// The live transcript's scroll, kept at its end while the recording runs.
    transcript_scroll: ScrollHandle,
    transcript_len: usize,
    _subs: Vec<Subscription>,
}

impl VoiceSheet {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Что съел и сколько")
                .auto_grow(2, 6)
        });
        let capture = env.stores.capture.clone();
        let subs = vec![
            cx.observe_in(&env.stores.capture, window, |this, capture, window, cx| {
                this.follow(&capture, window, cx)
            }),
            // Closed by the scrim, a drag or another sheet: «Отмена».
            cx.observe(&env.nav, |this, nav, cx| {
                if nav.read(cx).sheet() != Some(&Sheet::Voice) {
                    this.env
                        .stores
                        .capture
                        .update(cx, |c, cx| c.abandon(VoiceFor::NewDraft, cx));
                }
            }),
            cx.on_release(|this: &mut Self, cx| {
                let capture = this.env.stores.capture.clone();
                cx.defer(move |cx| capture.update(cx, |c, cx| c.abandon(VoiceFor::NewDraft, cx)));
            }),
            cx.subscribe_in(
                &editor,
                window,
                move |this, input, ev: &InputEvent, _, cx| match ev {
                    InputEvent::Change => {
                        let v = input.read(cx).value().to_string();
                        capture.update(cx, |c, cx| c.edit_transcript(v, cx));
                    }
                    InputEvent::Focus => {
                        this.editor_focused = true;
                        keyboard(cx, true, KeyboardKind::Default);
                    }
                    InputEvent::Blur => {
                        this.editor_focused = false;
                        keyboard(cx, false, KeyboardKind::Default);
                    }
                    InputEvent::PressEnter { .. } => {}
                },
            ),
        ];
        // Opened by the «+» sheet or the text sheet: the session is there already (or the primer).
        env.stores
            .capture
            .update(cx, |c, cx| c.open_new_draft_voice(cx));
        keyboard_down_on_release(cx, |this: &Self| this.editor_focused);
        Self {
            env,
            editor,
            editor_focused: false,
            editing_shown: false,
            sending: false,
            transcript_scroll: ScrollHandle::new(),
            transcript_len: 0,
            _subs: subs,
        }
    }

    /// Follows the session: the editor gets the transcript once recording stops; a finished send closes the sheet.
    fn follow(
        &mut self,
        capture: &Entity<super::store::CaptureStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let voice = capture.read(cx).voice().cloned();
        // The live text grows at the bottom of its panel: keep its end in view.
        let len = voice.as_ref().map_or(0, |v| v.transcript.len());
        if len != self.transcript_len {
            self.transcript_len = len;
            if voice
                .as_ref()
                .is_some_and(|v| v.phase == VoicePhase::Recording)
            {
                self.transcript_scroll.scroll_to_bottom();
            }
        }
        match &voice {
            Some(v) if v.phase == VoicePhase::Editing && !self.editing_shown => {
                self.editing_shown = true;
                let t = v.transcript.clone();
                self.editor.update(cx, |e, cx| {
                    e.set_value(t, window, cx);
                    e.focus(window, cx);
                });
            }
            Some(v) if v.phase == VoicePhase::Recording => self.editing_shown = false,
            Some(v) if v.phase == VoicePhase::Sending => self.sending = true,
            None if self.sending => {
                // The core took the recording: the sheet closes (the store says «Отправил — черновик появится…»).
                self.sending = false;
                self.env.nav.update(cx, |n, cx| n.close_sheet(cx));
            }
            _ => {}
        }
        cx.notify();
    }
}

/// The level bars: `levels` (0..1) as 3 px bars 4–36 tall, gap 3, then dim 4 px slots up to `BARS`.
pub fn level_bars(l: &Look, levels: &[f32], live: bool) -> gpui::Div {
    let p = l.p;
    let shown = &levels[levels.len().saturating_sub(BARS)..];
    let colour = if live { p.accent } else { p.ink3 };
    let mut bars = row().gap(px(3.)).h(px(40.));
    for v in shown {
        bars = bars.child(
            div()
                .w(px(3.))
                .h(px(4. + 32. * v.clamp(0., 1.)))
                .rounded(px(2.))
                .bg(colour),
        );
    }
    for _ in shown.len()..BARS {
        bars = bars.child(
            div()
                .w(px(3.))
                .h(px(4.))
                .rounded(px(2.))
                .bg(colour)
                .opacity(0.35),
        );
    }
    bars
}

impl Render for VoiceSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let capture = self.env.stores.capture.clone();
        let voice = capture.read(cx).voice().cloned();
        let nav = self.env.nav.clone();
        let cancel: Action = {
            let capture = capture.clone();
            Rc::new(move |_, cx| {
                capture.update(cx, |c, cx| c.cancel_voice(cx));
                nav.update(cx, |n, cx| n.close_sheet(cx));
            })
        };
        let mut sheet = col().child(sheet_header(
            &l,
            "S20",
            Sheet::Voice.title(),
            HeaderEnd::Text("Отмена", cancel.clone()),
            8.,
        ));
        let Some(v) = voice else {
            return sheet;
        };
        if v.phase == VoicePhase::Primer {
            let allow = capture.clone();
            return sheet
                .child(
                    col()
                        .gap(px(6.))
                        .p(px(14.))
                        .rounded(px(R_LG))
                        .bg(p.subtle)
                        .child(
                            row()
                                .gap(px(8.))
                                .child(icon(Ic::Mic, 18., p.accent_ink))
                                .child(text(&l, LABEL, p.ink, "Нужен микрофон")),
                        )
                        .child(text(
                            &l,
                            BODY,
                            p.ink2,
                            "Нужен микрофон, чтобы наговорить еду. Запись уходит на сервер для расшифровки и не хранится.",
                        )),
                )
                .child(
                    row()
                        .mt(px(16.))
                        .gap(px(10.))
                        .child(
                            Btn::new("S20-later", BtnKind::Secondary, BtnSize::L)
                                .label("Не сейчас")
                                .mark("S20-later")
                                .on_click(move |_, w, cx| cancel(w, cx)),
                        )
                        .child(
                            Btn::new("S20-allow", BtnKind::Primary, BtnSize::L)
                                .label("Разрешить")
                                .icon(Ic::Mic)
                                .grow()
                                .mark("S20-allow")
                                .on_click(move |_, _, cx| {
                                    allow.update(cx, |c, cx| c.allow_mic(cx))
                                }),
                        ),
                );
        }
        let recording = v.phase == VoicePhase::Recording;
        let editing = v.phase == VoicePhase::Editing;
        let sending = v.phase == VoicePhase::Sending;
        // The transcript: live text with the caret while recording; an editor once stopped.
        let pause = capture.clone();
        let mut panel = col()
            .id("S20-transcript")
            .relative()
            .min_h(px(96.))
            .pt(px(14.))
            .px(px(14.))
            .pb(px(16.))
            .rounded(px(R_LG))
            .bg(p.subtle)
            .role(Role::TextInput)
            .aria_label("Расшифровка");
        let max_text_h = f32::from(l.line(BODY)) * TRANSCRIPT_LINES;
        if editing {
            panel = panel.child(
                l.role(Textarea::new(&self.editor).appearance(false), BODY)
                    .px_0()
                    .py_0()
                    .text_color(p.ink),
            );
        } else {
            let caret = div()
                .w(px(2.))
                .h(px(22.))
                .ml(px(1.))
                .bg(p.accent)
                .flex_none();
            let body = if v.transcript.is_empty() {
                l.role(div(), BODY)
                    .text_color(p.ink3)
                    .flex()
                    .items_center()
                    .child(caret)
                    .into_any_element()
            } else {
                // The caret rides at the end of the last line: an inline-like run of words and the caret.
                words_with_caret(&l, &v.transcript, recording)
            };
            panel = panel
                .cursor_pointer()
                .child(
                    div()
                        .id("S20-transcript-text")
                        .max_h(px(max_text_h))
                        .overflow_y_scroll()
                        .track_scroll(&self.transcript_scroll)
                        .child(body),
                )
                .on_click(move |_, _, cx| pause.update(cx, |c, cx| c.pause_voice(cx)));
        }
        panel = panel
            .child(
                text(
                    &l,
                    CAPTION,
                    p.ink3,
                    "расшифровываю на сервере, текст можно поправить",
                )
                .mt(px(6.)),
            )
            .child(marks::mark("S20-transcript"));
        sheet = sheet.child(panel);
        // The recording row, or what went wrong.
        if let VoicePhase::Failed(msg) = &v.phase {
            let nav = self.env.nav.clone();
            let capture = capture.clone();
            sheet = sheet.child(
                row()
                    .mt(px(16.))
                    .gap(px(8.))
                    .child(icon_w(Ic::CircleX, 16., 2.2, p.bad_ink))
                    .child(text(&l, CAPTION, p.bad_ink, msg.clone()).flex_1())
                    .child(
                        Btn::new("S20-write", BtnKind::Tertiary, BtnSize::S)
                            .label("Написать текстом")
                            .color(p.accent_ink)
                            .pad_x(6.)
                            .mark("S20-write")
                            .on_click(move |_, _, cx| {
                                capture.update(cx, |c, cx| c.cancel_voice(cx));
                                nav.update(cx, |n, cx| n.open_sheet(Sheet::Text, cx));
                            }),
                    ),
            );
        } else {
            sheet = sheet.child(
                row()
                    .id("S20-recording")
                    .mt(px(16.))
                    .gap(px(12.))
                    .child(
                        row()
                            .gap(px(6.))
                            .child(div().size(px(10.)).rounded(px(5.)).bg(if recording {
                                p.bad
                            } else {
                                p.ink3
                            }))
                            .child(text(&l, LABEL, p.ink, v.clock())),
                    )
                    .child(level_bars(&l, &v.levels, recording))
                    .role(Role::Timer)
                    .aria_label(format!("Запись {}", v.clock())),
            );
        }
        sheet = sheet.child(
            row()
                .mt(px(8.))
                .gap(px(6.))
                .child(icon(Ic::Info, 15., p.ink3))
                .child(text(
                    &l,
                    CAPTION,
                    p.ink3,
                    "Можно назвать время: «вчера в восемь вечера».",
                )),
        );
        let restart = capture.clone();
        let send = capture.clone();
        // A recording kept after a failed upload goes again.
        let can_send = !sending && (!v.transcript.trim().is_empty() || recording || v.kept);
        let restart_btn = Btn::new("S20-restart", BtnKind::Secondary, BtnSize::L)
            .label("Заново")
            .icon(Ic::RotateCcw)
            .disabled(sending)
            .mark("S20-restart")
            .on_click(move |_, _, cx| restart.update(cx, |c, cx| c.restart_voice(cx)));
        let send_btn = Btn::new("S20-send", BtnKind::Primary, BtnSize::L)
            .label("Отправить")
            .icon(Ic::ArrowUp)
            .busy(sending)
            .disabled(!can_send && !sending)
            .mark("S20-send")
            .on_click(move |_, _, cx| send.update(cx, |c, cx| c.send_voice(cx)));
        if l.large_text() {
            sheet.child(
                col()
                    .mt(px(16.))
                    .gap(px(8.))
                    .child(send_btn.block())
                    .child(restart_btn.block()),
            )
        } else {
            sheet.child(
                row()
                    .mt(px(16.))
                    .gap(px(10.))
                    .child(restart_btn)
                    .child(send_btn.grow()),
            )
        }
    }
}

/// The transcript as a run of words that wraps like text, the caret after the last word (blinking is not
/// needed: the live text moves on its own).
fn words_with_caret(l: &Look, transcript: &str, live: bool) -> gpui::AnyElement {
    let p = l.p;
    let words: Vec<&str> = transcript.split_whitespace().collect();
    let n = words.len();
    let mut run = l.role(row(), BODY).flex_wrap().text_color(p.ink);
    for (i, w) in words.into_iter().enumerate() {
        let last = i + 1 == n;
        let word = div().child(if last {
            w.to_string()
        } else {
            format!("{w}\u{00A0}")
        });
        // A plain space would collapse at the end of a flex item: the no-break one keeps the gap; the last word
        // carries the caret so it never wraps alone.
        run = run.child(if last {
            row()
                .child(word)
                .when(live, |r| {
                    r.child(div().w(px(2.)).h(px(22.)).ml(px(1.)).bg(p.accent))
                })
                .into_any_element()
        } else {
            word.into_any_element()
        });
    }
    run.into_any_element()
}
