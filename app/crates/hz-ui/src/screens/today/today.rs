//! S17 · Сегодня — `/today` (tab 1), and S18, its morning while yesterday can be carried. DESIGN.md §9.13–§9.17
//! and §10.
//!
//! Header «Сегодня» with the date (→ history) and the avatar (→ settings); the news and the offline banner;
//! in the morning the carry card (S18); the plate with the bank's bite; the formula line (→ bank); the day's
//! open drafts (not counted until confirmed); the macro card; water (→ S31) and movement from Health;
//! «Съедено» with the meals of the day. Nothing eaten yet: the morning plate and «Завтрак ещё впереди».

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, ScrollEvent, ScrollHandle, ScrollSource,
    StatefulInteractiveElement as _, Styled as _, Subscription, TouchPhase, Window, div,
    prelude::FluentBuilder as _, px,
};

use super::carry::carry_card;
use crate::{
    components::{
        Action,
        button::icon_button,
        chrome::{avatar, header, header_sub},
        col,
        draft::day_draft_row,
        line,
        meters::{macro_card, movement_card, water_card},
        plate::{MORNING, TODAY, TODAY_LARGE_TEXT, plate},
        row, spinner,
        surface::{BannerKind, banner, card},
        text,
    },
    design::{BODY_M, CAPTION, H3, LABEL, Look, NUM_S, look},
    fmt::{self, NBSP},
    icons::{Ic, icon},
    marks,
    model::{
        MealType,
        day::{Formula, MealRow, Today},
    },
    photo::PhotoTile,
    shell::{
        Env,
        nav::Nav,
        routes::{Route, Sheet, Tab, TargetsStep},
    },
    stores::InboxBanner,
};

/// How far the list must be pulled down at its top to refresh, and how far the indicator follows the finger.
const PULL_TRIGGER: f32 = 56.;
const PULL_MAX: f32 = 80.;

pub struct TodayScreen {
    env: Env,
    scroll: ScrollHandle,
    /// The pull to refresh under the finger (0 = none).
    pull: f32,
    /// A touch pan is going on (its momentum after the release does not pull).
    pulling: bool,
    _subs: Vec<Subscription>,
}

impl TodayScreen {
    pub fn new(env: Env, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let s = &env.stores;
        let subs = vec![
            cx.observe(&s.today, |_, _, cx| cx.notify()),
            cx.observe(&s.session, |_, _, cx| cx.notify()),
            cx.observe(&s.carry, |_, _, cx| cx.notify()),
            // The offline banner follows the inbox's connection state.
            cx.observe(&s.inbox, |_, _, cx| cx.notify()),
        ];
        Self {
            env,
            scroll: ScrollHandle::new(),
            pull: 0.,
            pulling: false,
            _subs: subs,
        }
    }

