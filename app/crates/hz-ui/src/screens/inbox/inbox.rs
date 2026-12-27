//! S13 · Нашлось на фото — `/inbox` (tab 2), with its states S14 (others: needs an answer, failed, in flight)
//! and S15 (all confirmed). DESIGN.md §9.12 and §10.
//!
//! Header «Нашлось на фото» with «из 11 новых снимков еда на 6 · 3 черновика»; banners when relevant (no
//! consent, photo access, offline, server error); the drafts in the order of §9.12, every status of board 03;
//! the dock «Подтвердить все · N · X ккал» while anything is confirmable. A card swipes right to confirm and left
//! for «Не еда» ([`super::swipe`]); both go through the same undo windows as the buttons. A long press on a card
//! opens the «…» menu of S16; pulling the list down at its top asks for the list again (`ListDrafts`).
//!
//! gpui turns a touch pan into scroll events locked to the axis it starts on: a sideways pan over a card belongs
//! to the card from its first step to the end of the momentum after it, and the list scrolls only up and down.

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, Context, ElementId, HitboxBehavior,
    InteractiveElement as _, IntoElement, LongPressEvent, ParentElement as _, Pixels, Render, Role,
    ScrollDelta, ScrollEvent, ScrollHandle, ScrollSource, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, TouchPhase, Window, canvas, div, prelude::FluentBuilder as _,
    px,
};
use hz_core::platform::Haptic;

use super::swipe::{Allowed, Dir, Gesture, LIST_SETTLE, Step};
use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize,
        chrome::{header, header_sub},
        col,
        draft::{DraftAction, OnDraft, draft_card},
        row, spinner,
        surface::{BannerKind, banner, card, plate_art, section, skeleton_card},
        text,
    },
    design::{
        ASIDE_S, BASE, BODY, BUTTON_S, COLUMN_W, H2, Look, NARROW, R_CARD, SHEET_OPEN, STAGGER,
        TAB_BAR, look, sh2,
    },
    icons::{Ic, icon, icon_w},
    marks,
    model::draft::{Draft, Status, arrange, inbox_sub},
    screens::capture::parts::{MenuItem, popover},
    shell::{
        Env,
        routes::{Route, Sheet, SheetTarget},
    },
    stores::{InboxBanner, Intent, RejectReason, VoiceFor},
};

/// A card springing back after a swipe that stopped short of the threshold.
#[derive(Clone, Copy)]
struct Settle {
    id: i64,
    from: f32,
    seq: u64,
}

/// A card that just left the list (confirmed, «Не еда», gone on the server): it collapses in height and fades
/// (§7 BASE); after «Подтвердить все» the cards leave top to bottom, `STAGGER` apart. A card released past the
/// swipe threshold flies on out from where the finger left it.
struct Leaving {
    draft: Draft,
    height: f32,
    delay: Duration,
    seq: u64,
    /// Where a swiped card was released (0: it left by a button).
    offset: f32,
}

/// A list drawn longer ago than this is not animated against: its cards left while it was not on screen.
const FRESH: Duration = Duration::from_millis(1000);
/// How far the list must be pulled down at its top to refresh, and how far the indicator follows the finger.
const PULL_TRIGGER: f32 = 56.;
const PULL_MAX: f32 = 80.;
/// A STALE card on screen this long has been looked at: it goes with «Подтвердить все» again.
const LOOK: Duration = Duration::from_millis(1200);

