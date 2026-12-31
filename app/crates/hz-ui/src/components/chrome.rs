//! The frame of every screen (DESIGN.md §9.2–§9.4): the tab bar with its cobalt rim, the «+» key and the
//! inbox badge, the
//! dock (the sticky band above the tab bar), the top bar of pushed screens with its step dots, the header of root
//! screens and the avatar.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};

use super::{button::add_key, col, row, text};
use crate::{
    design::{BUTTON_M, H1, H2, Look, RIM, TAB, TAB_BAR},
    icons::{Ic, icon_w},
    marks,
};

/// One tab of the bar.
pub struct TabItem {
    pub id: &'static str,
    pub icon: Ic,
    pub label: &'static str,
    pub active: bool,
    /// The «Нашлось» badge: `open_count`, hidden at 0, «99+» above 99.
    pub badge: u32,
    pub a11y: SharedString,
}

type OnTab = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// «99+» above 99, nothing at 0.
pub fn badge_text(n: u32) -> Option<String> {
    match n {
        0 => None,
        1..=99 => Some(n.to_string()),
        _ => Some("99+".into()),
    }
}

/// A 20 × 20 badge with a 2 px ring of `ring` (the bar colour) around it.
pub fn badge(l: &Look, n: u32, ring: gpui::Hsla) -> Option<Div> {
    let s = badge_text(n)?;
    let p = l.p;
    Some(
        l.role(div(), TAB.sized(12., 20.))
            .min_w(px(24.))
            .h(px(24.))
            .px(px(6.))
            .rounded(px(12.))
            .border_2()
            .border_color(ring)
            .bg(p.accent)
            .text_color(p.accent_on)
            .flex()
            .items_center()
            .justify_center()
            .child(s),
    )
}

/// The tab bar: 58 + the home area, `tab` fill, the 2 px `rim` on top; four tabs and the «+» key in slot 3.
/// `tabs` are the four tabs in order (Сегодня, Нашлось, Графики, Банк).
pub fn tab_bar(
    l: &Look,
    tabs: Vec<TabItem>,
    bottom_inset: f32,
    on_tab: impl Fn(usize, &mut Window, &mut App) + 'static,
    on_add: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<Div> {
    let p = l.p;
    // The five cells share the width: their words stay whole on one line, so they grow only a little with the text.
    let words = Look {
        text_scale: l.text_scale.min(1.15),
        ..*l
    };
    let on_tab: OnTab = Rc::new(on_tab);
    let bar = row()
        .id("tab-bar")
        .flex_none()
        .items_start()
        .w_full()
        .h(px(TAB_BAR + bottom_inset))
        .pt(px(4.))
        .px(px(4.))
        .pb(px(bottom_inset))
        .bg(p.tab)
        .border_t(px(RIM))
        .border_color(p.rim)
        .role(Role::TabList);
    let mut cells: Vec<AnyElement> = Vec::new();
    for (i, t) in tabs.into_iter().enumerate() {
        let colour = if t.active { p.accent_ink } else { p.ink3 };
        let on_tab = on_tab.clone();
        let icon_box = div()
            .relative()
            .size(px(24.))
            .child(icon_w(t.icon, 24., 2., colour))
            .when_some(badge(l, t.badge, p.tab), |d, b| {
                d.child(b.absolute().top(px(-7.)).right(px(-13.)))
            });
        let cell = col()
            .id(ElementId::Name(format!("tab-{}", t.id).into()))
            .relative()
            .flex_1()
            .items_center()
            .gap(px(3.))
            .pt(px(3.))
            .min_h(px(48.))
            .cursor_pointer()
            .role(Role::Tab)
            .aria_label(t.a11y)
            .aria_selected(t.active)
            .child(icon_box)
            .child(text(&words, TAB, colour, t.label).whitespace_nowrap())
            .child(marks::mark(format!("tab-{}", t.id)))
            .on_click(move |_, window, cx| on_tab(i, window, cx));
        cells.push(cell.into_any_element());
    }
    let add = div()
        .flex_1()
        .flex()
        .justify_center()
        .pt(px(1.))
        .child(add_key(l, on_add));
    cells.insert(2, add.into_any_element());
    bar.children(cells)
}

/// The end of a scrolling page over something pinned: the last `FADE` points go into `ground`, so a line cut there reads
/// as «there is more», not as the end. The last child of a `relative` box around the scroll; takes no touches.
pub const FADE: f32 = 24.;

pub fn fade(ground: gpui::Hsla) -> Div {
    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(px(FADE))
        .bg(gpui::linear_gradient(
            180.,
            gpui::linear_color_stop(ground.opacity(0.), 0.),
            gpui::linear_color_stop(ground, 1.),
        ))
}

/// Under a header that stays: the first points of the page go into `ground` once it is scrolled under it.
pub fn fade_under(ground: gpui::Hsla, scroll: &gpui::ScrollHandle) -> impl IntoElement + use<> {
    let scroll = scroll.clone();
    gpui::canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            // It comes with the first points of the scroll.
            let k = (-f32::from(scroll.offset().y) / 12.).clamp(0., 1.);
            if k <= 0. {
                return;
            }
            window.paint_quad(gpui::fill(
                b,
                gpui::linear_gradient(
                    180.,
                    gpui::linear_color_stop(ground.opacity(k), 0.),
                    gpui::linear_color_stop(ground.opacity(0.), 1.),
                ),
            ));
        },
    )
    .absolute()
    .left_0()
    .right_0()
    .top_0()
    .h(px(16.))
}

