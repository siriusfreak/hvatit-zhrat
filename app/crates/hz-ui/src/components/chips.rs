//! Chips, tags and the confidence pill (DESIGN.md §9.6).

use gpui::{
    App, ClickEvent, Div, ElementId, Hsla, InteractiveElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use super::{col, hit_pad, row, text};
use crate::{
    design::{CAPTION, CHIP, LABEL, Look, TAB},
    icons::{Ic, icon, icon_w},
    keyboard::KeepsKeyboard as _,
    marks,
};

/// An answer chip of the AI's question (36 tall, radius 18): `surface` with a 1,5 px `line` edge, or
/// selected: `accent_tint`, 2 px `accent` edge, a `check` 16 in `accent_ink`; the text stays `ink`. A radio in a group.
pub fn answer_chip(
    l: &Look,
    id: impl Into<ElementId>,
    label: &str,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    answer_chip_delta(l, id, label, None, selected, on_click)
}

/// [`answer_chip`] of an answer that applies at once (ADR-0004): the change of the total in `ink3` («2 ложки +32»).
pub fn answer_chip_delta(
    l: &Look,
    id: impl Into<ElementId>,
    label: &str,
    delta: Option<String>,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let (bg, edge, w) = if selected {
        (p.accent_tint, p.accent, 2.)
    } else {
        (p.surface, p.line, 1.5)
    };
    let id = id.into();
    let mark = format!("chip-{}", label);
    let pad = hit_pad(36.);
    div()
        .id(id)
        .keeps_keyboard()
        .relative()
        .flex_none()
        .py(px(pad))
        .my(px(-pad))
        .cursor_pointer()
        .role(Role::RadioButton)
        .aria_label(match &delta {
            Some(d) => tf!("{label}, {d} ккал", "{label}, {d} kcal"),
            None => label.to_string(),
        })
        .aria_selected(selected)
        .child(
            l.role(row(), CHIP)
                .h(px(36.))
                .px(px(14. - w))
                .gap(px(6.))
                .rounded(px(18.))
                .bg(bg)
                .border(px(w))
                .border_color(edge)
                .text_color(p.ink)
                .whitespace_nowrap()
                .when(selected, |d| {
                    d.child(icon_w(Ic::Check, 16., 2.6, p.accent_ink))
                })
                .child(label.to_string())
                .when_some(delta, |d, delta| {
                    d.child(l.role(div(), CAPTION).text_color(p.ink3).child(delta))
                }),
        )
        .child(marks::mark(mark))
        .on_click(on_click)
}

/// A choice of a sheet or a screen, 44 tall: «Половина», «Новая ёмкость», «Ошибка · Идея». `surface` with a `line`
/// edge; selected as the answer chips, by colour and edge alone: the width does not change under the finger. In a
/// row of equal chips give it `.flex_1()`.
pub fn choice_chip(
    l: &Look,
    id: impl Into<ElementId>,
    ic: Option<Ic>,
    label: &str,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let (bg, edge, w) = if selected {
        (p.accent_tint, p.accent, 2.)
    } else {
        (p.surface, p.line, 1.5)
    };
    l.role(row(), CHIP)
        .id(id)
        .keeps_keyboard()
        .relative()
        .min_h(px(44.))
        .px(px(14. - w))
        .py(px(4.))
        .gap(px(7.))
        .justify_center()
        .rounded(px(22.))
        .bg(bg)
        .border(px(w))
        .border_color(edge)
        .text_color(p.ink)
        .text_center()
        .cursor_pointer()
        .active(move |s| {
            s.bg(if selected {
                p.accent_tint_strong
            } else {
                p.subtle
            })
        })
        .role(Role::Button)
        .aria_label(label.to_string())
        .aria_selected(selected)
        .when_some(ic, |d, ic| {
            d.child(div().flex_none().child(icon(ic, 18., p.ink)))
        })
        .child(div().min_w_0().child(label.to_string()))
        .on_click(on_click)
}

/// The voice answer chip: 36 tall, `mic` 18.
pub fn voice_chip(
    l: &Look,
    id: impl Into<ElementId>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let pad = hit_pad(36.);
    div()
        .id(id)
        .keeps_keyboard()
        .flex_none()
        .py(px(pad))
        .my(px(-pad))
        .cursor_pointer()
        .role(Role::Button)
        .aria_label(t!("Ответить голосом", "Answer by voice"))
        .child(
            row()
                .h(px(36.))
                .px(px(11. - 1.5))
                .rounded(px(18.))
                .bg(p.surface)
                .border(px(1.5))
                .border_color(p.line)
                .child(icon(Ic::Mic, 18., p.ink)),
        )
        .on_click(on_click)
}

/// How a refinement chip acts (ADR-0004, DESIGN.md §9.6).
#[derive(Clone, Debug, PartialEq)]
pub enum ChipKind {
    /// It carries its correction: applied at once; the change of the total in `ink3` («+60», «−45»).
    Instant(Option<String>),
    /// It asks the AI (an older server, or a correction the server could not check): `sparkles` instead of
    /// `plus`, the card goes to PROCESSING.
    Ai,
}

/// A refinement chip (`Draft.refinements`): 32 tall, radius 16, 13/18 Medium, `plus` 14 + text (+ the change of
/// the total) for an instant one, `sparkles` 14 + text for one that asks the AI.
pub fn refinement_chip(
    l: &Look,
    id: impl Into<ElementId>,
    label: &str,
    kind: ChipKind,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let pad = hit_pad(32.);
    let (ic, delta) = match &kind {
        // A plus only on what adds; «Половина» and «Это «Синий стакан»» put one thing for another.
        ChipKind::Instant(d) => (
            d.as_ref()
                .is_some_and(|d| d.starts_with('+'))
                .then_some(Ic::Plus),
            d.clone(),
        ),
        ChipKind::Ai => (Some(Ic::Sparkles), None),
    };
    let aria = match (&kind, &delta) {
        (ChipKind::Instant(_), Some(d)) => tf!("{label}, {d} ккал", "{label}, {d} kcal"),
        (ChipKind::Ai, _) => tf!("{label} — спросить ИИ", "{label} — ask the AI"),
        _ => label.to_string(),
    };
    div()
        .id(id)
        .keeps_keyboard()
        .flex_none()
        .max_w_full()
        .py(px(pad))
        .my(px(-pad))
        .cursor_pointer()
        .role(Role::Button)
        .aria_label(aria)
        .child(
            l.role(row(), LABEL.sized(13., 18.))
                .h(px(32.))
                .max_w_full()
                .px(px(12. - 1.5))
                .gap(px(6.))
                .rounded(px(16.))
                .bg(p.surface)
                .border(px(1.5))
                .border_color(p.line)
                .text_color(p.ink)
                .whitespace_nowrap()
                .children(ic.map(|ic| {
                    icon_w(
                        ic,
                        14.,
                        2.4,
                        if kind == ChipKind::Ai {
                            p.accent_ink
                        } else {
                            p.ink
                        },
                    )
                }))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(label.to_string()),
                )
                .when_some(delta, |d, delta| {
                    d.child(
                        l.role(div(), CAPTION)
                            .flex_none()
                            .text_color(p.ink3)
                            .child(delta),
                    )
                }),
        )
        .on_click(on_click)
}

