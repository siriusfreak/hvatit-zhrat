//! S41 · Что приготовить — `/recipe` (DESIGN.md §10 S17's «Что приготовить на 905 ккал? ›», RecipeService).
//!
//! Top bar «‹ Сегодня» · «Что приготовить»; the overline «осталось 905 ккал» over «Б 85 · Ж 17 · У 139 г»; before the
//! first ask, what the screen is for and the chip «Из купленного» with the week's purchases under it; the thread:
//! the person's bubble (typed or said) and the AI's answer as a card — headings in `H3`, list
//! items with their markers, bold words in Medium; «Думаю…» while it thinks (the composer is gone meanwhile); the
//! server's words when an ask was refused; «Другой запрос» once there is an answer. The bottom band holds the
//! composer: «Есть дома: творог, яйца…» first, then «Уточнить: без духовки…» (a follow-up on the last answer).
//! Without a norm the screen asks for one; with the norm used up it says to stop for today.

use std::rc::Rc;

use gpui::{
    AppContext as _, Context, Entity, FontWeight, HighlightStyle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, ScrollHandle, StatefulInteractiveElement as _,
    Styled as _, StyledText, Subscription, Window, div, prelude::FluentBuilder as _, px,
};

use super::model::{Block, RecipeContext, Span, Thread, blocks};
use crate::{
    components::{
        Action,
        button::{Btn, BtnKind, BtnSize},
        chrome::top_bar,
        col, dateline,
        field::{Composer, ComposerEvent},
        pulse, row,
        surface::{
            BannerKind, banner, card, empty_state, load_error, skeleton_card, skeleton_line,
        },
        text,
        thread::{ai_bubble, my_bubble},
    },
    design::{BODY, CAPTION, H3, LABEL, Look, look},
    icons::{Ic, icon, icon_w},
    marks,
    screens::{
        capture::{parts::mic_primer, store::VoicePhase},
        receipts::list::sync_recording,
    },
    shell::{
        Env,
        routes::{Route, TargetsStep},
    },
    stores::VoiceFor,
};

/// How many purchases the line under «Из купленного» names.
const PURCHASES_SHOWN: usize = 6;

pub struct RecipeScreen {
    env: Env,
    /// The opening ask: what is at home.
    ask: Entity<Composer>,
    /// A follow-up on the last answer.
    follow: Entity<Composer>,
    scroll: ScrollHandle,
    /// The thread as last drawn (turns, thinking): a new ask scrolls to it.
    seen: (usize, bool),
    _subs: Vec<Subscription>,
}

impl RecipeScreen {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let ask = cx.new(|cx| {
            Composer::new(
                t!("Есть дома: творог, яйца…", "At home: eggs, rice…"),
                window,
                cx,
            )
            .with_mark("S41-composer")
        });
        let follow = cx.new(|cx| {
            Composer::new(t!("Уточнить: без духовки…", "Refine: no oven…"), window, cx)
                .with_mark("S41-follow")
        });
        let mut subs = vec![
            // The screen is gone: a recording of its composer ends with it.
            cx.on_release(|this: &mut Self, cx| {
                let capture = this.env.stores.capture.clone();
                cx.defer(move |cx| capture.update(cx, |c, cx| c.abandon(VoiceFor::Recipe, cx)));
            }),
            cx.observe(&env.stores.recipe, |this, recipe, cx| {
                // A new ask goes to the bottom with its «Думаю…»; the answer to a follow-up puts its turn at the
                // top, to be read from its start (the first answer starts under the header anyway).
                let t = &recipe.read(cx).thread;
                let now = (t.turns.len(), t.thinking());
                if now != this.seen {
                    if now.1 {
                        this.scroll.scroll_to_bottom();
                    } else if this.seen == (now.0, true) && now.0 > 1 && t.answered_once() {
                        // The scroll's items: the header, then one per turn.
                        this.scroll.scroll_to_top_of_item(now.0);
                    }
                    this.seen = now;
                }
                cx.notify();
            }),
            cx.observe(&env.stores.capture, |this, capture, cx| {
                for c in [this.ask.clone(), this.follow.clone()] {
                    sync_recording(&c, &capture, VoiceFor::Recipe, cx);
                }
                cx.notify();
            }),
        ];
        for c in [ask.clone(), follow.clone()] {
            subs.push(cx.subscribe(&c, |this, _, ev: &ComposerEvent, cx| {
                let s = &this.env.stores;
                match ev {
                    ComposerEvent::SendText(t) => {
                        s.recipe.update(cx, |r, cx| r.say(t, None, cx));
                    }
                    ComposerEvent::StartVoice => s
                        .capture
                        .update(cx, |c, cx| c.open_voice(VoiceFor::Recipe, cx)),
                    ComposerEvent::SendVoice => s.capture.update(cx, |c, cx| c.send_voice(cx)),
                }
            }));
        }
        env.stores.recipe.update(cx, |r, cx| r.open(cx));
        let seen = {
            let t = &env.stores.recipe.read(cx).thread;
            (t.turns.len(), t.thinking())
        };
        Self {
            env,
            ask,
            follow,
            scroll: ScrollHandle::new(),
            seen,
            _subs: subs,
        }
    }
}

