//! S16 · Черновик и поправка — `/inbox/draft/:id` (DESIGN.md §9.11, §9.12, §10 S16).
//!
//! The header: back, the round photo, the name with «черновик, 13:25», the rolling total, «…» (Переименовать ·
//! Отделить фото · Разбить на дни · Изменить время · Не моё · Уже записано · Удалить черновик). Then the page: a strip
//! of photos when there are several, the dateline with the confidence and the macros, the AI's question, the items
//! (a tap opens the grams sheet), the receipt footnote, the correction thread. Docked under it: the quick
//! corrections (one row that scrolls sideways), the composer with its round button, «Не еда» · «Записать · 517 ккал»
//! (an edit of a saved meal: «Сохранить правку»), which make room while the soft keyboard is up. While the AI re-runs
//! the items fade to 55 %, its bubble shows the three dots and the buttons wait; the page follows the thread down to
//! each new turn.
//!
//! Opened by the pencil on a card, S16 focuses its composer; a recording of its composer ends with the screen. Back in
//! «Нашлось» this draft's card is on top.

use std::rc::Rc;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Context, Corners, ElementId,
    Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize,
        chips::{TagKind, confidence, refinement_chip, tag},
        chrome::fade_more,
        col, dateline_full,
        draft::{DraftAction, OnDraft, draft_card, question_panel},
        field::{Composer, ComposerEvent, ComposerMode},
        row,
        surface::plate_art,
        text,
        thread::{ai_said, ai_typing, footnote, my_bubble},
    },
    design::{
        BASE, BODY, CAPTION, COLUMN_W, DISH, Face, H2, LABEL, Look, NUM_L, R_LG, RIM, Role, look,
        measure,
    },
    fmt::{self, NBSP},
    icons::{Ic, icon, icon_w},
    keyboard, marks,
    model::draft::{Draft, Status, over_days},
    motion::Odometer,
    photo::PhotoTile,
    screens::{
        capture::{
            parts::{MenuItem, mic_primer, popover},
            store::{CaptureStore, DraftDetail, Turn, VoicePhase},
        },
        meal::rows::{ItemRow, item_row},
    },
    shell::{
        Env,
        routes::{Route, Sheet, SheetTarget},
    },
    stores::{RejectReason, VoiceFor},
};

/// The strip of S16: up to three equal tiles, 76 tall (§9.12), as wide as the board draws it at 390 (the inner
/// width of a card) and never wider than the column (a 360 phone).
const STRIP_W: f32 = crate::components::draft::CARD_INNER;
const STRIP_H: f32 = 76.;
/// The header with the round photo.
const HEAD: f32 = 62.;
/// The name in it.
const NAME: Role = DISH.face(Face::SemiBold);

pub struct DraftScreen {
    env: Env,
    pub id: i64,
    composer: Entity<Composer>,
    menu: bool,
    scroll: ScrollHandle,
    /// The row of quick corrections.
    quick: ScrollHandle,
    /// The thread as last drawn (turns, recounting): a new turn scrolls the page down to it.
    thread_seen: (usize, bool),
    /// The height left over the keyboard, and whether the keyboard is up, as last drawn: the page shows less, or the
    /// band takes more of it.
    room: Option<(i32, bool)>,
    /// The turns there were when the screen opened: only later ones come in with a movement.
    thread_old: usize,
    _subs: Vec<Subscription>,
}

