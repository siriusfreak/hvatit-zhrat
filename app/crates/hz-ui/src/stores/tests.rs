//! The undo windows of «Нашлось» and «Сегодня» with a simulated clock: what is on both screens, what goes out and when.

use std::{cell::RefCell, rc::Rc, time::Duration};

use gpui::{App, TestAppContext};
use hz_core::pb;

use super::*;
use crate::{
    live::map,
    mock,
    model::day::{MealRow, Plate},
};

#[derive(Default, Clone)]
struct Sent(Rc<RefCell<Vec<Intent>>>);

impl Backend for Sent {
    fn send(&self, i: Intent, _: &mut App) {
        self.0.borrow_mut().push(i)
    }
}

impl Sent {
    fn names(&self) -> Vec<&'static str> {
        self.0.borrow().iter().map(Intent::name).collect()
    }
}

/// An empty day of a 2 000 norm with `drafts` waiting.
fn setup(cx: &mut TestAppContext, drafts: Vec<Draft>) -> (Stores, Sent) {
    let sent = Sent::default();
    let backend = Rc::new(sent.clone());
    let s = cx.update(|cx| {
        let mut day = mock::today();
        day.meals.clear();
        day.plate = Plate {
            base: 2000,
            effective: 2000,
            eaten: 0,
        };
        day.macros.iter_mut().for_each(|m| m.value = 0.);
        day.drafts = map::day_drafts(&drafts, mock::TODAY);
        let s = build(backend, Gate::Ready, mock::TODAY, day, cx);
        let n = drafts.len() as u32;
        s.inbox.update(cx, |i, cx| i.set_drafts(drafts, n, cx));
        s
    });
    cx.run_until_parked();
    (s, sent)
}

fn wait(cx: &mut TestAppContext, ms: u64) {
    cx.executor().advance_clock(Duration::from_millis(ms));
    cx.run_until_parked();
}

/// (eaten on the plate, the rows of the day, the cards of the deck).
fn state(s: &Stores, cx: &mut TestAppContext) -> (i64, Vec<(i64, RowState)>, Vec<i64>) {
    cx.update(|cx| {
        let t = s.today.read(cx);
        (
            t.plate().eaten,
            t.rows().iter().map(|r| (r.0.id, r.1)).collect(),
            s.inbox.read(cx).visible().iter().map(|d| d.id).collect(),
        )
    })
}

fn inbox<R>(
    s: &Stores,
    cx: &mut TestAppContext,
    f: impl FnOnce(&mut InboxStore, &mut Context<InboxStore>) -> R,
) -> R {
    let r = cx.update(|cx| s.inbox.update(cx, f));
    cx.run_until_parked();
    r
}

fn today<R>(
    s: &Stores,
    cx: &mut TestAppContext,
    f: impl FnOnce(&mut TodayStore, &mut Context<TodayStore>) -> R,
) -> R {
    let r = cx.update(|cx| s.today.update(cx, f));
    cx.run_until_parked();
    r
}

fn run(act: &crate::components::Action, cx: &mut TestAppContext) {
    let w = cx.add_empty_window();
    w.update(|w, cx| act(w, cx));
    cx.run_until_parked();
}

fn meal(id: i64, d: &Draft) -> MealRow {
    let p = d.proposal.as_ref().unwrap();
    MealRow {
        id,
        title: p.title.clone(),
        at: d.from,
        meal: d.meal,
        kcal: p.kcal,
        photo: None,
    }
}

fn numbered(id: i64) -> Draft {
    let mut d = mock::lunch();
    d.id = id;
    d
}

const LUNCH: i64 = 553;

/// S16 opened from «Сегодня» decides in the inbox store: the day shows it at once and its row takes it back.
#[gpui::test]
fn a_draft_logged_in_s16_is_logged_on_today(cx: &mut TestAppContext) {
    let d = mock::lunch();
    let id = d.id;
    let (s, sent) = setup(cx, vec![d]);
    inbox(&s, cx, |i, cx| i.confirm(id, cx));
    let logged = (LUNCH, vec![(id, RowState::Logged)], vec![]);
    assert_eq!(state(&s, cx), logged);
    // A second window for the same draft does not open.
    today(&s, cx, |t, cx| t.confirm_draft(id, cx));
    assert!(cx.update(|cx| s.today.read(cx).held_elsewhere(id)));
    // «Отменить» on the row.
    inbox(&s, cx, |i, cx| i.release(id, cx));
    let waits = (0, vec![(id, RowState::Waiting)], vec![id]);
    assert_eq!(state(&s, cx), waits);
    wait(cx, 60_000);
    assert_eq!(state(&s, cx), waits);
    assert!(sent.names().is_empty(), "{:?}", sent.names());
}