/// A line of the answer: bold pieces in Medium `ink`, the rest in `ink`.
fn styled(spans: &[Span], ink: gpui::Hsla) -> StyledText {
    let mut s = String::new();
    let mut hl = vec![];
    for sp in spans {
        let start = s.len();
        s.push_str(&sp.text);
        if sp.bold {
            hl.push((
                start..s.len(),
                HighlightStyle {
                    color: Some(ink),
                    font_weight: Some(FontWeight::MEDIUM),
                    ..Default::default()
                },
            ));
        }
    }
    StyledText::new(s).with_highlights(hl)
}

/// The AI's answer: the chef's hat and a card of its blocks (the bubble's 300 is too narrow for a menu).
fn answer_card(l: &Look, answer: &str, n: usize) -> gpui::Stateful<gpui::Div> {
    let p = l.p;
    let mut body = col().min_w_0().gap(px(2.));
    for b in blocks(answer) {
        body = body.child(match b {
            Block::Heading(h) => text(l, H3, p.ink, h).pt(px(4.)).pb(px(2.)),
            Block::Item { marker, spans } => row()
                .items_start()
                .gap(px(8.))
                .child(text(l, BODY, p.ink3, marker).flex_none().min_w(px(16.)))
                .child(
                    l.role(div(), BODY)
                        .flex_1()
                        .min_w_0()
                        .text_color(p.ink)
                        .child(styled(&spans, p.ink)),
                ),
            Block::Line(spans) => l
                .role(div(), BODY)
                .min_w_0()
                .text_color(p.ink2)
                .child(styled(&spans, p.ink)),
            Block::Gap => div().h(px(8.)),
        });
    }
    let name = format!("S41-answer-{n}");
    col()
        .id(gpui::ElementId::Name(name.clone().into()))
        .relative()
        .gap(px(6.))
        .child(
            text(
                l,
                LABEL,
                p.ink2,
                t!("Вот что можно приготовить", "Here's what you can cook"),
            )
            .px(px(4.)),
        )
        .child(card(l).p(px(16.)).child(body))
        .child(marks::mark(name))
}

