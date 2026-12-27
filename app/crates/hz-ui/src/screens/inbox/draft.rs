//! S16 · Черновик и поправка — `/inbox/draft/:id` (DESIGN.md §9.11, §9.12, §10 S16).
//!
//! Top bar «‹ Нашлось» · «Черновик» · «…» (Разбить на дни · Изменить время · Не моё · Уже записано · Удалить
//! черновик). A strip of photos 76 tall; the dateline with «ИИ пересчитал»; the title in `H2`; the total with the
//! macro line; refinement chips and the AI's question when there are any; the items (a tap opens the grams
//! sheet), the receipt footnote, the correction thread. The bottom band holds the composer («Поправить
//! словами…», mic) and «Не еда» · «✓ Подтвердить · 517 ккал» (an edit of a saved meal: «Сохранить правку»).
//! While the AI re-runs the items fade to 55 %, its bubble says «Пересчитываю…» and the buttons wait; the page
//! follows the thread down to each new turn.
//!
//! Opened by «Поправить» on a card, S16 focuses its composer; a recording of its composer ends with the screen.

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Corners, ElementId, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::{
    components::{
        Action, Btn, BtnKind, BtnSize,
        chips::{TagKind, confidence, refinement_chip, tag},
        chrome::top_bar,
        col,
        draft::{DraftAction, OnDraft, draft_card, question_panel},
        field::{Composer, ComposerEvent, ComposerMode},
        overline, row,
        surface::plate_art,
        text,
        thread::{ai_bubble, footnote, my_bubble},
    },
    design::{BODY, CAPTION, H2, LABEL, Look, NUM_M, R_LG, look},
    fmt::{self, NBSP},
    icons::{Ic, icon, icon_w},
    marks,
    model::draft::{Draft, Status},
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

pub struct DraftScreen {
    env: Env,
    pub id: i64,
    composer: Entity<Composer>,
    menu: bool,
    scroll: ScrollHandle,
    /// The thread as last drawn (turns, recounting): a new turn scrolls the page down to it.
    thread_seen: (usize, bool),
    _subs: Vec<Subscription>,
}

impl DraftScreen {
    pub fn new(env: Env, id: i64, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer =
            cx.new(|cx| Composer::new("Поправить словами…", window, cx).with_mark("S16-composer"));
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
        // Opened to look at a changed draft: it goes with «Подтвердить все» again.
        env.stores.inbox.update(cx, |s, cx| s.seen(id, cx));
        // «Поправить» on a card: the composer takes the focus.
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
            thread_seen,
            _subs: subs,
        };
        // The mic of the card's question started the recording before the screen existed: show it.
        this.sync_composer(&capture, cx);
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
        // Under the top bar: the root starts below the status bar.
        let top = 44. + 2.;
        popover(
            l,
            "S16-menu",
            top,
            vec![
                MenuItem::new(
                    "split",
                    Ic::Calendar,
                    "Разбить на дни",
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
                    "Изменить время",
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
                    "Не моё",
                    reject(RejectReason::NotMine),
                ),
                MenuItem::new(
                    "duplicate",
                    Ic::CheckCheck,
                    "Уже записано",
                    reject(RejectReason::Duplicate),
                ),
                MenuItem::danger("delete", "Удалить черновик", reject(RejectReason::Other)),
            ],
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

/// Up to three photos as equal tiles (gap 4, outer radius 14); «+N» on the last when there are more.
fn strip(d: &Draft) -> gpui::Div {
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
            let t = PhotoTile::new(key, STRIP_H).grow(STRIP_H).corners(corners);
            if i + 1 == n && more > 0 {
                t.chip(format!("+{more}"))
            } else {
                t
            }
        }))
}