#[gpui::test]
fn a_draft_logged_in_s16_goes_out_once_and_counts_once(cx: &mut TestAppContext) {
    let d = mock::lunch();
    let (id, m) = (d.id, meal(900, &d));
    let (s, sent) = setup(cx, vec![d]);
    inbox(&s, cx, |i, cx| i.confirm(id, cx));
    wait(cx, 1000);
    today(&s, cx, |t, cx| t.confirm_draft(id, cx));
    wait(cx, 5100);
    assert_eq!(state(&s, cx).0, LUNCH);
    today(&s, cx, |t, cx| t.confirmed(id, vec![m], cx));
    wait(cx, 7000);
    assert_eq!(state(&s, cx), (LUNCH, vec![], vec![]));
    assert_eq!(sent.names(), ["ConfirmDraft"]);
}

#[gpui::test]
fn a_draft_rejected_in_s16_leaves_today(cx: &mut TestAppContext) {
    let d = mock::lunch();
    let id = d.id;
    let (s, sent) = setup(cx, vec![d]);
    inbox(&s, cx, |i, cx| i.reject(id, RejectReason::NotFood, cx));
    assert_eq!(state(&s, cx), (0, vec![], vec![]));
    today(&s, cx, |t, cx| t.confirm_draft(id, cx));
    wait(cx, 7000);
    assert_eq!(sent.names(), ["RejectDraft"]);
    assert_eq!(state(&s, cx).0, 0);
}

/// Every decision of a fast hand goes out after its own 6 s, not after all those before it.
#[gpui::test]
fn undo_windows_run_side_by_side(cx: &mut TestAppContext) {
    let (s, sent) = setup(cx, (200..208).map(numbered).collect());
    for id in 200..208 {
        inbox(&s, cx, |i, cx| i.confirm(id, cx));
        wait(cx, 300);
    }
    assert_eq!(sent.0.borrow().len(), 0);
    // The first one's window is over 6 s after it, the last one's 6 s after that one.
    wait(cx, 3700);
    assert_eq!(sent.0.borrow().len(), 1);
    wait(cx, 2200);
    assert_eq!(sent.0.borrow().len(), 8);
    assert!(cx.update(|cx| s.toasts.read(cx).current().is_none()));
}

/// The newest decision is taken back first, then the one under it.
#[gpui::test]
fn undo_goes_back_one_by_one(cx: &mut TestAppContext) {
    let (s, sent) = setup(cx, (1..5).map(numbered).collect());
    inbox(&s, cx, |i, cx| i.confirm(1, cx));
    inbox(&s, cx, |i, cx| i.reject(2, RejectReason::NotFood, cx));
    inbox(&s, cx, |i, cx| i.confirm_all(cx));
    assert_eq!(state(&s, cx).2, Vec::<i64>::new());
    for left in [vec![3, 4], vec![2, 3, 4]] {
        let act = cx.update(|cx| s.inbox.read(cx).last_undo(s.toasts.read(cx)).unwrap().1);
        run(&act, cx);
        assert_eq!(state(&s, cx).2, left);
    }
    wait(cx, 9000);
    assert_eq!(sent.names(), ["ConfirmDraft"]);
}

#[gpui::test]
fn one_draft_leaves_log_all(cx: &mut TestAppContext) {
    let (s, sent) = setup(cx, (1..4).map(numbered).collect());
    inbox(&s, cx, |i, cx| i.confirm_all(cx));
    assert_eq!(state(&s, cx).0, 3 * LUNCH);
    inbox(&s, cx, |i, cx| i.release(2, cx));
    assert_eq!((state(&s, cx).0, state(&s, cx).2), (2 * LUNCH, vec![2]));
    let text = cx.update(|cx| s.toasts.read(cx).current().unwrap().text.to_string());
    assert_eq!(text, logged_text(2, 2 * LUNCH));
    wait(cx, 9000);
    let sent = sent.0.borrow();
    let [Intent::ConfirmDrafts { items }] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!(items.iter().map(|i| i.0).collect::<Vec<_>>(), [1, 3]);
}