/// «Из купленного»: a 36 chip with the receipt and, under it, the purchases it means.
fn purchases(l: &Look, ctx: &RecipeContext, env: &Env) -> gpui::Div {
    let p = l.p;
    let recipe = env.stores.recipe.clone();
    col()
        .gap(px(6.))
        .child(
            div()
                .id("S41-purchases")
                .relative()
                .flex()
                .cursor_pointer()
                .role(Role::Button)
                .aria_label(t!("Приготовить из купленного", "Cook from what I bought"))
                .child(
                    l.role(row(), LABEL)
                        .h(px(36.))
                        .px(px(14. - 1.5))
                        .gap(px(6.))
                        .rounded(px(18.))
                        .bg(p.surface)
                        .border(px(1.5))
                        .border_color(p.line_strong)
                        .text_color(p.ink)
                        .whitespace_nowrap()
                        .child(icon_w(Ic::Receipt, 16., 2.2, p.accent_ink))
                        .child(t!("Из купленного", "From what I bought")),
                )
                .child(marks::mark("S41-purchases"))
                .on_click(move |_, _, cx| recipe.update(cx, |r, cx| r.from_purchases(cx))),
        )
        .child(
            text(l, CAPTION, p.ink3, {
                let names = ctx.purchases_line(PURCHASES_SHOWN);
                tf!(
                    "по чекам за неделю: {names}",
                    "from this week's receipts: {names}"
                )
            })
            .px(px(4.)),
        )
}

impl RecipeScreen {
    /// The thread, an item of the scroll per turn (its bubble and its answer or «Думаю…»), then the refusal and
    /// «Другой запрос».
    fn thread(&self, l: &Look, t: &Thread) -> Vec<gpui::Div> {
        let p = l.p;
        let mut items = vec![];
        for (i, turn) in t.turns.iter().enumerate() {
            let mut c = col()
                .gap(px(12.))
                .child(my_bubble(l, &turn.said, turn.voice));
            match &turn.answer {
                Some(a) => c = c.child(answer_card(l, a, i)),
                None => {
                    c = c.child(
                        div()
                            .relative()
                            .child(pulse(
                                l,
                                "S41-thinking",
                                ai_bubble(
                                    l,
                                    t!(
                                        "Думаю, что приготовить на остаток…",
                                        "Working out what fits what's left…"
                                    ),
                                    false,
                                ),
                            ))
                            .child(marks::mark("S41-thinking")),
                    )
                }
            }
            items.push(c);
        }
        let mut c = col().gap(px(12.));
        if let Some(e) = &t.error {
            c = c.child(
                div()
                    .relative()
                    .child(banner(
                        l,
                        "S41-error",
                        BannerKind::Error,
                        Ic::ChefHat,
                        None,
                        e,
                        None,
                    ))
                    .child(marks::mark("S41-error")),
            );
        }
        if t.answered_once() && !t.thinking() {
            let recipe = self.env.stores.recipe.clone();
            c = c.child(
                row().justify_center().child(
                    l.role(row(), LABEL)
                        .id("S41-restart")
                        .relative()
                        .gap(px(6.))
                        .py(px(13.))
                        .my(px(-6.))
                        .text_color(p.accent_ink)
                        .cursor_pointer()
                        .role(Role::Button)
                        .child(icon(Ic::RotateCcw, 16., p.accent_ink))
                        .child(t!("Другой запрос", "Ask something else"))
                        .child(marks::mark("S41-restart"))
                        .on_click(move |_, _, cx| recipe.update(cx, |r, cx| r.restart(cx))),
                ),
            );
        }
        items.push(c);
        items
    }
}