pub struct InboxScreen {
    env: Env,
    swipe: Option<Gesture>,
    /// The card that owns the sideways pan going on, through the momentum after the finger lifted.
    coast: Option<i64>,
    settle: Option<Settle>,
    seq: u64,
    /// The last vertical scroll of the list: a swipe does not start while it still moves.
    list_scrolled: Option<Instant>,
    scroll: ScrollHandle,
    /// The pull to refresh under the finger (0 = none), while a touch pan goes on.
    pull: f32,
    pulling: bool,
    /// The long-press menu: the card and where the finger was (window y).
    menu: Option<(i64, f32)>,
    /// The drafts of the last frame and when it was drawn; where its cards were.
    last: Vec<Draft>,
    drawn: Option<Instant>,
    bounds: Rc<RefCell<HashMap<i64, Bounds<Pixels>>>>,
    /// A card a swipe confirmed or rejected, and where it was released.
    released: Option<(i64, f32)>,
    leaving: Vec<Leaving>,
    _leave_timer: Option<Task<()>>,
    _look_timer: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl InboxScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subs = vec![cx.observe(&env.stores.inbox, |_, _, cx| cx.notify())];
        Self {
            env,
            swipe: None,
            coast: None,
            settle: None,
            seq: 0,
            list_scrolled: None,
            scroll: ScrollHandle::new(),
            pull: 0.,
            pulling: false,
            menu: None,
            last: vec![],
            drawn: None,
            bounds: Rc::new(RefCell::new(HashMap::new())),
            released: None,
            leaving: vec![],
            _leave_timer: None,
            _look_timer: None,
            _subs: subs,
        }
    }

    /// Notes the cards that left since the last frame (they collapse) and the ones that came back (undo).
    fn follow_leaving(&mut self, l: &Look, drafts: &[Draft], cx: &mut Context<Self>) {
        let fresh = self.drawn.is_some_and(|t| t.elapsed() < FRESH);
        self.drawn = Some(Instant::now());
        self.leaving
            .retain(|g| !drafts.iter().any(|d| d.id == g.draft.id));
        let released = self.released.take();
        if fresh && !l.reduce_motion {
            let bounds = self.bounds.borrow();
            let gone: Vec<Draft> = self
                .last
                .iter()
                .filter(|d| !drafts.iter().any(|x| x.id == d.id))
                .filter(|d| !self.leaving.iter().any(|g| g.draft.id == d.id))
                .cloned()
                .collect();
            let mut added = false;
            for (i, d) in gone.into_iter().enumerate() {
                if let Some(b) = bounds.get(&d.id) {
                    self.seq += 1;
                    let offset = released
                        .filter(|(id, _)| *id == d.id)
                        .map_or(0., |(_, x)| x);
                    self.leaving.push(Leaving {
                        draft: d,
                        height: f32::from(b.size.height),
                        delay: STAGGER * i as u32,
                        seq: self.seq,
                        offset,
                    });
                    added = true;
                }
            }
            drop(bounds);
            if added {
                let longest = self
                    .leaving
                    .iter()
                    .map(|g| g.delay)
                    .max()
                    .unwrap_or_default()
                    + BASE;
                self._leave_timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(longest).await;
                    let _ = this.update(cx, |s, cx| {
                        s.leaving.clear();
                        cx.notify();
                    });
                }));
            }
        } else {
            self.leaving.clear();
        }
        self.last = drafts.to_vec();
    }

    /// A card on its way out: the height and the gap above it shrink to nothing while it fades; a swiped one
    /// goes on sideways from where it was released, over the ground of its swipe.
    fn leaving_card(&self, l: &Look, g: &Leaving, gap: f32, width: f32) -> AnyElement {
        let total = g.delay + BASE;
        let (delay, base) = (g.delay.as_secs_f32(), BASE.as_secs_f32());
        let span = total.as_secs_f32();
        let height = g.height;
        let progress = move |t: f32| {
            let k = ((t * span - delay) / base).clamp(0., 1.);
            1. - (1. - k) * (1. - k)
        };
        let noop: OnDraft = Rc::new(|_, _, _| {});
        let id = ElementId::Name(format!("S13-leave-{}-{}", g.draft.id, g.seq).into());
        let card_el = draft_card(l, &g.draft, noop);
        let inner = if g.offset == 0. {
            card_el
        } else {
            let (from, to) = (g.offset, g.offset.signum() * (width + 24.));
            let (ground, moving) = swipe_frame(l, from, true, card_el);
            div()
                .relative()
                .children(ground)
                .child(moving.with_animation(
                    ElementId::from((id.clone(), "slide")),
                    Animation::new(total),
                    move |d, t| d.left(px(from + (to - from) * progress(t))),
                ))
                .into_any_element()
        };
        div()
            .overflow_hidden()
            .child(inner)
            .with_animation(id, Animation::new(total), move |d, t| {
                let k = progress(t);
                d.h(px(height * (1. - k))).mt(px(-gap * k)).opacity(1. - k)
            })
            .into_any_element()
    }

    fn on_draft(&self, d: &Draft) -> OnDraft {
        let inbox = self.env.stores.inbox.clone();
        let capture = self.env.stores.capture.clone();
        let nav = self.env.nav.clone();
        let id = d.id;
        // An edit of a saved meal is no photo: «Не еда» there only drops the edit.
        let not_food = if matches!(d.status, Status::Edit { .. }) {
            RejectReason::Other
        } else {
            RejectReason::NotFood
        };
        Rc::new(
            move |a: DraftAction, _w: &mut Window, cx: &mut App| match a {
                DraftAction::Confirm => inbox.update(cx, |s, cx| s.confirm(id, cx)),
                DraftAction::SaveEdit => inbox.update(cx, |s, cx| s.save_edit(id, cx)),
                DraftAction::NotFood | DraftAction::Hide => {
                    inbox.update(cx, |s, cx| s.reject(id, not_food, cx))
                }
                DraftAction::Answer(i) => inbox.update(cx, |s, cx| s.answer(id, i, cx)),
                DraftAction::Refine(i) => inbox.update(cx, |s, cx| s.refine(id, i, cx)),
                DraftAction::Retry => {
                    inbox.update(cx, |s, cx| s.send(Intent::RetryDraft { id }, cx))
                }
                DraftAction::SendNow => {
                    inbox.update(cx, |s, cx| s.send(Intent::SubmitGroup { id }, cx))
                }
                DraftAction::RetryUpload => {
                    inbox.update(cx, |s, cx| s.send(Intent::RetryUploads, cx))
                }
                DraftAction::Dismiss => inbox.update(cx, |s, cx| s.dismiss_receipt(id, false, cx)),
                DraftAction::DeleteReceipt => {
                    inbox.update(cx, |s, cx| s.dismiss_receipt(id, true, cx))
                }
                DraftAction::OpenReceipt => {
                    nav.update(cx, |n, cx| n.push(Route::Receipt { id }, cx))
                }
                // «Поправить», «Это еда», «Ещё»: S16 with its composer focused (§9.12 #8).
                DraftAction::Correct | DraftAction::IsFood | DraftAction::EditMore => {
                    capture.update(cx, |c, _| c.focus_composer_of(id));
                    nav.update(cx, |n, cx| n.push(Route::Draft { id }, cx))
                }
                // The mic of the question: S16 with the recording already going (or its primer).
                DraftAction::AnswerVoice => {
                    capture.update(cx, |c, cx| c.open_voice(VoiceFor::Amend { id }, cx));
                    nav.update(cx, |n, cx| n.push(Route::Draft { id }, cx))
                }
                DraftAction::Open => nav.update(cx, |n, cx| n.push(Route::Draft { id }, cx)),
            },
        )
    }

    /// A pan over card `id` (gpui delivers it as scroll events at the point where it began).
    fn on_card_scroll(
        &mut self,
        id: i64,
        allowed: Allowed,
        width: f32,
        ev: &ScrollEvent,
        cx: &mut Context<Self>,
    ) {
        // Mouse wheels and line scrolling never swipe.
        let ScrollDelta::Pixels(d) = ev.delta else {
            return;
        };
        if ev.source != ScrollSource::Touch {
            return;
        }
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        match ev.touch_phase {
            TouchPhase::Started => {
                self.coast = None;
                let moving = self
                    .list_scrolled
                    .is_some_and(|t| t.elapsed() < LIST_SETTLE);
                // A touch that stops a fling starts without movement: that is the list's.
                let caught = dx == 0. && dy == 0.;
                let g = Gesture::start(id, width, allowed, dx, dy, moving, caught);
                // A sideways pan is the card's from its first step, engaged or not, and so is its momentum.
                if !caught && dx.abs() > 2. * dy.abs() {
                    self.coast = Some(id);
                    cx.stop_propagation();
                }
                let engaged = g.engaged();
                self.swipe = Some(g);
                if engaged {
                    self.settle = None;
                    cx.notify();
                }
            }
            TouchPhase::Moved => {
                if self.coast == Some(id) {
                    cx.stop_propagation();
                }
                // After the release only the momentum comes: nothing for the card to follow.
                let Some(g) = self.swipe.as_mut().filter(|g| g.id == id) else {
                    return;
                };
                match g.moved(dx, dy) {
                    Step::Ignored => {}
                    step => {
                        if step == Step::Armed {
                            crate::platform::haptic(cx, Haptic::Light);
                        }
                        self.settle = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let owned = self.coast == Some(id);
                if owned {
                    cx.stop_propagation();
                }
                let Some(g) = self.swipe.take().filter(|g| g.id == id) else {
                    // The end of the momentum: the next pan is anybody's.
                    if owned {
                        self.coast = None;
                    }
                    return;
                };
                if !g.engaged() {
                    return;
                }
                cx.stop_propagation();
                let action = (ev.touch_phase == TouchPhase::Ended)
                    .then(|| g.released())
                    .flatten();
                let inbox = self.env.stores.inbox.clone();
                match action {
                    Some(dir) => {
                        self.released = Some((id, g.offset()));
                        match dir {
                            Dir::Right => inbox.update(cx, |s, cx| s.confirm(id, cx)),
                            Dir::Left => {
                                let reason = self
                                    .last
                                    .iter()
                                    .find(|d| d.id == id)
                                    .filter(|d| matches!(d.status, Status::Edit { .. }))
                                    .map_or(RejectReason::NotFood, |_| RejectReason::Other);
                                inbox.update(cx, |s, cx| s.reject(id, reason, cx))
                            }
                        }
                    }
                    None => {
                        self.seq += 1;
                        self.settle = Some(Settle {
                            id,
                            from: g.offset(),
                            seq: self.seq,
                        });
                    }
                }
                cx.notify();
            }
        }
    }

    /// The pull to refresh (S13 «Data»): a touch pan down while the list is at its top pulls the indicator after
    /// the finger (at half its speed); released past 56 it asks for the list again.
    fn on_list_scroll(&mut self, ev: &ScrollEvent, cx: &mut Context<Self>) {
        let dy = ev.delta.pixel_delta(px(20.)).y.as_f32();
        if dy != 0. {
            self.list_scrolled = Some(Instant::now());
        }
        if ev.source != ScrollSource::Touch {
            return;
        }
        match ev.touch_phase {
            TouchPhase::Started => {
                self.pulling = true;
                self.pull = 0.;
            }
            TouchPhase::Moved if self.pulling => {}
            TouchPhase::Ended if self.pulling => {
                self.pulling = false;
                let refresh = self.pull >= PULL_TRIGGER;
                self.pull = 0.;
                cx.notify();
                if refresh {
                    self.env.stores.inbox.update(cx, |s, cx| s.refresh(cx));
                }
                return;
            }
            TouchPhase::Cancelled => {
                self.pulling = false;
                self.pull = 0.;
                cx.notify();
                return;
            }
            _ => return,
        }
        let at_top = self.scroll.offset().y.as_f32() >= -0.5;
        let before = self.pull;
        if dy > 0. && at_top {
            self.pull = (self.pull + dy * 0.5).min(PULL_MAX);
        } else if dy < 0. {
            self.pull = (self.pull + dy).max(0.);
        }
        if self.pull != before {
            cx.notify();
        }
    }

    /// The card in its swipe frame: the ground with its word under it once it moves. Every card records where it
    /// was drawn; one with a «…» menu opens it on a long press.
    fn swipeable(
        &self,
        l: &Look,
        d: &Draft,
        card_el: AnyElement,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let allowed = swipe_ways(d);
        let bounds = self.bounds.clone();
        let id = d.id;
        let has_menu = !menu_items(d).is_empty();
        let this = cx.entity().downgrade();
        let measure = canvas(
            move |b, window, _| {
                bounds.borrow_mut().insert(id, b);
                has_menu.then(|| window.insert_hitbox(b, HitboxBehavior::Normal))
            },
            move |_, hitbox, window, _| {
                let Some(hitbox) = hitbox else { return };
                window.on_mouse_event(move |e: &LongPressEvent, phase, window, cx| {
                    if !phase.bubble()
                        || e.phase != TouchPhase::Started
                        || window.default_prevented()
                        || !hitbox.is_hovered(window)
                    {
                        return;
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                    let y = f32::from(e.start_position.y);
                    let _ = this.update(cx, |s, cx| {
                        s.menu = Some((id, y));
                        s.swipe = None;
                        crate::platform::haptic(cx, Haptic::Medium);
                        cx.notify();
                    });
                });
            },
        )
        .absolute()
        .inset_0();
        if !allowed.any() {
            return div()
                .relative()
                .child(card_el)
                .child(measure)
                .child(marks::mark(format!("S13-card-{id}")))
                .into_any_element();
        }
        let g = self.swipe.as_ref().filter(|g| g.id == id && g.engaged());
        let offset = g.map(|g| g.offset()).unwrap_or(0.);
        let armed = g.is_some_and(|g| g.armed());
        let settle = self
            .settle
            .filter(|s| s.id == id && g.is_none() && !l.reduce_motion && s.from != 0.);
        let (ground, moving) = swipe_frame(l, offset, armed, card_el);
        let moving = match settle {
            Some(s) => {
                let (dur, easing) = gpui::sampled_easing(spring(), 0.001);
                let from = s.from;
                moving
                    .with_animation(
                        ElementId::Name(format!("S13-settle-{id}-{}", s.seq).into()),
                        Animation::new(dur.min(SHEET_OPEN * 3)).with_easing(easing),
                        move |d, t| d.left(px(from * (1. - t))),
                    )
                    .into_any_element()
            }
            None => moving.into_any_element(),
        };
        let this = cx.entity().downgrade();
        div()
            .id(ElementId::Name(format!("S13-swipe-{id}").into()))
            .relative()
            .children(ground)
            .child(moving)
            .child(measure)
            .child(marks::mark(format!("S13-swipe-{id}")))
            .on_scroll(move |ev, _, cx| {
                let _ = this.update(cx, |s, cx| s.on_card_scroll(id, allowed, width, ev, cx));
            })
            .into_any_element()
    }

    /// The long-press menu of card `id` (S16's «…»), near the finger.
    fn card_menu(
        &self,
        l: &Look,
        d: &Draft,
        y: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ins = crate::platform::insets(cx);
        let items = menu_items(d);
        let n = items.len() as f32;
        let menu_h = 12. + 44. * n + if n > 1. { 5. } else { 0. };
        let bottom = f32::from(window.viewport_size().height) - ins.top - TAB_BAR - ins.bottom;
        let top = (y - ins.top + 8.).min(bottom - menu_h - 8.).max(8.);
        let id = d.id;
        let (inbox, nav) = (self.env.stores.inbox.clone(), self.env.nav.clone());
        let run = move |it: MenuAction| -> Action {
            let (inbox, nav) = (inbox.clone(), nav.clone());
            Rc::new(move |_, cx| match it {
                MenuAction::Split => nav.update(cx, |n, cx| {
                    n.open_sheet(
                        Sheet::Split {
                            target: SheetTarget::Draft(id),
                        },
                        cx,
                    )
                }),
                MenuAction::Time => nav.update(cx, |n, cx| {
                    n.open_sheet(
                        Sheet::When {
                            target: SheetTarget::Draft(id),
                        },
                        cx,
                    )
                }),
                MenuAction::Reject(r) => inbox.update(cx, |s, cx| s.reject(id, r, cx)),
            })
        };
        let me = cx.entity().downgrade();
        let close: Action = Rc::new(move |_, cx| {
            let _ = me.update(cx, |s, cx| {
                s.menu = None;
                cx.notify();
            });
        });
        let items = items
            .into_iter()
            .map(|(key, it)| match it {
                MenuAction::Split => MenuItem::new(key, Ic::Calendar, "Разбить на дни", run(it)),
                MenuAction::Time => MenuItem::new(key, Ic::Clock, "Изменить время", run(it)),
                MenuAction::Reject(RejectReason::NotMine) => {
                    MenuItem::new(key, Ic::Users, "Не моё", run(it))
                }
                MenuAction::Reject(RejectReason::Duplicate) => {
                    MenuItem::new(key, Ic::CheckCheck, "Уже записано", run(it))
                }
                MenuAction::Reject(_) => MenuItem::danger(key, "Удалить черновик", run(it)),
            })
            .collect();
        popover(l, "S13-menu", top, items, close)
    }

    /// STALE cards on screen are looked at after a moment (they go with «Подтвердить все» again): checked 1,2 s
    /// after a frame of the inbox shows one it has not looked at.
    fn watch_stale(&mut self, drafts: &[Draft], cx: &mut Context<Self>) {
        let inbox = self.env.stores.inbox.read(cx);
        let unseen: Vec<i64> = drafts
            .iter()
            .filter(|d| d.stale_before.is_some() && !inbox.stale_seen(d.id))
            .map(|d| d.id)
            .collect();
        if unseen.is_empty() || self._look_timer.is_some() {
            return;
        }
        self._look_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LOOK).await;
            let _ = this.update(cx, |s, cx| {
                s._look_timer = None;
                let on_screen = {
                    let nav = s.env.nav.read(cx);
                    let gate = s.env.stores.session.read(cx).gate;
                    nav.current(gate) == Route::Inbox && nav.sheet().is_none()
                };
                if !on_screen {
                    return;
                }
                let view = s.scroll.bounds();
                let seen: Vec<i64> = {
                    let bounds = s.bounds.borrow();
                    unseen
                        .iter()
                        .copied()
                        .filter(|id| bounds.get(id).is_some_and(|b| half_visible(b, &view)))
                        .collect()
                };
                // A card still off screen is checked again when a scroll draws the list anew.
                let inbox = s.env.stores.inbox.clone();
                for id in seen {
                    inbox.update(cx, |i, cx| i.seen(id, cx));
                }
            });
        }));
    }
}

