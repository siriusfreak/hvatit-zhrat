//! S21 · Приём пищи — `/meal/:id` (DESIGN.md §9.21, §10 S21).
//!
//! The photo header 300 tall under the status bar (a swipe goes through the photos, «1 / 3» on a `photo_chip`,
//! the `photo_scrim` behind the status-bar glyphs), the floating back and «…» (Изменить время · Разбить на дни ·
//! Удалить приём). The content sheet from y 232, top radius 24: the dateline, the title and «517 ккал», the macro
//! line with the confidence, the items (→ S22), the receipt footnote, «Записано в Здоровье …», the composer
//! («Поправить словами…» → `EditMealWithText`), and the EDIT draft it brings back, inline: «Сохранить правку»
//! holds it in the undo window of a confirm (the card says «Сохраняю правку…»), and the meal changes when the
//! window ends and the server has applied it.
//!
//! A sideways pan over the photo header is the header's, momentum included; the page scrolls only up and down.

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, InteractiveElement as _,
    IntoElement, ObjectFit, ParentElement as _, Render, Role, ScrollDelta, ScrollEvent,
    ScrollHandle, ScrollSource, StatefulInteractiveElement as _, Styled as _, StyledImage as _,
    Subscription, TouchPhase, Window, div, img, linear_color_stop, linear_gradient,
    prelude::FluentBuilder as _, px,
};

use super::{
    model::Meal,
    rows::{ItemRow, item_row},
};
use crate::{
    components::{
        Action, OnClick,
        chips::confidence,
        chrome::fade_more,
        col, dateline,
        draft::{DraftAction, OnDraft, draft_card},
        field::{Composer, ComposerEvent, ComposerMode},
        nowrap, row, spinner,
        surface::{group, skeleton_card},
        text,
        thread::footnote,
    },
    design::{BODY, CAPTION, H2, Look, NUM_L, RIM, TAB, look, sh2},
    fmt::{self, NBSP},
    icons::{Ic, icon, icon_w},
    marks,
    model::draft::Status,
    photo::{FULL, PhotoState, Photos},
    screens::capture::{
        parts::{MenuItem, mic_primer, popover},
        store::VoicePhase,
    },
    shell::{
        Env,
        routes::{Sheet, SheetTarget},
    },
    stores::{Intent, RejectReason, VoiceFor},
};

/// The photo header (from the top of the screen) and where the content sheet starts over it (below the status
/// bar, as on the board: 54 + 232 on an iPhone).
pub const HERO_H: f32 = 300.;
pub const SHEET_TOP: f32 = 232.;
/// A horizontal swipe this long changes the photo.
const PHOTO_SWIPE: f32 = 56.;
/// The composer's band without the home area.
const BAND: f32 = 66.;
/// The ETA of a recount before the draft (and its own estimate) is known: the spec's default.
const ETA_DEFAULT_S: u32 = 40;

pub struct MealScreen {
    env: Env,
    pub id: i64,
    composer: Entity<Composer>,
    photo: usize,
    /// The sideways pan over the header: its travel so far.
    pan: Option<f32>,
    /// The header owns the pan going on, through its momentum after the finger lifted.
    pan_owned: bool,
    menu: bool,
    scroll: ScrollHandle,
    /// The correction under the meal as last drawn: one that appears or is counted scrolls into view.
    edit_seen: u8,
    _subs: Vec<Subscription>,
}

