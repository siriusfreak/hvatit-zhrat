//! Surfaces (DESIGN.md §9.5, §9.19): card, group and list row; section header; banners, empty states and the
//! skeleton; the enamel plate illustration with an icon in it.

use gpui::{
    AnyElement, Div, ElementId, Hsla, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px, relative,
};

use super::{col, pulse, row, section_title, text};
use crate::{
    design::{
        BODY, BODY_M, CAPTION, H2, LABEL, Look, R_CARD, R_GROUP, R_LG, R_XS, RIM_GAP, RIM_PIC,
        SECTION_ABOVE, SECTION_BELOW, sh2,
    },
    icons::{Ic, icon, icon_w},
};

/// A card: flat white enamel, `surface`, radius 20, no edge and no shadow. Padding is the caller's (12–16).
pub fn card(l: &Look) -> Div {
    col().bg(l.p.surface).rounded(px(R_CARD))
}

/// A list group: radius 20, rows separated by 1 px `line` (each row after the first draws its top hairline).
pub fn group(l: &Look) -> Div {
    col().bg(l.p.surface).rounded(px(R_GROUP)).overflow_hidden()
}

/// A section header inside a list ([`section_title`]): 18 above, 8 below, 4 from the sides; an optional right element.
pub fn section(l: &Look, title: &str, right: Option<AnyElement>) -> Div {
    row()
        .justify_between()
        .gap(px(8.))
        .pt(px(SECTION_ABOVE))
        .pb(px(SECTION_BELOW))
        .px(px(4.))
        .child(section_title(l, title))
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

/// A banner: radius 18, padding 10–12, icon + text + an optional action in `LABEL` `accent_ink`.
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
        Some((t!("Повторить", "Retry"), retry)),
        Some(format!("{id}-retry")),
    )
}

/// Anything round with the rim of a round photo ([`PhotoTile::round`](crate::photo::PhotoTile::round)) around it:
/// the picture of what has no photo. As there, the rim lies 4,5 outside the box.
pub fn ringed(l: &Look, size: f32, fill: Hsla, child: impl gpui::IntoElement) -> Div {
    let p = l.p;
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .child(
            div()
                .absolute()
                .inset(px(-(RIM_GAP + RIM_PIC)))
                .rounded_full()
                .bg(p.surface)
                .border(px(RIM_PIC))
                .border_color(p.rim),
        )
        .child(
            div()
                .relative()
                .size_full()
                .rounded_full()
                .bg(fill)
                .flex()
                .items_center()
                .justify_center()
                .child(child),
        )
}

/// The enamel plate with an icon in it (illustration for empty and waiting states): white, the cobalt rim at the
/// edge and its faint second line inside.
pub fn plate_art(l: &Look, ic: Ic, size: f32) -> Div {
    let p = l.p;
    let inner = size * 0.09;
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .bg(p.surface)
        .border(px((size / 60.).clamp(1.5, 3.)))
        .border_color(p.rim)
        .shadow(sh2(&p))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .absolute()
                .inset(px(inner))
                .rounded_full()
                .border(px(RIM_PIC))
                .border_color(p.rim.opacity(0.35)),
        )
        .child(icon_w(ic, size * 40. / 150., 1.8, p.accent_ink))
}

/// An empty state: plate illustration, `H2` title, `BODY` `ink2`, an optional second line in `BODY`.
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
        .children(joke.map(|j| text(l, BODY, p.ink2, j.to_string()).w_full().text_center()))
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

/// A skeleton card (loading lists): a round photo and two lines.
pub fn skeleton_card(l: &Look, id: &str) -> Div {
    let p = l.p;
    card(l).p(px(12.)).child(
        row()
            .gap(px(12.))
            .child(pulse(
                l,
                ElementId::Name(format!("{id}-tile").into()),
                div().size(px(48.)).rounded_full().bg(p.subtle),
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
