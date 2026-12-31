//! S27 · Банк — `/bank` (tab 5) and its help sheet (DESIGN.md §9.15, §10).
//!
//! Header «Банк» + help; the debt in large and honest numbers with the story in the app's voice; the days the
//! bank changed, each a bar of its norm with the cut hatched at the end; «Разложить заново» with the price per
//! day; «Или погасить движением» with what clears the debt; the workouts it counted, each with «Не
//! засчитывать». An empty bank: «Банк пуст — норма обычная: 2 100 ккал.»

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, Entity, FontWeight, HighlightStyle,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use jiff::civil::Date;

use super::{
    model::{Bank, BankDay, Credit, CreditSource, duration, floors_label, km_label},
    store::BankStore,
};
use crate::{
    components::{
        Btn, BtnKind, BtnSize,
        button::icon_button,
        chips::{TagKind, option_chip, tag},
        chrome::header,
        col, dateline,
        meters::bank_day,
        row,
        surface::{card, empty_state, group, load_error, plate_art},
        text,
    },
    design::{BODY, BODY_M, CAPTION, H3, LABEL, Look, NUM_HERO, look},
    fmt,
    icons::{Ic, icon},
    marks,
    screens::bank::model::kind_icon,
    shell::{
        Env,
        routes::{Route, Sheet, TargetsStep},
    },
};

pub struct BankScreen {
    env: Env,
    /// The counted workout whose «…» is open.
    open_credit: Option<i64>,
    _subs: Vec<Subscription>,
}

impl BankScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        // The tab stays alive: a bank forgotten on a new day ([`BankStore::reset`]) is asked for again.
        let subs = vec![cx.observe(&env.stores.bank, |_, bank, cx| {
            bank.update(cx, |b, cx| b.ensure(cx));
            cx.notify()
        })];
        env.stores.bank.update(cx, |b, cx| b.ensure(cx));
        Self {
            env,
            open_credit: None,
            _subs: subs,
        }
    }
}

/// A section title in a list: `H3` and an optional caption or link at the right (padding 6 4 0).
fn section(l: &Look, title: &str, right: Option<AnyElement>) -> Div {
    row()
        .justify_between()
        .gap(px(8.))
        .pt(px(6.))
        .px(px(4.))
        .child(text(l, H3, l.p.ink, title.to_string()))
        .children(right)
}

/// A link in a section title: `LABEL` `accent_ink` with a 44 tall hit area.
fn link(
    l: &Look,
    id: &'static str,
    label: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    l.role(div(), LABEL)
        .id(id)
        .relative()
        .flex_none()
        .py(px(13.))
        .my(px(-13.))
        .px(px(8.))
        .mx(px(-8.))
        .text_color(l.p.accent_ink)
        .cursor_pointer()
        .role(Role::Button)
        .child(label)
        .child(marks::mark(id))
        .on_click(on_click)
        .into_any_element()
}

/// What the bank holds, open on the page: «в банке» + «долг», «−528 ккал», the story.
fn debt_card(l: &Look, bank: &Bank) -> Div {
    let p = l.p;
    let total = bank.total();
    let (kind, word) = if total < 0 {
        (TagKind::Warn, t!("долг", "debt"))
    } else {
        (TagKind::Good, t!("запас", "reserve"))
    };
    col()
        .px(px(4.))
        .pt(px(2.))
        .pb(px(8.))
        .gap(px(4.))
        .child(
            row()
                .justify_between()
                .child(dateline(l, t!("в банке", "in the bank")))
                .child(tag(l, kind, Some(Ic::PiggyBank), word)),
        )
        .child(
            row()
                .items_end()
                .gap(px(6.))
                .child(text(l, NUM_HERO, p.ink, fmt::signed(total)))
                .child(text(l, H3, p.ink2, fmt::units::kcal()).pb(px(4.5))),
        )
        .children(
            bank.story
                .as_ref()
                .map(|s| text(l, BODY, p.ink2, s.clone())),
        )
}