/// [`fade`] only while `scroll` has more under its bottom edge: read as the frame is painted, after its layout.
pub fn fade_more(ground: gpui::Hsla, scroll: &gpui::ScrollHandle) -> impl IntoElement + use<> {
    fade_more_of(FADE, ground, scroll)
}

/// [`fade_more`] `height` tall, where [`FADE`] would take a whole line of the little there is.
pub fn fade_more_of(
    height: f32,
    ground: gpui::Hsla,
    scroll: &gpui::ScrollHandle,
) -> impl IntoElement + use<> {
    let scroll = scroll.clone();
    gpui::canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            if f32::from(scroll.max_offset().y + scroll.offset().y) < 4. {
                return;
            }
            window.paint_quad(gpui::fill(
                b,
                gpui::linear_gradient(
                    180.,
                    gpui::linear_color_stop(ground.opacity(0.), 0.),
                    gpui::linear_color_stop(ground, 1.),
                ),
            ));
        },
    )
    .absolute()
    .left_0()
    .right_0()
    .bottom_0()
    .h(px(height))
}

/// The dock: `bg`, flat, padding 10 16; one full-width primary 52 inside.
pub fn dock(l: &Look, content: impl IntoElement) -> Div {
    let p = l.p;
    div()
        .flex_none()
        .w_full()
        .px(px(16.))
        .py(px(10.))
        .bg(p.bg)
        .child(content)
}

/// Step dots of the onboarding: 8 × 8, gap 5; done `accent` at 45 %, the current one a 22 × 8 pill.
pub fn step_dots(l: &Look, current: usize, total: usize) -> Div {
    let p = l.p;
    row().gap(px(5.)).children((1..=total).map(move |i| {
        let d = div().h(px(8.)).rounded(px(4.));
        if i == current {
            d.w(px(22.)).bg(p.accent)
        } else if i < current {
            d.w(px(8.)).bg(p.accent).opacity(0.45)
        } else {
            d.w(px(8.)).bg(p.line_strong)
        }
    }))
}

