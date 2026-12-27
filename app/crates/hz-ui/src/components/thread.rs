//! The correction thread (DESIGN.md §9.11): the person's bubble (text or voice), the AI's reply in the app's
//! voice, the changed item row («было: …») and the receipt footnote.

use gpui::{
    Div, ParentElement as _, SharedString, Styled as _, div, prelude::FluentBuilder as _, px,
};

use super::{col, row, text};
use crate::{
    design::{ASIDE, ASIDE_S, BODY, CAPTION, CAPTION_M, LABEL, Look},
    fmt,
    icons::{Ic, icon},
};

/// The person's bubble: right-aligned, max 270, `accent_tint`, radius 16 4 16 16; a voice reply carries
/// `mic` 13 + «голосом · 0:03» above the transcript.
pub fn my_bubble(l: &Look, body: &str, voice_secs: Option<u32>) -> Div {
    let p = l.p;
    row().justify_end().child(
        col()
            .max_w(px(270.))
            .px(px(12.))
            .py(px(8.))
            .gap(px(2.))
            .bg(p.accent_tint)
            .rounded_tl(px(16.))
            .rounded_tr(px(4.))
            .rounded_bl(px(16.))
            .rounded_br(px(16.))
            .when_some(voice_secs, |d, s| {
                d.child(
                    row()
                        .gap(px(4.))
                        .child(icon(Ic::Mic, 13., p.accent_ink))
                        .child(text(
                            l,
                            CAPTION_M,
                            p.accent_ink,
                            format!("голосом · {}:{:02}", s / 60, s % 60),
                        )),
                )
            })
            .child(text(l, BODY, p.ink, body.to_string())),
    )
}

/// The AI: a 30 round avatar (`surface`, 1 px `line`, `chef-hat` 16 `accent_ink`) and a `subtle` bubble with
/// radius 4 16 16 16, text in `ASIDE`, max 300. `working` shows «Пересчитываю…» instead.
pub fn ai_bubble(l: &Look, body: &str, working: bool) -> Div {
    let p = l.p;
    let (role, s) = if working {
        (ASIDE_S, "Пересчитываю…".to_string())
    } else {
        (ASIDE, body.to_string())
    };
    row()
        .items_start()
        .gap(px(8.))
        .child(
            div()
                .size(px(30.))
                .flex_none()
                .rounded(px(15.))
                .bg(p.surface)
                .border_1()
                .border_color(p.line)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(Ic::ChefHat, 16., p.accent_ink)),
        )
        .child(
            div()
                .max_w(px(300.))
                .px(px(12.))
                .py(px(10.))
                .bg(p.subtle)
                .rounded_tl(px(4.))
                .rounded_tr(px(16.))
                .rounded_bl(px(16.))
                .rounded_br(px(16.))
                .child(text(l, role, p.ink, s)),
        )
}

/// An item row of a draft or a meal: name, grams, kcal. A changed one (an edit made by the person) sits on
/// `subtle` with a 3 px `accent` rule and «было: <s>старое</s>», the old kcal struck in `ink3` before the new.
pub struct ItemLine {
    pub name: SharedString,
    pub grams: SharedString,
    pub kcal: i64,
    /// `¹`: the item came from the purchase log.
    pub footnote: bool,
    /// (old name, old kcal) when the person changed it.
    pub was: Option<(SharedString, i64)>,
}

pub fn item_row(l: &Look, it: &ItemLine, height: f32, first: bool) -> Div {
    let p = l.p;
    let name = if it.footnote {
        format!("{}¹", it.name)
    } else {
        it.name.to_string()
    };
    let changed = it.was.is_some();
    let mut left = col().flex_1().min_w_0().child(
        text(l, BODY.sized(15., 20.), p.ink, name)
            .whitespace_nowrap()
            .overflow_hidden()
            .text_ellipsis(),
    );
    if let Some((old, _)) = &it.was {
        left = left.child(
            row()
                .gap(px(4.))
                .child(text(l, CAPTION, p.ink3, "было:"))
                .child(text(l, CAPTION, p.ink3, old.clone()).line_through()),
        );
    }
    row()
        .relative()
        .min_h(px(height))
        .px(px(16.))
        .gap(px(10.))
        .when(!first, |d| d.border_t_1().border_color(p.line))
        // gpui borders share one colour: the 3 px rule of «your edit» is its own strip.
        .when(changed, |d| {
            d.bg(p.subtle).child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(3.))
                    .bg(p.accent),
            )
        })
        .child(left)
        .child(text(l, CAPTION, p.ink3, it.grams.clone()).whitespace_nowrap())
        .when_some(it.was.as_ref().map(|w| w.1), |d, old| {
            d.child(text(l, LABEL, p.ink3, fmt::int(old)).line_through())
        })
        .child(
            text(l, LABEL, p.ink, fmt::int(it.kcal))
                .min_w(px(36.))
                .text_right(),
        )
}

/// The receipt footnote under an item list: «¹ по чеку «Mix Markt», 22 дек — «Бородинский», 400 г».
pub fn footnote(l: &Look, s: &str) -> Div {
    text(l, CAPTION, l.p.ink3, format!("¹ {s}"))
}