impl DraftScreen {
    pub fn new(env: Env, id: i64, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| {
            Composer::new(t!("Напиши, что не так", "Say what's off"), window, cx)
                .with_mark("S16-composer")
        });
        let subs = vec![
            cx.observe(&env.stores.inbox, |_, _, cx| cx.notify()),
            cx.observe(&env.stores.capture, |this, capture, cx| {
                this.sync_composer(&capture, cx);
                this.follow_thread(&capture, cx);
                cx.notify();
            }),
            cx.subscribe(&composer, |this, _, ev: &ComposerEvent, cx| {
                this.on_composer(ev, cx)
            }),
            // The screen is gone (back, another tab): a recording of its composer ends with it.
            cx.on_release(move |this: &mut Self, cx| {
                let capture = this.env.stores.capture.clone();
                cx.defer(move |cx| {
                    capture.update(cx, |c, cx| c.abandon(VoiceFor::Amend { id }, cx))
                });
            }),
        ];
        let thread_seen = env
            .stores
            .capture
            .read(cx)
            .detail(id)
            .map_or((0, false), |d| (d.thread.len(), d.recounting));
        // Opened to look at a changed draft: it goes with «Записать все» again. Its card
        // is on top when the person comes back.
        env.stores.inbox.update(cx, |s, cx| {
            s.focus(id);
            s.seen(id, cx)
        });
        // The pencil on a card: the composer takes the focus.
        if env
            .stores
            .capture
            .update(cx, |c, _| c.take_focus_composer(id))
        {
            let composer = composer.clone();
            window.defer(cx, move |window, cx| {
                composer.update(cx, |c, cx| c.input.update(cx, |i, cx| i.focus(window, cx)))
            });
        }
        let capture = env.stores.capture.clone();
        let mut this = Self {
            env,
            id,
            composer,
            menu: false,
            scroll: ScrollHandle::new(),
            quick: ScrollHandle::new(),
            thread_seen,
            room: None,
            thread_old: thread_seen.0,
            _subs: subs,
        };
        // The mic of the card's question started the recording before the screen existed: show it.
        this.sync_composer(&capture, cx);
        // A correspondence goes on where it stopped: at its newest turn.
        if this.thread_seen.0 > 0 {
            this.scroll.scroll_to_bottom();
        }
        this
    }

    /// A turn was added (or the AI started or ended its recount): the page scrolls down to the newest.
    fn follow_thread(&mut self, capture: &Entity<CaptureStore>, cx: &mut Context<Self>) {
        let now = capture
            .read(cx)
            .detail(self.id)
            .map_or((0, false), |d| (d.thread.len(), d.recounting));
        if now != self.thread_seen {
            self.thread_seen = now;
            self.scroll.scroll_to_bottom();
        }
    }

    /// The keyboard comes up or goes: who was at the newest turn stays there. Asked before the frame is laid out: the
    /// scroll still says where the page was.
    fn keep_end(&mut self, window: &Window, cx: &App) {
        let height = f32::from(window.viewport_size().height) - keyboard::keyboard_inset(cx);
        let now = (height.round() as i32, keyboard::is_up(cx));
        let moved = self.room.replace(now).is_some_and(|r| r != now);
        let turns = self.thread_seen.0 > 0 || self.thread_seen.1;
        let (at, end) = (self.scroll.offset().y, self.scroll.max_offset().y);
        if moved && turns && at_end(f32::from(at), f32::from(end)) {
            self.scroll.scroll_to_bottom();
        }
    }

    fn draft(&self, cx: &App) -> Option<Draft> {
        self.env
            .stores
            .inbox
            .read(cx)
            .visible()
            .into_iter()
            .find(|d| d.id == self.id)
    }

    /// The composer's mic records through the capture store: show its clock and levels while it does.
    fn sync_composer(&mut self, capture: &Entity<CaptureStore>, cx: &mut Context<Self>) {
        let rec = capture.read(cx).voice().and_then(|v| {
            (v.purpose == VoiceFor::Amend { id: self.id } && v.phase == VoicePhase::Recording).then(
                || {
                    let n = v.levels.len();
                    (v.seconds, v.levels[n.saturating_sub(12)..].to_vec())
                },
            )
        });
        let recording_now = matches!(
            self.composer.read(cx).mode(),
            ComposerMode::Recording { .. }
        );
        if rec.is_some() || recording_now {
            self.composer.update(cx, |c, cx| c.set_recording(rec, cx));
        }
    }

    fn on_composer(&mut self, ev: &ComposerEvent, cx: &mut Context<Self>) {
        let capture = self.env.stores.capture.clone();
        let id = self.id;
        match ev {
            ComposerEvent::SendText(t) => {
                let Some(d) = self.draft(cx) else { return };
                let text = t.clone();
                capture.update(cx, |c, cx| c.amend(id, d.version, text, None, cx));
            }
            ComposerEvent::StartVoice => {
                capture.update(cx, |c, cx| c.open_voice(VoiceFor::Amend { id }, cx));
            }
            ComposerEvent::SendVoice => capture.update(cx, |c, cx| c.send_voice(cx)),
        }
    }

    /// Back to the inbox, then the action (so the undo window opens after the navigation flushed the held ones).
    fn leave_then(&self, f: impl FnOnce(&mut App) + 'static, cx: &mut App) {
        self.env.nav.update(cx, |n, cx| {
            n.back(cx);
        });
        cx.defer(f);
    }

    fn confirm(&self, cx: &mut App) {
        let inbox = self.env.stores.inbox.clone();
        let id = self.id;
        let edit = self
            .draft(cx)
            .is_some_and(|d| matches!(d.status, Status::Edit { .. }));
        self.leave_then(
            move |cx| {
                inbox.update(cx, |s, cx| {
                    if edit {
                        s.save_edit(id, cx)
                    } else {
                        s.confirm(id, cx)
                    }
                })
            },
            cx,
        );
    }

    fn reject(&self, reason: RejectReason, cx: &mut App) {
        let inbox = self.env.stores.inbox.clone();
        let id = self.id;
        self.leave_then(
            move |cx| inbox.update(cx, |s, cx| s.reject(id, reason, cx)),
            cx,
        );
    }

    fn menu(&self, l: &Look, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let close: Action = Rc::new(move |_, cx| {
            let _ = this.update(cx, |s, cx| {
                s.menu = false;
                cx.notify();
            });
        });
        let nav = self.env.nav.clone();
        let nav2 = self.env.nav.clone();
        let id = self.id;
        let me = cx.entity().downgrade();
        let reject = move |reason: RejectReason| -> Action {
            let me = me.clone();
            Rc::new(move |_, cx| {
                let _ = me.update(cx, |s, cx| s.reject(reason, cx));
            })
        };
        // Under the header: the root starts below the status bar.
        let top = HEAD - 6.;
        let shown = self.draft(cx);
        let can_rename = shown.as_ref().is_some_and(|d| d.editable());
        let has_joins = shown.as_ref().is_some_and(|d| !d.joins.is_empty());
        let (nav3, nav4) = (self.env.nav.clone(), self.env.nav.clone());
        let mut extra = vec![];
        if can_rename {
            extra.push(MenuItem::new(
                "rename",
                Ic::Pencil,
                t!("Переименовать", "Rename"),
                Rc::new(move |_, cx| {
                    nav3.update(cx, |n, cx| n.open_sheet(Sheet::Rename { draft: id }, cx))
                }),
            ));
        }
        if has_joins {
            extra.push(MenuItem::new(
                "detach",
                Ic::Images,
                t!("Отделить фото", "Split off photos"),
                Rc::new(move |_, cx| {
                    nav4.update(cx, |n, cx| n.open_sheet(Sheet::Detach { draft: id }, cx))
                }),
            ));
        }
        popover(
            l,
            "S16-menu",
            top,
            extra
                .into_iter()
                .chain(vec![
                    MenuItem::new(
                        "split",
                        Ic::Calendar,
                        t!("Разбить на дни", "Split across days"),
                        Rc::new(move |_, cx| {
                            nav.update(cx, |n, cx| {
                                n.open_sheet(
                                    Sheet::Split {
                                        target: SheetTarget::Draft(id),
                                    },
                                    cx,
                                )
                            })
                        }),
                    ),
                    MenuItem::new(
                        "time",
                        Ic::Clock,
                        t!("Изменить время", "Change time"),
                        Rc::new(move |_, cx| {
                            nav2.update(cx, |n, cx| {
                                n.open_sheet(
                                    Sheet::When {
                                        target: SheetTarget::Draft(id),
                                    },
                                    cx,
                                )
                            })
                        }),
                    ),
                    MenuItem::new(
                        "not-mine",
                        Ic::Users,
                        t!("Не моё", "Not mine"),
                        reject(RejectReason::NotMine),
                    ),
                    MenuItem::new(
                        "duplicate",
                        Ic::CheckCheck,
                        t!("Уже записано", "Already logged"),
                        reject(RejectReason::Duplicate),
                    ),
                    MenuItem::danger(
                        "delete",
                        t!("Удалить черновик", "Delete draft"),
                        reject(RejectReason::Other),
                    ),
                ])
                .collect(),
            close,
        )
    }
}

