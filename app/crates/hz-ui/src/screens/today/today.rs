//! S17 · Сегодня — `/today` (tab 1), and S18, its morning while yesterday can be carried. DESIGN.md §9.13–§9.17
//! and §10.
//!
//! Header «Сегодня» with the date (→ history) and the avatar (→ settings); the news and the offline banner; in the
//! morning the carry card (S18); the plate with a segment per meal (a tap shows it in the middle), the formula line
//! (→ bank); the day's open drafts, two at most: «✓» sends the photo to its segment and the row says «Записано ·
//! Отменить»; the macros, the water strip (→ S31), movement from Health; «Съедено» with the meals of the day; «Что
//! приготовить на 905 ккал? ›» (→ S41) while a meal's worth is left. Nothing eaten yet: «Завтрак ещё впереди».
//!
//! Under the day, the same scroll goes on into the days before it ([`super::feed`], S17b–S17d): yesterday, the
//! day before and so on, a page more each time the end comes near.

use std::{rc::Rc, time::Instant};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, ClickEvent, Context, Div, ElementId, Entity,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, ScrollEvent,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};

use super::{carry::carry_card, feed::feed};
use crate::components::chrome::fade_under;
use crate::{
    components::{
        Action,
        button::icon_button,
        chrome::{avatar, header, header_sub},
        col,
        draft::DayDraftRow,
        meal_plate,
        meters::{WaterStrip, macro_row, movement_row},
        plate::{PlateView, today_size},
        pull::{Pull, Pulled},
        row,
        surface::{BannerKind, banner, card},
        text,
    },
    design::{
        BODY_M, CAPTION, CAPTION_M, COLUMN_W, DISH, FLY, H2, LABEL, LEAVE, Look, NARROW, NUM_S,
        look,
    },
    fmt::{self, NBSP},
    icons::{Ic, icon},
    marks,
    model::{
        MealType,
        day::{DayDraft, Formula, Key, MealRow, Pick, Plate, Slice, Today},
    },
    motion::{self, Flight, Landing},
    photo::PhotoTile,
    screens::history::store::FeedJump,
    shell::{
        Env,
        nav::{Nav, Navigated},
        routes::{Route, Sheet, Tab, TargetsStep},
    },
    stores::{InboxBanner, RowState},
};

/// How far the list must be pulled down at its top to refresh, and how far the indicator follows the finger.
/// Draft rows on the day; the rest is «ещё N ›».
const DRAFT_ROWS: usize = 2;
/// Older days are asked for once the end of the feed is this close below the screen.
const FEED_AHEAD: f32 = 900.;

pub struct TodayScreen {
    env: Env,
    scroll: ScrollHandle,
    pull: Pull,
    /// What the middle of the plate shows instead of the day.
    picked: Option<Pick>,
    date: jiff::civil::Date,
    /// The confirmed drafts whose photos are on their way to the plate, by flight. The store counts them already: only
    /// the plate waits, and never longer than a flight takes.
    flying: Vec<(u64, i64, Instant)>,
    flights: u64,
    _subs: Vec<Subscription>,
}

