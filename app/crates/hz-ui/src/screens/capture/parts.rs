//! Pieces the capture, draft, meal and receipt screens share: the board's sheet header, the «…» menu, the
//! microphone primer and a confirmation dialog. Menus and dialogs are absolute children of the screen's root
//! (gpui positions an absolute element in its parent) and `deferred` paints them over everything else; a
//! dialog's scrim reaches past the root over the status bar and the home area.

use gpui::{
    AnyElement, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, deferred, div,
    prelude::FluentBuilder as _, px,
};

use crate::{
    components::{Action, Btn, BtnKind, BtnSize, col, hit_pad, overlay::dialog, row, text},
    design::{BUTTON_S, H2, LABEL, Look, R_LG, sh2},
    icons::{Ic, icon, icon_w},
    marks,
    shell::routes::SheetTarget,
};

/// The screen a sheet of `target` sits on, for the names of its marks («S16-when-save»).
pub fn screen_of(target: SheetTarget) -> &'static str {
    match target {
        SheetTarget::Draft(_) => "S16",
        SheetTarget::Meal(_) => "S21",
        SheetTarget::Text => "S19",
    }
}

/// The right end of a sheet's title row.
pub enum HeaderEnd {
    /// The 36 round close button on `subtle` (a 44 hit area).
    Close(Action),
    /// A text action in `LABEL` `ink2` («Отмена»).
    Text(&'static str, Action),
}

/// The 36 round close button of a sheet on `subtle` (a 44 hit area).
pub fn close_button(l: &Look, mark: &str, f: Action) -> AnyElement {
    let p = l.p;
    let pad = hit_pad(36.);
    div()
        .id(ElementId::Name(format!("{mark}-close").into()))
        .relative()
        .flex_none()
        .p(px(pad))
        .m(px(-pad))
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
                .child(icon(Ic::X, 20., p.ink2)),
        )
        .child(marks::mark(format!("{mark}-close")))
        .on_click(move |_, w, cx| f(w, cx))
        .into_any_element()
}

/// A sheet's title row as on the board: padding 12 4 `bottom`, `H2` and the close button (or a text action).
pub fn sheet_header(l: &Look, mark: &str, title: &str, end: HeaderEnd, bottom: f32) -> Div {
    let p = l.p;
    let end = match end {
        HeaderEnd::Close(f) => close_button(l, mark, f),
        HeaderEnd::Text(label, f) => {
            let pad = hit_pad(18.);
            div()
                .id(ElementId::Name(format!("{mark}-cancel").into()))
                .relative()
                .flex_none()
                .py(px(pad))
                .my(px(-pad))
                .cursor_pointer()
                .role(Role::Button)
                .child(text(l, LABEL, p.ink2, label))
                .child(marks::mark(format!("{mark}-cancel")))
                .on_click(move |_, w, cx| f(w, cx))
                .into_any_element()
        }
    };
    row()
        .flex_none()
        .justify_between()
        .gap(px(12.))
        .pt(px(12.))
        .px(px(4.))
        .pb(px(bottom))
        .child(text(l, H2, p.ink, title.to_string()).flex_1())
        .child(end)
}

/// One item of a «…» menu.
pub struct MenuItem {
    pub id: &'static str,
    pub icon: Ic,
    pub label: SharedString,
    /// Destructive: `bad_ink`, the trash icon, the last item after a hairline.
    pub danger: bool,
    pub run: Action,
}

impl MenuItem {
    pub fn new(id: &'static str, icon: Ic, label: impl Into<SharedString>, run: Action) -> Self {
        Self {
            id,
            icon,
            label: label.into(),
            danger: false,
            run,
        }
    }

    pub fn danger(id: &'static str, label: impl Into<SharedString>, run: Action) -> Self {
        Self {
            id,
            icon: Ic::Trash,
            label: label.into(),
            danger: true,
            run,
        }
    }
}