/// At least half of `card` is inside `view`.
fn half_visible(card: &Bounds<Pixels>, view: &Bounds<Pixels>) -> bool {
    let top = card.origin.y.max(view.origin.y);
    let bottom = (card.origin.y + card.size.height).min(view.origin.y + view.size.height);
    let h = f32::from(card.size.height);
    h > 0. && f32::from(bottom - top) >= h / 2.
}

/// What an item of a card's «…» menu does.
#[derive(Clone, Copy)]
enum MenuAction {
    Split,
    Time,
    Reject(RejectReason),
}

/// The «…» menu of a card (§9.12): split and time where the draft has a proposal to save, the reasons to drop
/// it; a draft the AI still reads can only be deleted, local items and receipts have their own buttons.
fn menu_items(d: &Draft) -> Vec<(&'static str, MenuAction)> {
    let reasons = [
        ("not-mine", MenuAction::Reject(RejectReason::NotMine)),
        ("duplicate", MenuAction::Reject(RejectReason::Duplicate)),
        ("delete", MenuAction::Reject(RejectReason::Other)),
    ];
    match d.status {
        Status::Ready | Status::NeedsAnswer | Status::Failed => {
            let mut v = vec![];
            if d.proposal.is_some() {
                v.push(("split", MenuAction::Split));
            }
            v.push(("time", MenuAction::Time));
            v.extend(reasons);
            v
        }
        Status::Queued | Status::Processing { .. } | Status::Edit { .. } => {
            vec![("delete", MenuAction::Reject(RejectReason::Other))]
        }
        _ => vec![],
    }
}