impl TodayScreen {
    pub fn new(env: Env, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let s = &env.stores;
        let date = s.inbox.read(cx).today;
        let subs = vec![
            cx.observe(&s.today, |_, _, cx| cx.notify()),
            // Back on «Сегодня», or back in the app: the plate says the day again, not what was picked before.
            cx.subscribe(&env.nav, |this: &mut Self, _, _: &Navigated, cx| {
                this.picked = None;
                cx.notify();
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.picked = None;
                    cx.notify();
                }
            }),
            cx.observe(&s.session, |_, _, cx| cx.notify()),
            cx.observe(&s.carry, |_, _, cx| cx.notify()),
            // «Что приготовить» follows the AI consent.
            cx.observe(&s.account, |_, _, cx| cx.notify()),
            // A meal of a past day in its undo window of «Удалить приём» leaves the feed at once.
            cx.observe(&s.meals, |_, _, cx| cx.notify()),
            // The offline banner follows the inbox's connection state.
            cx.observe(&s.inbox, |this: &mut Self, inbox, cx| {
                let now = inbox.read(cx).today;
                if this.date != now {
                    (this.date, this.picked) = (now, None);
                }
                cx.notify()
            }),
            cx.observe(&s.containers, |_, _, cx| cx.notify()),
            // The feed of the days before; a new day ([`HistoryStore::reset`]) asks for them again.
            cx.observe(&s.history, |_, history, cx| {
                history.update(cx, |h, cx| h.feed_ensure(cx));
                cx.notify()
            }),
        ];
        s.history.update(cx, |h, cx| h.feed_ensure(cx));
        Self {
            env,
            scroll: ScrollHandle::new(),
            pull: Pull::default(),
            picked: None,
            date,
            flying: vec![],
            flights: 0,
            _subs: subs,
        }
    }

    /// «✓ ≈ 290»: the draft counts from now on (the store), its photo flies to its segment, and the plate follows as
    /// it lands. An undo on the way just takes it off the store: nothing is left to land on.
    fn confirm(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let photo = self
            .env
            .stores
            .today
            .read(cx)
            .day
            .drafts
            .iter()
            .find(|d| d.id == id)
            .and_then(|d| d.photo.clone());
        self.picked = None;
        self.env
            .stores
            .today
            .update(cx, |s, cx| s.confirm_draft(id, cx));
        crate::platform::haptic(cx, hz_core::platform::Haptic::Light);
        let (Some(photo), Some(from), false) = (
            photo,
            marks::bounds(&format!("today-draft-{id}-photo")),
            look(cx).reduce_motion,
        ) else {
            return;
        };
        let seat = format!("plate-seat-{id}");
        let Some(to) = marks::bounds(&seat) else {
            return;
        };
        self.flights += 1;
        let flight = self.flights;
        self.flying.push((flight, id, Instant::now()));
        let this = cx.entity().downgrade();
        motion::fly(
            Flight {
                photo,
                from,
                to: Landing::Mark(seat.into()),
                radius: (from.size.width.as_f32() / 2., to.size.width.as_f32() / 2.),
            },
            move |_, cx| {
                let _ = this.update(cx, |s, cx| {
                    s.flying.retain(|f| f.0 != flight);
                    cx.notify();
                });
            },
            window,
            cx,
        );
        cx.notify();
    }

    fn undo(&mut self, id: i64, cx: &mut Context<Self>) {
        self.flying.retain(|f| f.1 != id);
        self.picked = None;
        let s = &self.env.stores;
        if s.today.read(cx).held_elsewhere(id) {
            // Decided on its own screen (S16): its window is the one of «Нашлось».
            s.inbox.update(cx, |i, cx| i.release(id, cx));
        } else {
            s.today.update(cx, |s, cx| s.undo_draft(id, cx));
        }
        cx.notify();
    }

    /// The plate and its slices as drawn: the store's numbers, less what is still in the air.
    fn plate_now(&mut self, cx: &App) -> (Plate, Vec<Slice>) {
        // A landing that never comes (no frames while the app was away) holds nothing back.
        self.flying.retain(|f| f.2.elapsed() < FLY * 2);
        let store = self.env.stores.today.read(cx);
        let logged = store.logged();
        plate_and_slices(
            store.plate(),
            &store.day.meals,
            |meal| store.seat(meal),
            &logged,
            &store.visible_drafts(),
            |id| self.flying.iter().any(|f| f.1 == id),
        )
    }

    /// The first past day's top at 85 % of the screen: the end of today's block (the last meals, «Что приготовить»)
    /// above it.
    fn today_end_into_view(&self) {
        let (Some(feed), vp) = (self.scroll.bounds_for_item(1), self.scroll.bounds()) else {
            return;
        };
        let off = self.scroll.offset().y.as_f32();
        let below = (feed.top() - vp.top()).as_f32() - vp.size.height.as_f32() * 0.85;
        let max = self.scroll.max_offset().y.as_f32();
        let y = (off - below).clamp(-max, 0.);
        self.scroll.set_offset(gpui::point(px(0.), px(y)));
    }

    /// The end of the feed is near the bottom of the screen (or the feed is shorter than it): a page of older
    /// days, when every day shown is in and there are more.
    fn feed_near_end(&self, cx: &mut Context<Self>) {
        // Not laid out yet: nothing is known about the end.
        if self.scroll.bounds().size.height.as_f32() <= 0. {
            return;
        }
        let below = self.scroll.max_offset().y.as_f32() + self.scroll.offset().y.as_f32();
        if below > FEED_AHEAD {
            return;
        }
        let history = self.env.stores.history.clone();
        if history.read(cx).feed_can_grow() {
            cx.defer(move |cx| history.update(cx, |h, cx| h.feed_more(cx)));
        }
    }

    /// Pull to refresh (§10 S17): it asks for the day (`LoadToday`) and the feed's days again.
    fn on_scroll(&mut self, ev: &ScrollEvent, cx: &mut Context<Self>) {
        self.feed_near_end(cx);
        let pulled = self
            .pull
            .on_scroll(ev, self.scroll.offset().y.as_f32() >= -0.5);
        if pulled != Pulled::Nothing {
            cx.notify();
        }
        if pulled == Pulled::Refresh {
            let s = &self.env.stores;
            s.today.update(cx, |t, cx| t.refresh(cx));
            s.history.update(cx, |h, cx| h.refresh_feed(cx));
        }
    }
}

