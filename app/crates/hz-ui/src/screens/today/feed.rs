//! The day feed under «Сегодня» (S17b–S17d): after today's block, each finished day, newest
//! first — «Вчера, 26 декабря», «1 850 из 2 100 ккал · вода 1,9 л», the verdict, the meals with their photos
//! (tap → S21, the header → S24). Days without entries fold into one quiet line. Older days come a page at a time
//! ([`FEED_PAGE`](crate::screens::history::store::FEED_PAGE)) when the end of the scroll comes near; the feed ends
//! after a year without entries («До 20 ноября — год без записей»), with «Вся история» for anything older.
//!
//! The days are the history cache's ([`HistoryStore`]): `ListDays` summaries and `GetDay` of each day shown.

use gpui::{
    AnyElement, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use jiff::civil::Date;

use super::today::meal_row;
use crate::components::meters::verdict;
use crate::{
    components::{
        col, line, pulse, row, spinner,
        surface::{load_error, skeleton_line},
        text,
    },
    design::{CAPTION, H2, LABEL, Look},
    fmt,
    icons::{Ic, icon},
    marks,
    model::day::MealRow,
    screens::history::{
        model::{DaySummary, range_label, water_amount},
        store::{FeedStart, HistoryStore},
    },
    shell::{Env, routes::Route},
    stores::LoadError,
};

/// One entry of the feed.
#[derive(Clone, Debug, PartialEq)]
pub enum FeedItem {
    /// A finished day with entries.
    Day(Date),
    /// Days without entries in a row, `newest` down to `oldest`.
    Empty { newest: Date, oldest: Date },
    /// Older days are on their way (or will be asked for once the row comes near).
    Loading,
    /// The summaries did not come: why, with «Повторить».
    Failed(LoadError),
    /// The diary begins here (`At` its first day) or has nothing before today (`Nothing`).
    Start(FeedStart),
}

/// What the feed shows, from yesterday down: the days known so far, then the loading row, the error or the start.
/// `held` are the meals in their undo window of «Удалить приём»: they are gone from the feed at once, as from
/// today's list, and a day of nothing else folds into the quiet line.
pub fn items(h: &HistoryStore, held: &[i64]) -> Vec<FeedItem> {
    build(
        h.today,
        h.feed_floor(),
        h.feed_start(),
        h.failure().cloned(),
        |d| h.is_known(d),
        |d| {
            h.summary(d).is_some_and(|s| s.entries > 0)
                && !h.detail(d).is_some_and(|day| {
                    !day.meals.is_empty() && day.meals.iter().all(|m| held.contains(&m.id))
                })
        },
    )
}

/// The summary of `date` without the meals in `held` (their kcal and their count), and the meals left.
fn without_held<'a>(
    s: &DaySummary,
    meals: &'a [MealRow],
    held: &[i64],
) -> (DaySummary, Vec<&'a MealRow>) {
    let mut s = s.clone();
    let mut left = vec![];
    for m in meals {
        if held.contains(&m.id) {
            s.eaten = (s.eaten - m.kcal).max(0);
            s.entries = s.entries.saturating_sub(1);
        } else {
            left.push(m);
        }
    }
    (s, left)
}

fn build(
    today: Date,
    floor: Date,
    start: FeedStart,
    failure: Option<LoadError>,
    known: impl Fn(Date) -> bool,
    has_entries: impl Fn(Date) -> bool,
) -> Vec<FeedItem> {
    let mut out = vec![];
    let mut run: Option<(Date, Date)> = None;
    let mut complete = true;
    let mut d = match today.yesterday() {
        Ok(y) => y,
        Err(_) => return out,
    };
    while d >= floor {
        if !known(d) {
            complete = false;
            break;
        }
        if has_entries(d) {
            if let Some((newest, oldest)) = run.take() {
                out.push(FeedItem::Empty { newest, oldest });
            }
            out.push(FeedItem::Day(d));
        } else {
            run = Some((run.map_or(d, |r| r.0), d));
        }
        match d.yesterday() {
            Ok(y) => d = y,
            Err(_) => break,
        }
    }
    if let Some((newest, oldest)) = run {
        out.push(FeedItem::Empty { newest, oldest });
    }
    let at_start = match start {
        FeedStart::At(first) => floor <= first,
        FeedStart::Nothing => true,
        FeedStart::Unknown => false,
    };
    if complete && at_start {
        out.push(FeedItem::Start(start));
    } else if let Some(e) = failure {
        out.push(FeedItem::Failed(e));
    } else {
        out.push(FeedItem::Loading);
    }
    out
}