/// The SHEET spring of §7 (damping ratio 0,9, stiffness 300): a card that stopped short springs back with it.
fn spring() -> gpui::SpringConfig {
    let stiffness = 300.;
    gpui::SpringConfig::new(stiffness, 0.9 * 2. * f32::sqrt(stiffness), 1.)
}

/// The parts of a swiped card: the ground under it (`good_tint` with «Подтвердить» on the left once past the
/// threshold to the right, `subtle` with «Не еда» on the right to the left; only the word before the threshold)
/// and the card moved by `offset` with SH2.
pub fn swipe_frame(
    l: &Look,
    offset: f32,
    armed: bool,
    card_el: AnyElement,
) -> (Option<gpui::Div>, gpui::Div) {
    let p = l.p;
    let ground = (offset != 0.).then(|| {
        let right = offset > 0.;
        let (bg, fg, ic, word) = if right {
            (
                armed.then_some(p.good_tint),
                if armed { p.good_ink } else { p.ink3 },
                Ic::Check,
                "Подтвердить",
            )
        } else {
            (
                armed.then_some(p.subtle),
                if armed { p.ink2 } else { p.ink3 },
                Ic::Ban,
                "Не еда",
            )
        };
        let content = l
            .role(row(), BUTTON_S)
            .gap(px(8.))
            .text_color(fg)
            .child(icon_w(ic, 22., 2.6, fg))
            .child(word);
        div()
            .absolute()
            .inset_0()
            .rounded(px(R_CARD))
            .when_some(bg, |d, bg| d.bg(bg))
            .flex()
            .items_center()
            .px(px(18.))
            .when(right, |d| d.justify_start())
            .when(!right, |d| d.justify_end())
            .child(content)
    });
    let moving = div()
        .relative()
        .rounded(px(R_CARD))
        .when(offset != 0., |d| d.left(px(offset)).shadow(sh2(&p)))
        .child(card_el);
    (ground, moving)
}