/// A filter chip / spread option: 50 tall, two lines («3 дня / −176»), radius 18, selected as answer chips.
pub fn option_chip(
    l: &Look,
    id: impl Into<ElementId>,
    title: &str,
    sub: &str,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let (bg, edge, w) = if selected {
        (p.accent_tint, p.accent, 2.)
    } else {
        (p.surface, p.line, 1.5)
    };
    col()
        .id(id)
        .keeps_keyboard()
        .flex_1()
        .min_w_0()
        .min_h(px(50.))
        .px(px(9.5 - w))
        .py(px(7.5 - w))
        .items_center()
        .justify_center()
        .rounded(px(18.))
        .bg(bg)
        .border(px(w))
        .border_color(edge)
        .cursor_pointer()
        .role(Role::RadioButton)
        .aria_selected(selected)
        .aria_label(format!("{title}, {sub}"))
        .child(text(l, CHIP, p.ink, title.to_string()))
        .child(text(l, CAPTION, p.ink2, sub.to_string()).text_center())
        .on_click(on_click)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagKind {
    /// «в норме».
    Good,
    /// «маловато», «нужен ответ», «банк −128», «долг».
    Warn,
    /// «перебор 160», «закрыт».
    Bad,
    /// «1,25 л».
    Water,
    /// «ИИ пересчитал», «+1 фото».
    Accent,
    /// «в калории не идёт», «админ».
    Plain,
}

fn tag_colours(l: &Look, kind: TagKind) -> (Hsla, Hsla) {
    let p = &l.p;
    match kind {
        TagKind::Good => (p.good_tint, p.good_ink),
        TagKind::Warn => (p.warn_tint, p.warn_ink),
        TagKind::Bad => (p.bad_tint, p.bad_ink),
        TagKind::Water => (p.water_tint, p.water_ink),
        TagKind::Accent => (p.accent_tint, p.accent_ink),
        TagKind::Plain => (p.subtle, p.ink2),
    }
}

/// A tag: 24 tall, radius 12, padding 0 9, 12/16 Medium, an optional icon 14.
pub fn tag(l: &Look, kind: TagKind, ic: Option<Ic>, label: impl Into<SharedString>) -> Div {
    let (bg, fg) = tag_colours(l, kind);
    l.role(row(), TAB)
        .flex_none()
        .h(px(24.))
        .px(px(9.))
        .gap(px(4.))
        .rounded(px(12.))
        .bg(bg)
        .text_color(fg)
        .whitespace_nowrap()
        .when_some(ic, |d, ic| d.child(icon_w(ic, 14., 2.4, fg)))
        .child(label.into())
}

/// `Confidence` HIGH / MEDIUM / LOW of a proposal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confidence {
    High,
    Medium,
    Low,
}