/// «−200 +72 прогулка = 1 972»: the cut in `warn_ink` Medium, credits in `good_ink`, the result in `ink` Medium.
fn day_formula(l: &Look, d: &BankDay) -> StyledText {
    let p = l.p;
    let mut s = String::new();
    let mut hl: Vec<(std::ops::Range<usize>, HighlightStyle)> = vec![];
    let medium = |c| HighlightStyle {
        color: Some(c),
        font_weight: Some(FontWeight::MEDIUM),
        ..Default::default()
    };
    if d.carried != 0 {
        let cut = fmt::signed(d.carried);
        let colour = if d.carried < 0 {
            p.warn_ink
        } else {
            p.good_ink
        };
        hl.push((0..cut.len(), medium(colour)));
        s.push_str(&cut);
    }
    for (word, k) in &d.credits {
        if !s.is_empty() {
            s.push(' ');
        }
        let part = format!("+{} {word}", fmt::int(*k));
        hl.push((
            s.len()..s.len() + part.len(),
            HighlightStyle {
                color: Some(p.good_ink),
                ..Default::default()
            },
        ));
        s.push_str(&part);
    }
    s.push_str(" = ");
    let result = fmt::int(d.effective());
    hl.push((s.len()..s.len() + result.len(), medium(p.ink)));
    s.push_str(&result);
    StyledText::new(s).with_highlights(hl)
}

fn schedule(l: &Look, bank: &Bank, today: Date) -> Div {
    let p = l.p;
    let (days, after) = bank.rows(today);
    let mut g = group(l);
    for (i, d) in days.iter().enumerate() {
        let right = l
            .role(div(), CAPTION)
            .text_color(p.ink2)
            .whitespace_nowrap()
            .child(day_formula(l, d));
        g = g.child(
            bank_day(
                l,
                &d.label(today),
                right,
                d.base,
                d.effective(),
                d.a11y(today),
            )
            .when(i > 0, |r| r.border_t_1().border_color(p.line)),
        );
    }
    if let Some(date) = after {
        g = g.child(
            row()
                .min_h(px(44.))
                .px(px(16.))
                .gap(px(12.))
                .border_t_1()
                .border_color(p.line)
                .child(
                    text(
                        l,
                        BODY.sized(15., 20.),
                        p.ink,
                        crate::screens::history::model::bank_label(date, today),
                    )
                    .flex_1(),
                )
                .child(text(
                    l,
                    CAPTION,
                    p.ink3,
                    t!("обычная норма", "usual target"),
                ))
                .child(text(l, BODY_M, p.ink, fmt::int(bank.norm))),
        );
    }
    g
}

/// «Разложить заново» + «поровну с сегодня», the spans, the action.
fn respread(
    l: &Look,
    bank: &Bank,
    store: &Entity<BankStore>,
    chosen: Option<u32>,
) -> Vec<AnyElement> {
    let opts = bank.spread_options();
    // Four in a row; two by two with large text.
    let large = l.large_text();
    let chips = row()
        .gap(px(6.))
        .when(large, |d| d.flex_wrap())
        .children(opts.iter().map(|o| {
            let (title, sub) = o.labels();
            let s = store.clone();
            let days = o.days;
            let name = format!("bank-spread-{days}");
            option_chip(
                l,
                ElementId::Name(name.clone().into()),
                &title,
                &sub,
                Some(days) == chosen,
                move |_, _, cx| s.update(cx, |b, cx| b.choose_spread(days, cx)),
            )
            .px(px(4.))
            .when(large, |d| d.min_w(gpui::relative(0.45)))
            .relative()
            .child(marks::mark(name))
        }));
    let choice = chosen.and_then(|d| opts.iter().find(|o| o.days == d).copied());
    let action = choice.map(|c| {
        let s = store.clone();
        Btn::new("bank-spread-apply", BtnKind::Secondary, BtnSize::M)
            .label(c.action())
            .block()
            .mark("bank-spread-apply")
            .on_click(move |_, _, cx| s.update(cx, |b, cx| b.spread_bank(cx)))
            .into_any_element()
    });
    let mut out = vec![
        section(
            l,
            t!("Разложить заново", "Spread again"),
            Some(
                text(
                    l,
                    CAPTION,
                    l.p.ink3,
                    t!("поровну с сегодня", "evenly from today"),
                )
                .into_any_element(),
            ),
        )
        .into_any_element(),
        chips.into_any_element(),
    ];
    out.extend(action);
    out
}

/// What clears the debt: «Ходьба · 14 км · 2 ч 50 мин».
fn equivalents(l: &Look, store: &BankStore) -> Option<Div> {
    let p = l.p;
    let bank = store.bank.as_ref()?;
    let eq = bank.equivalents(&store.kinds, store.weight_kg);
    if eq.is_empty() {
        return None;
    }
    Some(group(l).children(eq.iter().enumerate().map(|(i, e)| {
        let amount = if e.km > 0. {
            km_label(e.km)
        } else if e.floors > 0 {
            floors_label(e.floors)
        } else {
            String::new()
        };
        row()
            .min_h(px(46.))
            .px(px(16.))
            .gap(px(12.))
            .when(i > 0, |r| r.border_t_1().border_color(p.line))
            .child(icon(kind_icon(&e.kind), 20., p.ink2))
            .child(text(l, BODY.sized(15., 20.), p.ink, e.name.clone()).flex_1())
            .child(text(l, BODY_M, p.ink, amount).whitespace_nowrap())
            .child(
                text(l, CAPTION, p.ink3, duration(e.minutes))
                    .flex_none()
                    .min_w(px(76. * l.text_scale.max(1.)))
                    .text_right()
                    .whitespace_nowrap(),
            )
    })))
}