/// Which way a card may be swiped: right where it can be confirmed (a STALE card too: its «Подтвердить» confirms
/// the new version), left where it has «Не еда» (or «Скрыть»).
pub fn swipe_ways(d: &Draft) -> Allowed {
    Allowed {
        right: d.confirmable(),
        left: matches!(
            d.status,
            Status::Ready | Status::NeedsAnswer | Status::Failed | Status::NotFood { .. }
        ),
    }
}

fn inbox_banner(l: &Look, b: InboxBanner, env: &Env) -> AnyElement {
    let nav = env.nav.clone();
    let inbox = env.stores.inbox.clone();
    match b {
        InboxBanner::NoConsent => banner(
            l,
            "banner-consent",
            BannerKind::Attention,
            Ic::ScanEye,
            Some("ИИ не видит фото"),
            "Нет согласия: снимки ждут на телефоне и не уходят.",
            Some((
                "Согласиться",
                Box::new(move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::Consent, cx))),
            )),
        )
        .into_any_element(),
        InboxBanner::PhotoAccess => banner(
            l,
            "banner-photos",
            BannerKind::Attention,
            Ic::Images,
            Some("Нет доступа к фото"),
            "Автопоиск выключен — добавляй вручную или открой доступ.",
            Some((
                "Настройки",
                Box::new(move |_, _, cx| {
                    nav.update(cx, |n, cx| {
                        n.push(Route::PhotosLimited { denied: false }, cx)
                    })
                }),
            )),
        )
        .into_any_element(),
        InboxBanner::Offline(at) => banner(
            l,
            "banner-offline",
            BannerKind::Quiet,
            Ic::WifiOff,
            None,
            &format!(
                "Нет связи — показываю сохранённое в {}. Фото уйдут сами.",
                at.list()
            ),
            None,
        )
        .into_any_element(),
        InboxBanner::ServerError => banner(
            l,
            "banner-error",
            BannerKind::Error,
            Ic::ChefHat,
            None,
            "Сервер не ответил. Показываю сохранённое.",
            Some((
                "Повторить",
                Box::new(move |_, _, cx| inbox.update(cx, |s, cx| s.refresh(cx))),
            )),
        )
        .into_any_element(),
    }
}

