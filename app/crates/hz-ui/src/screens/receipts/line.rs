//! The sheet of one receipt line (S30 → `EditReceiptItem`): the readable name, the figures per 100 g (kcal,
//! protein, fat, carbs) and «Не еда». The server's rule is checked before it goes out: kcal in (0, 900],
//! protein + fat + carbs ≤ 105 g. Each problem shows where it is: under the field that is not a number, under
//! the kcal, or over «Сохранить» for the sum of the three macros; editing a field takes its message away.

use std::rc::Rc;

use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window, div, px,
};
use hz_core::platform::KeyboardKind;

use super::{model::Per100g, store::LineEdit};
use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize, col,
        controls::toggle,
        field::{FieldEvent, FieldNote, TextField},
        row, text,
    },
    design::{BODY, CAPTION, LABEL, look},
    fmt::{self, NBSP},
    keyboard::pinned_sheet,
    marks,
    screens::capture::parts::{HeaderEnd, sheet_header},
    shell::Env,
};

/// A figure as typed: «12,5» or «12.5»; an empty field is 0. None: not a number (or below zero).
fn parse(s: &str) -> Option<f64> {
    let t = s.trim().replace(',', ".");
    if t.is_empty() {
        return Some(0.);
    }
    t.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.)
}

/// What is wrong with the figures, in the app's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrong {
    /// Kcal outside (0, 900].
    Kcal,
    /// Protein + fat + carbs over 105 g.
    Sum,
}

impl Wrong {
    pub fn message(self) -> String {
        match self {
            Wrong::Kcal => tf!(
                "Ккал на 100{NBSP}г — от 1 до 900.",
                "Kcal per 100{NBSP}g: from 1 to 900."
            ),
            Wrong::Sum => tf!(
                "Белки, жиры и углеводы вместе — не больше 105{NBSP}г на 100{NBSP}г.",
                "Protein, fat and carbs together: at most 105{NBSP}g per 100{NBSP}g."
            ),
        }
    }
}

/// A field holds something that is not a number.
fn not_a_number() -> &'static str {
    t!("Нужно число, например 12,5.", "Enter a number, like 12.5.")
}

/// The server's rule for figures per 100 g.
pub fn check(p: &Per100g) -> Result<(), Wrong> {
    if !(p.kcal > 0. && p.kcal <= 900.) {
        return Err(Wrong::Kcal);
    }
    if p.protein + p.fat + p.carbs > 105. {
        return Err(Wrong::Sum);
    }
    Ok(())
}

pub struct LineSheet {
    env: Env,
    receipt: i64,
    no: i32,
    name: Entity<TextField>,
    kcal: Entity<TextField>,
    protein: Entity<TextField>,
    fat: Entity<TextField>,
    carbs: Entity<TextField>,
    not_food: bool,
    /// The sum of the macros is over the rule: the message under the three of them.
    sum_error: Option<String>,
    _subs: Vec<Subscription>,
}

