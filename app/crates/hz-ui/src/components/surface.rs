//! Surfaces (DESIGN.md §9.5, §9.19): card, group and list row; section header; banners, empty states and the
//! skeleton; the porcelain plate illustration with an icon in its well.

use gpui::{
    AnyElement, Div, ElementId, Hsla, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, linear_color_stop, linear_gradient,
    prelude::FluentBuilder as _, px, relative,
};

use super::{col, overline, pulse, row, text};
use crate::{
    design::{
        ASIDE_S, BODY, BODY_M, CAPTION, H2, LABEL, Look, R_CARD, R_GROUP, R_LG, R_XS,
        SECTION_ABOVE, SECTION_BELOW, sh1, sh2,
    },
    icons::{Ic, icon, icon_w},
};

/// A card: `surface`, 1 px `line`, radius 20, SH1. Padding is the caller's (12–16).
pub fn card(l: &Look) -> Div {
    let p = l.p;
    col()
        .bg(p.surface)
        .border_1()
        .border_color(p.line)
        .rounded(px(R_CARD))
        .shadow(sh1(&p))
}

/// A list group: radius 18, rows separated by 1 px `line` (each row after the first draws its top hairline).
pub fn group(l: &Look) -> Div {
    let p = l.p;
    col()
        .bg(p.surface)
        .border_1()
        .border_color(p.line)
        .rounded(px(R_GROUP))
        .overflow_hidden()
}

/// What a list row shows at its end.
pub enum Trailing {
    None,
    /// A value in `LABEL` `ink3`.
    Value(SharedString),
    /// `chevron-right` 18 `ink3`.
    Chevron,
    /// A value and the chevron.
    ValueChevron(SharedString),
    Element(AnyElement),
}

/// A list row: min height 52 (two lines 56), padding 0 16, gap 12; leading icon 20 `ink2`, title `BODY`,
/// subtitle `CAPTION` `ink3`, a trailing value, toggle or chevron. Danger rows: icon and title in `bad_ink`, no
/// chevron. At text scale ≥ 1,2 the trailing value moves under the title.
pub struct ListRow {
    pub id: ElementId,
    pub icon: Option<Ic>,
    pub title: SharedString,
    pub subtitle: Option<SharedString>,
    pub trailing: Trailing,
    pub danger: bool,
    pub first: bool,
}

impl ListRow {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon: None,
            title: title.into(),
            subtitle: None,
            trailing: Trailing::None,
            danger: false,
            first: false,
        }
    }

    pub fn render(self, l: &Look, on_click: Option<super::OnClick>) -> gpui::Stateful<Div> {
        let p = l.p;
        let (title_c, icon_c) = if self.danger {
            (p.bad_ink, p.bad_ink)
        } else {
            (p.ink, p.ink2)
        };
        let large = l.large_text();
        let (value, chevron, element) = match self.trailing {
            Trailing::None => (None, false, None),
            Trailing::Value(v) => (Some(v), false, None),
            Trailing::Chevron => (None, true, None),
            Trailing::ValueChevron(v) => (Some(v), true, None),
            Trailing::Element(e) => (None, false, Some(e)),
        };
        let chevron = chevron && !self.danger;
        let two_lines = self.subtitle.is_some() || (large && value.is_some());
        let mut texts =
            col()
                .flex_1()
                .min_w_0()
                .child(text(l, BODY.sized(15., 20.), title_c, self.title));
        if let Some(s) = self.subtitle {
            texts = texts.child(text(l, CAPTION, p.ink3, s));
        }
        if large && let Some(v) = value.clone() {
            texts = texts.child(text(l, LABEL, p.ink3, v));
        }
        row()
            .id(self.id)
            .gap(px(12.))
            .min_h(px(if two_lines { 56. } else { 52. }))
            .px(px(16.))
            .py(px(6.))
            .when(!self.first, |d| d.border_t_1().border_color(p.line))
            .when_some(self.icon, |d, ic| d.child(icon(ic, 20., icon_c)))
            .child(texts)
            .when(!large, |d| {
                d.when_some(value, |d, v| {
                    d.child(text(l, LABEL, p.ink3, v).whitespace_nowrap())
                })
            })
            .children(element)
            .when(chevron, |d| d.child(icon(Ic::ChevronRight, 18., p.ink3)))
            .when_some(on_click, |d, f| {
                d.cursor_pointer()
                    .active(move |s| s.bg(p.subtle))
                    .on_click(f)
            })
    }
}

