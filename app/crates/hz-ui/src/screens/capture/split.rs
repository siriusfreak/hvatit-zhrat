//! «Разбить на дни» (DESIGN.md §9.12 «…» menu): a pot of borscht for four days. A stepper 2–14 days, the
//! sentence «Кастрюля борща на 4 дня — по 612 ккал в день», chips of the usual spans, and «Разбить на 4 дня»
//! (`SetDraftSplit` for a draft, an EDIT draft for a saved meal).

use std::rc::Rc;

use gpui::{
    App, Context, ElementId, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Window, div, px,
};

use super::{
    parts::{HeaderEnd, screen_of, sheet_header},
    stepper::{Repeater, Steps, stepper, stop_on_blur},
};
use crate::{
    components::{Action, Btn, BtnKind, BtnSize, chips::answer_chip, col, row, text},
    design::{BODY, look},
    fmt::{self, NBSP},
    shell::{
        Env,
        routes::{Sheet, SheetTarget},
    },
};

const MIN: u32 = 2;
const MAX: u32 = 14;
const PRESETS: [u32; 4] = [2, 3, 4, 7];

pub struct SplitSheet {
    env: Env,
    target: SheetTarget,
    days: u32,
    repeat: Repeater,
    _subs: Vec<Subscription>,
}

impl SplitSheet {
    pub fn new(env: Env, target: SheetTarget, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let days = match target {
            SheetTarget::Draft(id) => env
                .stores
                .capture
                .read(cx)
                .detail(id)
                .map(|d| d.split_days)
                .unwrap_or(0),
            _ => 0,
        };
        Self {
            env,
            target,
            days: days.clamp(MIN, MAX),
            repeat: Repeater::default(),
            _subs: vec![stop_on_blur(window, cx)],
        }
    }

    /// The title and the kcal of what is split.
    fn what(&self, cx: &App) -> Option<(String, i64, i32)> {
        match self.target {
            SheetTarget::Draft(id) => self
                .env
                .stores
                .inbox
                .read(cx)
                .drafts
                .iter()
                .find(|d| d.id == id)
                .and_then(|d| {
                    d.proposal
                        .as_ref()
                        .map(|p| (p.title.clone(), p.kcal, d.version))
                }),
            SheetTarget::Meal(id) => self
                .env
                .stores
                .meals
                .read(cx)
                .meal(id)
                .map(|m| (m.title.clone(), m.kcal(), 0)),
            SheetTarget::Text => None,
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let days = self.days;
        match self.target {
            SheetTarget::Draft(id) => {
                let version = self.what(cx).map(|w| w.2).unwrap_or_default();
                self.env
                    .stores
                    .capture
                    .update(cx, |c, cx| c.split(id, version, days, cx));
                // The card and what is said on its save at once; the server's draft follows.
                self.env
                    .stores
                    .inbox
                    .update(cx, |s, cx| s.set_split(id, days, cx));
            }
            SheetTarget::Meal(id) => self
                .env
                .stores
                .meals
                .update(cx, |m, cx| m.split(id, days, cx)),
            SheetTarget::Text => {}
        }
        self.env.nav.update(cx, |n, cx| n.close_sheet(cx));
    }
}

impl Steps for SplitSheet {
    fn repeater(&mut self) -> &mut Repeater {
        &mut self.repeat
    }

    fn step(&mut self, dir: i32, _big: bool, cx: &mut Context<Self>) {
        let next = (self.days as i32 + dir).clamp(MIN as i32, MAX as i32) as u32;
        if next != self.days {
            self.days = next;
            cx.notify();
        }
    }
}

/// «Борщ на 4 дня — по 612 ккал в день».
pub fn split_sentence(title: &str, kcal: i64, days: u32) -> String {
    let per_day = (kcal as f64 / days.max(1) as f64).round() as i64;
    let (span, per_day, kcal) = (
        fmt::count(days as i64, fmt::words::DAYS),
        fmt::int(per_day),
        fmt::units::kcal(),
    );
    tf!(
        "{title} на {span} — по {per_day}{NBSP}{kcal} в день",
        "{title} over {span}: {per_day}{NBSP}{kcal} a day"
    )
}

impl Render for SplitSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let me = cx.entity().downgrade();
        let nav = self.env.nav.clone();
        let close: Action = Rc::new(move |_, cx| nav.update(cx, |n, cx| n.close_sheet(cx)));
        let screen = screen_of(self.target);
        let (title, kcal, _) = self.what(cx).unwrap_or_default();
        let unit = fmt::plural(self.days as i64, fmt::words::DAYS);
        let presets = row()
            .justify_center()
            .gap(px(6.))
            .flex_wrap()
            .children(PRESETS.iter().map(|&d| {
                let me = me.clone();
                answer_chip(
                    &l,
                    ElementId::Name(format!("{screen}-split-{d}").into()),
                    &fmt::count(d as i64, fmt::words::DAYS),
                    self.days == d,
                    move |_, _, cx| {
                        let _ = me.update(cx, |s, cx| {
                            s.days = d;
                            cx.notify();
                        });
                    },
                )
            }));
        let save = me.clone();
        col()
            .child(sheet_header(
                &l,
                &format!("{screen}-split"),
                Sheet::Split {
                    target: self.target,
                }
                .title(),
                HeaderEnd::Close(close),
                2.,
            ))
            .child(text(&l, BODY, p.ink2, split_sentence(&title, kcal, self.days)).px(px(4.)))
            .child(div().mt(px(20.)).mb(px(12.)).child(stepper(
                &l,
                &format!("{screen}-split"),
                &fmt::int(self.days as i64),
                unit,
                me.clone(),
            )))
            .child(presets)
            .child(
                div().mt(px(16.)).child(
                    Btn::new("split-save", BtnKind::Primary, BtnSize::L)
                        .label(tf!(
                            "Разбить на {}",
                            "Split into {}",
                            fmt::count(self.days as i64, fmt::words::DAYS)
                        ))
                        .block()
                        .mark(format!("{screen}-split-save"))
                        .on_click(move |_, _, cx| {
                            let _ = save.update(cx, |s, cx| s.save(cx));
                        }),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};

    #[test]
    fn the_split_sentence_names_the_share_of_a_day() {
        with_locale(Locale::Ru, || {
            assert_eq!(
                split_sentence("Кастрюля борща", 2448, 4),
                "Кастрюля борща на 4\u{00A0}дня — по 612\u{00A0}ккал в день"
            );
            assert_eq!(
                split_sentence("Плов", 1000, 3),
                "Плов на 3\u{00A0}дня — по 333\u{00A0}ккал в день"
            );
        });
        with_locale(Locale::En, || {
            assert_eq!(
                split_sentence("Pot of borscht", 2448, 4),
                "Pot of borscht over 4\u{00A0}days: 612\u{00A0}kcal a day"
            );
            assert_eq!(
                split_sentence("Pilaf", 1000, 1),
                "Pilaf over 1\u{00A0}day: 1,000\u{00A0}kcal a day"
            );
        });
    }
}
