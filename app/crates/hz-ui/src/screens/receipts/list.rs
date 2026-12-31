//! S29 · Чеки и покупки — `/receipts` (DESIGN.md §10 S29).
//!
//! Top bar «‹ Настройки» · «Чеки и покупки»; «В калории не идут — по ним я узнаю твой хлеб и йогурт, когда пишешь
//! «кусок хлеба».»; the receipts of the last 30 days by month (rows 72: the photo 44 × 56, «REWE · 41,80 €», «чт, 24 дек ·
//! 23 позиции · фото», «КБЖУ нашёл: 18 из 21 съедобной»); «Добавить PDF или список покупок»; the composer for
//! fixes over every receipt («Что не так? «сельдь — это индейка»»). Empty: what receipts are for.

use std::rc::Rc;

use gpui::{
    AppContext as _, Context, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px,
};

use super::model::{Receipt, month_name};
use crate::{
    components::{
        Action,
        chrome::top_bar,
        col,
        field::{Composer, ComposerEvent, ComposerMode},
        row,
        surface::{empty_state, group, section, skeleton_card},
        text,
    },
    design::{BODY, BODY_M, CAPTION, Look, R_SM, look},
    icons::{Ic, icon},
    keyboard::fields_in_view,
    marks,
    photo::PhotoTile,
    screens::capture::{parts::mic_primer, store::VoicePhase},
    shell::{Env, routes::Route},
    stores::{Intent, VoiceFor},
};

pub struct ReceiptsScreen {
    env: Env,
    composer: Entity<Composer>,
    _subs: Vec<Subscription>,
}

impl ReceiptsScreen {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| {
            Composer::new(
                t!(
                    "Что не так? «сельдь — это индейка»",
                    "What's wrong? “the herring is turkey”",
                ),
                window,
                cx,
            )
            .with_mark("S29-composer")
        });
        let subs = vec![
            // The screen is gone: a recording of its composer ends with it.
            cx.on_release(|this: &mut Self, cx| {
                let capture = this.env.stores.capture.clone();
                cx.defer(move |cx| {
                    capture.update(cx, |c, cx| {
                        c.abandon(VoiceFor::FixReceipts { id: None }, cx)
                    })
                });
            }),
            cx.observe(&env.stores.receipts, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.capture, |this, capture, cx| {
                sync_recording(
                    &this.composer,
                    &capture,
                    VoiceFor::FixReceipts { id: None },
                    cx,
                );
                cx.notify();
            }),
            cx.subscribe(&composer, |this, _, ev: &ComposerEvent, cx| {
                let receipts = this.env.stores.receipts.clone();
                match ev {
                    ComposerEvent::SendText(t) => {
                        let ids: Vec<i64> =
                            receipts.read(cx).receipts().iter().map(|r| r.id).collect();
                        let t = t.clone();
                        receipts.update(cx, |r, cx| r.fix_by_text(ids, t, cx));
                    }
                    ComposerEvent::StartVoice => this.env.stores.capture.update(cx, |c, cx| {
                        c.open_voice(VoiceFor::FixReceipts { id: None }, cx)
                    }),
                    ComposerEvent::SendVoice => {
                        this.env.stores.capture.update(cx, |c, cx| c.send_voice(cx))
                    }
                }
            }),
        ];
        env.stores.receipts.update(cx, |r, cx| r.request(cx));
        Self {
            env,
            composer,
            _subs: subs,
        }
    }
}

/// The composer of a receipt screen shows the recorder of `purpose` while it records.
pub fn sync_recording<V>(
    composer: &Entity<Composer>,
    capture: &Entity<crate::screens::capture::store::CaptureStore>,
    purpose: VoiceFor,
    cx: &mut Context<V>,
) {
    let rec = capture.read(cx).voice().and_then(|v| {
        (v.purpose == purpose && v.phase == VoicePhase::Recording).then(|| {
            let n = v.levels.len();
            (v.seconds, v.levels[n.saturating_sub(12)..].to_vec())
        })
    });
    let recording_now = matches!(composer.read(cx).mode(), ComposerMode::Recording { .. });
    if rec.is_some() || recording_now {
        composer.update(cx, |c, cx| c.set_recording(rec, cx));
    }
}

/// A receipt row: min 72, the receipt's photo 44 × 56, the store and total, the meta line, the enrichment in
/// `good_ink`, the chevron.
fn receipt_row(
    l: &Look,
    r: &Receipt,
    first: bool,
    long: bool,
    env: &Env,
) -> gpui::Stateful<gpui::Div> {
    let p = l.p;
    let nav = env.nav.clone();
    let id = r.id;
    let name = format!("S29-receipt-{id}");
    let photo = r.photo.clone().unwrap_or_default();
    let row_el = row()
        .id(ElementId::Name(name.clone().into()))
        .relative()
        .min_h(px(72.))
        .px(px(16.))
        .py(px(11.))
        .gap(px(12.))
        .cursor_pointer()
        .active(move |s| s.bg(p.subtle))
        .role(Role::Link)
        .aria_label(format!(
            "{}, {}. {}",
            r.title(),
            r.meta(),
            r.enrichment(true)
        ))
        .child(PhotoTile::new(photo, 44.).size(44., 56.).radius(R_SM))
        .child(
            col()
                .flex_1()
                .min_w_0()
                .gap(px(1.))
                .child(text(l, BODY_M, p.ink, r.title()))
                .child(text(l, CAPTION, p.ink3, r.meta()))
                .child(text(l, CAPTION, p.good_ink, r.enrichment(long))),
        )
        .child(icon(Ic::ChevronRight, 18., p.ink3))
        .child(marks::mark(name))
        .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::Receipt { id }, cx)));
    if first {
        row_el
    } else {
        row_el.border_t_1().border_color(p.line)
    }
}