/// The meals in time order (the confirmed drafts among them), then the drafts that wait or are still in the air; the
/// plate without those in the air.
fn plate_and_slices(
    mut plate: Plate,
    meals: &[MealRow],
    seat: impl Fn(i64) -> Option<i64>,
    logged: &[DayDraft],
    waiting: &[DayDraft],
    flying: impl Fn(i64) -> bool,
) -> (Plate, Vec<Slice>) {
    let (air, landed): (Vec<_>, Vec<_>) = logged.iter().partition(|d| flying(d.id));
    plate.eaten -= air.iter().map(|d| d.kcal).sum::<i64>();
    let mut eaten: Vec<_> = meals
        .iter()
        .map(|m| {
            let mut s = Slice::meal(m);
            if let Some(draft) = seat(m.id) {
                s.key = Key::Draft(draft);
            }
            (m.at, s)
        })
        .chain(landed.iter().map(|d| (d.at, Slice::logged(d))))
        .collect();
    eaten.sort_by_key(|e| e.0);
    let mut drafts: Vec<&DayDraft> = waiting.iter().chain(air).collect();
    drafts.sort_by_key(|d| (d.at, d.id));
    let slices = eaten
        .into_iter()
        .map(|e| e.1)
        .chain(drafts.into_iter().map(Slice::draft))
        .collect();
    (plate, slices)
}

