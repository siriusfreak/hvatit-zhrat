//! S46 · Сообщить о проблеме — the sheet (ADR-0006 §9), as tall as a sheet gets: «Закрыть» and «Отправить» in its
//! first row, where no keyboard reaches; «Что случилось?», «Ошибка · Идея · Другое», and the text (required, focused at
//! once, a counter from 3 500) with all the room there is. What goes with it lies under it as chips: the screenshot
//! of the screen it was opened from (a cross takes it out), «Версия и журнал» (on by default; the chevron unfolds
//! exactly what goes). The draft is the store's: closing the sheet keeps the text.

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription, Toggled, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Sizable as _,
    input::{InputEvent, Textarea, TextareaState},
};
use hz_core::{
    feedback::{COUNTER_FROM, Diagnostics, Kind, MAX_TEXT},
    platform::KeyboardKind,
};

use super::store::{Draft, FeedbackStore};
use crate::{
    components::{
        Btn, BtnKind, BtnSize,
        chips::choice_chip,
        col, nowrap, row,
        surface::{BannerKind, banner},
        text,
    },
    design::{BODY, CAPTION, CHIP, H2_L, Look, R_LG, R_XS, look},
    icons::{Ic, icon, icon_w},
    keyboard::{KeepsKeyboard as _, SoftField as _, fields_in_view, show_spot, spot},
    marks,
    photo::PhotoTile,
    shell::Env,
};

/// The height of the screenshot's thumbnail in its chip (pt).
const SHOT_H: f32 = 32.;

pub struct FeedbackSheet {
    env: Env,
    store: Entity<FeedbackStore>,
    input: Entity<TextareaState>,
    /// The draft's `filled` the field was last set from.
    filled: u64,
    _subs: Vec<Subscription>,
}

impl FeedbackSheet {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = env.stores.feedback.clone();
        let (text_now, filled) = store
            .read(cx)
            .draft
            .as_ref()
            .map(|d| (d.text.clone(), d.filled))
            .unwrap_or_default();
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(t!(
                    "Что делал и что пошло не так",
                    "What you were doing and what went wrong"
                ))
                .auto_grow(3, 40)
                .default_value(text_now)
        });
        let subs = vec![
            cx.observe_in(&store, window, |this, store, window, cx| {
                // A refused report came back with its text: the field shows it once.
                let d = store.read(cx).draft.clone();
                if let Some(d) = d
                    && d.filled != this.filled
                {
                    this.filled = d.filled;
                    this.input
                        .update(cx, |s, cx| s.set_value(d.text.clone(), window, cx));
                }
                cx.notify();
            }),
            cx.subscribe_in(
                &input,
                window,
                |this, input, ev: &InputEvent, _, cx| match ev {
                    InputEvent::Change => {
                        let v = input.read(cx).value().to_string();
                        this.store.update(cx, |s, cx| s.set_text(&v, cx));
                    }
                    InputEvent::Focus | InputEvent::Blur | InputEvent::PressEnter { .. } => {}
                },
            ),
        ];
        input.update(cx, |s, cx| {
            let end = s.value().len();
            s.set_selected_range(end..end, cx);
            s.focus(window, cx)
        });
        Self {
            env,
            store,
            input,
            filled,
            _subs: subs,
        }
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| {
            s.send(cx);
        });
    }
}

/// An attachment under the text: a pill 44 tall on `bg`; what is left out is struck through.
fn attachment(l: &Look) -> gpui::Div {
    row()
        .relative()
        .h(px(44.))
        .rounded(px(22.))
        .bg(l.p.bg)
        .overflow_hidden()
}