impl Render for RecipeScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let store = self.env.stores.recipe.read(cx);
        let ctx = store.context().cloned();
        let failed = store.load_error().cloned();
        let loading = store.is_loading();
        let thread = store.thread.clone();
        let primer = self
            .env
            .stores
            .capture
            .read(cx)
            .voice()
            .is_some_and(|v| v.purpose == VoiceFor::Recipe && v.phase == VoicePhase::Primer);
        let nav = self.env.nav.clone();
        let back: Action = Rc::new(move |_, cx| {
            nav.update(cx, |n, cx| {
                n.back(cx);
            });
        });

        let mut body = col().px(px(16.)).pt(px(4.)).pb(px(12.)).gap(px(12.));
        let mut turns = vec![];
        let mut composer = None;
        if loading {
            body = body
                .child(skeleton_line(&l, "S41-loading-overline", 220., 16.))
                .child(skeleton_card(&l, "S41-loading"));
        } else if let (None, Some(e)) = (&ctx, &failed) {
            let recipe = self.env.stores.recipe.clone();
            body = body.child(load_error(
                &l,
                "S41-load",
                e,
                Box::new(move |_, _, cx| recipe.update(cx, |r, cx| r.open(cx))),
            ));
        } else if let Some(c) = &ctx {
            body = body.child(
                col()
                    .px(px(4.))
                    .gap(px(2.))
                    .child(dateline(&l, &c.overline()))
                    .when(c.targets_set, |d| {
                        d.child(text(&l, CAPTION, p.ink3, c.macros_line()))
                    }),
            );
            if !c.targets_set {
                let nav = self.env.nav.clone();
                body = body
                    .child(empty_state(
                        &l,
                        Ic::Target,
                        112.,
                        t!("Сначала норма", "Set a target first"),
                        t!(
                            "Блюда подбираются на то, что осталось от дневной нормы, — без неё не от чего отталкиваться.",
                            "Meals are picked to fit what's left of your daily target — without one there's nothing to fit."
                        ),
                        None,
                    ))
                    .child(
                        Btn::new("S41-targets", BtnKind::Primary, BtnSize::L)
                            .label(t!("Задать норму", "Set a target"))
                            .block()
                            .mark("S41-targets")
                            .on_click(move |_, _, cx| {
                                nav.update(cx, |n, cx| {
                                    n.push(Route::Targets(TargetsStep::About), cx)
                                })
                            }),
                    );
            } else if !c.has_room() && thread.turns.is_empty() {
                body = body.child(empty_state(
                    &l,
                    Ic::ChefHat,
                    112.,
                    t!("Норма на сегодня съедена", "Today's target is used up"),
                    t!(
                        "На сегодня лучше остановиться — завтра подберу что-нибудь вкусное.",
                        "Better to stop for today — tomorrow I'll find something tasty."
                    ),
                    None,
                ));
            } else {
                if thread.turns.is_empty() {
                    body = body.child(
                        text(
                            &l,
                            BODY,
                            p.ink2,
                            t!(
                                "Напиши, что есть дома, — предложу блюда на этот остаток и скажу, что докупить.",
                                "Tell me what's at home — I'll suggest meals that fit what's left and what to buy."
                            ),
                        )
                        .px(px(4.)),
                    );
                    if !c.purchases.is_empty() {
                        body = body.child(purchases(&l, c, &self.env));
                    }
                }
                turns = self.thread(&l, &thread);
                if !thread.thinking() {
                    composer = Some(if thread.answered_once() {
                        (self.follow.clone(), "S41-follow")
                    } else {
                        (self.ask.clone(), "S41-composer")
                    });
                }
            }
        }

        let back_label = self.env.nav.read(cx).back_label(&Route::Recipe);
        let mut page = col()
            .size_full()
            .bg(p.bg)
            .child(top_bar(
                &l,
                Some((back_label.into(), back)),
                Route::Recipe.title(),
                None,
            ))
            .child(
                div()
                    .id("S41-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .restrict_scroll_to_axis()
                    .child(body)
                    .children(turns.into_iter().map(|t| t.px(px(16.)).pb(px(12.))))
                    .child(div().h(px(4.))),
            );
        if let Some((c, mark)) = composer {
            page = page.child(
                col()
                    .relative()
                    .child(marks::mark("S41-band"))
                    .flex_none()
                    .px(px(16.))
                    .pt(px(10.))
                    .pb(px(6.))
                    .bg(p.bg)
                    .border_t_1()
                    .border_color(p.line)
                    .child(div().relative().child(c).child(marks::mark(mark))),
            );
        }
        if primer {
            let capture = self.env.stores.capture.clone();
            let capture2 = self.env.stores.capture.clone();
            let ins = crate::platform::insets(cx);
            page = page.child(mic_primer(
                &l,
                "S41-mic-primer",
                Rc::new(move |_, cx| capture.update(cx, |c, cx| c.allow_mic(cx))),
                Rc::new(move |_, cx| capture2.update(cx, |c, cx| c.cancel_voice(cx))),
                (ins.top, ins.bottom),
            ));
        }
        page
    }
}