/// «2 100 − 200 банк + 72 прогулка = 1 972 ›»; without bank «норма 2 100 · банк пуст». Each part stays whole and the
/// line wraps between them (a second credit, a large text size, a narrow phone); «= 1 972 ›» goes together.
fn formula_line(l: &Look, f: &Formula) -> Div {
    let p = l.p;
    let seg = |s: String, c, medium: bool| {
        let role = if medium { CAPTION_M } else { CAPTION }.sized(14., 20.);
        text(l, role, c, s).flex_none().whitespace_nowrap()
    };
    let mut r = row()
        .flex_wrap()
        .justify_center()
        .gap_x(px(5.))
        .gap_y(px(2.))
        .text_color(p.ink2);
    if f.is_plain() {
        r = r.child(
            row()
                .flex_none()
                .gap(px(4.))
                .child(seg(
                    {
                        let base = fmt::int(f.base);
                        tf!("норма {base} · банк пуст", "target {base} · bank empty")
                    },
                    p.ink2,
                    false,
                ))
                .child(icon(Ic::ChevronRight, 16., p.ink3)),
        );
    } else {
        r = r.child(seg(fmt::int(f.base), p.ink2, false));
        if f.bank_cut > 0 {
            r = r.child(seg(
                {
                    let (minus, cut) = (fmt::MINUS, fmt::int(f.bank_cut));
                    tf!(
                        "{minus}{NBSP}{cut}{NBSP}банк",
                        "{minus}{NBSP}{cut}{NBSP}bank"
                    )
                },
                p.ink,
                true,
            ));
        } else if f.bank_cut < 0 {
            r = r.child(seg(
                {
                    let back = fmt::int(-f.bank_cut);
                    tf!("+{NBSP}{back}{NBSP}банк", "+{NBSP}{back}{NBSP}bank")
                },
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
                .child(seg(format!("={NBSP}{}", fmt::int(f.result)), p.ink2, false))
                .child(icon(Ic::ChevronRight, 16., p.ink3)),
        );
    }
    r
}

/// A meal of the day: the round photo, the name, «08:40, завтрак», the kcal (→ S21). `screen` prefixes the e2e mark
/// («today-meal-3», «day-meal-201»). It lies straight on the table; the photo's rim stands at the row's left edge.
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
        .gap(px(16.))
        .pl(px(5.))
        .py(px(11.))
        .when(!last, |d| d.border_b_1().border_color(p.line))
        .cursor_pointer()
        .active(|s| s.opacity(0.7))
        .role(Role::Button)
        .aria_label(format!(
            "{}, {}, {}",
            m.title,
            m.sub(),
            fmt::kcal(m.kcal as f64)
        ))
        .child(match m.photo.clone() {
            Some(key) => PhotoTile::round(key, 46.).into_any_element(),
            None => meal_plate(l, 46.),
        })
        .child(
            col()
                .flex_1()
                .min_w_0()
                .child(
                    text(l, DISH, p.ink, m.title.clone())
                        .line_clamp(2)
                        .text_ellipsis(),
                )
                .child(text(l, CAPTION, p.ink3, m.sub())),
        )
        .child(text(l, NUM_S, p.ink, fmt::int(m.kcal)).flex_none())
        .child(marks::mark(name))
        .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::Meal { id }, cx)))
}

/// What «Что приготовить» would cook for: the kcal left of today's norm, when there is a norm, a meal's worth (≥ 300)
/// is left and the person agreed to the AI.
pub fn recipe_room(plate: Plate, ai_consent: bool) -> Option<i64> {
    let left = plate.effective - plate.eaten;
    (ai_consent && plate.base > 0 && left >= RECIPE_MIN_KCAL).then_some(left)
}

/// Below this, «Что приготовить» is not offered on S17 (DESIGN.md S17: «when ≥ 300 kcal left»).
pub const RECIPE_MIN_KCAL: i64 = 300;