/// An error does not wait for the undo windows and does not end them; an info toast waits.
#[gpui::test]
fn errors_pass_undo_toasts(cx: &mut TestAppContext) {
    let (s, sent) = setup(cx, vec![numbered(1), numbered(2)]);
    let text = |s: &Stores, cx: &mut TestAppContext| {
        cx.update(|cx| {
            s.toasts
                .read(cx)
                .current()
                .map(|t| (t.text.to_string(), t.undo))
        })
    };
    inbox(&s, cx, |i, cx| i.confirm(1, cx));
    let (info, err) = cx.update(|cx| {
        s.toasts.update(cx, |t, cx| {
            let info = t.info(Ic::Check, "info", None, cx);
            (info, t.show(Ic::CircleX, "error", None, None, false, cx))
        })
    });
    assert_eq!(text(&s, cx), Some(("error".into(), false)));
    // A new undo window covers the error; it is back once no window is open.
    inbox(&s, cx, |i, cx| i.confirm(2, cx));
    assert!(text(&s, cx).unwrap().1);
    wait(cx, 6100);
    assert_eq!(sent.0.borrow().len(), 2);
    assert_eq!(text(&s, cx), Some(("error".into(), false)));
    cx.update(|cx| s.toasts.update(cx, |t, cx| t.dismiss(err, cx)));
    assert_eq!(
        cx.update(|cx| s.toasts.read(cx).current().map(|t| t.id)),
        Some(info)
    );
    wait(cx, 4100);
    assert_eq!(text(&s, cx), None);
}

/// «Записать все» is answered, then the day cannot be read: the numbers stay and the day is asked for again.
#[gpui::test]
fn a_failed_get_day_keeps_what_was_logged(cx: &mut TestAppContext) {
    let v = vec![mock::lunch(), mock::syrniki()];
    let (ids, meals): (Vec<i64>, Vec<MealRow>) = v
        .iter()
        .enumerate()
        .map(|(n, d)| (d.id, meal(900 + n as i64, d)))
        .unzip();
    let (s, sent) = setup(cx, v);
    inbox(&s, cx, |i, cx| i.confirm_all(cx));
    wait(cx, 8100);
    today(&s, cx, |t, _| {
        for (n, id) in ids.iter().enumerate() {
            t.answered(*id, &[900 + n as i64])
        }
    });
    assert_eq!(state(&s, cx).0, 983);
    today(&s, cx, |t, cx| t.refresh_ended(cx));
    // A day older than the answer does not have the meals either.
    today(&s, cx, |t, cx| {
        let old = t.day.clone();
        t.set_day(old, cx)
    });
    assert_eq!(state(&s, cx).0, 983);
    wait(cx, 60_000);
    assert_eq!(state(&s, cx).0, 983);
    assert!(sent.names().contains(&"LoadToday"), "{:?}", sent.names());
    today(&s, cx, |t, cx| {
        let mut day = t.day.clone();
        day.plate.eaten = 983;
        day.meals = meals;
        t.set_day(day, cx)
    });
    assert_eq!(state(&s, cx).0, 983);
    let n = sent.0.borrow().len();
    wait(cx, 120_000);
    assert_eq!(sent.0.borrow().len(), n, "nothing is asked any more");
}

/// A draft over three days counts with today's third everywhere.
#[gpui::test]
fn a_split_draft_counts_todays_share(cx: &mut TestAppContext) {
    let mut d = mock::lunch();
    d.split_days = 3;
    let p = d.proposal.as_mut().unwrap();
    p.kcal = 1500;
    p.title = "Борщ".into();
    let id = d.id;
    let mut part = meal(901, &d);
    part.kcal = 500;
    part.title = "Борщ (1/3)".into();
    let (s, _) = setup(cx, vec![d]);
    let row = cx.update(|cx| s.today.read(cx).rows()[0].0.clone());
    assert_eq!((row.kcal, row.days), (500, 3));
    today(&s, cx, |t, cx| t.confirm_draft(id, cx));
    assert_eq!(state(&s, cx).0, 500);
    wait(cx, 6100);
    assert_eq!(state(&s, cx).0, 500);
    // The `GetDay` ahead of the answer, then the answer.
    today(&s, cx, |t, cx| {
        let mut day = t.day.clone();
        day.plate.eaten = 500;
        day.meals.push(part.clone());
        t.set_day(day, cx)
    });
    assert_eq!(state(&s, cx).0, 500);
    today(&s, cx, |t, cx| t.confirmed(id, vec![part], cx));
    assert_eq!(state(&s, cx).0, 500);
}