/// An overline section header inside a list: 14 above, 6 below, 4 from the sides; an optional right element.
pub fn section(l: &Look, title: &str, right: Option<AnyElement>) -> Div {
    row()
        .justify_between()
        .gap(px(8.))
        .pt(px(SECTION_ABOVE))
        .pb(px(SECTION_BELOW))
        .px(px(4.))
        .child(overline(l, title))
        .children(right)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerKind {
    /// Offline: «Нет связи — показываю сохранённое…».
    Quiet,
    /// Server error.
    Error,
    /// Consent or photo access missing.
    Attention,
    /// Health Connect missing.
    Water,
}

/// A banner: radius 14, padding 10–12, icon + text + an optional action in `LABEL` `accent_ink`.
pub fn banner(
    l: &Look,
    id: impl Into<ElementId>,
    kind: BannerKind,
    ic: Ic,
    title: Option<&str>,
    body: &str,
    action: Option<(&str, super::OnClick)>,
) -> gpui::Stateful<Div> {
    banner_marked(l, id, kind, ic, title, body, action, None)
}

/// [`banner`] whose action carries an e2e mark.
#[allow(clippy::too_many_arguments)]
fn banner_marked(
    l: &Look,
    id: impl Into<ElementId>,
    kind: BannerKind,
    ic: Ic,
    title: Option<&str>,
    body: &str,
    action: Option<(&str, super::OnClick)>,
    action_mark: Option<String>,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let (bg, icon_c) = match kind {
        BannerKind::Quiet => (p.subtle, p.ink2),
        BannerKind::Error => (p.bad_tint, p.bad_ink),
        BannerKind::Attention => (p.warn_tint, p.warn_ink),
        BannerKind::Water => (p.water_tint, p.water_ink),
    };
    let mut texts = col().flex_1().min_w_0();
    if let Some(t) = title {
        texts = texts.child(text(l, BODY_M.sized(15., 20.), p.ink, t.to_string()));
        texts = texts.child(text(l, CAPTION, p.ink2, body.to_string()));
    } else {
        texts = texts.child(text(l, CAPTION, p.ink2, body.to_string()));
    }
    let mut b = row()
        .id(id)
        .items_start()
        .gap(px(10.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(R_LG))
        .bg(bg)
        .child(div().pt(px(1.)).child(icon(ic, 18., icon_c)))
        .child(texts);
    if let Some((label, f)) = action {
        b = b.child(
            l.role(div(), LABEL)
                .id("banner-action")
                .relative()
                .flex_none()
                .min_h(px(20.))
                .text_color(p.accent_ink)
                .cursor_pointer()
                .child(label.to_string())
                .children(action_mark.map(crate::marks::mark))
                .on_click(f),
        );
    }
    b
}

/// A read that did not come back, in place of its skeleton (§9.19): `subtle` with `wifi-off` without a network,
/// `bad_tint` with the chef's hat for a server error; the message and «Повторить» (e2e mark `<id>-retry`).
pub fn load_error(
    l: &Look,
    id: &str,
    error: &crate::stores::LoadError,
    retry: super::OnClick,
) -> gpui::Stateful<Div> {
    let (kind, ic) = if error.offline {
        (BannerKind::Quiet, Ic::WifiOff)
    } else {
        (BannerKind::Error, Ic::ChefHat)
    };
    banner_marked(
        l,
        id.to_string(),
        kind,
        ic,
        None,
        &error.message,
        Some(("Повторить", retry)),
        Some(format!("{id}-retry")),
    )
}

/// The porcelain plate with an icon in its well (illustration for empty and waiting states).
pub fn plate_art(l: &Look, ic: Ic, size: f32) -> Div {
    let p = l.p;
    let well = size - 34.;
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded_full()
                .bg(linear_gradient(
                    145.,
                    linear_color_stop(p.surface_raised, 0.),
                    linear_color_stop(p.well, 1.),
                ))
                .shadow(sh2(&p))
                .border_1()
                .border_color(p.line),
        )
        .child(
            div()
                .absolute()
                .top(px(17.))
                .left(px(17.))
                .size(px(well))
                .rounded_full()
                .bg(p.well)
                .border_1()
                .border_color(p.line),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(icon_w(ic, size * 40. / 150., 1.8, p.accent_ink)),
        )
}

/// An empty state: plate illustration, `H2` title, `BODY` `ink2`, an optional joke in `ASIDE_S`.
pub fn empty_state(
    l: &Look,
    ic: Ic,
    plate: f32,
    title: &str,
    body: &str,
    joke: Option<&str>,
) -> Div {
    let p = l.p;
    col()
        .items_center()
        .gap(px(10.))
        .px(px(20.))
        .py(px(20.))
        .child(div().pb(px(8.)).child(plate_art(l, ic, plate)))
        .child(text(l, H2, p.ink, title.to_string()).w_full().text_center())
        .child(
            text(l, BODY, p.ink2, body.to_string())
                .w_full()
                .text_center(),
        )
        .children(joke.map(|j| {
            text(l, ASIDE_S, p.ink2, j.to_string())
                .w_full()
                .text_center()
        }))
}

/// A skeleton line: `subtle`, radius 6, pulsing.
pub fn skeleton_line(l: &Look, id: impl Into<ElementId>, width: f32, height: f32) -> AnyElement {
    pulse(
        l,
        id,
        div()
            .h(px(height))
            .w(relative(width))
            .rounded(px(R_XS))
            .bg(l.p.subtle),
    )
}

/// A skeleton card (loading lists): a 56 tile and two lines.
pub fn skeleton_card(l: &Look, id: &str) -> Div {
    let p = l.p;
    card(l).p(px(12.)).child(
        row()
            .gap(px(12.))
            .child(pulse(
                l,
                ElementId::Name(format!("{id}-tile").into()),
                div().size(px(56.)).rounded(px(12.)).bg(p.subtle),
            ))
            .child(
                col()
                    .flex_1()
                    .gap(px(8.))
                    .child(skeleton_line(
                        l,
                        ElementId::Name(format!("{id}-a").into()),
                        0.7,
                        12.,
                    ))
                    .child(skeleton_line(
                        l,
                        ElementId::Name(format!("{id}-b").into()),
                        0.45,
                        12.,
                    )),
            ),
    )
}

/// A pill of text on a coloured ground (used by tags and the plate's bite tag).
pub fn pill(
    l: &Look,
    role: crate::design::Role,
    bg: Hsla,
    fg: Hsla,
    s: impl Into<SharedString>,
) -> Div {
    l.role(row(), role)
        .flex_none()
        .whitespace_nowrap()
        .bg(bg)
        .text_color(fg)
        .child(s.into())
}