impl LineSheet {
    pub fn new(
        env: Env,
        receipt: i64,
        no: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let line = env
            .stores
            .receipts
            .read(cx)
            .receipt(receipt)
            .and_then(|r| r.lines.iter().find(|l| l.no == no).cloned());
        let per = line.as_ref().and_then(|l| l.per_100g).unwrap_or_default();
        let value = |v: f64| {
            if v > 0. {
                fmt::decimal(v, 1)
            } else {
                String::new()
            }
        };
        let field = |placeholder: &str,
                     unit: &str,
                     v: String,
                     kind: KeyboardKind,
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            let unit = unit.to_string();
            let placeholder = placeholder.to_string();
            cx.new(|cx| {
                let mut f = TextField::new(&placeholder, kind, window, cx).with_height(52.);
                if !unit.is_empty() {
                    f = f.with_unit(&unit);
                }
                f.set_value(&v, window, cx);
                f
            })
        };
        let name_v = line.as_ref().map(|l| l.name.clone()).unwrap_or_default();
        let name = field(
            t!("Название по-русски", "Readable name"),
            "",
            name_v,
            KeyboardKind::Default,
            window,
            cx,
        );
        let kcal = field(
            "0",
            fmt::units::kcal(),
            value(per.kcal),
            KeyboardKind::Decimal,
            window,
            cx,
        );
        let protein = field(
            "0",
            fmt::units::g(),
            value(per.protein),
            KeyboardKind::Decimal,
            window,
            cx,
        );
        let fat = field(
            "0",
            fmt::units::g(),
            value(per.fat),
            KeyboardKind::Decimal,
            window,
            cx,
        );
        let carbs = field(
            "0",
            fmt::units::g(),
            value(per.carbs),
            KeyboardKind::Decimal,
            window,
            cx,
        );
        // Editing a field takes its message away (and the sum's, for a macro).
        let clear = |macro_field: bool| {
            move |this: &mut Self,
                  field: Entity<TextField>,
                  ev: &FieldEvent,
                  cx: &mut Context<Self>| {
                if matches!(ev, FieldEvent::Changed(_)) {
                    field.update(cx, |f, cx| f.set_note(FieldNote::None, cx));
                    if macro_field && this.sum_error.take().is_some() {
                        for f in [&this.protein, &this.fat, &this.carbs] {
                            f.update(cx, |f, cx| f.set_note(FieldNote::None, cx));
                        }
                        cx.notify();
                    }
                }
            }
        };
        let subs = vec![
            cx.subscribe(&kcal, clear(false)),
            cx.subscribe(&protein, clear(true)),
            cx.subscribe(&fat, clear(true)),
            cx.subscribe(&carbs, clear(true)),
        ];
        Self {
            env,
            receipt,
            no,
            name,
            kcal,
            protein,
            fat,
            carbs,
            not_food: line.map(|l| l.not_food).unwrap_or(false),
            sum_error: None,
            _subs: subs,
        }
    }

    /// The figure in `field`, or its error note when it is not a number.
    fn figure(field: &Entity<TextField>, cx: &mut Context<Self>) -> Option<f64> {
        let v = parse(&field.read(cx).value(cx));
        if v.is_none() {
            field.update(cx, |f, cx| {
                f.set_note(FieldNote::Error(not_a_number().into()), cx)
            });
        }
        v
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value(cx).trim().to_string();
        let per_100g = if self.not_food {
            None
        } else {
            let fields = [
                self.kcal.clone(),
                self.protein.clone(),
                self.fat.clone(),
                self.carbs.clone(),
            ];
            let figures: Vec<Option<f64>> = fields.iter().map(|f| Self::figure(f, cx)).collect();
            let [Some(kcal), Some(protein), Some(fat), Some(carbs)] = figures[..] else {
                // «Сохранить» stays in place while the fields scroll: the first wrong one comes to the person.
                if let Some(i) = figures.iter().position(Option::is_none) {
                    fields[i].update(cx, |f, cx| f.show(window, cx));
                }
                return;
            };
            let per = Per100g {
                kcal,
                protein,
                fat,
                carbs,
            };
            match check(&per) {
                Ok(()) => Some(per),
                Err(Wrong::Kcal) => {
                    let note = FieldNote::Error(Wrong::Kcal.message().into());
                    self.kcal.update(cx, |f, cx| {
                        f.set_note(note, cx);
                        f.show(window, cx)
                    });
                    return;
                }
                Err(Wrong::Sum) => {
                    // The three together: their edges, and the words over the button.
                    self.sum_error = Some(Wrong::Sum.message());
                    for f in &fields[1..] {
                        f.update(cx, |f, cx| f.set_note(FieldNote::Error("".into()), cx));
                    }
                    self.protein.update(cx, |f, cx| f.show(window, cx));
                    cx.notify();
                    return;
                }
            }
        };
        let edit = LineEdit {
            name: (!name.is_empty()).then_some(name),
            not_food: self.not_food,
            per_100g,
        };
        let (id, no) = (self.receipt, self.no);
        self.env
            .stores
            .receipts
            .update(cx, |r, cx| r.edit_line(id, no, edit, cx));
        self.env.nav.update(cx, |n, cx| n.close_sheet(cx));
    }
}