/// «Вчера, 26 декабря», «Четверг, 24 декабря» (the year when it is not this year's).
pub fn day_title(d: Date, today: Date) -> String {
    let date = fmt::date_long(d, today.year());
    if today.yesterday().ok() == Some(d) {
        tf!("Вчера, {date}", "Yesterday, {date}")
    } else {
        let wd = fmt::capitalize(fmt::weekday_full(d.weekday()));
        format!("{wd}, {date}")
    }
}

/// «1 850 из 2 100 ккал» (without a target: «1 850 ккал»).
fn kcal_line(s: &DaySummary) -> String {
    if s.target > 0 {
        let (eaten, target) = (fmt::int(s.eaten), fmt::kcal(s.target as f64));
        tf!("{eaten} из {target}", "{eaten} of {target}")
    } else {
        fmt::kcal(s.eaten as f64)
    }
}

fn open_day(
    env: &Env,
    date: Date,
) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static {
    let nav = env.nav.clone();
    move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::Day { date }, cx))
}

/// A finished day: the header (→ S24) with its numbers and verdict, then its meals (→ S21).
fn day_card(l: &Look, env: &Env, h: &HistoryStore, held: &[i64], date: Date) -> AnyElement {
    let p = l.p;
    let today = h.today;
    let Some(s) = h.summary(date) else {
        return div().into_any_element();
    };
    let (s, meals) = without_held(s, h.detail(date).map_or(&[][..], |d| &d.meals[..]), held);
    let title = day_title(date, today);
    let (word, light) = s.verdict(today);
    let kcal = kcal_line(&s);
    let mut facts = vec![kcal.clone()];
    if s.water_ml > 0 {
        let w = water_amount(s.water_ml);
        facts.push(tf!("вода {w}", "water {w}"));
    }
    if s.workouts > 0 {
        facts.push(fmt::count(s.workouts as i64, fmt::words::WORKOUTS));
    }
    let head_name = format!("feed-day-{date}");
    let header = row()
        .id(ElementId::Name(head_name.clone().into()))
        .relative()
        .items_start()
        .gap(px(8.))
        .cursor_pointer()
        .role(Role::Link)
        .aria_label(format!("{title}: {kcal}, {word}"))
        .child(
            col()
                .flex_1()
                .min_w_0()
                .child(text(l, H2, p.ink, title))
                .child(row().flex_wrap().gap_x(px(4.)).children(
                    facts.into_iter().enumerate().map(|(i, f)| {
                        let s = if i == 0 { f } else { format!("· {f}") };
                        text(l, CAPTION, p.ink2, s).flex_none().whitespace_nowrap()
                    }),
                )),
        )
        .child(
            row()
                .flex_none()
                .gap(px(2.))
                .pt(px(5.))
                .child(verdict(l, word, light))
                .child(icon(Ic::ChevronRight, 16., p.ink3)),
        )
        .child(marks::mark(head_name))
        .on_click(open_day(env, date));

    let mut c = col()
        .id(ElementId::Name(format!("feed-card-{date}").into()))
        .pt(px(8.))
        .gap(px(2.))
        .child(header);
    if h.detail(date).is_some() {
        let n = meals.len();
        c = c.child(
            col().children(
                meals
                    .into_iter()
                    .enumerate()
                    .map(|(i, m)| meal_row(l, m, i + 1 == n, &env.nav, "feed")),
            ),
        );
    } else if let Some(e) = h.day_failure(date) {
        let history = env.stores.history.clone();
        c = c.child(div().pb(px(10.)).child(load_error(
            l,
            &format!("feed-error-{date}"),
            e,
            Box::new(move |_, _, cx| history.update(cx, |h, cx| h.retry_day(date, cx))),
        )));
    } else {
        // The meals are on their way: as many skeleton rows as the summary counts (up to four).
        c = c.child(col().children((0..s.entries.clamp(1, 4)).map(|i| {
            row()
                .gap(px(12.))
                .py(px(6.5))
                .child(pulse(
                    l,
                    ElementId::Name(format!("feed-{date}-tile-{i}").into()),
                    div().size(px(55.)).rounded_full().bg(p.subtle),
                ))
                .child(
                    col()
                        .flex_1()
                        .gap(px(8.))
                        .child(skeleton_line(
                            l,
                            ElementId::Name(format!("feed-{date}-a-{i}").into()),
                            0.7,
                            12.,
                        ))
                        .child(skeleton_line(
                            l,
                            ElementId::Name(format!("feed-{date}-b-{i}").into()),
                            0.4,
                            12.,
                        )),
                )
        })));
    }
    c.into_any_element()
}