    /// Pull to refresh (§10 S17): a touch pan down while the list is at its top pulls the indicator after the
    /// finger (at half its speed); released past 56 it asks for the day (`LoadToday`).
    fn on_scroll(&mut self, ev: &ScrollEvent, cx: &mut Context<Self>) {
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
                    self.env.stores.today.update(cx, |t, cx| t.refresh(cx));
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
        let dy = ev.delta.pixel_delta(px(20.)).y.as_f32();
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
}

/// The pull to refresh above the day: the arrow while pulling (in `accent_ink` once a release would refresh),
/// the spinner while the day is on its way.
fn pull_indicator(l: &Look, pull: f32, refreshing: bool) -> Option<gpui::Stateful<Div>> {
    let p = l.p;
    let h = if refreshing { 44. } else { pull };
    (h > 0.).then(|| {
        let inner: AnyElement = if refreshing {
            spinner(l, "today-refreshing", 22., p.ink3)
        } else {
            let c = if pull >= PULL_TRIGGER {
                p.accent_ink
            } else {
                p.ink3
            };
            icon(Ic::RefreshCw, 20., c).into_any_element()
        };
        row()
            .id("today-pull")
            .h(px(h))
            .flex_none()
            .justify_center()
            .overflow_hidden()
            .role(Role::Status)
            .aria_label(if refreshing {
                "Обновляю день"
            } else {
                "Отпусти, чтобы обновить"
            })
            .child(inner)
    })
}

/// «2 100 − 200 банк + 72 прогулка = 1 972 на сегодня ›»; without bank «норма 2 100 · банк пуст». Each part
/// stays whole and the line wraps between them (a second credit, a large text size, a narrow phone);
/// «= 1 972 на сегодня ›» goes together.
fn formula_line(l: &Look, f: &Formula) -> Div {
    let p = l.p;
    let seg = |s: String, c, medium: bool| {
        let role = if medium { CAPTION.medium() } else { CAPTION };
        text(l, role, c, s).flex_none().whitespace_nowrap()
    };
    let mut r = row()
        .flex_wrap()
        .justify_center()
        .gap_x(px(4.))
        .gap_y(px(2.))
        .text_color(p.ink2);
    if f.is_plain() {
        r = r.child(
            row()
                .flex_none()
                .gap(px(4.))
                .child(seg(
                    format!("норма {} · банк пуст", fmt::int(f.base)),
                    p.ink2,
                    false,
                ))
                .child(icon(Ic::ChevronRight, 16., p.ink3)),
        );
    } else {
        r = r.child(seg(fmt::int(f.base), p.ink2, false));
        if f.bank_cut > 0 {
            r = r.child(seg(
                format!("{}{NBSP}{}{NBSP}банк", fmt::MINUS, fmt::int(f.bank_cut)),
                p.warn_ink,
                true,
            ));
        } else if f.bank_cut < 0 {
            r = r.child(seg(
                format!("+{NBSP}{}{NBSP}банк", fmt::int(-f.bank_cut)),
                p.good_ink,
                true,
            ));
        }
        for (title, kcal) in &f.credits {
            r = r.child(seg(
                format!("+{NBSP}{}{NBSP}{title}", fmt::int(*kcal)),
                p.good_ink,
                true,
            ));
        }
        r = r.child(
            row()
                .flex_none()
                .gap(px(4.))
                .child(seg("=".into(), p.ink2, false))
                .child(seg(
                    format!("{} на сегодня", fmt::int(f.result)),
                    p.ink,
                    true,
                ))
                .child(icon(Ic::ChevronRight, 16., p.ink3)),
        );
    }
    r
}

/// A meal of the day: the 48 photo, the name, «08:40 · завтрак», the kcal (→ S21). `screen` prefixes the e2e
/// mark («today-meal-3», «day-meal-201»).
pub fn meal_row(
    l: &Look,
    m: &MealRow,
    last: bool,
    nav: &Entity<Nav>,
    screen: &str,
) -> gpui::Stateful<Div> {
    let p = l.p;
    let nav = nav.clone();
    let id = m.id;
    let name = format!("{screen}-meal-{}", m.id);
    row()
        .id(ElementId::Name(name.clone().into()))
        .relative()
        .gap(px(12.))
        .py(px(8.))
        .when(!last, |d| d.border_b_1().border_color(p.line))
        .cursor_pointer()
        .role(Role::Button)
        .aria_label(format!(
            "{}, {}, {}",
            m.title,
            m.sub(),
            fmt::kcal(m.kcal as f64)
        ))
        .child(PhotoTile::new(m.photo.clone().unwrap_or_default(), 48.).radius(12.))
        .child(
            col()
                .flex_1()
                .min_w_0()
                .child(line(l, BODY_M, p.ink, m.title.clone()))
                .child(text(l, CAPTION, p.ink3, m.sub())),
        )
        .child(
            col()
                .items_end()
                .child(text(l, NUM_S, p.ink, fmt::int(m.kcal)))
                .child(text(l, CAPTION, p.ink3, "ккал")),
        )
        .child(marks::mark(name))
        .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::Meal { id }, cx)))
}

/// «Завтрак ещё впереди»: nothing is logged yet (tap → the add sheet).
fn first_meal_card(l: &Look, day: &Today, nav: &Entity<Nav>) -> gpui::Stateful<Div> {
    let p = l.p;
    let hour = 7 + (day.day_progress.clamp(0., 1.) * 15.).floor() as u16;
    let meal = fmt::capitalize(MealType::of_hour(hour).word());
    let nav = nav.clone();
    card(l)
        .id("today-first-meal")
        .relative()
        .p(px(14.))
        .gap(px(4.))
        .cursor_pointer()
        .role(Role::Button)
        .child(
            row()
                .gap(px(8.))
                .child(icon(Ic::Camera, 18., p.accent_ink))
                .child(text(l, BODY_M, p.ink, format!("{meal} ещё впереди"))),
        )
        .child(text(
            l,
            CAPTION,
            p.ink2,
            "Сфотографируй тарелку — остальное посчитаю сам. Фото из галереи найдутся и без тебя.",
        ))
        .child(marks::mark("today-first-meal"))
        .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.open_sheet(Sheet::Add, cx)))
}

