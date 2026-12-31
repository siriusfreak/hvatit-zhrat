//! Sheet, scrim and dialog (DESIGN.md §9.10) and the toast (§9.18). The shell places them; these draw them.

use gpui::{
    AnimationExt as _, AnyElement, App, ClickEvent, Div, ElementId, InteractiveElement as _,
    IntoElement, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px, relative,
};

use super::{col, row, text};
use crate::{
    design::{BODY, H2, H3, LABEL, Look, R_CARD, R_SHEET, RIM, sh2},
    icons::{Ic, icon, icon_w},
    marks,
};

/// The scrim under sheets and dialogs (no blur anywhere); a tap closes what is over it. It occludes the screen
/// under it: a tap, a hover or a pan there never reaches that screen's elements.
pub fn scrim(
    l: &Look,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    div()
        .id("scrim")
        .absolute()
        .inset_0()
        .bg(l.p.overlay.scrim)
        .occlude()
        .on_click(move |e, w, cx| {
            cx.stop_propagation();
            on_click(e, w, cx)
        })
        .child(marks::mark("scrim"))
}

/// A bottom sheet: `surface`, top radius 28, the 2 px `rim` along its top edge, padding 0 16 40 (the 40 of the 844 frame include its 34 home
/// area: 6 above the home indicator, at least 24 on a phone without one), the grab 40 × 5 8 from the top; a
/// title in `H2` with a 36 close button on `subtle` when `title` is set (sheets that draw their own header
/// pass none).
///
/// At most 92 % of the screen tall; what does not fit scrolls under the grab and the title (a small phone, a
/// large text size). A sheet that keeps its own title or primary action in place makes its root
/// `flex_shrink_1().min_h_0()` and scrolls its middle itself: the root then shrinks to the space left instead.
pub fn sheet(
    l: &Look,
    title: Option<&str>,
    bottom_inset: f32,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    content: impl IntoElement,
) -> gpui::Stateful<Div> {
    let p = l.p;
    col()
        .id("sheet")
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .max_h(relative(0.92))
        .bg(p.surface)
        .rounded_tl(px(R_SHEET))
        .rounded_tr(px(R_SHEET))
        .border_t(px(RIM))
        .border_color(p.rim)
        .px(px(16.))
        .pb(px((bottom_inset + 6.).max(24.)))
        .role(Role::Dialog)
        // A tap on the sheet itself must not reach the scrim under it.
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex_none()
                .mt(px(8. - RIM))
                .mx_auto()
                .w(px(40.))
                .h(px(5.))
                .rounded(px(3.))
                .bg(p.line_strong),
        )
        .when_some(title, |d, t| {
            // The board's title row: padding 12 4 10, the 36 close button (its 44 hit area takes no room).
            d.child(
                row()
                    .flex_none()
                    .justify_between()
                    .gap(px(12.))
                    .pt(px(12.))
                    .pb(px(10.))
                    .px(px(4.))
                    .child(text(l, H2, p.ink, t.to_string()))
                    .child(
                        div()
                            .id("sheet-close")
                            .relative()
                            .size(px(44.))
                            .m(px(-4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .role(Role::Button)
                            .aria_label(t!("Закрыть", "Close"))
                            .child(
                                div()
                                    .size(px(36.))
                                    .rounded(px(18.))
                                    .bg(p.subtle)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon_w(Ic::X, 20., 2., p.ink2)),
                            )
                            .child(marks::mark("sheet-close"))
                            .on_click(on_close),
                    ),
            )
        })
        .child(crate::keyboard::fields_in_view(
            "sheet-body",
            div()
                .flex()
                .flex_col()
                .flex_shrink_1()
                .min_h_0()
                // Room for what fields and buttons draw around themselves: a scroll container clips it.
                .mx(px(-8.))
                .px(px(8.))
                .child(content),
        ))
}