impl MealScreen {
    pub fn new(env: Env, id: i64, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| {
            Composer::new(t!("Поправить словами…", "Fix it in words…"), window, cx)
                .with_mark("S21-composer")
        });
        let subs = vec![
            // The screen is gone: a recording of its composer ends with it.
            cx.on_release(move |this: &mut Self, cx| {
                let capture = this.env.stores.capture.clone();
                cx.defer(move |cx| {
                    capture.update(cx, |c, cx| c.abandon(VoiceFor::EditMeal { id }, cx))
                });
            }),
            cx.observe(&env.stores.meals, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.inbox, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.capture, |this, capture, cx| {
                let rec = capture.read(cx).voice().and_then(|v| {
                    (v.purpose == VoiceFor::EditMeal { id: this.id }
                        && v.phase == VoicePhase::Recording)
                        .then(|| {
                            let n = v.levels.len();
                            (v.seconds, v.levels[n.saturating_sub(12)..].to_vec())
                        })
                });
                let recording_now = matches!(
                    this.composer.read(cx).mode(),
                    ComposerMode::Recording { .. }
                );
                if rec.is_some() || recording_now {
                    this.composer.update(cx, |c, cx| c.set_recording(rec, cx));
                }
                cx.notify();
            }),
            cx.subscribe_in(
                &composer,
                window,
                move |this, _, ev: &ComposerEvent, window, cx| {
                    let id = this.id;
                    match ev {
                        ComposerEvent::SendText(t) => {
                            let t = t.clone();
                            // What comes of it is under the keyboard: it goes away.
                            window.blur(cx);
                            this.env
                                .stores
                                .meals
                                .update(cx, |m, cx| m.edit_with_text(id, t, cx));
                        }
                        ComposerEvent::StartVoice => this
                            .env
                            .stores
                            .capture
                            .update(cx, |c, cx| c.open_voice(VoiceFor::EditMeal { id }, cx)),
                        ComposerEvent::SendVoice => {
                            this.env.stores.capture.update(cx, |c, cx| c.send_voice(cx))
                        }
                    }
                },
            ),
        ];
        env.stores.meals.update(cx, |m, cx| m.request(id, cx));
        Self {
            env,
            id,
            composer,
            photo: 0,
            pan: None,
            pan_owned: false,
            menu: false,
            scroll: ScrollHandle::new(),
            edit_seen: 0,
            _subs: subs,
        }
    }

    /// A horizontal pan over the header goes through the photos (vertical ones scroll the page). gpui locks a
    /// pan to the axis it starts on; a sideways one is the header's from its first step to the end of its
    /// momentum.
    fn on_pan(&mut self, ev: &ScrollEvent, n: usize, cx: &mut Context<Self>) {
        let ScrollDelta::Pixels(d) = ev.delta else {
            return;
        };
        if ev.source != ScrollSource::Touch {
            return;
        }
        let dx = f32::from(d.x);
        let dy = f32::from(d.y);
        match ev.touch_phase {
            TouchPhase::Started => {
                let sideways = dx != 0. && dx.abs() > dy.abs() * 2.;
                self.pan = sideways.then_some(dx);
                self.pan_owned = sideways;
                if sideways {
                    cx.stop_propagation();
                }
            }
            TouchPhase::Moved => {
                if let Some(p) = self.pan.as_mut() {
                    *p += dx;
                }
                if self.pan_owned {
                    cx.stop_propagation();
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if self.pan_owned {
                    cx.stop_propagation();
                }
                let Some(total) = self.pan.take() else {
                    // The end of the momentum: the next pan is anybody's.
                    self.pan_owned = false;
                    return;
                };
                if ev.touch_phase == TouchPhase::Ended && total.abs() >= PHOTO_SWIPE && n > 1 {
                    // The content follows the finger: a swipe to the left shows the next photo.
                    self.photo = if total < 0. {
                        (self.photo + 1).min(n - 1)
                    } else {
                        self.photo.saturating_sub(1)
                    };
                    cx.notify();
                }
            }
        }
    }

    fn menu(&self, l: &Look, top: f32, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let close: Action = Rc::new(move |_, cx| {
            let _ = this.update(cx, |s, cx| {
                s.menu = false;
                cx.notify();
            });
        });
        let id = self.id;
        let sheet = |s: Sheet| -> Action {
            let nav = self.env.nav.clone();
            Rc::new(move |_, cx| {
                let s = s.clone();
                nav.update(cx, |n, cx| n.open_sheet(s, cx))
            })
        };
        let env = self.env.clone();
        let mut items = vec![MenuItem::new(
            "time",
            Ic::Clock,
            t!("Изменить время", "Change time"),
            sheet(Sheet::When {
                target: SheetTarget::Meal(id),
            }),
        )];
        // Only where the server can do it (a saved meal is not split there; a draft is, from S16).
        if self.env.stores.meals.read(cx).can_split {
            items.push(MenuItem::new(
                "split",
                Ic::Calendar,
                t!("Разбить на дни", "Split across days"),
                sheet(Sheet::Split {
                    target: SheetTarget::Meal(id),
                }),
            ));
        }
        items.push(MenuItem::danger(
            "delete",
            t!("Удалить приём", "Delete meal"),
            Rc::new(move |_, cx| {
                let today = env.stores.today.clone();
                env.stores
                    .meals
                    .update(cx, |m, cx| m.delete(id, &today, cx));
                env.nav.update(cx, |n, cx| {
                    n.back(cx);
                });
            }),
        ));
        popover(l, "S21-menu", top, items, close)
    }

    /// The EDIT draft of this meal, inline: on its way, the card with «Сохранить правку», or saved and waiting
    /// for its undo window to end. Nothing once it is dropped («Не еда» held or sent) or gone.
    fn edit(&self, l: &Look, cx: &App) -> Option<AnyElement> {
        let p = l.p;
        let state = self.env.stores.meals.read(cx).edit_draft(self.id)?;
        let inbox = self.env.stores.inbox.read(cx);
        let draft = match state {
            // `EditMealWithText` is on its way: no draft yet.
            None => None,
            Some(id) => Some(inbox.drafts.iter().find(|d| d.id == id)?.clone()),
        };
        let held = draft
            .as_ref()
            .and_then(|d| inbox.held_intent(d.id).cloned());
        let line = |ic: AnyElement, title: &str, caption: String| {
            crate::components::surface::card(l)
                .p(px(12.))
                .gap(px(6.))
                .child(
                    row()
                        .gap(px(6.))
                        .child(ic)
                        .child(text(l, BODY, p.ink2, title.to_string())),
                )
                .child(text(l, CAPTION, p.ink3, caption))
                .into_any_element()
        };
        match (draft, held) {
            // Dropped: its toast brings it back with «Вернуть».
            (Some(_), Some(Intent::RejectDraft { .. })) => None,
            // Saved: the meal changes when the toast ends.
            (Some(d), Some(_)) => {
                let before = match &d.status {
                    Status::Edit { before_kcal, .. } => *before_kcal,
                    _ => self
                        .env
                        .stores
                        .meals
                        .read(cx)
                        .meal(self.id)
                        .map_or(0, |m| m.kcal()),
                };
                let after = d.proposal.as_ref().map_or(before, |pr| pr.kcal);
                Some(line(
                    icon_w(Ic::Check, 16., 2.4, p.good_ink).into_any_element(),
                    t!("Сохраняю правку…", "Saving the edit…"),
                    {
                        let (before, after) = (fmt::int(before), fmt::kcal(after as f64));
                        tf!("было {before}, станет {after}", "was {before}, now {after}")
                    },
                ))
            }
            (Some(d), None)
                if d.proposal.is_some() && !matches!(d.status, Status::Processing { .. }) =>
            {
                let inbox = self.env.stores.inbox.clone();
                let composer = self.composer.clone();
                let draft_id = d.id;
                let on: OnDraft = Rc::new(move |a, window, cx| match a {
                    DraftAction::SaveEdit | DraftAction::Confirm => {
                        inbox.update(cx, |s, cx| s.save_edit(draft_id, cx))
                    }
                    DraftAction::NotFood | DraftAction::Hide => {
                        inbox.update(cx, |s, cx| s.reject(draft_id, RejectReason::Other, cx))
                    }
                    _ => {
                        composer.update(cx, |c, cx| c.input.update(cx, |i, cx| i.focus(window, cx)))
                    }
                });
                Some(draft_card(l, &d, on))
            }
            (d, _) => {
                // The AI recounts: its own estimate once the draft is known, the spec's default before.
                let eta = match d.map(|d| d.status) {
                    Some(Status::Processing { eta_s, .. }) => eta_s,
                    _ => ETA_DEFAULT_S,
                };
                Some(line(
                    spinner(l, "S21-edit-spin", 16., p.accent_ink),
                    t!("Пересчитываю правку…", "Recounting with your edit…"),
                    {
                        let (eta, s) = (fmt::int(eta as i64), fmt::units::s());
                        tf!(
                            "ИИ считает · ≈{NBSP}{eta}{NBSP}{s}",
                            "AI is counting · ≈{NBSP}{eta}{NBSP}{s}"
                        )
                    },
                ))
            }
        }
    }
}