/// The macros move with the kcal: at the tap, back at the undo, once with the answer.
#[gpui::test]
fn macros_follow_a_confirmed_draft(cx: &mut TestAppContext) {
    let d = mock::lunch();
    let (id, m) = (d.id, meal(900, &d));
    let protein = d.proposal.as_ref().unwrap().macros.protein;
    let (s, _) = setup(cx, vec![d]);
    let now =
        |s: &Stores, cx: &mut TestAppContext| cx.update(|cx| s.today.read(cx).macros()[0].value);
    today(&s, cx, |t, cx| t.confirm_draft(id, cx));
    assert_eq!(now(&s, cx), protein);
    today(&s, cx, |t, cx| t.undo_draft(id, cx));
    assert_eq!(now(&s, cx), 0.);
    today(&s, cx, |t, cx| t.confirm_draft(id, cx));
    wait(cx, 6100);
    today(&s, cx, |t, cx| t.confirmed(id, vec![m], cx));
    assert_eq!(now(&s, cx), protein);
}

/// The server refuses an instant edit while the confirm of the draft waits: nothing is logged with other numbers.
#[gpui::test]
fn a_refused_edit_takes_the_confirm_back(cx: &mut TestAppContext) {
    let (s, sent) = setup(cx, vec![numbered(1), numbered(2)]);
    let edit = |s: &Stores, cx: &mut TestAppContext, id: i64| {
        let ok = inbox(s, cx, |i, cx| {
            let e = DraftEdit::Ops {
                ops: vec![hz_core::patch::remove("i1")],
                words: "".into(),
            };
            i.edit(id, e, "x", cx)
        });
        assert!(ok);
    };
    edit(&s, cx, 1);
    inbox(&s, cx, |i, cx| i.confirm(1, cx));
    wait(cx, 1000);
    inbox(&s, cx, |i, cx| i.edit_failed(1, Some("server".into()), cx));
    assert_eq!(
        state(&s, cx),
        (
            0,
            vec![(1, RowState::Waiting), (2, RowState::Waiting)],
            vec![1, 2]
        )
    );
    let toast = cx.update(|cx| s.toasts.read(cx).current().unwrap().undo);
    assert!(!toast, "the error is on screen at once");
    // Out of «Записать все» it takes only its own draft.
    edit(&s, cx, 1);
    inbox(&s, cx, |i, cx| i.confirm_all(cx));
    inbox(&s, cx, |i, cx| i.edit_failed(1, None, cx));
    wait(cx, 9000);
    let sent = sent.0.borrow();
    let confirms: Vec<&Intent> = sent
        .iter()
        .filter(|i| i.name().starts_with("Conf"))
        .collect();
    let [Intent::ConfirmDrafts { items }] = confirms.as_slice() else {
        panic!("{confirms:?}");
    };
    assert_eq!(items.iter().map(|i| i.0).collect::<Vec<_>>(), [2]);
}

/// Leaving «Сегодня» sends once; a late undo and the timers change nothing.
#[gpui::test]
fn a_flush_sends_once(cx: &mut TestAppContext) {
    let d = mock::lunch();
    let (id, m) = (d.id, meal(900, &d));
    let (s, sent) = setup(cx, vec![d]);
    today(&s, cx, |t, cx| t.confirm_draft(id, cx));
    wait(cx, 1000);
    inbox(&s, cx, |i, cx| i.flush(cx));
    today(&s, cx, |t, cx| t.flush(cx));
    today(&s, cx, |t, cx| t.flush(cx));
    today(&s, cx, |t, cx| t.undo_draft(id, cx));
    today(&s, cx, |t, cx| t.confirmed(id, vec![m], cx));
    wait(cx, 60_000);
    assert_eq!(state(&s, cx).0, LUNCH);
    assert_eq!(sent.names(), ["ConfirmDraft"]);
}

