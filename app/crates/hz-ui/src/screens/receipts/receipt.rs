//! S30 · Чек — `/receipts/:id` (DESIGN.md §10 S30).
//!
//! Top bar «‹ Чеки» · the store · «…»; the photo 56 × 72, «41,80 €» in `NUM_L` and «чт, 24 декабря, 18:12 · 23 позиции,
//! съедобных 21»; the enrichment line «КБЖУ по реальным товарам — 18 из 21: база продуктов 11, …»; the lines (64
//! tall: the readable name, the printed one in quotes with the quantity and price, «208 ккал/100 г» and where it
//! came from; a line the person corrected is marked like §9.11; not food in `ink3`); «Все 23 позиции ⌄»; the
//! composer for fixes («огурцы — это корнишоны»); «Удалить чек» (a dialog → `DeleteReceipt`). A tap on a line opens
//! its sheet.

use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, Context, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, prelude::FluentBuilder as _, px,
};

use super::{
    list::sync_recording,
    model::{Receipt, ReceiptLine},
};
use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize,
        chips::tag,
        chrome::top_bar,
        col,
        field::{Composer, ComposerEvent},
        row,
        surface::{empty_state, group},
        text,
    },
    design::{BODY, BODY_M, CAPTION, CAPTION_M, Look, NUM_L, R_MD, look},
    fmt::{self, NBSP},
    icons::{Ic, icon},
    keyboard::fields_in_view,
    marks,
    photo::PhotoTile,
    screens::capture::{
        parts::{MenuItem, dialog_over, mic_primer, popover},
        store::VoicePhase,
    },
    shell::{
        Env,
        routes::{Route, Sheet},
    },
    stores::VoiceFor,
};

/// Lines shown before «Все 23 позиции».
pub const FIRST_LINES: usize = 5;

pub struct ReceiptScreen {
    env: Env,
    pub id: i64,
    composer: Entity<Composer>,
    menu: bool,
    confirm_delete: bool,
    _subs: Vec<Subscription>,
}

impl ReceiptScreen {
    pub fn new(env: Env, id: i64, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| {
            Composer::new(
                t!("«огурцы — это корнишоны»", "“the cucumbers are gherkins”"),
                window,
                cx,
            )
            .with_mark("S30-composer")
        });
        let subs = vec![
            // The screen is gone: a recording of its composer ends with it.
            cx.on_release(move |this: &mut Self, cx| {
                let capture = this.env.stores.capture.clone();
                cx.defer(move |cx| {
                    capture.update(cx, |c, cx| {
                        c.abandon(VoiceFor::FixReceipts { id: Some(id) }, cx)
                    })
                });
            }),
            cx.observe(&env.stores.receipts, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.capture, move |this, capture, cx| {
                sync_recording(
                    &this.composer,
                    &capture,
                    VoiceFor::FixReceipts { id: Some(id) },
                    cx,
                );
                cx.notify();
            }),
            cx.subscribe(&composer, move |this, _, ev: &ComposerEvent, cx| match ev {
                ComposerEvent::SendText(t) => {
                    let t = t.clone();
                    this.env
                        .stores
                        .receipts
                        .update(cx, |r, cx| r.fix_by_text(vec![id], t, cx));
                }
                ComposerEvent::StartVoice => this.env.stores.capture.update(cx, |c, cx| {
                    c.open_voice(VoiceFor::FixReceipts { id: Some(id) }, cx)
                }),
                ComposerEvent::SendVoice => {
                    this.env.stores.capture.update(cx, |c, cx| c.send_voice(cx))
                }
            }),
        ];
        if env.stores.receipts.read(cx).receipt(id).is_none() {
            env.stores.receipts.update(cx, |r, cx| {
                r.send(crate::stores::Intent::LoadReceipt { id }, cx)
            });
        }
        Self {
            env,
            id,
            composer,
            menu: false,
            confirm_delete: false,
            _subs: subs,
        }
    }

    fn set(&mut self, f: impl FnOnce(&mut Self), cx: &mut Context<Self>) {
        f(self);
        cx.notify();
    }
}

