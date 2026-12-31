//! S13 · Нашлось — `/inbox` (tab 2), with its states S14 (needs an answer, failed, on its way), S14b (water) and S15
//! (all sorted). DESIGN.md §9.12 and §10.
//!
//! One card at a time: the deck ([`super::deck`]) with its top card ([`super::card`]) and two more peeking out under
//! it. A swipe to the right saves, to the left is «Не еда» ([`super::swipe`]); the buttons under the deck do the same,
//! the pencil and a tap on the card open S16. What is on its way is a slim line over the deck, the banners are lines
//! too. «Записать все · N» is there while two or more can go at once. The last decision can be taken back with
//! «Вернуть» in the header for as long as its undo window is open (the store's; the toast itself is not drawn here).
//! A long press on a card opens the «…» menu of S16; pulling the card down asks for the list again (`ListDrafts`).
//!
//! gpui turns a touch pan into scroll events locked to the axis it starts on: a sideways pan belongs to the card
//! from its first step to the end of the momentum after it, also when the card has left meanwhile.

use std::{
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Context, ElementId, HitboxBehavior,
    InteractiveElement as _, IntoElement, LongPressEvent, ParentElement as _, Render, Role,
    ScrollDelta, ScrollEvent, ScrollHandle, ScrollSource, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, TouchPhase, Window, canvas, div, prelude::FluentBuilder as _,
    px,
};
use hz_core::platform::Haptic;

use super::{
    card::{self, CardArgs, Middle, OnPhoto, R_DECK, acts, deck_card, lifted, way_pill},
    deck::{Deck, Laid},
    swipe::{Dir, Gesture, LIST_SETTLE, Step},
};
use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize, col,
        draft::{DraftAction, OnDraft, draft_card},
        line,
        pull::{Pull, Pulled},
        row,
        surface::skeleton_line,
        text,
    },
    design::{
        BASE, BODY, BUTTON_S, CAPTION_M, COLUMN_W, Face, H1, H2, LEAVE, Look, NARROW, RIM, SCORE,
        STAGGER, TAB_BAR, look, sh2,
    },
    fmt,
    icons::{Ic, icon_w},
    marks,
    model::draft::{Draft, Status, inbox_sub},
    motion,
    screens::capture::parts::{MenuItem, popover},
    shell::{
        Env,
        nav::Navigated,
        routes::{Route, Sheet, SheetTarget},
    },
    stores::{InboxBanner, Intent, RejectReason, VoiceFor},
};

/// A card on its way back to its place: a swipe that stopped short, or «Вернуть».
#[derive(Clone, Copy)]
struct Settle {
    id: i64,
    from: f32,
    seq: u64,
}

/// Where a card goes when it leaves the deck.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// Saved, or «Не еда»: over the edge.
    Out(Dir),
    /// Gone on the server, or decided on another screen.
    Fade,
}

/// A card that just left the deck: it flies on out from where the finger left it, over the cards that move up. After
/// «Записать все» they leave top to bottom, `STAGGER` apart.
struct Leaving {
    draft: Draft,
    way: Way,
    from: f32,
    /// Its place in the deck.
    depth: usize,
    delay: Duration,
    took: Duration,
    seq: u64,
}

/// A STALE card on top this long has been looked at: it goes with «Записать все» again.
const LOOK: Duration = Duration::from_millis(1200);
/// Cards drawn: the top one and two under it.
const SHOWN: usize = 3;
/// Each card deeper is this much narrower on both sides and peeks out this much at the bottom.
const STEP_X: f32 = 14.;
const STEP_Y: f32 = 11.;
/// The room under the deck where the others peek out.
const PEEK: f32 = 28.;
/// The tallest card (a tablet, the desktop): a photo taller than wide says nothing more.
const CARD_MAX: f32 = 660.;

pub struct InboxScreen {
    env: Env,
    deck: Deck,
    swipe: Option<Gesture>,
    /// The card that owns the sideways pan going on, through the momentum after the finger lifted.
    coast: Option<i64>,
    settle: Option<Settle>,
    seq: u64,
    born: Instant,
    /// The last vertical scroll: a swipe does not start while the text still moves.
    list_scrolled: Option<Instant>,
    scroll: ScrollHandle,
    pull: Pull,
    /// The long-press menu: the card and where the finger was (window y).
    menu: Option<(i64, f32)>,
    /// What is on its way is unfolded.
    way_open: bool,
    /// The photo each card shows.
    photo: HashMap<i64, usize>,
    /// The cards of the last frame.
    last: Vec<Draft>,
    /// The deck has been on screen since that frame, however long nothing moved: cards that left are animated. One
    /// that left behind another screen or in the background is just gone.
    on_screen: bool,
    /// A card a swipe decided about: where it was released and how fast.
    released: Option<(i64, f32, f32)>,
    leaving: Vec<Leaving>,
    /// Which way the cards of the open undo windows went, in that order: «Вернуть» brings them from there.
    gone: Vec<(i64, Dir)>,
    /// A short screen or large text (as of this frame): the photo, the words and «Записать все» take less room.
    tight: bool,
    /// See [`short`].
    short: bool,
    /// A phone under 350 pt: the header has room for the title and the words of «Записать все», not for its icon.
    narrow: bool,
    /// The row of «Записать все» was there in the last frame (and how often it came or went).
    all_row: Option<(bool, u64)>,
    _leave_timer: Option<Task<()>>,
    _settle_timer: Option<Task<()>>,
    _look_timer: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl InboxScreen {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subs = vec![
            cx.observe_window_activation(window, |this, window, _| {
                if !window.is_window_active() {
                    this.off_screen();
                }
            }),
            cx.observe(&env.stores.inbox, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.toasts, |_, _, cx| cx.notify()),
            // Away from «Нашлось» (its drafts are a part of it): the deck and the sum start anew.
            cx.subscribe(&env.nav, |this, _, ev: &Navigated, cx| {
                if ev.to != Route::Inbox {
                    this.off_screen();
                }
                let home = |r: &Route| matches!(r, Route::Inbox | Route::Draft { .. });
                if !home(&ev.to) {
                    this.deck.reset();
                    this.way_open = false;
                    this.photo.clear();
                    this.env.stores.inbox.update(cx, |s, _| s.forget_logged());
                }
            }),
        ];
        Self {
            env,
            deck: Deck::default(),
            swipe: None,
            coast: None,
            settle: None,
            seq: 0,
            born: Instant::now(),
            list_scrolled: None,
            scroll: ScrollHandle::new(),
            pull: Pull::default(),
            menu: None,
            way_open: false,
            photo: HashMap::new(),
            last: vec![],
            on_screen: false,
            released: None,
            leaving: vec![],
            gone: vec![],
            tight: false,
            short: false,
            narrow: false,
            all_row: None,
            _leave_timer: None,
            _settle_timer: None,
            _look_timer: None,
            _subs: subs,
        }
    }