/// «обед · сегодня, 13:05–13:20» (the changed time when the person set one).
pub fn s16_dateline(d: &Draft, detail: &DraftDetail, today: jiff::civil::Date) -> String {
    match detail.eaten_at {
        Some((day, at)) => format!(
            "{} · {}, {}",
            d.meal.word(),
            fmt::day_label(day, today),
            at.list()
        ),
        None => format!(
            "{} · {}, {}",
            d.meal.word(),
            fmt::day_label(d.day, today),
            fmt::span(d.from, d.to)
        ),
    }
}

/// Up to three photos as equal tiles (gap 4, outer radius 14); «+N» on the last when there are more, «добавлено»
/// on a photo the person added by hand (ADR-0004).
fn strip(d: &Draft) -> gpui::Div {
    let joined: Vec<SharedString> = d.joins.iter().flat_map(|j| j.photos.clone()).collect();
    let shown: Vec<SharedString> = d.photos.iter().take(3).cloned().collect();
    let n = shown.len().max(1);
    let more = d.photo_count.saturating_sub(3);
    let r = px(R_LG);
    let z = px(0.);
    // Equal shares of the strip's width (an explicit width with another height would keep the photo square).
    row()
        .w_full()
        .max_w(px(STRIP_W))
        .gap(px(4.))
        .h(px(STRIP_H))
        .children(shown.into_iter().enumerate().map(move |(i, key)| {
            let corners = Corners {
                top_left: if i == 0 { r } else { z },
                bottom_left: if i == 0 { r } else { z },
                top_right: if i + 1 == n { r } else { z },
                bottom_right: if i + 1 == n { r } else { z },
            };
            let added = joined.contains(&key);
            let t = PhotoTile::new(key, STRIP_H).grow(STRIP_H).corners(corners);
            if i + 1 == n && more > 0 {
                t.chip(format!("+{more}"))
            } else if added {
                t.chip(t!("добавлено", "added"))
            } else {
                t
            }
        }))
}

