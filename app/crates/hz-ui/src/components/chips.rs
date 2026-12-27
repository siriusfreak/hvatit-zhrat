//! Chips, tags and the confidence pill (DESIGN.md §9.6).

use gpui::{
    App, ClickEvent, Div, ElementId, Hsla, InteractiveElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use super::{col, hit_pad, row, text};
use crate::{
    design::{CAPTION, LABEL, Look, TAB},
    icons::{Ic, icon, icon_w},
    marks,
};

/// An answer chip of the AI's question (36 tall, radius 18): `surface` with a 1,5 px `line_strong` edge, or
/// selected: `accent_tint`, 1,5 px `accent` edge, a `check` 16 and `accent_ink` text. A radio in a group.
pub fn answer_chip(
    l: &Look,
    id: impl Into<ElementId>,
    label: &str,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let (bg, edge, fg) = if selected {
        (p.accent_tint, p.accent, p.accent_ink)
    } else {
        (p.surface, p.line_strong, p.ink)
    };
    let id = id.into();
    let mark = format!("chip-{}", label);
    let pad = hit_pad(36.);
    div()
        .id(id)
        .relative()
        .flex_none()
        .py(px(pad))
        .my(px(-pad))
        .cursor_pointer()
        .role(Role::RadioButton)
        .aria_label(label.to_string())
        .aria_selected(selected)
        .child(
            l.role(row(), LABEL)
                .h(px(36.))
                .px(px(14. - 1.5))
                .gap(px(6.))
                .rounded(px(18.))
                .bg(bg)
                .border(px(1.5))
                .border_color(edge)
                .text_color(fg)
                .whitespace_nowrap()
                .when(selected, |d| {
                    d.child(icon_w(Ic::Check, 16., 2.6, p.accent_ink))
                })
                .child(label.to_string()),
        )
        .child(marks::mark(mark))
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
        .flex_none()
        .py(px(pad))
        .my(px(-pad))
        .cursor_pointer()
        .role(Role::Button)
        .aria_label("Ответить голосом")
        .child(
            row()
                .h(px(36.))
                .px(px(11. - 1.5))
                .rounded(px(18.))
                .bg(p.surface)
                .border(px(1.5))
                .border_color(p.line_strong)
                .child(icon(Ic::Mic, 18., p.ink)),
        )
        .on_click(on_click)
}

/// A refinement chip (`Draft.refinements`): 32 tall, radius 16, 13/18 Medium, `plus` 14 + text.
pub fn refinement_chip(
    l: &Look,
    id: impl Into<ElementId>,
    label: &str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let pad = hit_pad(32.);
    div()
        .id(id)
        .flex_none()
        .py(px(pad))
        .my(px(-pad))
        .cursor_pointer()
        .role(Role::Button)
        .aria_label(label.to_string())
        .child(
            l.role(row(), LABEL.sized(13., 18.))
                .h(px(32.))
                .px(px(12. - 1.5))
                .gap(px(6.))
                .rounded(px(16.))
                .bg(p.surface)
                .border(px(1.5))
                .border_color(p.line_strong)
                .text_color(p.ink)
                .whitespace_nowrap()
                .child(icon_w(Ic::Plus, 14., 2.4, p.ink))
                .child(label.to_string()),
        )
        .on_click(on_click)
}

/// A filter chip / spread option: 50 tall, two lines («3 дня / −176»), radius 14, selected as answer chips.
pub fn option_chip(
    l: &Look,
    id: impl Into<ElementId>,
    title: &str,
    sub: &str,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    let p = l.p;
    // The second line takes the chip's colour, as on the board (`color: inherit`).
    let (bg, edge, fg, sub_c) = if selected {
        (p.accent_tint, p.accent, p.accent_ink, p.accent_ink)
    } else {
        (p.surface, p.line_strong, p.ink, p.ink)
    };
    col()
        .id(id)
        .flex_1()
        .min_w_0()
        .min_h(px(50.))
        .px(px(8.))
        .py(px(6.))
        .items_center()
        .justify_center()
        .rounded(px(14.))
        .bg(bg)
        .border(px(1.5))
        .border_color(edge)
        .cursor_pointer()
        .role(Role::RadioButton)
        .aria_selected(selected)
        .aria_label(format!("{title}, {sub}"))
        .child(text(l, LABEL, fg, title.to_string()))
        .child(text(l, CAPTION, sub_c, sub.to_string()))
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
            Confidence::High => "уверенно",
            Confidence::Medium => "примерно",
            Confidence::Low => "наугад",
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