/// Days without entries: «Вчера · без записей», «21–23 декабря · без записей». A single day opens S24 (to add
/// something to it).
fn empty_row(l: &Look, env: &Env, today: Date, newest: Date, oldest: Date) -> AnyElement {
    let p = l.p;
    let what = if newest == oldest {
        day_title(newest, today)
    } else {
        fmt::capitalize(&range_label(oldest, newest, today))
    };
    let label = tf!("{what} · без записей", "{what} · no entries");
    let name = format!("feed-empty-{newest}");
    let r = row()
        .id(ElementId::Name(name.clone().into()))
        .relative()
        .min_h(px(44.))
        .gap(px(8.))
        .child(icon(Ic::Minus, 16., p.ink3))
        .child(text(l, CAPTION, p.ink3, label).flex_1().min_w_0())
        .child(marks::mark(name));
    if newest == oldest {
        r.cursor_pointer()
            .role(Role::Link)
            .child(icon(Ic::ChevronRight, 16., p.ink3))
            .on_click(open_day(env, newest))
            .into_any_element()
    } else {
        r.into_any_element()
    }
}

fn loading_row(l: &Look) -> AnyElement {
    let p = l.p;
    row()
        .id("feed-loading")
        .relative()
        .justify_center()
        .gap(px(8.))
        .min_h(px(56.))
        .role(Role::Status)
        .child(spinner(l, "feed-loading-spinner", 18., p.ink3))
        .child(text(
            l,
            CAPTION,
            p.ink3,
            t!("Загружаю прошлые дни", "Loading earlier days"),
        ))
        .child(marks::mark("feed-loading"))
        .into_any_element()
}

/// The end: where the feed stops, and «Вся история ›». `At` is only inferred from a year without entries before
/// that day (an imported Telegram diary may have older ones), so the words say just that.
fn start_row(l: &Look, env: &Env, today: Date, start: FeedStart) -> AnyElement {
    let p = l.p;
    let words = match start {
        FeedStart::At(first) => {
            let date = fmt::date_long(first, today.year());
            tf!(
                "До {date} — год без записей",
                "No entries for a year before {date}"
            )
        }
        _ => t!("Раньше записей нет", "Nothing logged before today").to_string(),
    };
    let nav = env.nav.clone();
    col()
        .id("feed-start")
        .relative()
        .items_center()
        .gap(px(2.))
        .pt(px(12.))
        .child(icon(Ic::Sparkles, 18., p.ink3))
        .child(line(l, CAPTION, p.ink3, words).text_center())
        .child(
            row()
                .id("feed-history")
                .relative()
                .gap(px(4.))
                .min_h(px(44.))
                .px(px(8.))
                .cursor_pointer()
                .role(Role::Link)
                .child(text(
                    l,
                    LABEL,
                    p.accent_ink,
                    t!("Вся история", "All history"),
                ))
                .child(icon(Ic::ChevronRight, 16., p.accent_ink))
                .child(marks::mark("feed-history"))
                .on_click(move |_, _, cx| nav.update(cx, |n, cx| n.push(Route::History, cx))),
        )
        .child(marks::mark("feed-start"))
        .into_any_element()
}

/// The feed's entries as elements, each its own child of the scroll (the gallery scrolls to the first one).
pub fn feed(l: &Look, env: &Env, h: &HistoryStore, held: &[i64]) -> Vec<AnyElement> {
    let today = h.today;
    items(h, held)
        .into_iter()
        .map(|it| {
            let el: AnyElement = match it {
                FeedItem::Day(d) => day_card(l, env, h, held, d),
                FeedItem::Empty { newest, oldest } => empty_row(l, env, today, newest, oldest),
                FeedItem::Loading => loading_row(l),
                FeedItem::Failed(e) => {
                    let history = env.stores.history.clone();
                    load_error(
                        l,
                        "feed-error",
                        &e,
                        Box::new(move |_, _, cx| history.update(cx, |h, cx| h.retry_feed(cx))),
                    )
                    .into_any_element()
                }
                FeedItem::Start(s) => start_row(l, env, today, s),
            };
            pad(el)
        })
        .collect()
}