impl DraftScreen {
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
        let mut body = col().px(px(16.)).gap(px(8.)).pb(px(16.));
        let Some(pr) = d.proposal.as_ref() else {
            // Not ready yet (or no proposal at all): the card says where it is.
            return body.pt(px(4.)).child(draft_card(l, d, on));
        };
        body = body.child(strip(d));
        let tag_el = if d.recounted {
            tag(l, TagKind::Accent, Some(Ic::Sparkles), "ИИ пересчитал").into_any_element()
        } else {
            confidence(l, pr.confidence).into_any_element()
        };
        body = body.child(
            row()
                .justify_between()
                .gap(px(8.))
                .child(overline(l, &s16_dateline(d, detail, today)))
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
                            format!(
                                "Черновик обновился — проверь: было {}{NBSP}ккал",
                                fmt::int(before)
                            ),
                        )
                        .flex_1(),
                    ),
            );
        }
        body = body.child(text(l, H2, p.ink, pr.title.clone()).mt(px(-4.)));
        let kcal = if pr.approximate() {
            fmt::approx(pr.kcal)
        } else {
            fmt::int(pr.kcal)
        };
        body = body.child(
            row()
                .mt(px(-4.))
                .items_end()
                .gap(px(10.))
                .child(
                    row()
                        .items_end()
                        .child(text(l, NUM_M, p.ink, kcal))
                        .child(text(l, LABEL, p.ink2, "ккал").ml(px(4.)).pb(px(1.))),
                )
                .when_some(pr.kcal_pm.filter(|_| pr.approximate()), |r, pm| {
                    r.child(text(l, CAPTION, p.ink3, fmt::pm(pm)).pb(px(2.)))
                })
                .child(text(l, CAPTION, p.ink3, pr.macros.line()).pb(px(2.))),
        );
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
                        format!(
                            "Разложу на {} — по {}{NBSP}ккал в день",
                            fmt::count(days, fmt::words::DAYS),
                            fmt::int((pr.kcal as f64 / days as f64).round() as i64)
                        ),
                    )),
            );
        }
        if !d.refinements.is_empty() {
            body = body.child(row().flex_wrap().gap(px(6.)).children(
                d.refinements.iter().take(3).enumerate().map(|(i, r)| {
                    let on = on.clone();
                    refinement_chip(
                        l,
                        ElementId::Name(format!("S16-refine-{i}").into()),
                        r,
                        move |_, w, cx| on(DraftAction::Refine(i), w, cx),
                    )
                    .relative()
                    .child(marks::mark(format!("S16-refine-{i}")))
                }),
            ));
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
                (!recounting).then(|| -> crate::components::OnClick {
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
                .children(rows),
        );
        if let Some(f) = detail.footnote.as_deref() {
            body = body.child(footnote(l, f));
        }
        // The thread: the person's turns on the right, the AI's on the left in the app's voice.
        let mut thread = col().gap(px(8.));
        for t in &detail.thread {
            thread = thread.child(match t {
                Turn::Me { text, voice_secs } => my_bubble(l, text, *voice_secs),
                Turn::Ai { text } => ai_bubble(l, text, false),
            });
        }
        if detail.recounting {
            thread = thread.child(ai_bubble(l, "", true));
        }
        if !detail.thread.is_empty() || detail.recounting {
            body = body.child(thread.mt(px(2.)));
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
                    "Сохранить правку"
                } else if d.is_some_and(|d| d.confirm_error.is_some()) {
                    "Повторить"
                } else {
                    "Подтвердить"
                };
                format!("{verb} · {k}{NBSP}ккал")
            })
            .unwrap_or_else(|| "Подтвердить".into());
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
        let not_food = if edit {
            RejectReason::Other
        } else {
            RejectReason::NotFood
        };
        // From text scale 1,2 «Подтвердить» takes its own row, «Не еда» goes under it (§4.4).
        let large = l.large_text();
        let mut buttons = if large {
            col().gap(px(8.))
        } else {
            row().gap(px(8.))
        };
        let mut not_food_btn = None;
        if has_not_food {
            not_food_btn = Some(
                Btn::new("S16-notfood", BtnKind::Tertiary, BtnSize::L)
                    .label("Не еда")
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
                .icon(Ic::Check)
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
        col()
            .flex_none()
            .gap(px(8.))
            .px(px(16.))
            .pt(px(10.))
            .pb(px(6.))
            .bg(p.bg)
            .border_t_1()
            .border_color(p.line)
            .child(
                div()
                    .relative()
                    .when(recounting, |d| d.opacity(0.55))
                    .child(self.composer.clone())
                    .child(marks::mark("S16-composer")),
            )
            .child(buttons)
    }
}

impl Render for DraftScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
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
        let me = cx.entity().downgrade();
        let menu_btn = div()
            .id("S16-menu")
            .relative()
            .size(px(44.))
            .flex()
            .items_center()
            .justify_end()
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label("Ещё")
            .child(icon(Ic::Ellipsis, 24., p.ink2))
            .child(marks::mark("S16-menu"))
            .on_click(move |_, _, cx| {
                let _ = me.update(cx, |s, cx| {
                    s.menu = true;
                    cx.notify();
                });
            })
            .into_any_element();
        let back_label = self
            .env
            .nav
            .read(cx)
            .back_label(&Route::Draft { id: self.id });
        let mut page = col().size_full().bg(p.bg).child(top_bar(
            &l,
            Some((back_label.into(), back.clone())),
            "Черновик",
            draft.as_ref().map(|_| menu_btn),
        ));
        match &draft {
            Some(d) => {
                page = page
                    .child(
                        div()
                            .id("S16-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .restrict_scroll_to_axis()
                            .track_scroll(&self.scroll)
                            .child(self.body(&l, d, &detail, cx)),
                    )
                    .child(self.band(&l, Some(d), &detail, cx));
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
                            text(&l, H2, p.ink, "Черновика уже нет")
                                .w_full()
                                .text_center()
                                .mt(px(8.)),
                        )
                        .child(
                            text(
                                &l,
                                BODY,
                                p.ink2,
                                "Он подтверждён или убран. Остальные ждут в «Нашлось».",
                            )
                            .w_full()
                            .text_center(),
                        )
                        .child(
                            Btn::new("S16-gone-back", BtnKind::Secondary, BtnSize::M)
                                .label("В «Нашлось»")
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