/// «Что приготовить на 905 ккал? ›» (→ S41).
fn recipe_row(l: &Look, left: i64, nav: &Entity<Nav>) -> gpui::Stateful<Div> {
    let p = l.p;
    let nav = nav.clone();
    let label = {
        let kcal = fmt::kcal(left as f64);
        tf!("Что приготовить на {kcal}?", "What to cook for {kcal}?")
    };
    card(l)
        .id("today-recipe")
        .relative()
        .min_h(px(52.))
        .px(px(16.))
        .py(px(10.))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.))
        .cursor_pointer()
        .role(Role::Link)
        .aria_label(label.clone())
        .child(icon(Ic::ChefHat, 20., p.accent_ink))
        .child(text(l, BODY_M, p.ink, label).flex_1())
        .child(icon(Ic::ChevronRight, 18., p.ink3))
        .child(marks::mark("today-recipe"))
        .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::Recipe, cx)))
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
                .child(text(
                    l,
                    BODY_M,
                    p.ink,
                    tf!("{meal} ещё впереди", "{meal} is still ahead"),
                )),
        )
        .child(text(
            l,
            CAPTION,
            p.ink2,
            t!(
                "Сфотографируй тарелку — остальное посчитаю сам. Фото из галереи найдутся и без тебя.",
                "Snap your plate — I'll count the rest. I'll find food photos in your gallery myself."
            ),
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
        Some(t!("Новости", "News")),
        text_s,
        None,
    )
    .child(
        icon_button(
            l,
            "today-announcement-close",
            Ic::X,
            false,
            t!("Закрыть новость", "Dismiss news"),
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look(cx);
        let p = l.p;
        let day = self.env.stores.today.read(cx).day.clone();
        let rows = self.env.stores.today.read(cx).rows();
        let (plate, slices) = self.plate_now(cx);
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
        let morning = carry.is_some() && plate.eaten == 0 && rows.is_empty();

        // The date line is 20 tall: it gets a 44 hit area that takes no room.
        let date = {
            let nav = nav.clone();
            div()
                .id("today-date")
                .relative()
                .py(px(12.))
                .my(px(-12.))
                .cursor_pointer()
                .role(Role::Link)
                .aria_label({
                    let date = &day.date_label;
                    tf!("{date}, история", "{date}, history")
                })
                .child(header_sub(&l, day.date_label.clone()))
                .child(marks::mark("today-date"))
                .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::History, cx)))
        };
        let ava = {
            let nav = nav.clone();
            div()
                .id("today-avatar")
                .relative()
                .cursor_pointer()
                .role(Role::Button)
                .aria_label(t!("Настройки", "Settings"))
                .child(avatar(&l, &letter, 44.))
                .child(marks::mark("today-avatar"))
                .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::Settings, cx)))
        };

        let credits: Vec<(String, i64)> = day
            .formula
            .as_ref()
            .map(|f| f.credits.clone())
            .unwrap_or_default();
        let vw = f32::from(window.viewport_size().width);
        let width = if vw < NARROW { vw } else { vw.min(COLUMN_W) };
        let size = today_size(width, l.text_scale, morning);
        let set_targets = {
            let nav = nav.clone();
            Box::new(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                nav.update(cx, |n, cx| n.push(Route::Targets(TargetsStep::About), cx))
            })
        };
        let (this, nav_open) = (cx.entity().downgrade(), nav.clone());
        let opens: Vec<(Key, Option<Key>)> = slices.iter().map(|s| (s.key, s.open)).collect();
        let plate_el = div()
            .relative()
            .child(
                PlateView::new("today-plate", plate, size, plate.a11y_value(&credits))
                    .slices(slices)
                    .picks(
                        self.picked,
                        move |pick, _, cx| {
                            let _ = this.update(cx, |s, cx| {
                                s.picked = pick;
                                cx.notify();
                            });
                        },
                        move |pick, _, cx| {
                            nav_open.update(cx, |n, cx| match pick {
                                Pick::Bank => n.select(Tab::Bank, cx),
                                Pick::Slice(k) => {
                                    match opens.iter().find(|o| o.0 == k).and_then(|o| o.1) {
                                        Some(Key::Meal(id)) => n.push(Route::Meal { id }, cx),
                                        Some(Key::Draft(id)) => n.push(Route::Draft { id }, cx),
                                        None => {}
                                    }
                                }
                            })
                        },
                    )
                    .set_targets(set_targets),
            )
            .child(marks::mark("today-plate"));

        // Cards stand 16 from the sides, words and rows 20.
        let wide = |top: f32| div().px(px(16.)).pt(px(top));
        let inner = |top: f32| div().px(px(20.)).pt(px(top));
        let refreshing = self.env.stores.today.read(cx).refreshing;
        let mut body = col().pt(px(4.)).pb(px(20.)).children(self.pull.view(
            &l,
            "today-pull",
            refreshing,
            t!("Обновляю день", "Refreshing the day"),
        ));
        if let Some(a) = &day.announcement {
            body = body.child(wide(4.).child(announcement(&l, &a.text, &today)));
        }
        if let Some(at) = offline {
            body = body.child(wide(8.).child(banner(
                &l,
                "today-offline",
                BannerKind::Quiet,
                Ic::WifiOff,
                None,
                &{
                    let at = at.list();
                    tf!(
                        "Нет связи — показываю сохранённое в {at}. Фото уйдут сами.",
                        "Offline — showing what was saved at {at}. Photos will upload once you're back online."
                    )
                },
                None,
            )));
        }
        if let Some(offer) = &carry {
            let change: Action = {
                let nav = nav.clone();
                Rc::new(move |_, cx| nav.update(cx, |n, cx| n.select(Tab::Bank, cx)))
            };
            body = body.child(wide(8.).child(carry_card(
                &l,
                offer,
                carry_days,
                today_date,
                &self.env.stores.carry,
                change,
            )));
        }
        body = body.child(
            row()
                .justify_center()
                .pt(px(if morning { 16. } else { 2. }))
                .child(plate_el),
        );
        if let Some(f) = &day.formula {
            let line = if morning && f.is_plain() {
                text(&l, CAPTION, p.ink3, {
                    let base = fmt::int(f.base);
                    tf!(
                        "норма {base} · банк пока пуст",
                        "target {base} · bank still empty"
                    )
                })
                .w_full()
                .text_center()
                .into_any_element()
            } else {
                let nav = nav.clone();
                div()
                    .id("today-formula")
                    .relative()
                    // The line is 20 tall, its hit area 44.
                    .py(px(12.))
                    .my(px(-12.))
                    .cursor_pointer()
                    .role(Role::Link)
                    .aria_label(f.a11y())
                    .child(formula_line(&l, f))
                    .child(marks::mark("today-formula"))
                    .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.select(Tab::Bank, cx)))
                    .into_any_element()
            };
            body = body.child(inner(12.).child(line));
        }

        // The drafts: at most two rows (a confirmed one keeps its place until it is gone), the rest in «Нашлось».
        let waiting = rows.iter().filter(|r| r.1 == RowState::Waiting).count();
        let mut shown = 0;
        for (d, state) in rows.into_iter().take(DRAFT_ROWS) {
            shown += (state == RowState::Waiting) as usize;
            let id = d.id;
            let nav = nav.clone();
            let (yes, no) = (cx.entity().downgrade(), cx.entity().downgrade());
            let el = DayDraftRow::new(d, state != RowState::Waiting)
                .on_confirm(move |w, cx| {
                    let _ = yes.update(cx, |s, cx| s.confirm(id, w, cx));
                })
                .on_undo(move |_, cx| {
                    let _ = no.update(cx, |s, cx| s.undo(id, cx));
                })
                .on_open(move |_, cx| nav.update(cx, |n, cx| n.push(Route::Draft { id }, cx)));
            let el = wide(8.).child(el);
            body = body.child(if state == RowState::Leaving {
                // It closes from its own height, so what is under it slides up.
                let h = marks::bounds(&format!("today-draft-{id}"))
                    .map_or(80., |b| b.size.height.as_f32() + 8.);
                div()
                    .overflow_hidden()
                    .child(el)
                    .with_animation(
                        ElementId::Name(format!("today-draft-{id}-leave").into()),
                        Animation::new(LEAVE).with_easing(motion::ease_out),
                        move |d, t| d.h(px(h * (1. - t))).opacity(1. - t),
                    )
                    .into_any_element()
            } else {
                el.into_any_element()
            });
        }
        let more = waiting - shown + day.more_drafts;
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
                        tf!("ещё {more} в «Нашлось»", "{more} more in Found"),
                    ))
                    .child(icon(Ic::ChevronRight, 16., p.accent_ink))
                    .child(marks::mark("today-more-drafts"))
                    .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.select(Tab::Inbox, cx))),
            );
        }
        if plate.eaten == 0 && day.meals.is_empty() {
            body = body.child(wide(12.).child(first_meal_card(&l, &day, &nav)));
        } else if !day.macros.is_empty() {
            // Without a norm there is nothing to measure the macros against: no meters.
            let macros = self.env.stores.today.read(cx).macros();
            body = body.child(inner(12.).child(macro_row(&l, &macros)));
        }
        if !morning {
            // The default container's «750» when the person has one (ADR-0005 §6.5), else «250».
            let default = self.env.stores.containers.read(cx).default_container();
            let (today, nav) = (today.clone(), nav.clone());
            let containers = self.env.stores.containers.clone();
            let add_ml = default.as_ref().map(|c| c.pour(1.)).unwrap_or(250) as i64;
            let ml = fmt::ml(add_ml);
            let said = match &default {
                Some(c) => tf!("Добавить {ml}, {}", "Add {ml}, {}", c.name),
                None => tf!("Добавить {ml} воды", "Add {ml} of water"),
            };
            let strip = WaterStrip::new(day.water, add_ml, said, move |_, _, cx| {
                cx.stop_propagation();
                match &default {
                    Some(c) => containers.update(cx, |s, cx| s.pour(c, 1., cx)),
                    None => today.update(cx, |s, cx| s.add_water(250, cx)),
                }
            });
            body = body.child(
                wide(12.).child(
                    div()
                        .id("today-water")
                        .relative()
                        .cursor_pointer()
                        .role(Role::Group)
                        .aria_label(t!("Вода, открыть", "Water, open"))
                        .child(strip)
                        .child(marks::mark("today-water"))
                        .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::Water, cx))),
                ),
            );
            if let Some(m) = &day.movement {
                body = body.child(inner(8.).child(movement_row(&l, m)));
            }
        }
        if !day.meals.is_empty() {
            let nav_h = nav.clone();
            let n = day.meals.len();
            body = body.child(
                inner(14.).child(
                    row()
                        .gap(px(10.))
                        .child(
                            row()
                                .flex_1()
                                .min_w_0()
                                .items_baseline()
                                .gap(px(10.))
                                .child(text(&l, H2, p.ink, t!("Съедено", "Eaten")).flex_none())
                                .child(text(
                                    &l,
                                    CAPTION,
                                    p.ink3,
                                    fmt::count(n as i64, fmt::words::MEALS),
                                )),
                        )
                        .child(
                            div()
                                .id("today-history")
                                .relative()
                                .flex_none()
                                .py(px(13.))
                                .my(px(-13.))
                                .px(px(8.))
                                .mx(px(-8.))
                                .cursor_pointer()
                                .role(Role::Link)
                                .child(text(&l, LABEL, p.accent_ink, t!("История", "History")))
                                .child(marks::mark("today-history"))
                                .on_click(move |_, _, cx| {
                                    nav_h.update(cx, |n, cx| n.push(Route::History, cx))
                                }),
                        ),
                ),
            );
            body = body.child(
                inner(2.).child(
                    col().children(
                        day.meals
                            .iter()
                            .enumerate()
                            .map(|(i, m)| meal_row(&l, m, i + 1 == n, &nav, "today")),
                    ),
                ),
            );
        }
        // S17's last row: «Что приготовить на 905 ккал? ›» (RecipeService, the bot's 🍳 Рецепт) while a meal's
        // worth is left and the AI may be asked.
        let consent = self.env.stores.account.read(cx).me.ai_consent;
        if let Some(left) = recipe_room(plate, consent).filter(|_| !morning) {
            body = body.child(wide(6.).child(recipe_row(&l, left, &nav)));
        }

        // The feed of the days before, each entry its own child of the scroll (the gallery scrolls to them).
        let held = self.env.stores.meals.read(cx).held_deletions();
        let past = feed(&l, &self.env, self.env.stores.history.read(cx), &held);
        // The end of today is placed by the laid-out bounds: it waits for a frame that has them.
        let laid_out = self.scroll.bounds_for_item(1).is_some();
        match self
            .env
            .stores
            .history
            .update(cx, |h, _| match h.feed_jump {
                Some(FeedJump::TodayEnd) if !laid_out => None,
                _ => h.feed_jump.take(),
            }) {
            Some(FeedJump::Top) => self.scroll.set_offset(gpui::point(px(0.), px(0.))),
            Some(FeedJump::Feed) => self.scroll.scroll_to_top_of_item(1),
            Some(FeedJump::Bottom) => self.scroll.scroll_to_bottom(),
            Some(FeedJump::TodayEnd) => self.today_end_into_view(),
            None => {}
        }
        self.feed_near_end(cx);

        col()
            .size_full()
            .bg(p.bg)
            .child(header(
                &l,
                t!("Сегодня", "Today"),
                Some(date.into_any_element()),
                Some(ava.into_any_element()),
            ))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("today-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .on_scroll(
                                cx.listener(|this, ev: &ScrollEvent, _, cx| this.on_scroll(ev, cx)),
                            )
                            .child(body)
                            .children(past),
                    )
                    .child(fade_under(p.bg, &self.scroll)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::day::{Plate, SliceKind};

    #[test]
    fn what_to_cook_is_offered_while_a_meal_is_left() {
        let mut d = crate::mock::today();
        assert_eq!(recipe_room(d.plate, true), Some(905));
        assert_eq!(recipe_room(d.plate, false), None, "no AI consent");
        d.plate = Plate {
            base: 2100,
            effective: 1972,
            eaten: 1700,
        };
        assert_eq!(
            recipe_room(d.plate, true),
            None,
            "272 left: less than a meal"
        );
        d.plate.eaten = 1672;
        assert_eq!(recipe_room(d.plate, true), Some(300));
        d.plate = Plate {
            base: 0,
            effective: 0,
            eaten: 0,
        };
        assert_eq!(recipe_room(d.plate, true), None, "no norm");
    }

    #[test]
    fn the_plate_waits_for_the_photo_and_keeps_the_time_order() {
        let day = crate::mock::today();
        let draft = day.drafts[0].clone();
        let id = draft.id;
        let counted = Plate {
            eaten: day.plate.eaten + draft.kcal,
            ..day.plate
        };
        let kinds = |s: &[Slice]| s.iter().map(|s| (s.key, s.kind)).collect::<Vec<_>>();
        let logged = std::slice::from_ref(&draft);

        // In the air: the old number, still a draft.
        let (p, s) = plate_and_slices(counted, &day.meals, |_| None, logged, &[], |_| true);
        assert_eq!(p.eaten, day.plate.eaten);
        assert_eq!(kinds(&s)[3], (Key::Draft(id), SliceKind::Draft));

        // Landed: a meal under the same key, so that its segment only changes colour.
        let (p, s) = plate_and_slices(counted, &day.meals, |_| None, logged, &[], |_| false);
        assert_eq!(p.eaten, counted.eaten);
        assert_eq!(kinds(&s)[3], (Key::Draft(id), SliceKind::Meal));

        // Answered: the real meal sits in the draft's seat.
        let mut meals = day.meals.clone();
        meals.push(MealRow {
            id: 900,
            title: draft.title.clone(),
            at: draft.at,
            meal: draft.meal,
            kcal: draft.kcal,
            photo: draft.photo.clone(),
        });
        let seat = |m: i64| (m == 900).then_some(id);
        let (p, s) = plate_and_slices(counted, &meals, seat, &[], &[], |_| false);
        assert_eq!(p.eaten, counted.eaten);
        assert_eq!(s.len(), 4);
        assert_eq!(kinds(&s)[3], (Key::Draft(id), SliceKind::Meal));
        assert_eq!(s[3].open, Some(Key::Meal(900)));
    }
}