/// The «…» menu: a `surface_raised` card with SH2 under the button at the top right (`top` from the top of the
/// screen's root), rows 44 tall; a tap outside closes it. Each item is marked `<mark>-<id>`.
pub fn popover(l: &Look, mark: &str, top: f32, items: Vec<MenuItem>, close: Action) -> AnyElement {
    let p = l.p;
    let mut card = col()
        .id(ElementId::Name(format!("{mark}-card").into()))
        .absolute()
        .top(px(top))
        .right(px(12.))
        .min_w(px(232.))
        .py(px(6.))
        .rounded(px(R_LG))
        .bg(p.surface_raised)
        .border_1()
        .border_color(p.line)
        .shadow(sh2(&p))
        .role(Role::Menu)
        // A tap on the card itself must not close it through the layer under it.
        .on_click(|_, _, cx| cx.stop_propagation());
    let n = items.len();
    for (i, it) in items.into_iter().enumerate() {
        let colour = if it.danger { p.bad_ink } else { p.ink };
        let icon_c = if it.danger { p.bad_ink } else { p.ink2 };
        let run = it.run.clone();
        let close = close.clone();
        let name = format!("{mark}-{}", it.id);
        card = card.child(
            l.role(row(), BUTTON_S)
                .id(ElementId::Name(name.clone().into()))
                .relative()
                .h(px(44.))
                .px(px(14.))
                .gap(px(10.))
                .when(it.danger && i + 1 == n && n > 1, |d| {
                    d.mt(px(4.)).border_t_1().border_color(p.line)
                })
                .text_color(colour)
                .cursor_pointer()
                .active(move |s| s.bg(p.subtle))
                .role(Role::MenuItem)
                .child(icon_w(it.icon, 18., 2., icon_c))
                .child(div().whitespace_nowrap().child(it.label))
                .child(marks::mark(name))
                .on_click(move |_, w, cx| {
                    close(w, cx);
                    run(w, cx);
                }),
        );
    }
    let close_layer = close.clone();
    // The layer occludes the screen: a tap outside the card only closes the menu.
    deferred(
        div()
            .id(ElementId::Name(format!("{mark}-layer").into()))
            .absolute()
            .inset_0()
            .occlude()
            .on_click(move |_, w, cx| {
                cx.stop_propagation();
                close_layer(w, cx)
            })
            .child(crate::shell::back::layer(close.clone()))
            .child(card),
    )
    .with_priority(1)
    .into_any_element()
}

/// A dialog over a scrim (logout, deletion, the microphone primer): the buttons stacked, the first one the
/// action. A tap on the scrim cancels. `cover` is how far the scrim reaches past the root, (top, bottom): the
/// status bar and the home area of a screen the shell frames.
pub fn dialog_over(
    l: &Look,
    mark: &str,
    title: &str,
    body: &str,
    buttons: Vec<AnyElement>,
    cancel: Action,
    cover: (f32, f32),
) -> AnyElement {
    let p = l.p;
    deferred(
        div()
            .id(ElementId::Name(format!("{mark}-scrim").into()))
            .absolute()
            .left_0()
            .right_0()
            .top(px(-cover.0))
            .bottom(px(-cover.1))
            .bg(p.overlay.scrim)
            .occlude()
            .child(crate::shell::back::layer(cancel.clone()))
            .on_click(move |_, w, cx| {
                cx.stop_propagation();
                cancel(w, cx)
            })
            .child(dialog(l, title, body, buttons)),
    )
    .with_priority(2)
    .into_any_element()
}

/// «Нужен микрофон»: the title of the microphone primer and of S20's inline ask.
pub fn mic_title() -> &'static str {
    t!("Нужен микрофон", "Microphone needed")
}

/// Why the microphone: the body of the primer and of S20's inline ask.
pub fn mic_body() -> &'static str {
    t!(
        "Нужен микрофон, чтобы наговорить еду. Запись уходит на сервер для расшифровки и не хранится.",
        "To say what you ate I need the microphone. The recording goes to the server to be transcribed and isn't kept."
    )
}

/// The microphone primer of the first recording (DESIGN.md S20).
pub fn mic_primer(
    l: &Look,
    mark: &str,
    allow: Action,
    later: Action,
    cover: (f32, f32),
) -> AnyElement {
    let later2 = later.clone();
    dialog_over(
        l,
        mark,
        mic_title(),
        mic_body(),
        vec![
            Btn::new(
                ElementId::Name(format!("{mark}-allow").into()),
                BtnKind::Primary,
                BtnSize::M,
            )
            .label(t!("Разрешить микрофон", "Allow microphone"))
            .icon(Ic::Mic)
            .block()
            .mark(format!("{mark}-allow"))
            .on_click(move |_, w, cx| allow(w, cx))
            .into_any_element(),
            Btn::new(
                ElementId::Name(format!("{mark}-later").into()),
                BtnKind::Tertiary,
                BtnSize::M,
            )
            .label(t!("Не сейчас", "Not now"))
            .block()
            .mark(format!("{mark}-later"))
            .on_click(move |_, w, cx| later2(w, cx))
            .into_any_element(),
        ],
        later,
        cover,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};

    #[test]
    fn the_mic_ask_reads_in_both_languages() {
        with_locale(Locale::Ru, || {
            assert_eq!(mic_title(), "Нужен микрофон");
            assert!(mic_body().starts_with("Нужен микрофон, чтобы"));
        });
        with_locale(Locale::En, || {
            assert_eq!(mic_title(), "Microphone needed");
            assert!(mic_body().is_ascii(), "{}", mic_body());
        });
    }
}
