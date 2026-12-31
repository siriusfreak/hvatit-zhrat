//! The item rows of a draft (S16) and of a meal (S21), as the board draws them: row padding 0 16, gap 12; the
//! name in 15/20 `ink` with an ellipsis («¹» when it came from a receipt), the weight in `CAPTION` `ink3`, the
//! kcal in `BODY_M` right-aligned in 40. A row the person changed (§9.11) sits on `subtle` with a 3 px `accent`
//! rule, «было: <s>старое</s>» under the name and the old kcal struck before the new one. S21's rows end with a
//! chevron (a tap opens the grams sheet). The number columns widen with the text scale and never wrap (§4.4).
//! A row lower than 44 (S16's 42) is tapped in a 44 box around it (§5), the extra point reaching over the hairlines
//! into its neighbours.

use gpui::{
    Div, ElementId, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};

use crate::{
    components::{OnClick, col, hit_pad, row, text},
    design::{BODY, BODY_M, CAPTION, LABEL, Look},
    fmt,
    icons::{Ic, icon},
    marks,
};

/// What one row shows.
pub struct ItemRow {
    pub name: SharedString,
    /// From the purchase log: «¹».
    pub footnote: bool,
    /// «350 г».
    pub amount: SharedString,
    pub kcal: i64,
    /// The person changed it: (the old name, the old kcal).
    pub was: Option<(SharedString, i64)>,
    pub chevron: bool,
    /// The board's minimum: 42 in S16, 48 in S21 (52 for a changed row).
    pub height: f32,
    pub first: bool,
}

/// One item row; `on_click` opens the grams sheet, `mark` names it for the e2e driver.
pub fn item_row(
    l: &Look,
    id: impl Into<ElementId>,
    it: ItemRow,
    mark: String,
    on_click: Option<OnClick>,
) -> gpui::Stateful<Div> {
    let p = l.p;
    // The columns of the numbers: 30 for the struck old kcal, 34 / 40 for the kcal, at ×1,0.
    let col_w = |w: f32| px((w * l.text_scale).round());
    let changed = it.was.is_some();
    let shown = crate::fmt::tie(&it.name);
    let style = BODY.sized(15., 20.);
    let name = if it.footnote {
        // gpui breaks a line before «¹», so the words wrap as elements and the last one keeps its mark.
        let words: Vec<&str> = shown.split(' ').collect();
        let last = words.len() - 1;
        row()
            .flex_wrap()
            .gap_x(px(4. * l.text_scale))
            .max_h(px(40. * l.text_scale))
            .overflow_hidden()
            .children(words.iter().enumerate().map(|(i, w)| {
                let w = if i == last {
                    format!("{w}¹")
                } else {
                    w.to_string()
                };
                text(l, style, p.ink, w).whitespace_nowrap()
            }))
    } else {
        // A long name takes a second line rather than lose its end on a narrow phone.
        text(l, style, p.ink, shown).line_clamp(2).text_ellipsis()
    };
    let mut left = col().flex_1().min_w_0().child(name);
    if let Some((old, _)) = &it.was {
        left = left.child(
            row()
                .gap(px(4.))
                .child(
                    text(l, CAPTION, p.ink3, t!("было:", "was:"))
                        .flex_none()
                        .whitespace_nowrap(),
                )
                .child(
                    text(l, CAPTION, p.ink3, old.clone())
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .line_through(),
                ),
        );
    }
    let min_h = if changed {
        it.height.max(52.)
    } else {
        it.height
    };
    // The visual row; the hit box around it is 44 at least (the board's S16 rows are 42).
    let group = SharedString::from(format!("{mark}-row"));
    let visual = row()
        .id(ElementId::Name(format!("{mark}-visual").into()))
        .min_h(px(min_h))
        .py(px(4.))
        .px(px(16.))
        .gap(px(12.))
        .when(!it.first, |d| d.border_t_1().border_color(p.line))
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
        .relative()
        .child(left)
        .child(
            text(l, CAPTION, p.ink3, it.amount.clone())
                .flex_none()
                .whitespace_nowrap(),
        )
        .when_some(it.was.as_ref().map(|w| w.1), |d, old| {
            d.child(
                text(l, LABEL, p.ink3, fmt::int(old))
                    .flex_none()
                    .min_w(col_w(30.))
                    .whitespace_nowrap()
                    .text_right()
                    .line_through(),
            )
        })
        .child(
            text(l, BODY_M, p.ink, fmt::int(it.kcal))
                .flex_none()
                .min_w(col_w(if changed { 34. } else { 40. }))
                .whitespace_nowrap()
                .text_right(),
        )
        .when(it.chevron, |d| d.child(icon(Ic::ChevronRight, 16., p.ink3)))
        .when(on_click.is_some(), |d| {
            d.group_active(group.clone(), move |s| s.bg(p.subtle))
        });
    let pad = hit_pad(min_h);
    div()
        .id(id)
        .relative()
        .group(group)
        .py(px(pad))
        .my(px(-pad))
        .child(visual)
        .child(marks::mark(mark))
        .when_some(on_click, |d, f| d.cursor_pointer().on_click(f))
}