/// The counted workouts: «Прогулка 25 мин» · «2,1 км · из Здоровья, 10:05» · «−72», «…» → «Не засчитывать».
fn credits(
    l: &Look,
    list: &[Credit],
    open: Option<i64>,
    store: &Entity<BankStore>,
    screen: &Entity<BankScreen>,
) -> Div {
    let p = l.p;
    group(l).children(list.iter().enumerate().map(|(i, c)| {
        let id = c.id;
        let more = {
            let screen = screen.clone();
            icon_button(
                l,
                ElementId::Name(format!("bank-credit-{id}-more").into()),
                Ic::Ellipsis,
                false,
                t!("Ещё", "More"),
                move |_, _, cx| {
                    screen.update(cx, |s, cx| {
                        s.open_credit = if s.open_credit == Some(id) {
                            None
                        } else {
                            Some(id)
                        };
                        cx.notify();
                    })
                },
            )
            .relative()
            .child(marks::mark(format!("bank-credit-{id}-more")))
        };
        let head = row()
            .min_h(px(56.))
            .pl(px(16.))
            .pr(px(6.))
            .gap(px(12.))
            .child(icon(kind_icon(&c.kind), 20., p.ink2))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(text(l, BODY.sized(15., 20.), p.ink, c.title.clone()))
                    .child(text(l, CAPTION, p.ink3, c.sub())),
            )
            .child(
                text(
                    l,
                    BODY_M,
                    p.good_ink,
                    format!("{}{}", fmt::MINUS, fmt::int(c.repaid)),
                )
                .whitespace_nowrap(),
            )
            .child(more);
        let menu = (open == Some(id)).then(|| {
            let s = store.clone();
            let screen = screen.clone();
            row().px(px(10.)).pb(px(8.)).child(
                Btn::new(
                    ElementId::Name(format!("bank-credit-{id}-uncount").into()),
                    BtnKind::DangerText,
                    BtnSize::S,
                )
                .label(t!("Не засчитывать", "Don't count"))
                .mark(format!("bank-credit-{id}-uncount"))
                .on_click(move |_, _, cx| {
                    screen.update(cx, |sc, cx| {
                        sc.open_credit = None;
                        cx.notify();
                    });
                    s.update(cx, |b, cx| b.uncount(id, cx));
                }),
            )
        });
        col()
            .id(ElementId::Name(format!("bank-credit-{id}").into()))
            .when(i > 0, |r| r.border_t_1().border_color(p.line))
            .role(Role::Group)
            .aria_label(format!("{}, {}", c.title, c.sub()))
            .child(head)
            .children(menu)
    }))
}

fn empty(l: &Look, bank: &Bank) -> Div {
    let p = l.p;
    card(l)
        .items_center()
        .px(px(20.))
        .pt(px(22.))
        .pb(px(20.))
        .gap(px(14.))
        .child(plate_art(l, Ic::PiggyBank, 112.))
        .child(
            text(
                l,
                BODY,
                p.ink2,
                tf!(
                    "Банк пуст — норма обычная: {}.",
                    "The bank is empty — your usual target: {}.",
                    fmt::kcal(bank.norm as f64)
                ),
            )
            .w_full()
            .text_center(),
        )
}