/// The header photo at full width (`width` of the frame): `subtle` while it loads, the `image` icon when it
/// failed.
fn hero(l: &Look, key: Option<&gpui::SharedString>, width: f32, cx: &mut App) -> AnyElement {
    let p = l.p;
    let state = key.map(|k| Photos::state(k, FULL, cx));
    match state {
        Some(PhotoState::Ready(image)) => img(image)
            .w_full()
            .h(px(HERO_H))
            // The frame's ratio: `img` would take the photo's own and grow to keep it (see `PhotoTile`).
            .aspect_ratio(width / HERO_H)
            .object_fit(ObjectFit::Cover)
            .into_any_element(),
        Some(PhotoState::Loading) => div().w_full().h(px(HERO_H)).bg(p.subtle).into_any_element(),
        _ => div()
            .w_full()
            .h(px(HERO_H))
            .bg(p.subtle)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(Ic::Image, 40., p.ink3))
            .into_any_element(),
    }
}

/// A floating 44 button on the photo: `surface` circle with SH2.
fn floating(
    l: &Look,
    id: &'static str,
    ic: Ic,
    label: &str,
    stroke: f32,
    on: Action,
) -> gpui::Stateful<gpui::Div> {
    let p = l.p;
    div()
        .id(id)
        .relative()
        .size(px(44.))
        .rounded(px(22.))
        .bg(p.surface)
        .shadow(sh2(&p))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .active(move |s| s.bg(p.subtle))
        .role(Role::Button)
        .aria_label(label.to_string())
        .child(icon_w(
            ic,
            if ic == Ic::Ellipsis { 22. } else { 24. },
            stroke,
            p.ink,
        ))
        .child(marks::mark(id))
        .on_click(move |_, w, cx| on(w, cx))
}