/// A confirm that waits long (the retries of an edit before it) stays counted; one nobody answers does not for ever.
#[gpui::test]
fn a_slow_confirm_stays_counted(cx: &mut TestAppContext) {
    let d = mock::lunch();
    let id = d.id;
    let (s, _) = setup(cx, vec![d]);
    inbox(&s, cx, |i, cx| i.confirm(id, cx));
    wait(cx, 6100);
    for _ in 0..4 {
        wait(cx, 30_100);
    }
    assert_eq!(state(&s, cx).0, LUNCH);
    for _ in 0..8 {
        wait(cx, 30_100);
    }
    assert_eq!(state(&s, cx).0, 0);
}

/// «Убрать» on the toast takes one glass, however often it is tapped, and closes the toast.
#[gpui::test]
fn the_water_toast_takes_back_one_glass(cx: &mut TestAppContext) {
    let (s, sent) = setup(cx, vec![]);
    let was = cx.update(|cx| s.today.read(cx).day.water.ml);
    today(&s, cx, |t, cx| t.add_water(250, cx));
    let act = cx.update(|cx| {
        let t = s.toasts.read(cx).current().unwrap();
        t.action.clone().unwrap().run
    });
    run(&act, cx);
    assert!(cx.update(|cx| s.toasts.read(cx).current().is_none()));
    run(&act, cx);
    assert_eq!(cx.update(|cx| s.today.read(cx).day.water.ml), was);
    assert_eq!(sent.names(), ["AddWater", "UndoWater"]);
}