impl Render for BankScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let screen = cx.entity();
        let store = self.env.stores.bank.clone();
        let nav = self.env.nav.clone();
        let help = {
            let nav = nav.clone();
            icon_button(
                &l,
                "bank-help",
                Ic::CircleQuestionMark,
                false,
                Sheet::BankHelp.title(),
                move |_, _, cx| nav.update(cx, |n, cx| n.open_sheet(Sheet::BankHelp, cx)),
            )
            .relative()
            .mt(px(-4.))
            .mr(px(-10.))
            .child(marks::mark("bank-help"))
        };
        let open_sheet = {
            let nav = nav.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                nav.update(cx, |n, cx| n.open_sheet(Sheet::Workout, cx))
            }
        };
        let b = store.read(cx);
        let today = b.today;
        let mut body = col().px(px(16.)).pt(px(6.)).pb(px(24.)).gap(px(10.));
        match &b.bank {
            // No norm, no bank: the cuts and the repayments are counted from a norm.
            None if b.no_targets => {
                let nav = nav.clone();
                body = body.child(
                    card(&l)
                        .pb(px(20.))
                        .child(empty_state(
                            &l,
                            Ic::PiggyBank,
                            112.,
                            t!("Нормы пока нет", "No target yet"),
                            t!(
                                "Банк переносит перебор и недобор от дневной нормы — сначала посчитаем её.",
                                "The bank carries what's over or under your daily target — let's work that out first."
                            ),
                            None,
                        ))
                        .child(
                            div().flex().justify_center().child(
                                Btn::new("bank-targets", BtnKind::Tint, BtnSize::M)
                                    .label(t!("Задать норму", "Set a target"))
                                    .mark("bank-targets")
                                    .on_click(move |_, _, cx| {
                                        nav.update(cx, |n, cx| {
                                            n.push(Route::Targets(TargetsStep::About), cx)
                                        })
                                    }),
                            ),
                        ),
                );
            }
            None => match &b.failed {
                Some(e) => {
                    let store = store.clone();
                    body = body.child(
                        load_error(
                            &l,
                            "bank-error",
                            e,
                            Box::new(move |_, _, cx| store.update(cx, |b, cx| b.retry(cx))),
                        )
                        .child(marks::mark("bank-error")),
                    );
                }
                None => {
                    body = body
                        .child(crate::components::surface::skeleton_card(&l, "bank-1"))
                        .child(crate::components::surface::skeleton_card(&l, "bank-2"));
                }
            },
            Some(bank) => {
                if bank.is_empty() {
                    body = body.child(empty(&l, bank));
                } else {
                    body = body.child(debt_card(&l, bank));
                }
                if let Some(note) = &bank.note {
                    body = body.child(
                        row()
                            .items_start()
                            .gap(px(8.))
                            .px(px(4.))
                            .py(px(6.))
                            .child(div().pt(px(1.)).child(icon(Ic::Info, 16., p.ink2)))
                            .child(text(&l, CAPTION, p.ink2, note.clone()).flex_1()),
                    );
                }
                if !bank.is_empty() {
                    body = body.child(schedule(&l, bank, today));
                    if bank.total() < 0 {
                        body = body.children(respread(
                            &l,
                            bank,
                            &store,
                            b.spread_choice().map(|c| c.days),
                        ));
                    }
                }
                if bank.debt() > 0 {
                    body = body
                        .child(section(
                            &l,
                            t!("Или погасить движением", "Or work it off"),
                            Some(link(
                                &l,
                                "bank-log",
                                t!("Записать", "Log"),
                                open_sheet.clone(),
                            )),
                        ))
                        .children(equivalents(&l, b));
                } else {
                    body = body.child(
                        Btn::new("bank-log", BtnKind::Secondary, BtnSize::M)
                            .label(Sheet::Workout.title())
                            .icon(Ic::Plus)
                            .block()
                            .mark("bank-log")
                            .on_click(open_sheet.clone()),
                    );
                }
                let list = b.credits();
                if !list.is_empty() {
                    let all_health = list.iter().all(|c| c.source == CreditSource::Health);
                    body = body
                        .child(section(
                            &l,
                            if all_health {
                                t!("Засчитано из Здоровья", "Counted from Health")
                            } else {
                                t!("Засчитано", "Counted")
                            },
                            None,
                        ))
                        .child(credits(&l, &list, self.open_credit, &store, &screen));
                }
            }
        }
        col()
            .size_full()
            .bg(p.bg)
            .child(header(
                &l,
                Route::Bank.title(),
                None,
                Some(help.into_any_element()),
            ))
            .child(
                div()
                    .id("bank-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}

/// S27's help: how the bank works.
pub struct BankHelpSheet;

impl BankHelpSheet {
    pub fn new(_env: Env, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self
    }
}

impl Render for BankHelpSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        text(
            &l,
            BODY,
            l.p.ink2,
            t!(
                "Перебор снижает норму следующих дней, недобор — поднимает (не больше 25\u{00A0}% нормы). \
                 Тренировки из Здоровья гасят долг сами. Норму движение не поднимает.",
                "Going over lowers the next days' target, staying under raises it (by no more than 25% of the \
                 target). Workouts from Health pay off the debt on their own. Activity doesn't raise the target."
            ),
        )
        .pb(px(8.))
    }
}