impl Render for ReceiptsScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let store = self.env.stores.receipts.read(cx);
        let receipts: Vec<Receipt> = store.receipts().to_vec();
        let loading = store.loading;
        let primer = self.env.stores.capture.read(cx).voice().is_some_and(|v| {
            v.purpose == VoiceFor::FixReceipts { id: None } && v.phase == VoicePhase::Primer
        });
        let nav = self.env.nav.clone();
        let back: Action = Rc::new(move |_, cx| {
            nav.update(cx, |n, cx| {
                n.back(cx);
            });
        });
        let mut list = col()
            .px(px(16.))
            .gap(px(10.))
            .pb(px(16.))
            .child(
                text(
                    &l,
                    CAPTION,
                    p.ink2,
                    t!(
                        "В калории не идут — по ним я узнаю твой хлеб и йогурт, когда пишешь «кусок хлеба».",
                        "They don't count toward calories: they tell me which bread and yogurt you mean when you write “a slice of bread”.",
                    ),
                )
                .px(px(4.)),
            );
        if loading && receipts.is_empty() {
            list = list
                .child(skeleton_card(&l, "S29-loading-1"))
                .child(skeleton_card(&l, "S29-loading-2"));
        } else if receipts.is_empty() {
            list = list.child(empty_state(
                &l,
                Ic::Receipt,
                112.,
                t!("Чеков пока нет", "No receipts yet"),
                t!(
                    "Чеков за последний месяц нет. Сфотографируй чек или пришли PDF — я разберу его на позиции и буду понимать, какой продукт ты имеешь в виду.",
                    "No receipts from the last month. Snap a receipt or send a PDF: I'll split it into items and know which product you mean.",
                ),
                None,
            ));
        } else {
            // Sections by month, newest first (the store keeps them sorted).
            let mut months: Vec<(i16, i8)> = receipts
                .iter()
                .map(|r| (r.day.year(), r.day.month()))
                .collect();
            months.dedup();
            let mut first_row = true;
            for (y, m) in months {
                let rows: Vec<&Receipt> = receipts
                    .iter()
                    .filter(|r| r.day.year() == y && r.day.month() == m)
                    .collect();
                let this_year = self.env.stores.inbox.read(cx).today.year();
                let title = if y == this_year {
                    month_name(m).to_string()
                } else {
                    format!("{} {y}", month_name(m))
                };
                list = list.child(section(&l, &title, None));
                let mut g = group(&l).mt(px(-6.));
                for (i, r) in rows.into_iter().enumerate() {
                    g = g.child(receipt_row(&l, r, i == 0, first_row, &self.env));
                    first_row = false;
                }
                list = list.child(g);
            }
        }
        let backend = self.env.stores.receipts.clone();
        list = list.child(
            group(&l).child(
                row()
                    .id("S29-add")
                    .relative()
                    .min_h(px(52.))
                    .px(px(16.))
                    .py(px(6.))
                    .gap(px(12.))
                    .cursor_pointer()
                    .active(move |s| s.bg(p.subtle))
                    .role(Role::Button)
                    .child(icon(Ic::FileText, 20., p.ink2))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(text(
                                &l,
                                BODY.sized(15., 20.),
                                p.ink,
                                t!(
                                    "Добавить PDF или список покупок",
                                    "Add a PDF or a shopping list",
                                ),
                            ))
                            .child(text(
                                &l,
                                CAPTION,
                                p.ink3,
                                t!(
                                    "фото чеков найдутся в галерее сами",
                                    "I'll find receipt photos in your gallery too",
                                ),
                            )),
                    )
                    .child(icon(Ic::Plus, 20., p.accent_ink))
                    .child(marks::mark("S29-add"))
                    .on_click(move |_, _, cx| {
                        backend.update(cx, |r, cx| r.send(Intent::AddReceipt, cx))
                    }),
            ),
        );
        list = list.child(
            div()
                .relative()
                .child(self.composer.clone())
                .child(marks::mark("S29-composer")),
        );
        let back_label = self.env.nav.read(cx).back_label(&Route::Receipts);
        let mut page = col()
            .size_full()
            .bg(p.bg)
            .child(top_bar(
                &l,
                Some((back_label.into(), back)),
                Route::Receipts.title(),
                None,
            ))
            .child(fields_in_view(
                "S29-scroll",
                div().flex_1().min_h_0().child(list),
            ));
        if primer {
            let capture = self.env.stores.capture.clone();
            let capture2 = self.env.stores.capture.clone();
            let ins = crate::platform::insets(cx);
            page = page.child(mic_primer(
                &l,
                "S29-mic-primer",
                Rc::new(move |_, cx| capture.update(cx, |c, cx| c.allow_mic(cx))),
                Rc::new(move |_, cx| capture2.update(cx, |c, cx| c.cancel_voice(cx))),
                (ins.top, ins.bottom),
            ));
        }
        page
    }
}