/// The top bar of a pushed screen (44): «‹ <parent>» in `accent_ink`, the title, a right slot ≥ 88. As on the board
/// the title is centred between the back label and the right slot (`space-between`), not in the whole bar.
pub fn top_bar(
    l: &Look,
    back: Option<(SharedString, super::Action)>,
    title: &str,
    right: Option<AnyElement>,
) -> Div {
    let p = l.p;
    let back_el = match back {
        Some((label, f)) => l
            .role(row(), BUTTON_M)
            .id("top-back")
            .relative()
            .flex_none()
            .gap(px(2.))
            .min_w(px(88.))
            .h(px(44.))
            .text_color(p.accent_ink)
            .cursor_pointer()
            .role(Role::Button)
            .aria_label(tf!("Назад: {label}", "Back: {label}"))
            .child(icon_w(Ic::ChevronLeft, 24., 2.2, p.accent_ink))
            .child(div().whitespace_nowrap().child(label))
            .child(marks::mark("top-back"))
            .on_click(move |_, window, cx| f(window, cx))
            .into_any_element(),
        // An empty side gives its room to the title first on a narrow phone («Норма · 1 из 3» next to the dots).
        None => div().w(px(88.)).flex_shrink(50.).into_any_element(),
    };
    let right_empty = right.is_none();
    // The sides never shrink and keep at least 8 to the title: with a long back label at a large text scale the
    // title ellipsizes instead of running into it.
    row()
        .flex_none()
        .relative()
        .h(px(44.))
        .pl(px(8.))
        .pr(px(12.))
        .gap(px(8.))
        .justify_between()
        .child(back_el)
        .child(
            l.role(div(), BUTTON_M)
                .min_w_0()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .text_color(p.ink)
                .child(title.to_string()),
        )
        .child(
            row()
                .when(!right_empty, |d| d.flex_none().min_w(px(88.)))
                .when(right_empty, |d| d.w(px(88.)).flex_shrink(50.))
                .justify_end()
                .gap(px(6.))
                .text_color(p.ink2)
                .children(right),
        )
}

/// The header of a root screen: `H1` + an optional sub line 14/20 `ink3`, padding 8 20 0; the right element
/// (avatar, «Таблица», help) aligned to the top.
pub fn header(l: &Look, title: &str, sub: Option<AnyElement>, right: Option<AnyElement>) -> Div {
    let p = l.p;
    row()
        .flex_none()
        .items_start()
        .justify_between()
        .gap(px(12.))
        .pt(px(8.))
        .px(px(20.))
        .child(
            col()
                // Grows: beside the column of a wide window a title measured alone would break into letters.
                .flex_1()
                .min_w_0()
                .child(text(l, H1, p.ink, title.to_string()))
                .children(sub.map(|s| div().mt(px(2.)).child(s))),
        )
        .children(right)
}

/// The header's sub line (14/20 `ink3`).
pub fn header_sub(l: &Look, s: impl Into<SharedString>) -> Div {
    text(
        l,
        crate::design::Role::new(crate::design::Face::Text, 14., 20.),
        l.p.ink3,
        s,
    )
}

/// A round avatar with the first letter: white enamel with the 2 px cobalt rim.
pub fn avatar(l: &Look, letter: &str, size: f32) -> Div {
    let p = l.p;
    l.role(div(), H2.sized(size * 0.43, size - 2. * RIM))
        .size(px(size))
        .flex_none()
        .rounded(px(size / 2.))
        .bg(p.surface)
        .border(px(RIM))
        .border_color(p.rim)
        .text_color(p.ink)
        .flex()
        .items_center()
        .justify_center()
        .child(letter.to_string())
}

#[cfg(test)]
mod tests {
    use super::badge_text;

    #[test]
    fn badges_hide_at_zero_and_cap_at_99() {
        assert_eq!(badge_text(0), None);
        assert_eq!(badge_text(3).as_deref(), Some("3"));
        assert_eq!(badge_text(99).as_deref(), Some("99"));
        assert_eq!(badge_text(100).as_deref(), Some("99+"));
    }
}