impl Confidence {
    pub fn word(self) -> &'static str {
        match self {
            Confidence::High => t!("уверенно", "confident"),
            Confidence::Medium => t!("примерно", "rough"),
            Confidence::Low => t!("наугад", "guess"),
        }
    }

    pub fn dots(self) -> usize {
        match self {
            Confidence::High => 3,
            Confidence::Medium => 2,
            Confidence::Low => 1,
        }
    }
}

/// The confidence tag: three 5 px dots (filled = opacity 1, empty 0,28) + the word; screen readers read the word.
pub fn confidence(l: &Look, c: Confidence) -> Div {
    let kind = match c {
        Confidence::High => TagKind::Good,
        Confidence::Medium => TagKind::Warn,
        Confidence::Low => TagKind::Bad,
    };
    let (bg, fg) = tag_colours(l, kind);
    l.role(row(), TAB)
        .flex_none()
        .h(px(24.))
        .pl(px(8.))
        .pr(px(9.))
        .gap(px(6.))
        .rounded(px(12.))
        .bg(bg)
        .text_color(fg)
        .whitespace_nowrap()
        .child(row().gap(px(2.)).children((0..3).map(move |i| {
            div()
                .size(px(5.))
                .rounded(px(2.5))
                .bg(fg)
                .opacity(if i < c.dots() { 1.0 } else { 0.28 })
        })))
        .child(c.word())
}

/// A static 20 × 20 badge before a row's chevron.
pub fn row_badge(l: &Look, n: u32) -> Option<Div> {
    let s = super::chrome::badge_text(n)?;
    let p = l.p;
    Some(
        l.role(div(), TAB.sized(12., 20.))
            .min_w(px(20.))
            .h(px(20.))
            .px(px(6.))
            .rounded(px(10.))
            .bg(p.accent)
            .text_color(p.accent_on)
            .flex()
            .items_center()
            .justify_center()
            .child(s),
    )
}