/// The pull to refresh above the list: the arrow while pulling (in `accent_ink` once a release would refresh),
/// the spinner while the list is on its way.
fn pull_indicator(l: &Look, pull: f32, refreshing: bool) -> Option<gpui::Stateful<gpui::Div>> {
    let p = l.p;
    let h = if refreshing { 44. } else { pull };
    (h > 0.).then(|| {
        let inner: AnyElement = if refreshing {
            spinner(l, "inbox-refreshing", 22., p.ink3)
        } else {
            let c = if pull >= PULL_TRIGGER {
                p.accent_ink
            } else {
                p.ink3
            };
            icon(Ic::RefreshCw, 20., c).into_any_element()
        };
        row()
            .id("inbox-pull")
            .h(px(h))
            .flex_none()
            .justify_center()
            .overflow_hidden()
            .role(Role::Status)
            .aria_label(if refreshing {
                "Обновляю «Нашлось»"
            } else {
                "Отпусти, чтобы обновить"
            })
            .child(inner)
    })
}

/// S15: nothing waits for the person.
fn all_confirmed(l: &Look) -> gpui::Div {
    let p = l.p;
    // Centred text takes the card's full width: a fit-content box would wrap it earlier than the board.
    card(l)
        .items_center()
        .px(px(20.))
        .pt(px(22.))
        .pb(px(20.))
        .mt(px(6.))
        .child(plate_art(l, Ic::CheckCheck, 112.))
        .child(
            text(l, H2, p.ink, "Всё подтверждено")
                .w_full()
                .mt(px(14.))
                .text_center(),
        )
        .child(
            text(
                l,
                BODY,
                p.ink2,
                "Новые фото еды появятся здесь сами. Если что-то не нашлось — «+» внизу.",
            )
            .w_full()
            .mt(px(4.))
            .text_center(),
        )
        .child(
            text(
                l,
                ASIDE_S,
                p.ink3,
                "Котики и скриншоты остались на телефоне.",
            )
            .w_full()
            .mt(px(8.))
            .text_center(),
        )
}