impl Render for LineSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let me = cx.entity().downgrade();
        let nav = self.env.nav.clone();
        let close: Action = Rc::new(move |_, cx| nav.update(cx, |n, cx| n.close_sheet(cx)));
        let raw = self
            .env
            .stores
            .receipts
            .read(cx)
            .receipt(self.receipt)
            .and_then(|r| {
                r.lines
                    .iter()
                    .find(|x| x.no == self.no)
                    .map(|x| x.raw.clone())
            })
            .unwrap_or_default();
        let label = |s: &str| text(&l, LABEL, p.ink2, s.to_string()).mb(px(6.));
        let cell = |s: &str, f: &Entity<TextField>, mark: &str| {
            col()
                .flex_1()
                .min_w_0()
                .child(label(s))
                .child(marks::marked(format!("S30-line-{mark}"), f.clone()))
        };
        let [protein, fat, carbs, _] = fmt::macro_names();
        let toggle_me = me.clone();
        let save = me.clone();
        let figures = col()
            .gap(px(10.))
            .child(
                row()
                    .items_start()
                    .gap(px(10.))
                    .child(cell(t!("Ккал", "Kcal"), &self.kcal, "kcal"))
                    .child(cell(protein, &self.protein, "protein")),
            )
            .child(
                row()
                    .items_start()
                    .gap(px(10.))
                    .child(cell(fat, &self.fat, "fat"))
                    .child(cell(carbs, &self.carbs, "carbs")),
            );
        let header = sheet_header(
            &l,
            "S30-line",
            t!("Строка чека", "Receipt line"),
            HeaderEnd::Close(close),
            2.,
        );
        let body = col()
            .child(
                text(
                    &l,
                    CAPTION,
                    p.ink3,
                    tf!("на чеке: «{raw}»", "on the receipt: “{raw}”"),
                )
                .px(px(4.)),
            )
            .child(
                div()
                    .mt(px(14.))
                    .child(label(t!("Название", "Name")))
                    .child(self.name.clone()),
            )
            .child(
                row()
                    .mt(px(14.))
                    .gap(px(12.))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(text(
                                &l,
                                BODY.sized(15., 20.),
                                p.ink,
                                t!("Не еда", "Not food"),
                            ))
                            .child(text(
                                &l,
                                CAPTION,
                                p.ink3,
                                t!(
                                    "пакет, бытовая химия: в подсказки не идёт",
                                    "a bag, cleaning supplies: left out of suggestions",
                                ),
                            )),
                    )
                    .child(toggle(
                        &l,
                        "S30-line-notfood",
                        t!("Не еда", "Not food"),
                        self.not_food,
                        false,
                        move |_, _, cx| {
                            let _ = toggle_me.update(cx, |s, cx| {
                                s.not_food = !s.not_food;
                                cx.notify();
                            });
                        },
                    )),
            )
            .children((!self.not_food).then(|| {
                col()
                    .mt(px(14.))
                    .child(
                        text(&l, LABEL, p.ink, tf!("На 100{NBSP}г", "Per 100{NBSP}g")).mb(px(8.)),
                    )
                    .child(figures)
            }));
        let save_btn = Btn::new("S30-line-save", BtnKind::Primary, BtnSize::L)
            .label(t!("Сохранить", "Save"))
            .block()
            .mark("S30-line-save")
            .on_click(move |_, window, cx| {
                let _ = save.update(cx, |s, cx| s.save(window, cx));
            });
        let action = col()
            .mt(px(16.))
            .gap(px(8.))
            .children(
                self.sum_error
                    .clone()
                    .map(|e| text(&l, LABEL, p.bad_ink, e)),
            )
            .child(save_btn);
        pinned_sheet(
            &l,
            "S30-line-body",
            Some(header.into_any_element()),
            body,
            action,
            window,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};

    #[test]
    fn figures_follow_the_servers_rule() {
        assert!(
            check(&Per100g {
                kcal: 110.,
                protein: 22.,
                fat: 2.,
                carbs: 1.
            })
            .is_ok()
        );
        assert!(
            check(&Per100g {
                kcal: 0.,
                protein: 0.,
                fat: 0.,
                carbs: 0.
            })
            .is_err()
        );
        assert!(
            check(&Per100g {
                kcal: 950.,
                protein: 0.,
                fat: 0.,
                carbs: 0.
            })
            .is_err()
        );
        assert_eq!(
            check(&Per100g {
                kcal: 400.,
                protein: 50.,
                fat: 40.,
                carbs: 30.
            }),
            Err(Wrong::Sum)
        );
        assert_eq!(parse("12,5"), Some(12.5));
        assert_eq!(parse(" 7 "), Some(7.));
        assert_eq!(parse(""), Some(0.), "an empty macro is 0");
        assert_eq!(parse("-3"), None);
        assert_eq!(parse("1O"), None, "a letter O is not a zero");
        with_locale(Locale::Ru, || {
            assert_eq!(Wrong::Kcal.message(), "Ккал на 100\u{00A0}г — от 1 до 900.");
            assert_eq!(not_a_number(), "Нужно число, например 12,5.");
        });
        with_locale(Locale::En, || {
            assert_eq!(
                Wrong::Kcal.message(),
                "Kcal per 100\u{00A0}g: from 1 to 900."
            );
            assert_eq!(
                Wrong::Sum.message(),
                "Protein, fat and carbs together: at most 105\u{00A0}g per 100\u{00A0}g."
            );
            assert_eq!(parse("12.5"), Some(12.5));
        });
    }
}