impl MealScreen {
    fn content(
        &self,
        l: &Look,
        m: &Meal,
        min_h: f32,
        bottom: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let p = l.p;
        let today = self.env.stores.inbox.read(cx).today;
        let id = self.id;
        let nav = self.env.nav.clone();
        let items = m.items.iter().enumerate().map(|(i, it)| {
            let nav = nav.clone();
            let open: OnClick = Box::new(move |_, _, cx| {
                nav.update(cx, |n, cx| {
                    n.open_sheet(Sheet::Grams { meal: id, item: i }, cx)
                })
            });
            item_row(
                l,
                ElementId::Name(format!("S21-item-{i}").into()),
                ItemRow {
                    name: it.name.clone().into(),
                    footnote: it.footnote,
                    amount: it.amount_text().into(),
                    kcal: it.kcal_i(),
                    was: None,
                    chevron: true,
                    height: 48.,
                    first: i == 0,
                },
                format!("S21-item-{i}"),
                Some(open),
            )
        });
        let mut c = col()
            .min_h(px(min_h))
            .bg(p.bg)
            .rounded_tl(px(24.))
            .rounded_tr(px(24.))
            .pt(px(18.))
            .px(px(16.))
            .pb(px(bottom))
            .gap(px(10.))
            .child(dateline(l, &m.dateline(today)))
            .child(
                row()
                    .mt(px(-6.))
                    .items_end()
                    .gap(px(10.))
                    .child(text(l, H2, p.ink, m.title.clone()).flex_1().min_w_0())
                    .child(
                        col()
                            .flex_none()
                            .items_end()
                            .child(nowrap(l, NUM_L, p.ink, fmt::int(m.kcal())))
                            .child(nowrap(l, CAPTION, p.ink3, fmt::units::kcal())),
                    ),
            )
            .child(
                row()
                    .mt(px(-4.))
                    .gap(px(8.))
                    .child(text(l, CAPTION, p.ink3, m.macros().line()).flex_1())
                    .child(confidence(l, m.confidence)),
            )
            .child(group(l).children(items).child({
                // «+ Добавить продукт» (ADR-0004): S42 over the meal.
                let nav = self.env.nav.clone();
                row()
                    .id("S21-add")
                    .relative()
                    .min_h(px(48.))
                    .px(px(16.))
                    .gap(px(10.))
                    .border_t_1()
                    .border_color(p.line)
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .child(icon_w(Ic::Plus, 18., 2.4, p.accent_ink))
                    .child(text(
                        l,
                        crate::design::LABEL,
                        p.accent_ink,
                        t!("Добавить продукт", "Add food"),
                    ))
                    .child(marks::mark("S21-add"))
                    .on_click(move |_, _, cx| {
                        nav.update(cx, |n, cx| {
                            n.open_sheet(
                                Sheet::AddFood {
                                    target: SheetTarget::Meal(id),
                                },
                                cx,
                            )
                        })
                    })
            }));
        if let Some(f) = m.footnote.as_deref() {
            c = c.child(footnote(
                l,
                &tf!(
                    "{f} · нажми строку, чтобы поправить граммы",
                    "{f} · tap a line to fix the grams"
                ),
            ));
        }
        if m.in_health {
            let line = match &m.water {
                Some(w) => {
                    let (with, ml) = (&w.with, fmt::ml(w.ml));
                    tf!(
                        "Записано в Здоровье · вода {with} +{ml}",
                        "Saved to Health · water {with} +{ml}"
                    )
                }
                None => t!("Записано в Здоровье", "Saved to Health").to_string(),
            };
            c = c.child(
                row()
                    .gap(px(6.))
                    .child(icon(Ic::Heart, 14., p.ink2))
                    .child(text(l, CAPTION, p.ink2, line)),
            );
        }
        c.children(self.edit(l, cx))
    }