/// One line: min 64; the readable name (`ink3` when not food), the old name struck when the person corrected it,
/// «1 шт · 2,49 € · «Brot Borodinski»»; on the right «208 ккал/100 г» and the source tag, or «не еда». From text
/// scale 1,2 the right side moves under the name (§9.5) and the row gets 10 above and below.
fn line_row(
    l: &Look,
    r: &Receipt,
    line: &ReceiptLine,
    first: bool,
    env: &Env,
) -> gpui::Stateful<gpui::Div> {
    let p = l.p;
    let large = l.large_text();
    let changed = line.source == super::model::LineSource::User && line.was.is_some();
    let name = format!("S30-line-{}", line.no);
    let mut left = col().flex_1().min_w_0().child(text(
        l,
        BODY.sized(15., 20.),
        if line.edible() { p.ink } else { p.ink3 },
        line.name.clone(),
    ));
    if let Some(was) = line.was.as_ref().filter(|_| changed) {
        left = left.child(text(l, CAPTION, p.ink3, was.clone()).line_through());
    }
    left = left.child(text(l, CAPTION, p.ink3, line.sub(&r.currency)));
    let right: AnyElement = match (line.edible(), line.per_100g) {
        (false, _) => text(l, CAPTION, p.ink3, t!("не еда", "not food")).into_any_element(),
        (true, Some(per)) => {
            let (word, kind) = line.source.tag();
            let parts = if large {
                row().flex_wrap().gap(px(8.))
            } else {
                col().items_end().gap(px(3.))
            };
            parts
                .child(
                    row()
                        .items_end()
                        .child(text(l, BODY_M, p.ink, fmt::number(per.kcal)))
                        .child(
                            text(
                                l,
                                CAPTION,
                                p.ink3,
                                format!(
                                    "{NBSP}{}/100{NBSP}{}",
                                    fmt::units::kcal(),
                                    fmt::units::g()
                                ),
                            )
                            .pb(px(1.)),
                        ),
                )
                .child(tag(l, kind, None, word))
                .into_any_element()
        }
        (true, None) => {
            let (word, kind) = line.source.tag();
            tag(l, kind, None, word).into_any_element()
        }
    };
    let nav = env.nav.clone();
    let (receipt, no) = (r.id, line.no);
    row()
        .id(ElementId::Name(name.clone().into()))
        .relative()
        .min_h(px(64.))
        .px(px(16.))
        .gap(px(10.))
        .when(!first, |d| d.border_t_1().border_color(p.line))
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
        .cursor_pointer()
        .active(move |s| s.bg(p.subtle))
        .role(Role::Button)
        .aria_label(format!("{}: {}", line.name, line.sub(&r.currency)))
        .py(px(10.))
        .map(|d| {
            if large {
                d.child(left.child(div().mt(px(4.)).child(right)))
            } else {
                d.child(left).child(right)
            }
        })
        .child(marks::mark(name))
        .on_click(move |_, _, cx| {
            nav.update(cx, |n, cx| {
                n.open_sheet(Sheet::ReceiptLine { receipt, line: no }, cx)
            })
        })
}