impl DraftScreen {
    /// «+ Добавить продукт» (`plus` 18 `accent_ink`, 44): S42 over the draft.
    fn add_row(&self, l: &Look, first: bool) -> gpui::Stateful<gpui::Div> {
        let p = l.p;
        let nav = self.env.nav.clone();
        let id = self.id;
        row()
            .id("S16-add")
            .relative()
            .min_h(px(44.))
            .px(px(16.))
            .gap(px(10.))
            .when(!first, |d| d.border_t_1().border_color(p.line))
            .cursor_pointer()
            .role(gpui::Role::Button)
            .child(icon_w(Ic::Plus, 18., 2.4, p.accent_ink))
            .child(text(
                l,
                LABEL,
                p.accent_ink,
                t!("Добавить продукт", "Add food"),
            ))
            .child(marks::mark("S16-add"))
            .on_click(move |_, _, cx| {
                nav.update(cx, |n, cx| {
                    n.open_sheet(
                        Sheet::AddFood {
                            target: SheetTarget::Draft(id),
                        },
                        cx,
                    )
                })
            })
    }

    fn on_draft(&self) -> OnDraft {
        let inbox = self.env.stores.inbox.clone();
        let id = self.id;
        let me = self.composer.clone();
        let capture = self.env.stores.capture.clone();
        Rc::new(
            move |a: DraftAction, window: &mut Window, cx: &mut App| match a {
                DraftAction::Answer(i) => inbox.update(cx, |s, cx| s.answer(id, i, cx)),
                DraftAction::Refine(i) => inbox.update(cx, |s, cx| s.refine(id, i, cx)),
                DraftAction::AnswerVoice => {
                    capture.update(cx, |c, cx| c.open_voice(VoiceFor::Amend { id }, cx))
                }
                DraftAction::Retry => inbox.update(cx, |s, cx| {
                    s.send(crate::stores::Intent::RetryDraft { id }, cx)
                }),
                _ => {
                    // Everything else asks for words: the composer takes the focus.
                    me.update(cx, |c, cx| c.input.update(cx, |i, cx| i.focus(window, cx)));
                }
            },
        )
    }