    /// The composer on its band at the bottom, as on S16.
    fn band(&self, l: &Look, bottom: f32) -> gpui::Div {
        let p = l.p;
        col()
            .relative()
            .flex_none()
            .px(px(16.))
            .pt(px(8.))
            .pb(px(bottom + 8.))
            .bg(p.surface)
            .border_t(px(RIM))
            .border_color(p.rim)
            .child(
                div()
                    .relative()
                    .child(self.composer.clone())
                    .child(marks::mark("S21-composer")),
            )
            .child(marks::mark("S21-band"))
    }

    /// 0: no correction, 1: on its way, 2: counted. Up a step, the page scrolls down to it.
    fn follow_edit(&mut self, cx: &App) {
        let now = match self.env.stores.meals.read(cx).edit_draft(self.id) {
            None => 0,
            Some(None) => 1,
            Some(Some(id)) => {
                let inbox = self.env.stores.inbox.read(cx);
                let counted = inbox.drafts.iter().any(|d| {
                    d.id == id
                        && d.proposal.is_some()
                        && !matches!(d.status, Status::Processing { .. })
                });
                1 + u8::from(counted)
            }
        };
        if now > self.edit_seen {
            self.scroll.scroll_to_bottom();
        }
        self.edit_seen = now;
    }
}