impl Render for ReceiptScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let store = self.env.stores.receipts.read(cx);
        let receipt = store.receipt(self.id).cloned();
        let expanded = store.expanded(self.id);
        let today = self.env.stores.inbox.read(cx).today;
        let primer = self.env.stores.capture.read(cx).voice().is_some_and(|v| {
            v.purpose == VoiceFor::FixReceipts { id: Some(self.id) }
                && v.phase == VoicePhase::Primer
        });
        let nav = self.env.nav.clone();
        let back: Action = Rc::new(move |_, cx| {
            nav.update(cx, |n, cx| {
                n.back(cx);
            });
        });
        let me = cx.entity().downgrade();
        let back_label = self
            .env
            .nav
            .read(cx)
            .back_label(&Route::Receipt { id: self.id });
        let Some(r) = receipt else {
            return col()
                .size_full()
                .bg(p.bg)
                .child(top_bar(
                    &l,
                    Some((back_label.into(), back)),
                    t!("Чек", "Receipt"),
                    None,
                ))
                .child(empty_state(
                    &l,
                    Ic::Receipt,
                    112.,
                    t!("Чека нет", "No receipt"),
                    t!(
                        "Его удалили, или он ещё не дошёл с сервера.",
                        "It was deleted, or it hasn't arrived from the server yet.",
                    ),
                    None,
                ))
                .into_any_element();
        };
        let menu_btn = {
            let me = me.clone();
            div()
                .id("S30-menu")
                .relative()
                .size(px(44.))
                .flex()
                .items_center()
                .justify_end()
                .cursor_pointer()
                .role(Role::Button)
                .aria_label(t!("Ещё", "More"))
                .child(icon(Ic::Ellipsis, 24., p.ink2))
                .child(marks::mark("S30-menu"))
                .on_click(move |_, _, cx| {
                    let _ = me.update(cx, |s, cx| s.set(|s| s.menu = true, cx));
                })
                .into_any_element()
        };
        let shown: Vec<&ReceiptLine> = if expanded {
            r.lines.iter().collect()
        } else {
            r.lines.iter().take(FIRST_LINES).collect()
        };
        let lines = group(&l).children(
            shown
                .iter()
                .enumerate()
                .map(|(i, line)| line_row(&l, &r, line, i == 0, &self.env)),
        );
        let receipts = self.env.stores.receipts.clone();
        let id = self.id;
        let more = (r.lines.len() > FIRST_LINES).then(|| {
            let label = if expanded {
                t!("Свернуть", "Show less").to_string()
            } else {
                let items = fmt::count(r.positions as i64, fmt::words::ITEMS);
                tf!("Все {items}", "All {items}")
            };
            let pad = crate::components::hit_pad(18.);
            row()
                .id("S30-all")
                .relative()
                .gap(px(4.))
                .px(px(4.))
                .py(px(pad))
                .my(px(-pad))
                .cursor_pointer()
                .role(Role::Button)
                .child(text(&l, CAPTION_M, p.accent_ink, label))
                .child(icon(
                    if expanded {
                        Ic::ChevronUp
                    } else {
                        Ic::ChevronDown
                    },
                    16.,
                    p.accent_ink,
                ))
                .child(marks::mark("S30-all"))
                .on_click(move |_, _, cx| receipts.update(cx, |s, cx| s.toggle_expanded(id, cx)))
        });
        let delete_me = me.clone();
        let content = col()
            .px(px(16.))
            .gap(px(10.))
            .pb(px(16.))
            .child(
                row()
                    .gap(px(12.))
                    .child(
                        PhotoTile::new(r.photo.clone().unwrap_or_default(), 56.)
                            .size(56., 72.)
                            .radius(R_MD),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(text(&l, NUM_L, p.ink, r.total_text()))
                            .child(text(&l, CAPTION, p.ink3, r.header_line(today.year()))),
                    ),
            )
            .child(
                row()
                    .items_start()
                    .px(px(4.))
                    .py(px(4.))
                    .gap(px(8.))
                    .child(icon(Ic::Sparkles, 18., p.accent_ink))
                    .child(text(&l, CAPTION, p.ink2, r.enrichment_note()).flex_1()),
            )
            .child(lines)
            .children(more)
            .child(
                div()
                    .relative()
                    .child(self.composer.clone())
                    .child(marks::mark("S30-composer")),
            )
            .child(
                row().justify_center().child(
                    Btn::new("S30-delete", BtnKind::DangerText, BtnSize::S)
                        .label(t!("Удалить чек", "Delete receipt"))
                        .mark("S30-delete")
                        .on_click(move |_, _, cx| {
                            let _ = delete_me
                                .update(cx, |s, cx| s.set(|s| s.confirm_delete = true, cx));
                        }),
                ),
            );
        let mut page = col()
            .size_full()
            .bg(p.bg)
            .child(top_bar(
                &l,
                Some((back_label.into(), back.clone())),
                &r.store,
                Some(menu_btn),
            ))
            .child(fields_in_view(
                "S30-scroll",
                div().flex_1().min_h_0().child(content),
            ));
        if self.menu {
            let close_me = me.clone();
            let ask_me = me.clone();
            page = page.child(popover(
                &l,
                "S30-menu",
                44. + 2.,
                vec![MenuItem::danger(
                    "delete",
                    t!("Удалить чек", "Delete receipt"),
                    Rc::new(move |_, cx| {
                        let _ = ask_me.update(cx, |s, cx| s.set(|s| s.confirm_delete = true, cx));
                    }),
                )],
                Rc::new(move |_, cx| {
                    let _ = close_me.update(cx, |s, cx| s.set(|s| s.menu = false, cx));
                }),
            ));
        }
        let ins = crate::platform::insets(cx);
        if self.confirm_delete {
            let cancel_me = me.clone();
            let cancel: Action = Rc::new(move |_, cx| {
                let _ = cancel_me.update(cx, |s, cx| s.set(|s| s.confirm_delete = false, cx));
            });
            let cancel2 = cancel.clone();
            let receipts = self.env.stores.receipts.clone();
            let nav = self.env.nav.clone();
            let id = self.id;
            page = page.child(dialog_over(
                &l,
                "S30-delete-dialog",
                t!("Удалить чек?", "Delete the receipt?"),
                &{
                    let items = fmt::capitalize(&fmt::count(r.positions as i64, fmt::words::ITEMS));
                    tf!(
                        "{items} уйдут из журнала покупок. На калории это не влияет.",
                        "{items} will leave the purchase log. Your calories stay as they are."
                    )
                },
                vec![
                    Btn::new("S30-delete-yes", BtnKind::DangerOutline, BtnSize::M)
                        .label(t!("Удалить чек", "Delete receipt"))
                        .block()
                        .mark("S30-delete-yes")
                        .on_click(move |_, _, cx| {
                            nav.update(cx, |n, cx| {
                                n.back(cx);
                            });
                            receipts.update(cx, |r, cx| r.delete(id, cx));
                        })
                        .into_any_element(),
                    Btn::new("S30-delete-no", BtnKind::Tertiary, BtnSize::M)
                        .label(t!("Отмена", "Cancel"))
                        .block()
                        .mark("S30-delete-no")
                        .on_click(move |_, w, cx| cancel2(w, cx))
                        .into_any_element(),
                ],
                cancel,
                (ins.top, ins.bottom),
            ));
        }
        if primer {
            let capture = self.env.stores.capture.clone();
            let capture2 = self.env.stores.capture.clone();
            page = page.child(mic_primer(
                &l,
                "S30-mic-primer",
                Rc::new(move |_, cx| capture.update(cx, |c, cx| c.allow_mic(cx))),
                Rc::new(move |_, cx| capture2.update(cx, |c, cx| c.cancel_voice(cx))),
                (ins.top, ins.bottom),
            ));
        }
        page.into_any_element()
    }
}
