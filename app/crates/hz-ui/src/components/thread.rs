//! The correction thread (DESIGN.md §9.11): the person's bubble (text or voice), the AI's reply, the changed item row («было: …») and the receipt footnote.

use gpui::{
    Animation, AnimationExt as _, Div, ElementId, HighlightStyle, InteractiveElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, StyledText,
    div, prelude::FluentBuilder as _, px,
};

use super::{col, row, text};
use crate::{
    design::{BODY, CAPTION, CAPTION_M, Look, R_XL, R_XS},
    icons::{Ic, icon},
};

/// The person's bubble: right-aligned, max 290, cobalt (`rim` / `rim_on`), radius 20 20 6 20; a voice reply
/// carries `mic` 13 + «голосом · 0:03» above the transcript.
pub fn my_bubble(l: &Look, body: &str, voice_secs: Option<u32>) -> Div {
    let p = l.p;
    row().justify_end().child(
        col()
            .min_w_0()
            .max_w(px(290.))
            .px(px(14.))
            .py(px(10.))
            .gap(px(2.))
            .bg(p.rim)
            .rounded(px(R_XL))
            .rounded_br(px(R_XS))
            .when_some(voice_secs, |d, s| {
                d.child(
                    row()
                        .gap(px(4.))
                        .child(icon(Ic::Mic, 13., p.rim_on))
                        .child(text(
                            l,
                            CAPTION_M,
                            p.rim_on,
                            tf!("голосом · {}:{:02}", "voice · {}:{:02}", s / 60, s % 60),
                        )),
                )
            })
            .child(text(l, BODY, p.rim_on, body.to_string())),
    )
}

/// The AI's bubble: left-aligned, max 300, `subtle` (a thread lies on `surface`: a card, a sheet), radius
/// 20 20 20 6, text in `BODY`. `working` shows «Пересчитываю…» instead, in `ink2`.
pub fn ai_bubble(l: &Look, body: &str, working: bool) -> Div {
    let p = l.p;
    let (color, s) = if working {
        (p.ink2, t!("Пересчитываю…", "Recalculating…").to_string())
    } else {
        (p.ink, body.to_string())
    };
    row().child(
        div()
            .min_w_0()
            .max_w(px(300.))
            .px(px(14.))
            .py(px(10.))
            .bg(p.subtle)
            .rounded(px(R_XL))
            .rounded_bl(px(R_XS))
            .child(text(l, BODY, color, s)),
    )
}

/// The AI's turn on the page itself (S16): `surface`, the same shape, «+18 ккал» in it in `good_ink`.
pub fn ai_said(l: &Look, body: &str) -> Div {
    let p = l.p;
    let hot = delta_in(body).map(|r| {
        (
            r,
            HighlightStyle {
                color: Some(p.good_ink),
                font_weight: Some(gpui::FontWeight::SEMIBOLD),
                ..Default::default()
            },
        )
    });
    page_bubble(l).child(
        l.role(div(), BODY)
            .text_color(p.ink)
            .child(StyledText::new(body.to_string()).with_highlights(hot)),
    )
}

/// The AI at work: three dots that hop one after another; with reduce motion the words.
pub fn ai_typing(l: &Look, id: impl Into<ElementId>) -> gpui::Stateful<Div> {
    let p = l.p;
    let words = t!("Пересчитываю…", "Recalculating…");
    let id = id.into();
    let bubble = |el: Div| el.id(id.clone()).role(gpui::Role::Status).aria_label(words);
    if l.reduce_motion {
        return bubble(page_bubble(l).child(text(l, BODY, p.ink2, words)));
    }
    let dots = (0..3).map(|i| {
        div().size(px(8.)).rounded_full().bg(p.ink3).with_animation(
            ElementId::from((id.clone(), SharedString::from(format!("dot-{i}")))),
            Animation::new(DOTS).repeat(),
            move |d, t| d.mt(px(-10. * hop(t - i as f32 * 0.13))),
        )
    });
    bubble(
        page_bubble(l).child(
            row()
                .h(px(l.line(BODY).as_f32()))
                .items_center()
                .gap(px(5.))
                .children(dots),
        ),
    )
}

/// One round of the dots.
const DOTS: std::time::Duration = std::time::Duration::from_millis(900);

/// How high a dot is at `t` of its round (0..1): up by 40 %, down by 80 %, then it rests.
fn hop(t: f32) -> f32 {
    let t = t.rem_euclid(1.);
    if t < 0.8 {
        (t / 0.8 * std::f32::consts::PI).sin().max(0.)
    } else {
        0.
    }
}

fn page_bubble(l: &Look) -> Div {
    let p = l.p;
    div()
        .min_w_0()
        .max_w(px(300.))
        .px(px(15.))
        .py(px(10.))
        .bg(p.surface)
        .rounded(px(R_XL))
        .rounded_bl(px(R_XS))
}

/// «+18 ккал» in a sentence: a signed number with its unit.
fn delta_in(s: &str) -> Option<std::ops::Range<usize>> {
    ["ккал", "kcal"].iter().find_map(|unit| {
        s.match_indices(unit).find_map(|(at, _)| {
            let mut start = at;
            for (i, c) in s[..at].char_indices().rev() {
                match c {
                    '0'..='9' | ' ' | '\u{A0}' | '\u{202F}' | ',' => start = i,
                    '+' | '\u{2212}' | '-' if start < at => return Some(i..at + unit.len()),
                    _ => return None,
                }
            }
            None
        })
    })
}

/// The receipt footnote under an item list: «¹ по чеку «Mix Markt», 22 дек — «Бородинский», 400 г».
pub fn footnote(l: &Look, s: &str) -> Div {
    text(l, CAPTION, l.p.ink3, format!("¹ {s}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_change_is_found_in_the_sentence() {
        let hot = |s: &'static str| delta_in(s).map(|r| &s[r]);
        assert_eq!(hot("Добавил молока, +18\u{A0}ккал."), Some("+18\u{A0}ккал"));
        assert_eq!(
            hot("Half of it, \u{2212}1,240 kcal."),
            Some("\u{2212}1,240 kcal")
        );
        assert_eq!(hot("Весь обед — 517 ккал."), None);
        assert_eq!(hot("Поправил, что скажешь?"), None);
    }

    #[test]
    fn the_dots_rest_between_their_hops() {
        assert_eq!(hop(0.), 0.);
        assert!(hop(0.4) > 0.99);
        assert_eq!(hop(0.9), 0.);
        assert_eq!(hop(-0.1), 0.);
    }
}