impl Render for MealScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let ins = crate::platform::insets(cx);
        let meal = self.env.stores.meals.read(cx).meal(self.id).cloned();
        let primer = self.env.stores.capture.read(cx).voice().is_some_and(|v| {
            v.purpose == VoiceFor::EditMeal { id: self.id } && v.phase == VoicePhase::Primer
        });
        let nav = self.env.nav.clone();
        let back: Action = Rc::new(move |_, cx| {
            nav.update(cx, |n, cx| {
                n.back(cx);
            });
        });
        let Some(m) = meal else {
            // Loading: the frame, the back button and skeletons (or why it did not come, with «Повторить»).
            let failed = self.env.stores.meals.read(cx).failure(self.id).cloned();
            let body = match failed {
                Some(e) => {
                    let (meals, id) = (self.env.stores.meals.clone(), self.id);
                    col().gap(px(10.)).px(px(16.)).pt(px(18.)).child(
                        crate::components::surface::load_error(
                            &l,
                            "S21-error",
                            &e,
                            Box::new(move |_, _, cx| meals.update(cx, |m, cx| m.retry(id, cx))),
                        )
                        .child(marks::mark("S21-error")),
                    )
                }
                None => col()
                    .gap(px(10.))
                    .px(px(16.))
                    .pt(px(18.))
                    .child(skeleton_card(&l, "S21-loading-1"))
                    .child(skeleton_card(&l, "S21-loading-2")),
            };
            return col()
                .size_full()
                .bg(p.bg)
                .child(div().w_full().h(px(ins.top + SHEET_TOP)).bg(p.subtle))
                .child(body)
                .child(
                    div()
                        .absolute()
                        .left(px(12.))
                        .top(px(ins.top))
                        .child(floating(
                            &l,
                            "S21-back",
                            Ic::ChevronLeft,
                            t!("Назад", "Back"),
                            2.2,
                            back,
                        )),
                )
                .into_any_element();
        };
        let n = m.photos.len();
        let photo = self.photo.min(n.saturating_sub(1));
        let key = m.photos.get(photo).cloned();
        let vw = f32::from(window.viewport_size().width);
        let frame_w = if vw < crate::design::NARROW {
            vw
        } else {
            vw.min(crate::design::COLUMN_W)
        };
        self.follow_edit(cx);
        // Said or typed: there is no photo to give the room to, only the buttons' row.
        let bare = n == 0;
        let hero_el = (!bare).then(|| hero(&l, key.as_ref(), frame_w, cx));
        let sheet_top = ins.top + if bare { 44. } else { SHEET_TOP };
        let viewport = window.viewport_size().height;
        let min_h = (f32::from(viewport) - sheet_top - ins.bottom - BAND).max(0.);
        let content = self.content(&l, &m, min_h, 20., cx);
        let me = cx.entity().downgrade();
        let pan = cx.listener(move |this, ev: &ScrollEvent, _, cx| this.on_pan(ev, n, cx));
        let scrim = p.overlay.photo_scrim;
        let mut transparent = scrim;
        transparent.a = 0.;
        let page = div()
            .w_full()
            .child(
                div()
                    .id("S21-photos")
                    .relative()
                    .h(px(sheet_top))
                    .role(Role::Image)
                    .aria_label({
                        let (i, of, label) = (photo + 1, n.max(1), m.label());
                        tf!("Фото {i} из {of}, {label}", "Photo {i} of {of}, {label}")
                    })
                    .children(hero_el.map(|h| div().absolute().top_0().left_0().right_0().child(h)))
                    .child(marks::mark("S21-photos"))
                    .on_scroll(pan),
            )
            .child(content);
        let menu_top = ins.top + 44. + 8.;
        let count = (n > 1).then(|| {
            l.role(div(), TAB.sized(13., 28.))
                .h(px(28.))
                .px(px(10.))
                .mt(px(8.))
                .rounded(px(14.))
                .bg(p.photo_chip)
                .text_color(p.photo_label)
                .child(format!("{} / {}", photo + 1, n))
        });
        let more = floating(
            &l,
            "S21-menu",
            Ic::Ellipsis,
            t!("Ещё", "More"),
            2.,
            Rc::new(move |_, cx| {
                let _ = me.update(cx, |s, cx| {
                    s.menu = true;
                    cx.notify();
                });
            }),
        );
        let mut root =
            col()
                .size_full()
                .bg(p.bg)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("S21-scroll")
                                .size_full()
                                .overflow_y_scroll()
                                .restrict_scroll_to_axis()
                                .track_scroll(&self.scroll)
                                .child(page),
                        )
                        .child(fade_more(p.bg, &self.scroll)),
                )
                .child(self.band(&l, ins.bottom))
                // The photo scrim behind the status-bar glyphs: photos do not change with the theme.
                .when(!bare, |r| {
                    r.child(div().absolute().top_0().left_0().right_0().h(px(96.)).bg(
                        linear_gradient(
                            180.,
                            linear_color_stop(scrim, 0.),
                            linear_color_stop(transparent, 1.),
                        ),
                    ))
                })
                .child(
                    row()
                        .absolute()
                        .left(px(12.))
                        .right(px(12.))
                        .top(px(ins.top))
                        .items_start()
                        .justify_between()
                        .child(floating(
                            &l,
                            "S21-back",
                            Ic::ChevronLeft,
                            t!("Назад", "Back"),
                            2.2,
                            back,
                        ))
                        .child(row().gap(px(8.)).children(count).child(more)),
                );
        if self.menu {
            root = root.child(self.menu(&l, menu_top, cx));
        }
        if primer {
            let capture = self.env.stores.capture.clone();
            let capture2 = self.env.stores.capture.clone();
            root = root.child(mic_primer(
                &l,
                "S21-mic-primer",
                Rc::new(move |_, cx| capture.update(cx, |c, cx| c.allow_mic(cx))),
                Rc::new(move |_, cx| capture2.update(cx, |c, cx| c.cancel_voice(cx))),
                (0., 0.),
            ));
        }
        root.into_any_element()
    }
}