/// A dialog: a centred card, radius 20, `surface_raised`, title `H3`, body `BODY`, buttons stacked (primary or
/// danger first, «Отмена» tertiary).
pub fn dialog(l: &Look, title: &str, body: &str, buttons: Vec<AnyElement>) -> Div {
    let p = l.p;
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .px(px(28.))
        .child(
            col()
                .id("dialog")
                .w_full()
                .max_w(px(340.))
                .p(px(20.))
                .gap(px(8.))
                .rounded(px(R_CARD))
                .bg(p.surface_raised)
                .shadow(sh2(&p))
                .role(Role::AlertDialog)
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(text(l, H3, p.ink, title.to_string()))
                .child(text(l, BODY, p.ink2, body.to_string()))
                .child(col().gap(px(8.)).pt(px(12.)).children(buttons)),
        )
}

/// An undo window of a toast: its animation's id, how long it is and when it opened.
pub type UndoWindow = (ElementId, std::time::Duration, std::time::Instant);

/// The toast: min 52, radius 18, `toast_bg` / `toast_fg`, SH2, padding 0 6 0 14; icon 20 (stroke 2,4); text 14/18
/// Medium (two lines at most); the action 15/18 Medium `toast_act` in a 44 hit area; under it a 3 px bar with the
/// time left of an undo window.
pub fn toast(
    l: &Look,
    ic: Ic,
    message: impl Into<SharedString>,
    action: Option<(SharedString, super::OnClick)>,
    undo: Option<UndoWindow>,
) -> Div {
    let p = l.p;
    let body = row()
        .id("toast")
        .min_h(px(52.))
        .pl(px(14.))
        .pr(px(6.))
        .gap(px(10.))
        .rounded(px(18.))
        .bg(p.toast_bg)
        .shadow(sh2(&p))
        .role(Role::Status)
        .child(icon_w(ic, 20., 2.4, p.toast_fg))
        .child(
            text(l, LABEL, p.toast_fg, message)
                .flex_1()
                .py(px(8.))
                .line_clamp(3)
                .text_ellipsis(),
        )
        .when_some(action, |d, (label, f)| {
            d.child(
                l.role(row(), LABEL.sized(15., 18.))
                    .id("toast-action")
                    .relative()
                    .flex_none()
                    .h(px(44.))
                    .px(px(10.))
                    .text_color(p.toast_act)
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .role(Role::Button)
                    .child(label)
                    .child(marks::mark("toast-action"))
                    .on_click(f),
            )
        });
    // The time left of an undo window: a 3 px bar along the toast's lower edge, emptying over the window (full and
    // still with reduce motion). Told by the clock: a toast that comes back from under a newer one goes on.
    let bar = undo.map(|(id, window, since)| {
        let fill = div().h_full().rounded(px(2.)).bg(p.toast_fg.opacity(0.45));
        let fill = if l.reduce_motion {
            fill.w_full().into_any_element()
        } else {
            fill.with_animation(id, gpui::Animation::new(window), move |d, _| {
                let t = since.elapsed().as_secs_f32() / window.as_secs_f32();
                d.w(relative((1. - t).clamp(0., 1.)))
            })
            .into_any_element()
        };
        div()
            .absolute()
            .bottom(px(3.))
            .left(px(18.))
            .right(px(18.))
            .h(px(3.))
            .rounded(px(2.))
            .bg(p.toast_fg.opacity(0.14))
            .child(fill)
    });
    // A tap on the toast (its action included) must not reach the card or row under it.
    col()
        .w_full()
        .occlude()
        .child(body.relative().children(bar))
}

/// A plain icon + text line in a sheet («Можно назвать время…»).
pub fn hint(l: &Look, ic: Ic, s: &str) -> Div {
    let p = l.p;
    row()
        .items_start()
        .gap(px(6.))
        .child(div().pt(px(1.)).child(icon(ic, 16., p.ink3)))
        .child(text(l, crate::design::CAPTION, p.ink3, s.to_string()))
}