    /// The deck is not drawn from now on: gpui forgets the animations that ran, and they would play again from their
    /// start when it is back.
    fn off_screen(&mut self) {
        self.on_screen = false;
        self.swipe = None;
        self.settle = None;
        self.released = None;
        self.leaving.clear();
        self.all_row = None;
    }

    /// Card `id` springs back to its place from `from` points aside.
    fn settle_from(&mut self, id: i64, from: f32, cx: &mut Context<Self>) {
        self.seq += 1;
        let seq = self.seq;
        self.settle = Some(Settle { id, from, seq });
        self._settle_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(settle_time().0).await;
            let _ = this.update(cx, |s, cx| {
                if s.settle.is_some_and(|x| x.seq == seq) {
                    s.settle = None;
                    cx.notify();
                }
            });
        }));
    }

    /// The deck of this frame, and the cards that left it or came back since the last one.
    fn follow(&mut self, l: &Look, drafts: &[Draft], cx: &mut Context<Self>) -> Laid {
        let (today, held, focus) = {
            let s = self.env.stores.inbox.read(cx);
            let held: Vec<(i64, Option<Dir>)> = self
                .last
                .iter()
                .filter(|d| !drafts.iter().any(|x| x.id == d.id))
                .map(|d| {
                    let dir = s.held_intent(d.id).map(|i| match i {
                        Intent::RejectDraft { .. }
                            if !matches!(d.status, Status::Receipt { .. }) =>
                        {
                            Dir::Left
                        }
                        _ => Dir::Right,
                    });
                    (d.id, dir)
                })
                .collect();
            (s.today, held, s.take_focus())
        };
        let fresh = std::mem::replace(&mut self.on_screen, true);

        // «Вернуть»: the first of them that had left goes on top, from the side it went to.
        let back: Vec<(i64, Dir)> = self
            .gone
            .iter()
            .copied()
            .filter(|(id, _)| drafts.iter().any(|d| d.id == *id))
            .collect();
        self.gone
            .retain(|(id, _)| !drafts.iter().any(|d| d.id == *id));
        if let Some((id, dir)) = back.first() {
            self.deck.focus(*id);
            self.scroll = ScrollHandle::new();
            if fresh {
                let far = self.width_out();
                self.settle_from(*id, if *dir == Dir::Right { far } else { -far }, cx);
            }
        }
        if let Some(id) = focus {
            self.deck.focus(id);
        }
        self.leaving
            .retain(|g| !drafts.iter().any(|d| d.id == g.draft.id));

        let released = self.released.take();
        let mut n = 0;
        for (id, dir) in held {
            if let Some(dir) = dir
                && !self.gone.iter().any(|g| g.0 == id)
            {
                self.gone.push((id, dir));
            }
            let Some(depth) = self.last.iter().position(|d| d.id == id) else {
                continue;
            };
            if !fresh || l.reduce_motion || depth > SHOWN {
                continue;
            }
            self.seq += 1;
            let (from, speed) = released
                .filter(|r| r.0 == id)
                .map_or((0., 0.), |r| (r.1, r.2));
            // A thrown card keeps its speed; one sent by a button takes its time.
            let left = self.width_out() - from.abs();
            let took = if speed > 0. {
                Duration::from_secs_f32((left / speed).clamp(0.14, LEAVE.as_secs_f32()))
            } else {
                LEAVE
            };
            self.leaving.push(Leaving {
                draft: self.last[depth].clone(),
                way: dir.map_or(Way::Fade, Way::Out),
                from,
                depth,
                delay: STAGGER * n,
                took,
                seq: self.seq,
            });
            n += 1;
        }
        if n > 0 {
            let longest = self
                .leaving
                .iter()
                .map(|g| g.delay + g.took)
                .max()
                .unwrap_or_default();
            self._leave_timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(longest).await;
                let _ = this.update(cx, |s, cx| {
                    s.leaving.clear();
                    cx.notify();
                });
            }));
        }
        let laid = self.deck.lay(drafts, today);
        if self.last.first().map(|d| d.id) != laid.cards.first().map(|d| d.id) {
            self.scroll = ScrollHandle::new();
        }
        self.last = laid.cards.clone();
        // The card under the finger changed on the server and may not go that way any more: it springs back now, the
        // rest of the pan does nothing.
        if let Some(g) = &self.swipe
            && let Some(d) = laid.cards.iter().find(|d| d.id == g.id)
            && !g.still(acts(d).swipe)
        {
            let (id, from) = (g.id, g.offset());
            self.swipe = None;
            self.settle_from(id, from, cx);
        }
        laid
    }

    /// How far out a card is over the edge.
    fn width_out(&self) -> f32 {
        COLUMN_W
    }

    fn on_draft(&self, d: &Draft) -> OnDraft {
        let inbox = self.env.stores.inbox.clone();
        let capture = self.env.stores.capture.clone();
        let nav = self.env.nav.clone();
        let id = d.id;
        let reason = reject_reason(d);
        Rc::new(
            move |a: DraftAction, _w: &mut Window, cx: &mut App| match a {
                DraftAction::Confirm => inbox.update(cx, |s, cx| s.confirm(id, cx)),
                DraftAction::SaveEdit => inbox.update(cx, |s, cx| s.save_edit(id, cx)),
                DraftAction::NotFood | DraftAction::Hide => {
                    inbox.update(cx, |s, cx| s.reject(id, reason, cx))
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

    /// A pan over the deck (gpui delivers it as scroll events at the point where it began): sideways it is the top
    /// card's, up and down its text's, and at the top of the text it pulls to refresh.
    fn on_deck_scroll(&mut self, width: f32, ev: &ScrollEvent, cx: &mut Context<Self>) {
        if !self.on_card_pan(width, ev, cx) {
            self.on_pull(ev, cx);
        }
    }

    /// True when the event was the card's.
    fn on_card_pan(&mut self, width: f32, ev: &ScrollEvent, cx: &mut Context<Self>) -> bool {
        // Mouse wheels and line scrolling never swipe.
        let ScrollDelta::Pixels(d) = ev.delta else {
            return false;
        };
        if ev.source != ScrollSource::Touch {
            return false;
        }
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        let now = self.born.elapsed();
        match ev.touch_phase {
            TouchPhase::Started => {
                self.coast = None;
                let Some(top) = self.last.first() else {
                    return false;
                };
                let id = top.id;
                let moving = self
                    .list_scrolled
                    .is_some_and(|t| t.elapsed() < LIST_SETTLE);
                // A touch that stops a fling starts without movement: that is the text's.
                let caught = dx == 0. && dy == 0.;
                let g = Gesture::start(id, width, acts(top).swipe, dx, dy, moving, caught).at(now);
                // A sideways pan is the card's from its first step, engaged or not, and so is its momentum.
                let mine = !caught && dx.abs() > 2. * dy.abs();
                if mine {
                    self.coast = Some(id);
                }
                if g.engaged() {
                    self.settle = None;
                    cx.notify();
                }
                self.swipe = Some(g);
                mine
            }
            TouchPhase::Moved => {
                // After the release only the momentum comes: nothing for a card to follow.
                let Some(g) = self.swipe.as_mut() else {
                    return self.coast.is_some();
                };
                match g.moved_at(dx, dy, now) {
                    Step::Ignored => self.coast.is_some(),
                    step => {
                        if step == Step::Armed {
                            crate::platform::haptic(cx, Haptic::Light);
                        }
                        self.settle = None;
                        cx.notify();
                        true
                    }
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let owned = self.coast.is_some();
                let Some(mut g) = self.swipe.take() else {
                    // The end of the momentum: the next pan is anybody's.
                    self.coast = None;
                    return owned;
                };
                if !g.engaged() {
                    return owned;
                }
                let (id, armed, offset) = (g.id, g.armed(), g.offset());
                let action = (ev.touch_phase == TouchPhase::Ended)
                    .then(|| g.released_at(now))
                    .flatten();
                let top = self.last.first().filter(|d| d.id == id).cloned();
                match (action, top) {
                    (Some((dir, speed)), Some(top)) => {
                        if !armed {
                            // Thrown before the threshold ticked.
                            crate::platform::haptic(cx, Haptic::Light);
                        }
                        self.released = Some((id, offset, speed));
                        if !self.decide(&top, dir, cx) {
                            self.released = None;
                            self.settle_from(id, offset, cx);
                        }
                    }
                    _ => self.settle_from(id, offset, cx),
                }
                cx.notify();
                true
            }
        }
    }

    /// What a swipe does: the main button to the right, the left one to the left. False: the draft stays (it changed
    /// under the finger).
    fn decide(&self, d: &Draft, dir: Dir, cx: &mut Context<Self>) -> bool {
        let a = acts(d);
        let action = match dir {
            Dir::Right => a.main.1,
            Dir::Left => a.left.map(|x| x.1),
        };
        let inbox = self.env.stores.inbox.clone();
        let id = d.id;
        inbox.update(cx, |s, cx| match action {
            Some(DraftAction::Confirm) => s.confirm(id, cx),
            Some(DraftAction::SaveEdit) => s.save_edit(id, cx),
            Some(DraftAction::Dismiss) => s.dismiss_receipt(id, false, cx),
            Some(DraftAction::NotFood | DraftAction::Hide) => s.reject(id, reject_reason(d), cx),
            _ => {}
        });
        inbox.read(cx).is_held(id)
    }

    /// The pull to refresh (S13 «Data») while the card's text is at its top: it asks for the list again.
    fn on_pull(&mut self, ev: &ScrollEvent, cx: &mut Context<Self>) {
        if ev.delta.pixel_delta(px(20.)).y.as_f32() != 0. {
            self.list_scrolled = Some(Instant::now());
        }
        let pulled = self
            .pull
            .on_scroll(ev, self.scroll.offset().y.as_f32() >= -0.5);
        if pulled != Pulled::Nothing {
            cx.notify();
        }
        if pulled == Pulled::Refresh {
            self.env.stores.inbox.update(cx, |s, cx| s.refresh(cx));
        }
    }

    /// The long-press menu of card `id` (S16's «…»), near the finger.
    fn card_menu(
        &self,
        l: &Look,
        d: &Draft,
        others: bool,
        y: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ins = crate::platform::resting_insets(cx);
        let items = menu_items(d, others);
        let n = items.len() as f32;
        let menu_h = 12. + 44. * n + if n > 1. { 5. } else { 0. };
        let bottom = f32::from(window.viewport_size().height) - ins.top - TAB_BAR - ins.bottom;
        let top = (y - ins.top + 8.).min(bottom - menu_h - 8.).max(8.);
        let id = d.id;
        let (inbox, nav) = (self.env.stores.inbox.clone(), self.env.nav.clone());
        let later = cx.entity().downgrade();
        let run = move |it: MenuAction| -> Action {
            let (inbox, nav, later) = (inbox.clone(), nav.clone(), later.clone());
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
                MenuAction::Later => {
                    let _ = later.update(cx, |s, cx| s.put_off(cx));
                }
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
                MenuAction::Split => MenuItem::new(
                    key,
                    Ic::Calendar,
                    t!("Разбить на дни", "Split across days"),
                    run(it),
                ),
                MenuAction::Time => {
                    MenuItem::new(key, Ic::Clock, t!("Изменить время", "Change time"), run(it))
                }
                MenuAction::Later => {
                    MenuItem::new(key, Ic::ChevronDown, t!("Потом", "Later"), run(it))
                }
                MenuAction::Reject(RejectReason::NotMine) => {
                    MenuItem::new(key, Ic::Users, t!("Не моё", "Not mine"), run(it))
                }
                MenuAction::Reject(RejectReason::Duplicate) => MenuItem::new(
                    key,
                    Ic::CheckCheck,
                    t!("Уже записано", "Already logged"),
                    run(it),
                ),
                MenuAction::Reject(_) => {
                    MenuItem::danger(key, t!("Удалить черновик", "Delete draft"), run(it))
                }
            })
            .collect();
        popover(l, "S13-menu", top, items, close)
    }

    /// Lies over a card: a long press opens its «…» menu.
    fn long_press(&self, d: &Draft, cx: &mut Context<Self>) -> Option<AnyElement> {
        if menu_items(d, false).is_empty() {
            return None;
        }
        let id = d.id;
        let this = cx.entity().downgrade();
        Some(
            canvas(
                |b, window, _| window.insert_hitbox(b, HitboxBehavior::Normal),
                move |_, hitbox, window, _| {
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
            .inset_0()
            .into_any_element(),
        )
    }

    /// The STALE card on top is looked at after a moment (it goes with «Записать все» again): checked 1,2 s after
    /// a frame shows one that was not.
    fn watch_stale(&mut self, cx: &mut Context<Self>) {
        let unseen = |s: &Self, cx: &App| {
            s.last
                .first()
                .filter(|d| {
                    d.stale_before.is_some() && !s.env.stores.inbox.read(cx).stale_seen(d.id)
                })
                .map(|d| d.id)
        };
        let Some(id) = unseen(self, cx) else { return };
        if self._look_timer.is_some() {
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
                if on_screen && unseen(s, cx) == Some(id) {
                    let inbox = s.env.stores.inbox.clone();
                    inbox.update(cx, |i, cx| i.seen(id, cx));
                }
            });
        }));
    }

    /// The deck, filling its room: the cards under, the top one, the ones on their way out.
    fn deck_el(
        &mut self,
        l: &Look,
        laid: &Laid,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let (today, all) = {
            let s = self.env.stores.inbox.read(cx);
            (
                s.today,
                s.confirmable_all().is_some_and(|a| a.items.len() > 1),
            )
        };
        let swiped = self
            .swipe
            .as_ref()
            .filter(|g| g.engaged() && laid.cards.first().is_some_and(|d| d.id == g.id));
        let offset = swiped.map_or(0., |g| g.offset());
        // The next card comes up a little with the finger, and all the way once the top one goes.
        let near = swiped.map_or(0., |g| (offset.abs() / g.threshold()).min(1.) * 0.5);
        let this = cx.entity().downgrade();
        let on_photo = |id: i64| -> OnPhoto {
            let this = this.clone();
            Rc::new(move |i, _, cx| {
                let _ = this.update(cx, |s, cx| {
                    s.photo.insert(id, i);
                    cx.notify();
                });
            })
        };
        let still = ScrollHandle::new();
        let noop: OnDraft = Rc::new(|_, _, _| {});
        let mut cards: Vec<AnyElement> = vec![];
        for (i, d) in laid.cards.iter().take(SHOWN).enumerate() {
            let top = i == 0;
            let depth = motion::spring_to(
                ElementId::Name(format!("S13-depth-{}", d.id).into()),
                if top { 0. } else { i as f32 - near },
                Some((i + 1) as f32),
                SCORE,
                window,
                cx,
            );
            // A card coming back over the edge, or springing back after the finger.
            let settle = self
                .settle
                .filter(|s| top && s.id == d.id && swiped.is_none() && !l.reduce_motion);
            let on = if top { self.on_draft(d) } else { noop.clone() };
            let depth = if settle.is_some() { 0. } else { depth };
            let inset = STEP_X * depth;
            let el = deck_card(
                l,
                CardArgs {
                    d,
                    today,
                    on: &on,
                    top,
                    photo: self.photo.get(&d.id).copied().unwrap_or(0),
                    on_photo: on_photo(d.id),
                    width,
                    inset,
                    scroll: if top { &self.scroll } else { &still },
                    offset: if top { offset } else { 0. },
                    text: if top { 1. } else { (1. - depth).clamp(0., 1.) },
                    tight: self.tight,
                    short: self.short,
                    all,
                },
            );
            let mut frame = place(l, depth)
                .id(ElementId::Name(format!("S13-frame-{}", d.id).into()))
                .child(el);
            if top {
                let name = if acts(d).swipe.any() {
                    "S13-swipe"
                } else {
                    "S13-card"
                };
                let name_of = d.proposal.as_ref().map(|p| p.title.clone());
                let said = [
                    Some(card::when(d, today)),
                    name_of,
                    d.proposal.as_ref().map(|p| fmt::kcal(p.kcal as f64)),
                    d.over_days(),
                    d.proposal.as_ref().map(|p| p.confidence.word().to_string()),
                ];
                frame = frame
                    .role(Role::Group)
                    .aria_label(said.into_iter().flatten().collect::<Vec<_>>().join(". "))
                    .children(self.long_press(d, cx))
                    .child(marks::mark(format!("{name}-{}", d.id)));
            }
            let frame = match settle {
                Some(s) => {
                    let (dur, easing) = settle_time();
                    let from = s.from;
                    frame
                        .with_animation(
                            ElementId::Name(format!("S13-settle-{}-{}", d.id, s.seq).into()),
                            Animation::new(dur).with_easing(easing),
                            move |f, t| shift(f, from * (1. - t), 0.),
                        )
                        .into_any_element()
                }
                None if offset != 0. && top => {
                    shift(frame, offset, offset.abs() * 0.05).into_any_element()
                }
                None => frame.into_any_element(),
            };
            cards.push(frame);
        }
        cards.reverse();
        let mut out: Vec<AnyElement> = vec![];
        for g in &self.leaving {
            out.push(self.leaving_el(l, g, today, width, &still, &noop));
        }
        out.reverse();
        let next = (laid.cards.len() > 1).then(|| {
            let this = this.clone();
            // The edge of the next card: a tap on it puts the top one off.
            div()
                .id("S13-next")
                .absolute()
                .left(px(24.))
                .right(px(24.))
                .bottom(px(-PEEK - 6.))
                .h(px(PEEK + 6.))
                .cursor_pointer()
                .role(Role::Button)
                .aria_label(t!(
                    "Отложить и показать следующую",
                    "Put off and show the next one"
                ))
                .child(marks::mark("S13-next"))
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |s, cx| s.put_off(cx));
                })
        });
        div()
            .id("S13-deck")
            .relative()
            .flex_1()
            .min_h_0()
            .max_h(px(CARD_MAX))
            .mb(px(PEEK))
            .on_scroll(move |ev, _, cx| {
                let _ = this.update(cx, |s, cx| s.on_deck_scroll(width, ev, cx));
            })
            .children(next)
            .children(cards)
            .children(out)
            .child(marks::mark("S13-deck"))
    }

    /// The top card goes under the others.
    fn put_off(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.last.first() {
            self.deck.put_off(d.id);
            self.settle = None;
            cx.notify();
        }
    }

    fn leaving_el(
        &self,
        l: &Look,
        g: &Leaving,
        today: jiff::civil::Date,
        width: f32,
        scroll: &ScrollHandle,
        on: &OnDraft,
    ) -> AnyElement {
        let depth = g.depth as f32;
        let out = match g.way {
            Way::Out(Dir::Right) => width + 60.,
            Way::Out(Dir::Left) => -width - 60.,
            Way::Fade => 0.,
        };
        // The stamp is there from the start when a button sent the card.
        let stamp = if out != 0. && g.from.abs() < 90. {
            90. * out.signum()
        } else {
            g.from
        };
        let el = deck_card(
            l,
            CardArgs {
                d: &g.draft,
                today,
                on,
                top: false,
                photo: self.photo.get(&g.draft.id).copied().unwrap_or(0),
                on_photo: Rc::new(|_, _, _| {}),
                width,
                inset: STEP_X * depth,
                scroll,
                offset: stamp,
                text: if g.depth == 0 { 1. } else { 0. },
                tight: self.tight,
                short: self.short,
                all: false,
            },
        );
        let (from, thrown) = (g.from, g.from != 0.);
        let total = g.delay + g.took;
        let (delay, took, span) = (
            g.delay.as_secs_f32(),
            g.took.as_secs_f32(),
            total.as_secs_f32(),
        );
        let fade = g.way == Way::Fade;
        place(l, depth)
            .child(el)
            .with_animation(
                ElementId::Name(format!("S13-leave-{}-{}", g.draft.id, g.seq).into()),
                Animation::new(total),
                move |f, t| {
                    let k = ((t * span - delay) / took).clamp(0., 1.);
                    if fade {
                        return f.opacity(1. - k);
                    }
                    // Sent by a button it starts slowly; thrown it is on its way already.
                    let k = if thrown { k } else { k * k };
                    let x = from + (out - from) * k;
                    shift(f, x, x.abs() * 0.05)
                },
            )
            .into_any_element()
    }

    /// «Не еда», the pencil, «Записать» for the top card.
    fn buttons(&self, l: &Look, d: &Draft) -> gpui::Div {
        let a = acts(d);
        let on = self.on_draft(d);
        let go = |a: DraftAction| {
            let on = on.clone();
            move |_: &gpui::ClickEvent, w: &mut Window, cx: &mut App| on(a.clone(), w, cx)
        };
        let pad = if l.large_text() { 12. } else { 18. };
        let left = a.left.map(|(label, act)| {
            Btn::new("S13-left", BtnKind::Secondary, BtnSize::M)
                .label(label)
                .pad_x(pad)
                .nowrap()
                .mark(format!("draft-{}-notfood", d.id))
                .on_click(go(act))
        });
        let middle = a.middle.map(|m| {
            let b = Btn::new("S13-middle", BtnKind::Secondary, BtnSize::M)
                .nowrap()
                .mark(format!("draft-{}-correct", d.id));
            match m {
                Middle::Pencil(act) => b
                    .icon(Ic::Pencil)
                    .pad_x(18.)
                    .a11y(t!("Поправить", "Fix"))
                    .on_click(go(act)),
                Middle::Word(s, act) => b.label(s).pad_x(pad).on_click(go(act)),
            }
        });
        let (label, act) = a.main;
        let main = Btn::new("S13-main", BtnKind::Primary, BtnSize::M)
            .label(label)
            .pad_x(12.)
            .grow()
            .nowrap()
            .disabled(act.is_none())
            .mark(format!("draft-{}-confirm", d.id));
        let main = match act {
            Some(act) => main.on_click(go(act)),
            None => main,
        };
        row()
            .flex_none()
            .flex_wrap()
            .gap(px(8.))
            .children(left)
            .children(middle)
            .child(main)
    }

    /// «Записать все · 3 · ≈ 1 278 ккал» under the buttons, while two or more can go: the row opens and closes
    /// smoothly, the deck takes its room.
    fn all(&mut self, l: &Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let inbox = self.env.stores.inbox.clone();
        let all = inbox
            .read(cx)
            .confirmable_all()
            .filter(|a| a.items.len() > 1 && !self.tight);
        let here = all.is_some();
        let (was, turns) = self.all_row.unwrap_or((here, 0));
        let turns = turns + u64::from(was != here);
        self.all_row = Some((here, turns));
        let h = 44. + 8.;
        let row_el = all.map(|all| {
            let label = if l.large_text() {
                tf!("Записать все · {}", "Log all · {}", all.items.len())
            } else {
                all.label()
            };
            div().pt(px(8.)).child(
                Btn::new("confirm-all", BtnKind::Secondary, BtnSize::S)
                    .label(label)
                    .a11y(all.label())
                    .icon(Ic::CheckCheck)
                    .height(44.)
                    .block()
                    .mark("confirm-all")
                    .on_click(move |_, _, cx| inbox.update(cx, |s, cx| s.confirm_all(cx))),
            )
        });
        if turns == 0 || l.reduce_motion {
            return row_el.map(|r| r.flex_none().into_any_element());
        }
        Some(
            div()
                .flex_none()
                .overflow_hidden()
                .children(row_el)
                .with_animation(
                    ElementId::Name(format!("S13-all-{turns}").into()),
                    Animation::new(BASE).with_easing(motion::ease_out),
                    move |d, t| {
                        let k = if here { t } else { 1. - t };
                        // At rest the row is as tall as its text needs.
                        if here && t >= 1. { d } else { d.h(px(h * k)) }
                    },
                )
                .into_any_element(),
        )
    }

    /// What is on its way, unfolded over the deck: each with its state and its button.
    fn way_list(&self, l: &Look, v: &[Draft], cx: &mut Context<Self>) -> AnyElement {
        let p = l.p;
        let this = cx.entity().downgrade();
        let list = col().gap(px(8.)).p(px(8.)).children(v.iter().map(|d| {
            div()
                .relative()
                .child(draft_card(l, d, self.on_draft(d)))
                .children(self.long_press(d, cx))
                .child(marks::mark(format!("S13-card-{}", d.id)))
        }));
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("S13-way-away")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |s, cx| {
                            s.way_open = false;
                            cx.notify();
                        });
                    }),
            )
            .child(
                div()
                    .id("S13-way-list")
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .max_h_full()
                    .overflow_y_scroll()
                    .occlude()
                    .rounded(px(R_DECK))
                    .bg(p.bg)
                    .border(px(RIM))
                    .border_color(p.rim)
                    .shadow(sh2(&p))
                    .child(list),
            )
            .into_any_element()
    }

    /// The header: the title with the state of the deck, and «Вернуть» while the last decision can be taken back.
    fn head(&self, l: &Look, laid: &Laid, cx: &mut Context<Self>) -> gpui::Div {
        let p = l.p;
        let inbox = self.env.stores.inbox.read(cx);
        let toasts = self.env.stores.toasts.read(cx);
        let undo = inbox.last_undo(toasts);
        let said = undo.as_ref().map(|u| u.0.to_string()).or_else(|| {
            toasts
                .current()
                .filter(|t| inbox.says(t.id))
                .map(|t| t.text.to_string())
        });
        let full = said
            .clone()
            .unwrap_or_else(|| inbox_sub(&laid.cards, inbox.checked_at));
        // One line: the first sentence of what was done.
        let short = full.split(". ").next().unwrap_or(&full).to_string();
        let sub = line(
            l,
            crate::design::Role::new(Face::Text, 14., 20.),
            if said.is_some() { p.good_ink } else { p.ink3 },
            short,
        )
        .id("S13-sub")
        .role(Role::Status)
        .aria_label(full);
        let back = undo.map(|(_, run)| {
            Btn::new("S13-undo", BtnKind::Tertiary, BtnSize::M)
                .label(t!("Вернуть", "Undo"))
                .icon(Ic::RotateCcw)
                .pad_x(10.)
                .nowrap()
                .mark("S13-undo")
                .on_click(move |_, w, cx| run(w, cx))
                .into_any_element()
        });
        // Without room for a row of its own «Записать все» is up here, after «Вернуть».
        let back = back.or_else(|| {
            let all = inbox
                .confirmable_all()
                .filter(|a| a.items.len() > 1 && self.tight)?;
            let n = all.items.len();
            let store = self.env.stores.inbox.clone();
            let mut b = Btn::new("confirm-all", BtnKind::Tertiary, BtnSize::M);
            if !self.narrow || l.large_text() {
                b = b.icon(Ic::CheckCheck);
            }
            Some(
                b.label(if l.large_text() {
                    fmt::int(n as i64)
                } else {
                    tf!("Записать все · {n}", "Log all · {n}")
                })
                .a11y(all.label())
                .pad_x(10.)
                .nowrap()
                .mark("confirm-all")
                .on_click(move |_, _, cx| store.update(cx, |s, cx| s.confirm_all(cx)))
                .into_any_element(),
            )
        });
        // The line is as wide as the screen: on a narrow phone it goes under «Вернуть».
        col()
            .flex_none()
            .pt(px(8.))
            .px(px(20.))
            .gap(px(2.))
            .child(
                row()
                    .justify_between()
                    .gap(px(8.))
                    .child(text(l, H1, p.ink, Route::Inbox.title()).whitespace_nowrap())
                    .children(back.map(|b| div().my(px(-6.)).mr(px(-8.)).child(b))),
            )
            .child(sub.overflow_hidden().text_ellipsis())
    }
}