/// The wire's `split_days` reaches the row of the day.
#[test]
fn split_days_come_from_the_server() {
    let ms = 1_798_286_400_000; // 2026-12-26 12:00 UTC
    let tz = jiff::tz::TimeZone::UTC;
    let p = pb::Draft {
        id: 7,
        status: pb::DraftStatus::Ready as i32,
        split_days: 3,
        proposal: Some(pb::Meal {
            eaten_at: Some(hz_core::time::to_proto(ms)),
            totals: Some(pb::Macros {
                kcal: 1000.,
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    let ctx = map::DraftCtx {
        tz: &tz,
        now_ms: ms,
        auto_confirm_hours: 0,
        eta_s: 20,
    };
    let d = map::draft(&p, &ctx).unwrap();
    let row = map::day_drafts(std::slice::from_ref(&d), d.day).remove(0);
    assert_eq!((row.kcal, row.days), (333, 3));
    assert!(row.names(" (1/3)") && !row.names(""));
}

#[gpui::test]
fn a_question_nobody_answered_holds_only_itself(cx: &mut TestAppContext) {
    use crate::screens::settings::account::{Busy, Step};
    let (s, sent) = setup(cx, vec![]);
    cx.update(|cx| {
        s.account.update(cx, |a, cx| {
            a.device.health = crate::screens::settings::account::HealthAvail::Available;
            a.request_health(cx);
            let asked = sent.0.borrow().len();
            a.request_health(cx);
            assert_eq!(sent.0.borrow().len(), asked, "once");
            assert!(a.is_busy(Busy::Health));
            a.request_notifications(cx);
            assert!(a.is_busy(Busy::Notifications), "the next step works");
            // «Не сейчас» over a dialog that never answered.
            a.complete(Step::Health, cx);
            assert!(!a.is_busy(Busy::Health) && a.is_busy(Busy::Notifications));
        })
    });
}

/// What is said about a split draft names the days and the share of one.
#[gpui::test]
fn a_split_draft_says_so_when_saved(cx: &mut TestAppContext) {
    use crate::i18n::{Locale, with_locale};
    let mut d = mock::lunch();
    d.proposal.as_mut().unwrap().kcal = 350;
    let id = d.id;
    with_locale(Locale::Ru, || {
        assert_eq!(d.done("Записал"), "Записал обед · 350\u{00A0}ккал");
        assert_eq!(d.over_days(), None);
    });
    let (s, _) = setup(cx, vec![d]);
    inbox(&s, cx, |i, cx| i.set_split(id, 3, cx));
    let d = cx.update(|cx| s.inbox.read(cx).visible()[0].clone());
    assert_eq!(d.share(350), 117);
    with_locale(Locale::Ru, || {
        assert_eq!(
            d.done("Записал"),
            "Записал обед на 3\u{00A0}дня · по 117\u{00A0}ккал"
        );
    });
    with_locale(Locale::En, || {
        assert_eq!(
            d.done("Logged"),
            "Logged lunch over 3\u{00A0}days · 117\u{00A0}kcal each"
        );
    });
    inbox(&s, cx, |i, cx| i.confirm(id, cx));
    let said = cx.update(|cx| s.toasts.read(cx).current().unwrap().text.to_string());
    assert!(said.contains("117"), "{said}");
}

#[gpui::test]
fn charts_are_asked_again_after_a_change(cx: &mut TestAppContext) {
    use crate::screens::charts::model::{Period, Report};
    let (s, sent) = setup(cx, vec![]);
    let asked = |sent: &Sent| {
        let v = sent.names();
        v.iter().filter(|n| **n == "LoadReport").count()
    };
    let report: Report = crate::live::empty_report(Period::Month, mock::TODAY);
    cx.update(|cx| {
        s.charts.update(cx, |c, cx| {
            c.ensure(cx);
            c.ensure(cx);
            assert_eq!(asked(&sent), 1);
            c.set_report(report, cx);
            c.ensure(cx);
            assert_eq!(asked(&sent), 1, "known");
            c.outdated(cx);
            assert!(c.report().is_some(), "drawn until the new one is here");
            c.ensure(cx);
            c.ensure(cx);
            assert_eq!(asked(&sent), 2);
            c.report_failed(
                Period::Month,
                LoadError {
                    message: "нет связи".into(),
                    offline: true,
                },
                cx,
            );
            assert!(c.failure().is_none() && c.report().is_some());
            // A change while one is on its way: that answer may be older, it is asked for once more.
            c.outdated(cx);
            c.ensure(cx);
            assert_eq!(asked(&sent), 3);
            c.outdated(cx);
            c.ensure(cx);
            assert_eq!(asked(&sent), 3, "one at a time");
            c.set_report(crate::live::empty_report(Period::Month, mock::TODAY), cx);
            c.ensure(cx);
            assert_eq!(asked(&sent), 4);
        })
    });
}

#[gpui::test]
fn water_just_poured_is_the_newest(cx: &mut TestAppContext) {
    use crate::screens::water::model::{WaterEntry, WaterSource};
    let (s, _) = setup(cx, vec![]);
    let now = cx.update(|cx| {
        let z = crate::platform::now(cx);
        crate::fmt::Clock::hm(z.hour() as u16, z.minute() as u16)
    });
    cx.update(|cx| {
        s.water.update(cx, |w, cx| {
            let e = WaterEntry {
                id: 900,
                at: now,
                ml: 330,
                title: "330".into(),
                source: WaterSource::Manual,
                meal: None,
                poured: None,
            };
            w.set_entries(vec![e], now, cx);
            w.add(250, cx);
        });
        s.water.update(cx, |w, cx| w.add(500, cx));
    });
    cx.run_until_parked();
    let of: Vec<i64> = cx.update(|cx| s.water.read(cx).entries().iter().map(|e| e.ml).collect());
    assert_eq!(of, [500, 250, 330]);
}

#[gpui::test]
fn the_summary_is_of_what_the_history_shows(cx: &mut TestAppContext) {
    use crate::screens::history::{model::DaySummary, store::HistoryMode};
    use jiff::civil::date;
    let (s, _) = setup(cx, vec![]);
    let day = |d: i8, eaten: i64| DaySummary {
        date: date(2026, 12, d),
        eaten,
        target: 2000,
        entries: 3,
        water_ml: 0,
        workouts: 0,
    };
    cx.update(|cx| {
        s.history.update(cx, |h, cx| {
            let (from, to) = (date(2026, 12, 1), date(2026, 12, 25));
            h.set_days(from, to, vec![day(2, 1600), day(24, 2000)], cx);
            h.set_mode(HistoryMode::Month, cx);
            assert_eq!(h.summary_span(), (from, mock::TODAY), "not the days ahead");
            assert_eq!(h.overview().avg, Some(1800));
            h.set_mode(HistoryMode::Week, cx);
            assert_eq!(h.overview().avg, Some(2000));
        })
    });
}