/// The feed's side margins and the gap between its entries, as the rows of today have them.
fn pad(el: AnyElement) -> AnyElement {
    let d: Div = div().px(px(20.)).pb(px(12.)).child(el);
    d.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    const TODAY: Date = date(2026, 12, 26);

    fn run(floor: Date, start: FeedStart, known_from: Date, entries: &[i8]) -> Vec<FeedItem> {
        build(
            TODAY,
            floor,
            start,
            None,
            |d| d >= known_from,
            |d| d.month() == 12 && entries.contains(&d.day()),
        )
    }

    #[test]
    fn days_fold_empty_runs_and_end_with_loading() {
        let items = run(
            date(2026, 12, 19),
            FeedStart::Unknown,
            date(2026, 1, 1),
            &[25, 24, 20],
        );
        assert_eq!(
            items,
            vec![
                FeedItem::Day(date(2026, 12, 25)),
                FeedItem::Day(date(2026, 12, 24)),
                FeedItem::Empty {
                    newest: date(2026, 12, 23),
                    oldest: date(2026, 12, 21)
                },
                FeedItem::Day(date(2026, 12, 20)),
                FeedItem::Empty {
                    newest: date(2026, 12, 19),
                    oldest: date(2026, 12, 19)
                },
                FeedItem::Loading,
            ]
        );
    }

    #[test]
    fn unknown_days_stop_the_feed_at_a_loading_row() {
        let items = run(
            date(2026, 12, 12),
            FeedStart::Unknown,
            date(2026, 12, 23),
            &[25, 24, 23, 20],
        );
        assert_eq!(
            items,
            vec![
                FeedItem::Day(date(2026, 12, 25)),
                FeedItem::Day(date(2026, 12, 24)),
                FeedItem::Day(date(2026, 12, 23)),
                FeedItem::Loading,
            ]
        );
    }

    #[test]
    fn the_start_ends_the_feed() {
        let items = run(
            date(2026, 12, 23),
            FeedStart::At(date(2026, 12, 23)),
            date(2025, 1, 1),
            &[25, 23],
        );
        assert_eq!(
            items,
            vec![
                FeedItem::Day(date(2026, 12, 25)),
                FeedItem::Empty {
                    newest: date(2026, 12, 24),
                    oldest: date(2026, 12, 24)
                },
                FeedItem::Day(date(2026, 12, 23)),
                FeedItem::Start(FeedStart::At(date(2026, 12, 23))),
            ]
        );
        assert_eq!(
            run(TODAY, FeedStart::Nothing, date(2025, 1, 1), &[]),
            vec![FeedItem::Start(FeedStart::Nothing)]
        );
    }

    #[test]
    fn a_known_start_further_back_still_loads_more() {
        let items = run(
            date(2026, 12, 24),
            FeedStart::At(date(2026, 11, 27)),
            date(2025, 1, 1),
            &[25, 24],
        );
        assert_eq!(
            items,
            vec![
                FeedItem::Day(date(2026, 12, 25)),
                FeedItem::Day(date(2026, 12, 24)),
                FeedItem::Loading,
            ]
        );
    }

    #[test]
    fn a_failure_replaces_the_loading_row() {
        let e = LoadError {
            message: "нет связи".into(),
            offline: true,
        };
        let items = build(
            TODAY,
            date(2026, 12, 19),
            FeedStart::Unknown,
            Some(e.clone()),
            |d| d >= date(2026, 12, 24),
            |_| true,
        );
        assert_eq!(items.last(), Some(&FeedItem::Failed(e)));
    }

    #[test]
    fn a_held_meal_leaves_the_day_and_its_numbers() {
        let row = |id, kcal| MealRow {
            id,
            title: "x".into(),
            at: crate::fmt::Clock::hm(12, 0),
            meal: crate::model::MealType::Lunch,
            kcal,
            photo: None,
        };
        let meals = [row(1, 500), row(2, 300)];
        let s = DaySummary {
            date: date(2026, 12, 25),
            eaten: 800,
            target: 2000,
            entries: 2,
            water_ml: 0,
            workouts: 0,
        };
        let (left, shown) = without_held(&s, &meals, &[1]);
        assert_eq!((left.eaten, left.entries), (300, 1));
        assert_eq!(shown.iter().map(|m| m.id).collect::<Vec<_>>(), vec![2]);
        let (left, shown) = without_held(&s, &meals, &[]);
        assert_eq!((left, shown.len()), (s, 2));
    }

    #[test]
    fn titles_name_yesterday_and_the_weekday() {
        crate::i18n::with_locale(crate::i18n::Locale::Ru, || {
            assert_eq!(
                day_title(date(2026, 12, 25), TODAY),
                "Вчера, 25\u{a0}декабря"
            );
            assert_eq!(
                day_title(date(2026, 12, 24), TODAY),
                "Четверг, 24\u{a0}декабря"
            );
        });
        crate::i18n::with_locale(crate::i18n::Locale::En, || {
            assert_eq!(
                day_title(date(2026, 12, 25), TODAY),
                "Yesterday, December\u{a0}25"
            );
        });
    }
}