impl Render for InboxScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (drafts, sub_line, banners, loading, refreshing, today, confirmable) = {
            let s = self.env.stores.inbox.read(cx);
            let visible = s.visible();
            let open = s.open_now();
            let sub = inbox_sub(&visible, open, s.scan, s.checked_at);
            let confirmable = s.confirmable_all().is_some();
            (
                visible,
                sub,
                s.banners.clone(),
                s.loading,
                s.refreshing,
                s.today,
                confirmable,
            )
        };
        // A gesture or a menu over a card that is gone (confirmed elsewhere) ends with it.
        if self
            .swipe
            .as_ref()
            .is_some_and(|g| !drafts.iter().any(|d| d.id == g.id))
        {
            self.swipe = None;
        }
        if self
            .menu
            .is_some_and(|(id, _)| !drafts.iter().any(|d| d.id == id))
        {
            self.menu = None;
        }
        let vw = f32::from(window.viewport_size().width);
        let frame_w = if vw < NARROW { vw } else { vw.min(COLUMN_W) };
        let card_w = (frame_w - 32.).max(0.);
        let nothing_open = !drafts.iter().any(|d| d.open() || d.status.in_flight());
        // 10 between cards while the dock is up (full READY cards), 8 between the compact ones of the evening and
        // of «Всё подтверждено» (the board's S13 / S14–S15; §5 allows 8–10). The evening's sections sit tighter
        // too (8 above, 4 below, the list from its top: the board's S14).
        let gap = if confirmable { 10. } else { 8. };
        let tight = !confirmable && !nothing_open;
        let mut list = col()
            .px(px(16.))
            .pt(px(if tight { 0. } else { 4. }))
            .pb(px(16.))
            .gap(px(gap));
        list = list.children(pull_indicator(&l, self.pull, refreshing));
        list = list.children(banners.into_iter().map(|b| inbox_banner(&l, b, &self.env)));
        self.follow_leaving(&l, &drafts, cx);
        self.watch_stale(&drafts, cx);
        if loading && drafts.is_empty() {
            list = list
                .child(skeleton_card(&l, "inbox-1"))
                .child(skeleton_card(&l, "inbox-2"))
                .child(skeleton_card(&l, "inbox-3"));
        } else {
            // Cards on their way out keep their place while they collapse.
            let mut shown = drafts.clone();
            shown.extend(self.leaving.iter().map(|g| g.draft.clone()));
            let sections = arrange(&shown, today);
            if nothing_open {
                list = list.child(all_confirmed(&l));
            }
            for s in sections {
                let staying = s
                    .drafts
                    .iter()
                    .any(|d| !self.leaving.iter().any(|g| g.draft.id == d.id));
                if staying {
                    let head = section(&l, &s.title, None);
                    list = list.child(if tight {
                        head.pt(px(8.)).pb(px(4.))
                    } else {
                        head
                    });
                }
                for d in &s.drafts {
                    if let Some(g) = self.leaving.iter().find(|g| g.draft.id == d.id) {
                        list = list.child(self.leaving_card(&l, g, gap, card_w));
                        continue;
                    }
                    let card_el = draft_card(&l, d, self.on_draft(d));
                    list = list.child(self.swipeable(&l, d, card_el, card_w, cx));
                }
            }
        }
        let this = cx.entity().downgrade();
        let menu = self.menu.and_then(|(id, y)| {
            let d = drafts.iter().find(|d| d.id == id)?;
            Some(self.card_menu(&l, d, y, window, cx))
        });
        col()
            .size_full()
            .bg(p.bg)
            .child(header(
                &l,
                "Нашлось на фото",
                Some(header_sub(&l, sub_line).into_any_element()),
                None,
            ))
            .child(
                div()
                    .id("inbox-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    // Only up and down: a sideways pan never moves the list (gpui would turn it into a vertical
                    // scroll of a container that scrolls on one axis).
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.scroll)
                    // Cards stop the sideways pans they take; what reaches the list is its own scrolling.
                    .on_scroll(move |ev, _, cx| {
                        let _ = this.update(cx, |s, cx| s.on_list_scroll(ev, cx));
                    })
                    .child(list),
            )
            .children(menu)
    }
}