/// The news banner with its close button (`DismissAnnouncement` with its id).
fn announcement(l: &Look, text_s: &str, today: &Entity<crate::stores::TodayStore>) -> AnyElement {
    let today = today.clone();
    banner(
        l,
        "today-announcement",
        BannerKind::Quiet,
        Ic::Megaphone,
        Some("Новости"),
        text_s,
        None,
    )
    .child(
        icon_button(
            l,
            "today-announcement-close",
            Ic::X,
            false,
            "Закрыть новость",
            move |_, _, cx| today.update(cx, |t, cx| t.dismiss_announcement(cx)),
        )
        .relative()
        .my(px(-12.))
        .mr(px(-10.))
        .child(marks::mark("today-announcement-close")),
    )
    .into_any_element()
}

impl Render for TodayScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let day = self.env.stores.today.read(cx).day.clone();
        let drafts = self.env.stores.today.read(cx).visible_drafts();
        let (carry, carry_days) = {
            let c = self.env.stores.carry.read(cx);
            (c.visible().cloned(), c.days)
        };
        let offline = self
            .env
            .stores
            .inbox
            .read(cx)
            .banners
            .iter()
            .find_map(|b| match b {
                InboxBanner::Offline(at) => Some(*at),
                _ => None,
            });
        let today_date = self.env.stores.history.read(cx).today;
        let letter = {
            let s = self.env.stores.session.read(cx);
            let letter = s.letter();
            if letter == "?" {
                day.letter.clone()
            } else {
                letter
            }
        };
        let nav = self.env.nav.clone();
        let today = self.env.stores.today.clone();
        // The morning of S18: the decision on top, nothing logged yet.
        let morning = carry.is_some() && day.meals.is_empty() && drafts.is_empty();

        // The date line is 20 tall and the avatar 40: both get a 44 hit area that takes no room.
        let date = {
            let nav = nav.clone();
            div()
                .id("today-date")
                .relative()
                .py(px(12.))
                .my(px(-12.))
                .cursor_pointer()
                .role(Role::Link)
                .aria_label(format!("{}, история", day.date_label))
                .child(header_sub(&l, day.date_label.clone()))
                .child(marks::mark("today-date"))
                .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::History, cx)))
        };
        let ava = {
            let nav = nav.clone();
            div()
                .id("today-avatar")
                .relative()
                .p(px(2.))
                .m(px(-2.))
                .cursor_pointer()
                .role(Role::Button)
                .aria_label("Настройки")
                .child(avatar(&l, &letter, 40.))
                .child(marks::mark("today-avatar"))
                .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::Settings, cx)))
        };

        let credits: Vec<(String, i64)> = day
            .formula
            .as_ref()
            .map(|f| f.credits.clone())
            .unwrap_or_default();
        // §4.4: from ×1,2 the plate is 240, the morning one too (its centre grows with the text).
        let plate_size = if l.large_text() {
            TODAY_LARGE_TEXT
        } else if morning {
            MORNING
        } else {
            TODAY
        };
        let set_targets = {
            let nav = nav.clone();
            Box::new(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                nav.update(cx, |n, cx| n.push(Route::Targets(TargetsStep::About), cx))
            })
        };
        let plate_el = div()
            .relative()
            .child(plate(
                &l,
                "today-plate",
                day.plate,
                plate_size,
                day.plate.a11y_value(&credits),
                Some(set_targets),
            ))
            .child(marks::mark("today-plate"));

        let refreshing = self.env.stores.today.read(cx).refreshing;
        let mut body = col()
            .px(px(16.))
            .pt(px(if morning { 10. } else { 6. }))
            .pb(px(16.))
            .gap(px(if morning { 12. } else { 10. }))
            .children(pull_indicator(&l, self.pull, refreshing));
        if let Some(a) = &day.announcement {
            body = body.child(announcement(&l, &a.text, &today));
        }
        if let Some(at) = offline {
            body = body.child(banner(
                &l,
                "today-offline",
                BannerKind::Quiet,
                Ic::WifiOff,
                None,
                &format!(
                    "Нет связи — показываю сохранённое в {}. Фото уйдут сами.",
                    at.list()
                ),
                None,
            ));
        }
        if let Some(offer) = &carry {
            let change: Action = {
                let nav = nav.clone();
                Rc::new(move |_, cx| nav.update(cx, |n, cx| n.select(Tab::Bank, cx)))
            };
            body = body.child(carry_card(
                &l,
                offer,
                carry_days,
                today_date,
                &self.env.stores.carry,
                change,
            ));
        }
        body = body.child(
            row()
                .justify_center()
                .pt(px(if morning { 4. } else { 16. }))
                .child(plate_el),
        );
        if let Some(f) = &day.formula {
            if morning && f.is_plain() {
                body = body.child(
                    text(
                        &l,
                        CAPTION,
                        p.ink3,
                        format!("норма {} · банк пока пуст", fmt::int(f.base)),
                    )
                    .w_full()
                    .text_center(),
                );
            } else {
                let nav = nav.clone();
                body = body.child(
                    div()
                        .id("today-formula")
                        .relative()
                        .cursor_pointer()
                        .role(Role::Link)
                        .aria_label(f.a11y())
                        .child(formula_line(&l, f))
                        .child(marks::mark("today-formula"))
                        .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.select(Tab::Bank, cx))),
                );
            }
        }
        for d in drafts.iter().take(3) {
            let (today_c, nav_c, nav_row) = (today.clone(), nav.clone(), nav.clone());
            let id = d.id;
            let name = format!("today-draft-{id}");
            body = body.child(
                day_draft_row(
                    &l,
                    d,
                    move |_, _, cx| {
                        cx.stop_propagation();
                        today_c.update(cx, |s, cx| s.confirm_draft(id, cx))
                    },
                    move |_, _, cx| {
                        cx.stop_propagation();
                        nav_c.update(cx, |n, cx| n.push(Route::Draft { id }, cx))
                    },
                )
                .relative()
                .cursor_pointer()
                .child(marks::mark(name))
                .on_click(move |_, _, cx| {
                    nav_row.update(cx, |n, cx| n.push(Route::Draft { id }, cx))
                }),
            );
        }
        let more = drafts.len().saturating_sub(3) + day.more_drafts;
        if more > 0 {
            let nav = nav.clone();
            body = body.child(
                row()
                    .id("today-more-drafts")
                    .relative()
                    .justify_center()
                    .gap(px(4.))
                    .min_h(px(44.))
                    .cursor_pointer()
                    .role(Role::Link)
                    .child(text(
                        &l,
                        LABEL,
                        p.accent_ink,
                        format!("ещё {more} в «Нашлось»"),
                    ))
                    .child(icon(Ic::ChevronRight, 16., p.accent_ink))
                    .child(marks::mark("today-more-drafts"))
                    .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.select(Tab::Inbox, cx))),
            );
        }
        if day.meals.is_empty() {
            body = body.child(first_meal_card(&l, &day, &nav));
        } else if !day.macros.is_empty() {
            // Without a norm there is nothing to measure the macros against: no meters.
            body = body.child(macro_card(&l, &day.macros));
        }
        if !morning {
            let water = {
                let (today, nav) = (today.clone(), nav.clone());
                water_card(&l, day.water, move |_, _, cx| {
                    cx.stop_propagation();
                    today.update(cx, |s, cx| s.add_water(250, cx))
                })
                .relative()
                .cursor_pointer()
                .role(Role::Group)
                .aria_label("Вода, открыть")
                .child(marks::mark("today-water"))
                .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::Water, cx)))
            };
            let movement = day
                .movement
                .as_ref()
                .map(|m| movement_card(&l, m).into_any_element());
            let pair: Vec<AnyElement> = std::iter::once(water.into_any_element())
                .chain(movement)
                .collect();
            body = body.child(if l.large_text() {
                col().gap(px(10.)).children(pair)
            } else {
                row().items_stretch().gap(px(10.)).children(pair)
            });
        }
        if !day.meals.is_empty() {
            let nav_h = nav.clone();
            body = body.child(
                row()
                    .justify_between()
                    .mt(px(4.))
                    .child(text(&l, H3, p.ink, "Съедено"))
                    .child(
                        div()
                            .id("today-history")
                            .relative()
                            .flex()
                            .items_center()
                            .py(px(13.))
                            .my(px(-13.))
                            .px(px(8.))
                            .mx(px(-8.))
                            .cursor_pointer()
                            .role(Role::Link)
                            .child(text(&l, LABEL, p.accent_ink, "История"))
                            .child(marks::mark("today-history"))
                            .on_click(move |_, _, cx| {
                                nav_h.update(cx, |n, cx| n.push(Route::History, cx))
                            }),
                    ),
            );
            let n = day.meals.len();
            body = body.child(
                col().children(
                    day.meals
                        .iter()
                        .enumerate()
                        .map(|(i, m)| meal_row(&l, m, i + 1 == n, &nav, "today")),
                ),
            );
        }

        col()
            .size_full()
            .bg(p.bg)
            .child(header(
                &l,
                "Сегодня",
                Some(date.into_any_element()),
                Some(ava.into_any_element()),
            ))
            .child(
                div()
                    .id("today-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| this.on_scroll(ev, cx)))
                    .child(body),
            )
    }
}