/// The screenshot: its thumbnail, «Снимок экрана» and the cross that takes it out; «Снимок убран» after that.
fn shot_chip(l: &Look, d: &Draft, store: &Entity<FeedbackStore>) -> Option<gpui::Div> {
    let p = l.p;
    if d.shot_removed {
        return Some(attachment(l).px(px(16.)).child(nowrap(
            l,
            CHIP,
            p.ink3,
            t!("Снимок убран", "Screenshot removed"),
        )));
    }
    let tile = if let Some(s) = &d.shot {
        let w = (SHOT_H / s.ratio()).clamp(14., 44.);
        PhotoTile::new(s.key.clone(), w)
            .size(w, SHOT_H)
            .radius(R_XS)
            .into_any_element()
    } else if d.shot_pending {
        div()
            .flex_none()
            .w(px(SHOT_H / 2.16))
            .h(px(SHOT_H))
            .rounded(px(R_XS))
            .bg(p.subtle_strong)
            .into_any_element()
    } else {
        return None;
    };
    let store = store.clone();
    Some(
        attachment(l)
            .pl(px(12.))
            .child(tile)
            .child(nowrap(l, CHIP, p.ink, t!("Снимок экрана", "Screenshot")).ml(px(9.)))
            .child(
                div()
                    .id("feedback-shot-remove")
                    .keeps_keyboard()
                    .relative()
                    .flex_none()
                    .size(px(44.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .active(move |s| s.bg(p.subtle))
                    .role(Role::Button)
                    .aria_label(t!("Убрать снимок", "Remove the screenshot"))
                    .child(icon(Ic::X, 18., p.ink2))
                    .child(marks::mark("S46-shot-remove"))
                    .on_click(move |_, _, cx| store.update(cx, |s, cx| s.remove_shot(cx))),
            ),
    )
}

/// «Версия и журнал»: a tap takes the details out or puts them back, the chevron unfolds exactly what goes.
fn details_chip(l: &Look, d: &Draft, store: &Entity<FeedbackStore>) -> gpui::Div {
    let p = l.p;
    let (on, open) = (d.include_details, d.details_open);
    let toggle = store.clone();
    let label = t!("Версия и журнал", "Version and log");
    let main = row()
        .id("feedback-details-toggle")
        .keeps_keyboard()
        .relative()
        .h_full()
        .pl(px(14.))
        .pr(px(if on { 2. } else { 16. }))
        .gap(px(7.))
        .cursor_pointer()
        .active(move |s| s.bg(p.subtle))
        .role(Role::Switch)
        .aria_label(t!("Сведения о приложении", "App details"))
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .child(icon_w(
            if on { Ic::Check } else { Ic::Plus },
            17.,
            2.4,
            if on { p.good_ink } else { p.ink3 },
        ))
        .child(
            nowrap(l, CHIP, if on { p.ink } else { p.ink3 }, label).when(!on, |d| d.line_through()),
        )
        .child(marks::mark("S46-details-toggle"))
        .on_click(move |_, _, cx| {
            toggle.update(cx, |s, cx| s.edit(|d| d.include_details = !on, cx))
        });
    let store = store.clone();
    let show = on.then(|| {
        div()
            .id("feedback-details-show")
            .keeps_keyboard()
            .relative()
            .flex_none()
            .size(px(44.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .active(move |s| s.bg(p.subtle))
            .role(Role::Button)
            .aria_label(if open {
                t!("Скрыть сведения", "Hide the details")
            } else {
                t!("Показать сведения", "Show the details")
            })
            .child(icon(
                if open { Ic::ChevronUp } else { Ic::ChevronDown },
                18.,
                p.ink2,
            ))
            .child(marks::mark("S46-details-show"))
            .on_click(move |_, window, cx| {
                store.update(cx, |s, cx| s.edit(|d| d.details_open = !open, cx));
                if !open {
                    show_spot("feedback-details", window, cx);
                }
            })
    });
    attachment(l).child(main).children(show)
}

/// The details as they go: the pairs, then the log (errors in `bad_ink`). `narrow` (under 360 pt, or large
/// text): each value under its name.
pub fn details_list(l: &Look, d: &Diagnostics, narrow: bool) -> gpui::Div {
    let p = l.p;
    let mut list = col().gap(px(if narrow { 6. } else { 2. }));
    for (k, v) in d.fields() {
        list = list.child(if narrow {
            col()
                .child(text(l, CAPTION, p.ink3, k))
                .child(text(l, CAPTION, p.ink2, v))
        } else {
            row()
                .items_start()
                .gap(px(8.))
                .child(text(l, CAPTION, p.ink3, k).w(px(112.)).flex_none())
                .child(text(l, CAPTION, p.ink2, v).flex_1())
        });
    }
    if !d.log.is_empty() {
        list = list.child(div().h(px(8.)));
        for line in &d.log {
            let c = match line.level.as_str() {
                "error" => p.bad_ink,
                "warn" => p.warn_ink,
                _ => p.ink3,
            };
            list = list.child(text(
                l,
                CAPTION.sized(12., 16.),
                c,
                Diagnostics::log_line(line),
            ));
        }
    }
    list
}

impl Render for FeedbackSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let Some(d) = self.store.read(cx).draft.clone() else {
            return col().child(text(
                &l,
                BODY,
                p.ink2,
                t!("Сообщение отправлено.", "The report is sent."),
            ));
        };
        let store = self.store.clone();
        let kind = row()
            .relative()
            .flex_wrap()
            .gap(px(8.))
            .children(Kind::ALL.iter().map(|&k| {
                let store = store.clone();
                choice_chip(
                    &l,
                    gpui::ElementId::Name(format!("feedback-kind-{}", k.to_pb()).into()),
                    None,
                    k.label(),
                    k == d.kind,
                    move |_, _, cx| store.update(cx, |s, cx| s.edit(|d| d.kind = k, cx)),
                )
            }))
            .child(marks::mark("S46-kind"));

        // The rest of the sheet is the text: no box around it, a tap anywhere in it writes.
        let field = div()
            .id("feedback-field")
            .relative()
            .flex_1()
            .min_h(px(104.))
            .mx(px(-4.))
            .cursor_text()
            .child(
                l.role(
                    Textarea::new(&self.input).appearance(false).xsmall(),
                    BODY.sized(17., 25.),
                )
                .px_0()
                .py_0()
                .text_color(p.ink),
            )
            .child(marks::mark("S46-field"))
            .soft_field(&self.input, KeyboardKind::Default);
        let n = d.text.trim().chars().count();
        let counter = (n >= COUNTER_FROM).then(|| {
            let c = if n > MAX_TEXT { p.bad_ink } else { p.ink3 };
            row()
                .justify_end()
                .child(text(&l, CAPTION, c, format!("{n} / {MAX_TEXT}")))
        });
        let error = d.error.as_ref().map(|e| {
            banner(
                &l,
                "feedback-error",
                BannerKind::Attention,
                Ic::TriangleAlert,
                None,
                e,
                None,
            )
        });

        let width = f32::from(window.viewport_size().width);
        let narrow = width < 360. || l.large_text();
        let unfolded = (d.include_details && d.details_open).then(|| {
            div()
                .id("feedback-details")
                .relative()
                .flex_none()
                .p(px(14.))
                .rounded(px(R_LG))
                .bg(p.bg)
                .child(match &d.diagnostics {
                    Some(diag) => details_list(&l, diag, narrow),
                    None => text(&l, CAPTION, p.ink3, t!("Собираю…", "Collecting…")),
                })
                .child(spot("feedback-details"))
        });
        let shot = shot_chip(&l, &d, &store);
        let privacy = if d.shot.is_some() || d.shot_pending {
            t!(
                "На снимке может быть твой дневник — его увидит только администратор.",
                "Your diary may be in the screenshot — only the administrator will see it."
            )
        } else {
            t!(
                "Версия, телефон, сервер и последние строки журнала помогают найти причину.",
                "Version, phone, server and the last log lines help to find the cause."
            )
        };
        let attach = col()
            .gap(px(8.))
            .child(
                row()
                    .flex_wrap()
                    .gap(px(8.))
                    .children(shot)
                    .child(details_chip(&l, &d, &store)),
            )
            .child(text(&l, CAPTION, p.ink3, privacy));

        let me = cx.entity().downgrade();
        let nav = self.env.nav.clone();
        let bar = row()
            .flex_none()
            .justify_between()
            .pt(px(6.))
            .child(
                Btn::new("feedback-close", BtnKind::Tertiary, BtnSize::S)
                    .label(t!("Закрыть", "Close"))
                    .height(44.)
                    .pad_x(6.)
                    .mark("sheet-close")
                    .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.close_sheet(cx))),
            )
            .child(
                Btn::new("feedback-send", BtnKind::Primary, BtnSize::S)
                    .label(t!("Отправить", "Send"))
                    .height(44.)
                    .pad_x(18.)
                    .disabled(!d.sendable())
                    .mark("S46-send")
                    .on_click(move |_, _, cx| {
                        let _ = me.update(cx, |s, cx| s.send(cx));
                    }),
            );
        // As tall as a sheet gets, whatever is in it: the text has the room, the attachments lie at its bottom.
        let insets = crate::platform::insets(cx).bottom;
        let height = f32::from(window.viewport_size().height);
        let tall = height * 0.92 - 13. - (insets + 6.).max(24.);
        let roomy = height - insets >= 360. && !l.large_text();
        let body = col()
            .min_h_full()
            .gap(px(12.))
            .child(text(&l, H2_L, p.ink, t!("Что случилось?", "What happened?")).mt(px(8.)))
            .child(kind)
            .children(error)
            .child(field)
            .children(counter)
            .children(unfolded);
        let (inside, under) = if roomy {
            (None, Some(attach))
        } else {
            (Some(attach), None)
        };
        col()
            .h(px(tall))
            .flex_shrink_1()
            .min_h_0()
            .px(px(4.))
            .child(bar)
            .child(fields_in_view(
                "S46-body",
                div()
                    .flex_1()
                    .min_h_0()
                    .m(px(-4.))
                    .p(px(4.))
                    .child(body.children(inside)),
            ))
            .children(under.map(|a| a.flex_none().pt(px(10.))))
    }
}