/// The dock: «Подтвердить все · 2 · ≈ 983 ккал» while anything is confirmable. From text scale 1,2 the label
/// keeps its one line without the sum («Подтвердить все · 2»): each card shows its own kcal.
pub fn dock(env: &Env, _window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let inbox = env.stores.inbox.clone();
    let all = inbox.read(cx).confirmable_all()?;
    let label = if look(cx).large_text() {
        format!("Подтвердить все · {}", all.items.len())
    } else {
        all.label()
    };
    Some(
        Btn::new("confirm-all", BtnKind::Primary, BtnSize::Dock)
            .label(label)
            .a11y(all.label())
            .icon(Ic::CheckCheck)
            .block()
            .mark("confirm-all")
            .on_click(move |_, _, cx| inbox.update(cx, |s, cx| s.confirm_all(cx)))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    #[test]
    fn a_card_half_in_the_list_has_been_seen() {
        let view = Bounds::new(point(px(0.), px(100.)), size(px(390.), px(500.)));
        let card = |y: f32| Bounds::new(point(px(16.), px(y)), size(px(358.), px(200.)));
        assert!(half_visible(&card(150.), &view));
        assert!(half_visible(&card(500.), &view), "100 of 200 inside");
        assert!(!half_visible(&card(520.), &view));
        assert!(!half_visible(&card(-120.), &view));
    }

    #[test]
    fn the_menu_fits_the_card() {
        let ready = crate::mock::lunch();
        let keys: Vec<&str> = menu_items(&ready).iter().map(|i| i.0).collect();
        assert_eq!(keys, ["split", "time", "not-mine", "duplicate", "delete"]);
        let busy = crate::mock::eclair_processing();
        let keys: Vec<&str> = menu_items(&busy).iter().map(|i| i.0).collect();
        assert_eq!(keys, ["delete"]);
        assert!(menu_items(&crate::mock::receipt()).is_empty());
        assert!(menu_items(&crate::mock::dinner_collecting()).is_empty());
    }
}