/// Whether the card has little height: a small phone (an SE: 647 between its bars), or a middling one with large text.
fn tight(height: f32, large_text: bool) -> bool {
    height < if large_text { 800. } else { 690. }
}

/// Whether a card with a question cannot have a photo too: an SE of the first size (320 × 568, also a zoomed one).
/// `lines` stand over the deck.
fn short(height: f32, lines: usize) -> bool {
    // The photo, the name and a question with two rows of answers need 280 of the deck; the rest of the page takes 224.
    height - 50. * (lines as f32) < 520.
}

/// The frame of a card `depth` places down.
fn place(l: &Look, depth: f32) -> gpui::Div {
    lifted(l)
        .absolute()
        .top(px(8. * depth.max(0.)))
        .left(px(STEP_X * depth))
        .right(px(STEP_X * depth))
        .bottom(px(-STEP_Y * depth))
}

/// Moves a placed card without changing its size.
fn shift<E: gpui::Styled>(f: E, x: f32, y: f32) -> E {
    f.ml(px(x)).mr(px(-x)).mt(px(y)).mb(px(-y))
}

/// Why a card goes to the left. An edit of a saved meal is no photo: it only drops the edit. «Не пил» of a
/// water-only draft (ADR-0005 §6.5) is no verdict on its photo either.
fn reject_reason(d: &Draft) -> RejectReason {
    if matches!(d.status, Status::Edit { .. }) || d.water_only() {
        RejectReason::Other
    } else {
        RejectReason::NotFood
    }
}