    fn body(&self, l: &Look, d: &Draft, detail: &DraftDetail, cx: &mut Context<Self>) -> gpui::Div {
        let p = l.p;
        let today = self.env.stores.inbox.read(cx).today;
        let id = self.id;
        let on = self.on_draft();
        let recounting = detail.recounting || matches!(d.status, Status::Processing { .. });
        let mut body = col().px(px(16.)).gap(px(8.)).pt(px(6.)).pb(px(16.));
        let Some(pr) = d.proposal.as_ref() else {
            // Not ready yet (or no proposal at all): the card says where it is. Without a proposal the person can
            // fill it by hand (ADR-0004): «+ Добавить продукт».
            let fill = matches!(
                d.status,
                Status::NeedsAnswer | Status::NotFood { .. } | Status::Failed
            ) && self.env.stores.inbox.read(cx).instant;
            return body.pt(px(4.)).child(draft_card(l, d, on)).children(
                fill.then(|| crate::components::surface::group(l).child(self.add_row(l, true))),
            );
        };
        let editable = d.editable() && !recounting;
        if strip_shown(Some(d)) {
            body = body.child(strip(d));
        }
        let tag_el = if d.recounted {
            tag(
                l,
                TagKind::Accent,
                Some(Ic::Sparkles),
                t!("ИИ пересчитал", "AI recounted"),
            )
            .into_any_element()
        } else {
            confidence(l, pr.confidence).into_any_element()
        };
        let nav_time = self.env.nav.clone();
        let dateline = div()
            .id("S16-dateline")
            .relative()
            .child(dateline_full(l, &s16_dateline(d, detail, today)))
            .child(marks::mark("S16-dateline"))
            .when(editable, |el| {
                // The time is tapped to change it (and with it the meal: «Обед 13:00»).
                el.cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(t!("Изменить время", "Change time"))
                    .on_click(move |_, _, cx| {
                        nav_time.update(cx, |n, cx| {
                            n.open_sheet(
                                Sheet::When {
                                    target: SheetTarget::Draft(id),
                                },
                                cx,
                            )
                        })
                    })
            });
        body = body.child(
            // The tag goes under the dateline when both do not fit: the dateline is never cut to «обед · сегодня…».
            row()
                .flex_wrap()
                .justify_between()
                .gap(px(8.))
                .child(dateline)
                .child(tag_el),
        );
        if let Some(before) = d.stale_before {
            body = body.child(
                row()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(12.))
                    .bg(p.warn_tint)
                    .child(icon(Ic::RefreshCw, 16., p.warn_ink))
                    .child(
                        text(
                            l,
                            LABEL,
                            p.warn_ink,
                            tf!(
                                "Черновик обновился — проверь: было {}{NBSP}{}",
                                "The draft changed — check it: it was {}{NBSP}{}",
                                fmt::int(before),
                                fmt::units::kcal()
                            ),
                        )
                        .flex_1(),
                    ),
            );
        }
        // The total is in the header; what it is made of is here.
        let macros = match pr.kcal_pm.filter(|_| pr.approximate()) {
            Some(pm) => format!("{} · {}", fmt::pm(pm), pr.macros.line()),
            None => pr.macros.line(),
        };
        body = body.child(text(l, CAPTION, p.ink3, macros).mt(px(-4.)));
        if detail.split_days >= 2 {
            let days = detail.split_days as i64;
            body = body.child(
                row()
                    .gap(px(6.))
                    .child(icon(Ic::Calendar, 16., p.accent_ink))
                    .child(text(
                        l,
                        CAPTION.medium(),
                        p.accent_ink,
                        tf!(
                            "Разложу на {} — по {}{NBSP}{} в день",
                            "I'll spread it over {}: {}{NBSP}{} a day",
                            fmt::count(days, fmt::words::DAYS),
                            fmt::int((pr.kcal as f64 / days as f64).round() as i64),
                            fmt::units::kcal()
                        ),
                    )),
            );
        }
        body = body.children(question_panel(
            l,
            d,
            &on,
            &ElementId::Name(format!("S16-draft-{id}").into()),
        ));
        // The items: a tap opens the grams sheet of the draft.
        let nav = self.env.nav.clone();
        let rows = pr.items.iter().enumerate().map(|(i, it)| {
            let nav = nav.clone();
            item_row(
                l,
                ElementId::Name(format!("S16-item-{i}").into()),
                ItemRow {
                    name: it.name.clone().into(),
                    footnote: it.footnote,
                    amount: it.amount_text().into(),
                    kcal: it.kcal,
                    was: it.was.clone().map(|(n, k)| (n.into(), k)),
                    chevron: false,
                    height: 42.,
                    first: i == 0,
                },
                format!("S16-item-{i}"),
                editable.then(|| -> crate::components::OnClick {
                    Box::new(move |_, _, cx| {
                        nav.update(cx, |n, cx| {
                            n.open_sheet(Sheet::DraftGrams { draft: id, item: i }, cx)
                        })
                    })
                }),
            )
        });
        body = body.child(
            crate::components::surface::group(l)
                .when(recounting, |g| g.opacity(0.55))
                .children(rows)
                .when(editable, |g| g.child(self.add_row(l, false))),
        );
        if let Some(f) = detail.footnote.as_deref() {
            body = body.child(footnote(l, f));
        }
        // The thread: the person's turns on the right, the AI's on the left in the app's voice.
        let mut thread = col().gap(px(8.));
        for (i, t) in detail.thread.iter().enumerate() {
            let turn = match t {
                Turn::Me { text, voice_secs } => my_bubble(l, text, *voice_secs),
                Turn::Ai { text } => row().child(ai_said(l, text)),
            };
            thread = thread.child(if i < self.thread_old || l.reduce_motion {
                turn.into_any_element()
            } else {
                // A new turn comes up from the composer.
                turn.with_animation(
                    ElementId::Name(format!("S16-turn-{i}").into()),
                    Animation::new(BASE).with_easing(crate::motion::ease_out),
                    |d, t| d.opacity(t).pt(px(14. * (1. - t))),
                )
                .into_any_element()
            });
        }
        if recounting {
            thread = thread.child(row().child(ai_typing(l, "S16-typing")));
        }
        if !detail.thread.is_empty() || recounting {
            body = body.child(
                thread
                    .relative()
                    .mt(px(2.))
                    .child(marks::mark("S16-thread")),
            );
        }
        if let Some(err) = &d.confirm_error {
            body = body.child(
                row()
                    .items_start()
                    .gap(px(6.))
                    .child(
                        div()
                            .pt(px(1.))
                            .child(icon_w(Ic::CircleX, 16., 2.2, p.bad_ink)),
                    )
                    .child(text(l, CAPTION, p.bad_ink, err.clone()).flex_1()),
            );
        }
        body
    }

    fn band(
        &self,
        l: &Look,
        d: Option<&Draft>,
        detail: &DraftDetail,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let p = l.p;
        let recounting =
            detail.recounting || d.is_some_and(|d| matches!(d.status, Status::Processing { .. }));
        // An edit of a saved meal is saved, not confirmed.
        let edit = d.is_some_and(|d| matches!(d.status, Status::Edit { .. }));
        let confirmable = d.is_some_and(|d| d.confirmable() || (edit && d.proposal.is_some()));
        let label = d
            .and_then(|d| d.proposal.as_ref())
            .map(|pr| {
                let k = if pr.approximate() {
                    fmt::approx(pr.kcal)
                } else {
                    fmt::int(pr.kcal)
                };
                let verb = if edit {
                    t!("Сохранить правку", "Save edit")
                } else if d.is_some_and(|d| d.confirm_error.is_some()) {
                    t!("Повторить", "Retry")
                } else {
                    t!("Записать", "Log")
                };
                if narrow {
                    format!("{verb} · {k}")
                } else {
                    format!("{verb} · {k}{NBSP}{}", fmt::units::kcal())
                }
            })
            .unwrap_or_else(|| t!("Записать", "Log").into());
        let me = cx.entity().downgrade();
        let me2 = cx.entity().downgrade();
        let has_not_food = d.is_some_and(|d| {
            matches!(
                d.status,
                Status::Ready
                    | Status::NeedsAnswer
                    | Status::Failed
                    | Status::Processing { .. }
                    | Status::Edit { .. }
            )
        });
        let water = d.is_some_and(|d| d.water_only());
        let not_food_word = if water {
            t!("Не пил", "Didn't drink")
        } else {
            t!("Не еда", "Not food")
        };
        let not_food = if edit || water {
            RejectReason::Other
        } else {
            RejectReason::NotFood
        };
        // From text scale 1,2 «Записать» takes its own row, «Не еда» goes under it (§4.4).
        let large = l.large_text();
        let mut buttons = if large {
            col().gap(px(8.))
        } else {
            row().gap(px(8.))
        };
        let mut not_food_btn = None;
        if has_not_food {
            not_food_btn = Some(
                Btn::new("S16-notfood", BtnKind::Secondary, BtnSize::L)
                    .label(not_food_word)
                    .disabled(recounting)
                    .mark("S16-notfood")
                    .on_click(move |_, _, cx| {
                        let _ = me.update(cx, |s, cx| s.reject(not_food, cx));
                    }),
            );
        }
        let confirm_btn = (confirmable || recounting).then(|| {
            let b = Btn::new("S16-confirm", BtnKind::Primary, BtnSize::L)
                .label(label)
                .nowrap()
                .disabled(recounting || !confirmable)
                .mark("S16-confirm")
                .on_click(move |_, _, cx| {
                    let _ = me2.update(cx, |s, cx| s.confirm(cx));
                });
            if large { b.block() } else { b.grow() }
        });
        if large {
            buttons = buttons
                .children(confirm_btn)
                .children(not_food_btn.map(|b| b.block()));
        } else {
            buttons = buttons.children(not_food_btn).children(confirm_btn);
        }
        let on = self.on_draft();
        let writing = keyboard::is_up(cx);
        let has_buttons = has_not_food || confirmable || recounting;
        let quick = d.filter(|d| !d.refinements.is_empty()).map(|d| {
            row()
                .id("S16-quick")
                .relative()
                .w_full()
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&self.quick)
                .px(px(16.))
                .pt(px(8.))
                .pb(px(10.))
                .gap(px(8.))
                .when(recounting, |r| r.opacity(0.55))
                .children(d.refinements.iter().take(3).enumerate().map(|(i, r)| {
                    let on = on.clone();
                    refinement_chip(
                        l,
                        ElementId::Name(format!("S16-refine-{i}").into()),
                        r,
                        d.chip_kind(i),
                        move |_, w, cx| {
                            if !recounting {
                                on(DraftAction::Refine(i), w, cx)
                            }
                        },
                    )
                    .relative()
                    .child(marks::mark(format!("S16-refine-{i}")))
                }))
        });
        col()
            .relative()
            .flex_none()
            .bg(p.bg)
            .children(quick)
            .child(marks::mark("S16-band"))
            .child(
                col()
                    .gap(px(10.))
                    .px(px(16.))
                    .pt(px(8.))
                    .pb(px(8.))
                    .bg(p.surface)
                    .border_t(px(RIM))
                    .border_color(p.rim)
                    .child(
                        div()
                            .relative()
                            .when(recounting, |d| d.opacity(0.55))
                            .child(self.composer.clone())
                            .child(marks::mark("S16-composer")),
                    )
                    // The keyboard needs the room: a tap on the page puts it away and brings them back.
                    .when(has_buttons && !writing, |c| c.child(buttons)),
            )
    }

    /// Back, the round photo, the name with its time, the total, «…».
    fn head(
        &self,
        l: &Look,
        d: Option<&Draft>,
        back: Action,
        narrow: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let p = l.p;
        let label = self
            .env
            .nav
            .read(cx)
            .back_label(&Route::Draft { id: self.id });
        let me = cx.entity().downgrade();
        let menu_btn = || {
            div()
                .id("S16-menu")
                .relative()
                .flex_none()
                .size(px(44.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(22.))
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_label(t!("Ещё", "More"))
                .child(icon(Ic::Ellipsis, 24., p.ink2))
                .child(marks::mark("S16-menu"))
                .on_click(move |_, _, cx| {
                    let _ = me.update(cx, |s, cx| {
                        s.menu = true;
                        cx.notify();
                    });
                })
        };
        let pr = d.and_then(|d| d.proposal.as_ref());
        // A narrow phone or large text needs the width for the name.
        let pic = d
            .and_then(|d| d.photos.first())
            .filter(|_| !narrow && !l.large_text() && !strip_shown(d))
            .map(|key| {
                div()
                    .flex_none()
                    .p(px(4.5))
                    .child(PhotoTile::round(key.clone(), 44.))
            });
        let sub = d.map(|d| {
            let detail = self.env.stores.capture.read(cx).detail(self.id);
            // The total is of all the days: the word next to it says so.
            let word =
                over_days(detail.map_or(d.split_days, |x| x.split_days)).unwrap_or_else(|| {
                    if matches!(d.status, Status::Edit { .. }) {
                        t!("правка", "fix").into()
                    } else {
                        t!("черновик", "draft").into()
                    }
                });
            let at = detail.and_then(|x| x.eaten_at).map_or(d.to, |x| x.1);
            format!("{word}, {}", at.list())
        });
        let number = pr.map(|pr| {
            if pr.approximate() {
                fmt::approx(pr.kcal)
            } else {
                fmt::int(pr.kcal)
            }
        });
        let total_role = NUM_L.sized(24., 28.);
        let title = pr.map_or_else(|| t!("Черновик", "Draft").into(), |pr| fmt::tie(&pr.title));
        // The name is nowhere else on the page: the photo leaves its room to one that does not fit in two lines.
        let pic = pic.filter(|_| {
            let total = number
                .as_deref()
                .map_or(0., |s| measure::width(l, total_role, s, window) + 8. + 4.);
            // Back, the photo, «…», the gaps between them.
            let taken = 4. + 44. + 4. + 53. + 4. + 4. + total + 4. + 44. + 6.;
            let column = f32::from(window.viewport_size().width).min(COLUMN_W);
            measure::lines(l, NAME, &title, column - taken, window) <= 2
        });
        let total = pr.zip(number).map(|(pr, s)| {
            let spread = pr
                .kcal_pm
                .filter(|_| pr.approximate())
                .map(|pm| format!(" {}", fmt::pm(pm)))
                .unwrap_or_default();
            let a11y = tf!("{s}{spread} ккал", "{s}{spread} kcal");
            div()
                .relative()
                .flex_none()
                .child(Odometer::new("S16-kcal", s, total_role, p.ink).a11y(a11y))
                .child(marks::mark("S16-kcal"))
        });
        row()
            .flex_none()
            .min_h(px(HEAD))
            .pl(px(4.))
            .pr(px(6.))
            .py(px(4.))
            .gap(px(4.))
            .child(
                div()
                    .id("top-back")
                    .relative()
                    .flex_none()
                    .size(px(44.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(tf!("Назад: {label}", "Back: {label}"))
                    .child(icon_w(Ic::ChevronLeft, 24., 2.2, p.ink))
                    .child(marks::mark("top-back"))
                    .on_click(move |_, w, cx| back(w, cx)),
            )
            .children(pic)
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .ml(px(4.))
                    .child(
                        text(l, NAME, p.ink, title)
                            .relative()
                            .line_clamp(4)
                            .text_ellipsis()
                            .child(marks::mark("S16-title")),
                    )
                    .children(sub.map(|s| text(l, CAPTION, p.ink3, s).whitespace_nowrap())),
            )
            .children(total.map(|t| t.ml(px(8.))))
            .children(d.map(|_| menu_btn()))
    }
}

/// Whether a page scrolled to `offset` (up is negative) of at most `max` shows its end.
fn at_end(offset: f32, max: f32) -> bool {
    max + offset < 8.
}

/// The photos have a strip of their own over the page: the header repeats none.
fn strip_shown(d: Option<&Draft>) -> bool {
    d.is_some_and(|d| d.photo_count > 1 || !d.joins.is_empty())
}

impl Render for DraftScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let narrow = window.viewport_size().width < px(350.);
        self.keep_end(window, cx);
        let p = l.p;
        let draft = self.draft(cx);
        let capture = self.env.stores.capture.read(cx);
        let detail = capture.detail(self.id).cloned().unwrap_or_default();
        let primer = capture.voice().is_some_and(|v| {
            v.purpose == VoiceFor::Amend { id: self.id } && v.phase == VoicePhase::Primer
        });
        let nav = self.env.nav.clone();
        let back: Action = Rc::new(move |_, cx| {
            nav.update(cx, |n, cx| {
                n.back(cx);
            });
        });
        let mut page = col().size_full().bg(p.bg).child(self.head(
            &l,
            draft.as_ref(),
            back.clone(),
            narrow,
            window,
            cx,
        ));
        match &draft {
            Some(d) => {
                page = page
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .id("S16-scroll")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .restrict_scroll_to_axis()
                                    .track_scroll(&self.scroll)
                                    .child(self.body(&l, d, &detail, cx)),
                            )
                            .child(fade_more(p.bg, &self.scroll)),
                    )
                    .child(self.band(&l, Some(d), &detail, narrow, cx));
            }
            None => {
                page = page.child(
                    col()
                        .flex_1()
                        .items_center()
                        .px(px(20.))
                        .pt(px(40.))
                        .gap(px(10.))
                        .child(plate_art(&l, Ic::CheckCheck, 112.))
                        .child(
                            text(&l, H2, p.ink, t!("Черновика уже нет", "This draft is gone"))
                                .w_full()
                                .text_center()
                                .mt(px(8.)),
                        )
                        .child(
                            text(
                                &l,
                                BODY,
                                p.ink2,
                                t!(
                                    "Он подтверждён или убран. Остальные ждут в «Нашлось».",
                                    "It was confirmed or removed. The rest are waiting in Found."
                                ),
                            )
                            .w_full()
                            .text_center(),
                        )
                        .child(
                            Btn::new("S16-gone-back", BtnKind::Secondary, BtnSize::M)
                                .label(t!("В «Нашлось»", "Back to Found"))
                                .mark("S16-gone-back")
                                .on_click(move |_, w, cx| back(w, cx)),
                        ),
                );
            }
        }
        if self.menu && draft.is_some() {
            page = page.child(self.menu(&l, cx));
        }
        if primer {
            let capture = self.env.stores.capture.clone();
            let capture2 = self.env.stores.capture.clone();
            let ins = crate::platform::insets(cx);
            page = page.child(mic_primer(
                &l,
                "S16-mic-primer",
                Rc::new(move |_, cx| capture.update(cx, |c, cx| c.allow_mic(cx))),
                Rc::new(move |_, cx| capture2.update(cx, |c, cx| c.cancel_voice(cx))),
                (ins.top, ins.bottom),
            ));
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};

    #[test]
    fn who_reads_the_newest_turn_stays_there() {
        assert!(at_end(0., 0.), "all of it is in view");
        assert!(at_end(-400., 400.) && at_end(-396., 400.));
        assert!(!at_end(-300., 400.), "scrolled up to the items");
        assert!(!at_end(0., 400.));
    }

    #[test]
    fn the_dateline_follows_the_language() {
        let d = crate::mock::lunch();
        let detail = DraftDetail::default();
        let today = d.day;
        with_locale(Locale::Ru, || {
            assert_eq!(
                s16_dateline(&d, &detail, today),
                "обед · сегодня, 13:05–13:20"
            );
        });
        with_locale(Locale::En, || {
            assert_eq!(
                s16_dateline(&d, &detail, today),
                "lunch · today, 13:05–13:20"
            );
        });
    }
}