/// What an item of a card's «…» menu does.
#[derive(Clone, Copy)]
enum MenuAction {
    Split,
    Time,
    Later,
    Reject(RejectReason),
}

/// The «…» menu of a card (§9.12): split and time where the draft has a proposal to save, «Потом» while there are
/// other cards, the reasons to drop it; a draft the AI still reads can only be deleted, local items and receipts
/// have their own buttons.
fn menu_items(d: &Draft, others: bool) -> Vec<(&'static str, MenuAction)> {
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
            if others {
                v.push(("later", MenuAction::Later));
            }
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
fn settle_spring() -> gpui::SpringConfig {
    let stiffness = 300.;
    gpui::SpringConfig::new(stiffness, 0.9 * 2. * f32::sqrt(stiffness), 1.)
}

/// How long that takes, and its easing.
fn settle_time() -> (Duration, impl Fn(f32) -> f32) {
    let (dur, easing) = gpui::sampled_easing(settle_spring(), 0.001);
    (dur.min(Duration::from_millis(900)), easing)
}

/// A banner of the inbox as one line over the deck: what is wrong and the way out.
fn banner_line(l: &Look, b: InboxBanner, env: &Env) -> AnyElement {
    let p = l.p;
    let nav = env.nav.clone();
    let inbox = env.stores.inbox.clone();
    type Act = (&'static str, Rc<dyn Fn(&mut App)>);
    let (id, bg, fg, ic, s, act): (_, _, _, _, String, Option<Act>) = match b {
        InboxBanner::NoConsent => (
            "banner-consent",
            p.warn_tint,
            p.warn_ink,
            Ic::ScanEye,
            t!(
                "ИИ не видит фото: нет согласия, снимки ждут на телефоне",
                "AI can't see photos: no consent, they wait on your phone"
            )
            .into(),
            Some((
                t!("Согласиться", "Agree"),
                Rc::new(move |cx| nav.update(cx, |n, cx| n.push(Route::Consent, cx))),
            )),
        ),
        InboxBanner::PhotoAccess => (
            "banner-photos",
            p.warn_tint,
            p.warn_ink,
            Ic::Images,
            t!(
                "Нет доступа к фото: сам не найду, добавляй вручную",
                "No access to photos: I can't find them, add food by hand"
            )
            .into(),
            Some((
                t!("Открыть", "Allow"),
                Rc::new(move |cx| {
                    nav.update(cx, |n, cx| {
                        n.push(Route::PhotosLimited { denied: false }, cx)
                    })
                }),
            )),
        ),
        InboxBanner::Offline(at) => (
            "banner-offline",
            p.subtle,
            p.ink2,
            Ic::WifiOff,
            tf!(
                "Нет связи: сохранённое в {}, фото уйдут сами",
                "Offline: saved at {}, photos will upload later",
                at.list()
            ),
            None,
        ),
        InboxBanner::ServerError => (
            "banner-error",
            p.bad_tint,
            p.bad_ink,
            Ic::ChefHat,
            t!(
                "Сервер не ответил, показываю сохранённое",
                "The server didn't answer, showing what was saved"
            )
            .into(),
            Some((
                t!("Повторить", "Retry"),
                Rc::new(move |cx| inbox.update(cx, |s, cx| s.refresh(cx))),
            )),
        ),
    };
    row()
        .id(id)
        .flex_none()
        .min_h(px(44.))
        .pl(px(14.))
        .pr(px(if act.is_some() { 4. } else { 14. }))
        .gap(px(10.))
        .rounded(px(22.))
        .bg(bg)
        .role(Role::Status)
        .aria_label(s.clone())
        .child(icon_w(ic, 18., 2.2, fg))
        .child(text(l, CAPTION_M, fg, s).flex_1().py(px(5.)))
        .children(act.map(|(label, f)| {
            l.role(row(), BUTTON_S)
                .id("banner-action")
                .relative()
                .flex_none()
                .h(px(44.))
                .px(px(10.))
                .text_color(fg)
                .whitespace_nowrap()
                .cursor_pointer()
                .role(Role::Button)
                .child(label)
                .child(marks::mark(format!("{id}-action")))
                .on_click(move |_, _, cx| f(cx))
        }))
        .into_any_element()
}

/// S15: nothing waits for the person.
fn all_sorted(
    l: &Look,
    kcal: i64,
    scan: Option<(u32, u32)>,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Div {
    let p = l.p;
    let k = motion::pop("S15-pop", 0, true, window, cx);
    let centred = |s: gpui::Div| s.w_full().text_center();
    let ring = div()
        .size(px(132. * k))
        .flex_none()
        .rounded_full()
        .bg(p.surface)
        .border(px(3.))
        .border_color(p.rim)
        .shadow(sh2(&p))
        .flex()
        .items_center()
        .justify_center()
        .child(icon_w(Ic::CheckCheck, 56. * k, 2., p.good));
    col()
        .min_h_full()
        .items_center()
        .justify_center()
        .px(px(20.))
        .pt(px(8.))
        .pb(px(24.))
        .child(
            div()
                .size(px(132.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(ring),
        )
        .child(centred(text(l, H2, p.ink, t!("Всё разобрано", "All sorted"))).mt(px(22.)))
        .when(kcal > 0, |c| {
            c.child(
                centred(text(
                    l,
                    BODY,
                    p.ink2,
                    tf!("Записано {}", "Logged {}", fmt::kcal(kcal as f64)),
                ))
                .mt(px(6.)),
            )
        })
        .child(
            centred(text(
                l,
                BODY,
                p.ink2,
                t!(
                    "Новые фото еды появятся здесь сами. Если что-то не нашлось — плюс внизу.",
                    "New food photos show up here on their own. Something missing? Tap “+” below."
                ),
            ))
            .mt(px(6.)),
        )
        .child(
            centred(text(
                l,
                BODY,
                p.ink3,
                match scan {
                    Some((seen, food)) => tf!(
                        "Из {} новых снимков еда на {}. Котики и скриншоты остались на телефоне.",
                        "Food in {1} of {0} new shots. Cat pics and screenshots stayed on the phone.",
                        fmt::int(seen as i64),
                        fmt::int(food as i64)
                    ),
                    None => t!(
                        "Котики и скриншоты остались на телефоне.",
                        "Cat pics and screenshots stayed on the phone."
                    )
                    .into(),
                },
            ))
            .mt(px(6.)),
        )
        .child(marks::mark("S15"))
}

/// The deck while the first list is on its way.
fn skeleton(l: &Look) -> gpui::Div {
    let p = l.p;
    let card = |depth: f32, body: Option<AnyElement>| {
        place(l, depth).child(
            col()
                .size_full()
                .rounded(px(R_DECK))
                .bg(p.surface)
                .border(px(RIM))
                .border_color(p.rim)
                .children(body),
        )
    };
    let body = col()
        .size_full()
        .child(
            div().relative().flex_1().child(crate::components::pulse(
                l,
                "S13-skeleton",
                div()
                    .absolute()
                    .inset_0()
                    .rounded_t(px(R_DECK - RIM))
                    .bg(p.subtle),
            )),
        )
        .child(
            col()
                .px(px(18.))
                .pt(px(18.))
                .pb(px(28.))
                .gap(px(10.))
                .child(skeleton_line(l, "S13-sk1", 0.6, 22.))
                .child(skeleton_line(l, "S13-sk2", 0.9, 13.))
                .child(skeleton_line(l, "S13-sk3", 0.45, 13.)),
        );
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .max_h(px(CARD_MAX))
        .mb(px(PEEK))
        .child(card(1., None))
        .child(card(0., Some(body.into_any_element())))
}

impl Render for InboxScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let (drafts, banners, loading, refreshing, kcal, scan) = {
            let s = self.env.stores.inbox.read(cx);
            (
                s.visible(),
                s.banners.clone(),
                s.loading,
                s.refreshing,
                s.logged_kcal(),
                s.scan,
            )
        };
        // A gesture or a menu over a card that is gone (confirmed elsewhere) ends with it.
        let there = |id: i64| drafts.iter().any(|d| d.id == id);
        if self.swipe.as_ref().is_some_and(|g| !there(g.id)) {
            self.swipe = None;
        }
        if self.menu.is_some_and(|(id, _)| !there(id)) {
            self.menu = None;
        }
        let vw = f32::from(window.viewport_size().width);
        let frame_w = if vw < NARROW { vw } else { vw.min(COLUMN_W) };
        let width = (frame_w - 32.).max(0.);
        let ins = crate::platform::resting_insets(cx);
        let height = f32::from(window.viewport_size().height) - ins.top - ins.bottom;
        self.tight = tight(height, l.large_text());
        self.narrow = vw < 350.;
        let laid = self.follow(&l, &drafts, cx);
        self.watch_stale(cx);
        if laid.flight.is_empty() {
            self.way_open = false;
        }
        self.short = short(height, banners.len() + usize::from(!laid.flight.is_empty()));

        let mut lines = col().flex_none().gap(px(6.));
        let mut any = false;
        for b in banners {
            any = true;
            lines = lines.child(banner_line(&l, b, &self.env));
        }
        if !laid.flight.is_empty() {
            any = true;
            let this = cx.entity().downgrade();
            lines = lines.child(way_pill(
                &l,
                &laid.flight,
                self.way_open,
                self.tight,
                move |_, _, cx| {
                    let _ = this.update(cx, |s, cx| {
                        s.way_open = !s.way_open;
                        cx.notify();
                    });
                },
            ));
        }

        let middle: AnyElement = if loading && drafts.is_empty() {
            skeleton(&l).into_any_element()
        } else if laid.cards.is_empty() && self.leaving.is_empty() {
            let this = cx.entity().downgrade();
            div()
                .id("S15-room")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .on_scroll(move |ev, _, cx| {
                    let _ = this.update(cx, |s, cx| s.on_deck_scroll(width, ev, cx));
                })
                .child(all_sorted(&l, kcal, scan, window, cx).relative())
                .into_any_element()
        } else {
            self.deck_el(&l, &laid, width, window, cx)
                .into_any_element()
        };
        // gpui orders what overlaps by its bounds, and a shadow's blur is not in them: the cards' shadows would fall on
        // the buttons. This all but clear ground reaches under the deck, so the buttons on it are painted over them.
        const UNDER: f32 = 80.;
        let buttons = laid.cards.first().map(|d| {
            div()
                .flex_none()
                .mt(px(-UNDER))
                .pt(px(UNDER))
                .bg(p.bg.opacity(0.004))
                .child(self.buttons(&l, d))
        });
        let all = self.all(&l, cx);
        let way_list = self.way_open.then(|| self.way_list(&l, &laid.flight, cx));
        let menu = self.menu.and_then(|(id, y)| {
            let d = drafts.iter().find(|d| d.id == id)?;
            let others = laid.cards.len() > 1 && laid.cards.first().is_some_and(|t| t.id == id);
            Some(self.card_menu(&l, d, others, y, window, cx))
        });
        let head = self.head(&l, &laid, cx);
        let work = col()
            .relative()
            .flex_1()
            .min_h_0()
            .child(middle)
            // The last cards leave from where they were: the room of the buttons goes after them.
            .when(laid.cards.is_empty() && !self.leaving.is_empty(), |c| {
                c.child(div().flex_none().h(px(48.)))
            })
            .children(buttons)
            .children(all)
            .children(way_list);
        col()
            .size_full()
            .bg(p.bg)
            .child(head)
            .child(
                col()
                    .flex_1()
                    .min_h_0()
                    .px(px(16.))
                    .pt(px(10.))
                    .pb(px(12.))
                    .children(self.pull.view(
                        &l,
                        "inbox-pull",
                        refreshing,
                        t!("Обновляю «Нашлось»", "Refreshing Found"),
                    ))
                    .when(any, |c| c.child(lines.pb(px(10.))))
                    .child(work),
            )
            .children(menu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_screen_is_tight() {
        assert!(tight(667. - 20., false));
        assert!(!tight(812. - 50. - 34., false), "a mini has room");
        assert!(tight(812. - 50. - 34., true));
        assert!(!tight(956. - 62. - 34., true));
    }

    #[test]
    fn a_question_needs_the_photos_room_on_the_shortest() {
        assert!(short(568. - 54. - 34., 0));
        assert!(short(568. - 31. - 24., 0), "Android, between its bars");
        assert!(short(568. - 20., 1));
        assert!(!short(568. - 20., 0));
        assert!(!short(667. - 20., 1), "an SE of now");
        assert!(!short(667. - 54. - 34., 1));
        assert!(short(667. - 20., 3), "with banners");
    }

    #[test]
    fn the_menu_fits_the_card() {
        let ready = crate::mock::lunch();
        let keys = |d: &Draft, others| -> Vec<&str> {
            menu_items(d, others).iter().map(|i| i.0).collect()
        };
        assert_eq!(
            keys(&ready, false),
            ["split", "time", "not-mine", "duplicate", "delete"]
        );
        assert_eq!(
            keys(&ready, true),
            ["split", "time", "later", "not-mine", "duplicate", "delete"]
        );
        assert_eq!(keys(&crate::mock::eclair_processing(), true), ["delete"]);
        assert!(keys(&crate::mock::receipt(), true).is_empty());
        assert!(keys(&crate::mock::dinner_collecting(), true).is_empty());
    }

    #[test]
    fn going_left_says_what_it_was() {
        assert_eq!(reject_reason(&crate::mock::lunch()), RejectReason::NotFood);
        assert_eq!(
            reject_reason(&crate::mock::water_bottle()),
            RejectReason::Other
        );
    }
}
