//! «Сегодня» with real taps and real motion on the mock (`HZ_E2E=today hvatit --e2e <dir>`).
//!
//! The plate: a tap on a segment shows its meal in the middle, a second one puts the number back, the bank explains
//! itself, a tap on the shown meal's text opens it. A draft row: «✓ ≈290» counts at once, the photo flies (a film
//! strip in `<dir>/fly-*.png`), the row says «Записано» with «Отменить» and no toast comes; undone in the flight and
//! after it the numbers are the old ones; left alone it goes to the server once and its meal is counted once,
//! whatever comes first, the answer or a fresh `GetDay`. At the end nothing asks for frames.

use gpui::{AppContext as _, AsyncApp};
use hz_core::t;
use hz_ui::{
    design, marks, mock, motion,
    shell::routes::{Route, Tab},
    stores::RowState,
};

use crate::e2e::Run;

const DRAFT: i64 = 103;
const EATEN: i64 = 1067;
const KCAL: i64 = 290;

/// What the store says: eaten on the plate, the draft rows, the meals of the day.
fn state(r: &Run, cx: &mut AsyncApp) -> (i64, Vec<RowState>, usize) {
    r.read(cx, |env, cx| {
        let t = env.stores.today.read(cx);
        (
            t.plate().eaten,
            t.rows().iter().map(|r| r.1).collect(),
            t.day.meals.len(),
        )
    })
}

fn expect(r: &mut Run, what: &str, want: (i64, Vec<RowState>, usize), cx: &mut AsyncApp) {
    let got = state(r, cx);
    r.check(what, got == want, format!("{got:?}, expected {want:?}"));
}

fn fresh_day(r: &Run, cx: &mut AsyncApp) {
    let today = r.env.stores.today.clone();
    cx.update(|cx| today.update(cx, |t, cx| t.set_day(mock::today(), cx)));
}

async fn picks(r: &mut Run, cx: &mut AsyncApp) {
    r.click("plate-meal-3", cx).await;
    r.pause(400, cx).await;
    let open = marks::bounds("plate-open").is_some();
    r.check("a tap on a segment shows its meal", open, String::new());
    r.shot("picked-meal", cx);
    r.click("plate-meal-3", cx).await;
    r.pause(400, cx).await;
    let open = marks::bounds("plate-open").is_some();
    r.check("a second tap puts the number back", !open, String::new());
    r.click("plate-bank", cx).await;
    r.pause(400, cx).await;
    r.shot("picked-bank", cx);
    r.click("plate-centre", cx).await;
    r.pause(300, cx).await;
    r.shot("picked-nothing", cx);
    r.click("plate-meal-1", cx).await;
    r.pause(300, cx).await;
    r.click("plate-open", cx).await;
    r.pause(500, cx).await;
    let there = r.read(cx, |env, cx| {
        let gate = env.stores.session.read(cx).gate;
        env.nav.read(cx).current(gate)
    });
    r.check(
        "a tap on the shown meal opens it",
        there == hz_ui::shell::routes::Route::Meal { id: 1 },
        format!("{there:?}"),
    );
    let nav = r.env.nav.clone();
    cx.update(|cx| nav.update(cx, |n, cx| n.back(cx)));
    r.pause(700, cx).await;
}

/// (open drafts by the badge, whether the deck has the dessert, eaten on the plate, draft rows of the day).
fn both(r: &Run, cx: &mut AsyncApp) -> (u32, bool, i64, usize) {
    r.read(cx, |env, cx| {
        let (i, t) = (env.stores.inbox.read(cx), env.stores.today.read(cx));
        (
            i.open_now(),
            i.visible().iter().any(|d| d.id == DRAFT),
            t.plate().eaten,
            t.rows().len(),
        )
    })
}

/// One draft, two screens: what is confirmed on «Сегодня» leaves «Нашлось» with the tap and comes back with its
/// «Отменить»; what is confirmed in «Нашлось» is on the plate as the person comes to «Сегодня».
async fn both_screens(r: &mut Run, cx: &mut AsyncApp) {
    let stores = r.env.stores.clone();
    let afternoon = |cx: &mut AsyncApp| {
        cx.update(|cx| {
            stores.today.update(cx, |t, _| t.forget_logged());
            mock::MockStores::apply(mock::Moment::Afternoon, &stores, cx)
        })
    };
    let go = |tab: Tab, r: &Run, cx: &mut AsyncApp| {
        let nav = r.env.nav.clone();
        cx.update(|cx| nav.update(cx, |n, cx| n.select(tab, cx)));
    };
    let confirm = format!("today-draft-{DRAFT}-confirm");
    let undo = format!("today-draft-{DRAFT}-undo");
    let check = |r: &mut Run, what: &str, want: (u32, bool, i64, usize), cx: &mut AsyncApp| {
        let got = both(r, cx);
        r.check(what, got == want, format!("{got:?}, expected {want:?}"));
    };

    go(Tab::Today, r, cx);
    afternoon(cx);
    r.pause(900, cx).await;
    check(r, "one draft on both", (1, true, EATEN, 1), cx);
    r.click(&confirm, cx).await;
    check(
        r,
        "confirmed on «Сегодня»: «Нашлось» and the badge know",
        (0, false, EATEN + KCAL, 1),
        cx,
    );
    r.click(&undo, cx).await;
    check(r, "undone: it waits on both", (1, true, EATEN, 1), cx);
    r.click(&confirm, cx).await;
    go(Tab::Inbox, r, cx);
    r.pause(700, cx).await;
    r.shot("found-after-today", cx);
    check(
        r,
        "leaving «Сегодня» sends it: not in «Нашлось», counted once",
        (0, false, EATEN + KCAL, 0),
        cx,
    );

    afternoon(cx);
    r.pause(700, cx).await;
    check(r, "one draft on both again", (1, true, EATEN, 1), cx);
    r.click(&format!("draft-{DRAFT}-confirm"), cx).await;
    r.pause(100, cx).await;
    go(Tab::Today, r, cx);
    r.pause(20, cx).await;
    check(
        r,
        "confirmed in «Нашлось»: on the plate at once, its row stays as a logged one",
        (0, false, EATEN + KCAL, 1),
        cx,
    );
    r.pause(1200, cx).await;
    r.shot("today-after-found", cx);
    let meals = state(r, cx).2;
    check(
        r,
        "answered: a meal, counted once",
        (0, false, EATEN + KCAL, 0),
        cx,
    );
    r.check("one meal more", meals == 4, meals.to_string());

    // S16 from «Сегодня»: logged there it is back on the day, counted, with a toast that takes it back.
    go(Tab::Today, r, cx);
    afternoon(cx);
    r.pause(900, cx).await;
    let row = format!("today-draft-{DRAFT}");
    let route = |r: &Run, cx: &mut AsyncApp| {
        r.read(cx, |env, cx| {
            let gate = env.stores.session.read(cx).gate;
            env.nav.read(cx).current(gate)
        })
    };
    r.click_at(&row, 0.4, 0.5, cx).await;
    r.pause(700, cx).await;
    let at = route(r, cx);
    r.check(
        "a tap on the row opens S16",
        at == Route::Draft { id: DRAFT },
        format!("{at:?}"),
    );
    r.click("S16-confirm", cx).await;
    r.pause(700, cx).await;
    r.shot("today-after-s16", cx);
    let at = route(r, cx);
    r.check(
        "logged in S16: back on «Сегодня»",
        at == Route::Today,
        format!("{at:?}"),
    );
    check(
        r,
        "logged in S16: counted, out of «Нашлось», a logged row on the day",
        (0, false, EATEN + KCAL, 1),
        cx,
    );
    r.click(&undo, cx).await;
    r.pause(300, cx).await;
    check(r, "its row takes it back", (1, true, EATEN, 1), cx);

    // Back (the phones' button is `escape` here): S16 closes, a tab goes home.
    let press = |r: &Run, cx: &mut AsyncApp| {
        cx.update(|cx| {
            let _ = cx.update_window(r.handle, |_, w, cx| {
                w.dispatch_keystroke(gpui::Keystroke::parse("escape").expect("a key"), cx)
            });
        });
    };
    r.click_at(&row, 0.4, 0.5, cx).await;
    r.pause(500, cx).await;
    press(r, cx);
    r.pause(300, cx).await;
    let at = route(r, cx);
    r.check("Back closes S16", at == Route::Today, format!("{at:?}"));
    go(Tab::Inbox, r, cx);
    r.pause(500, cx).await;
    press(r, cx);
    r.pause(300, cx).await;
    let at = route(r, cx);
    r.check(
        "Back from a tab is «Сегодня»",
        at == Route::Today,
        format!("{at:?}"),
    );
}

pub async fn scenario(mut r: Run, cx: &mut AsyncApp) -> bool {
    use RowState::{Logged, Waiting};
    let r = &mut r;
    r.settle(5, cx).await;
    r.click("login", cx).await;
    r.wait("signed in", 10, cx, |env, cx| {
        env.stores.session.read(cx).gate == hz_ui::stores::Gate::Ready
    })
    .await;
    // The machine's own setting may ask for less motion: this flow is about the motion.
    cx.update(|cx| {
        design::set_reduce_motion(false, cx);
        cx.set_reduce_motion(false);
    });
    fresh_day(r, cx);
    r.settle(5, cx).await;
    r.pause(900, cx).await;
    r.shot("today", cx);
    expect(r, "the day as it came", (EATEN, vec![Waiting], 3), cx);
    let eaten = marks::bounds("today-meal-1").map(|b| f32::from(b.origin.y));
    r.check(
        "«Съедено» starts on the first screen (its first row over the tab bar at 752)",
        eaten.is_some_and(|y| y < 752.),
        format!("{eaten:?}"),
    );

    picks(r, cx).await;

    // The confirm, filmed: the photo's flight, the herb, the number.
    let confirm = format!("today-draft-{DRAFT}-confirm");
    let undo = format!("today-draft-{DRAFT}-undo");
    r.click(&confirm, cx).await;
    expect(
        r,
        "confirmed: counted at once",
        (EATEN + KCAL, vec![Logged], 3),
        cx,
    );
    r.pause(1500, cx).await;
    let toast = r.read(cx, |env, cx| env.stores.toasts.read(cx).current().is_some());
    r.check("the row answers, not a toast", !toast, String::new());
    r.shot("logged", cx);
    r.click(&undo, cx).await;
    expect(r, "undone after the flight", (EATEN, vec![Waiting], 3), cx);
    r.pause(900, cx).await;
    r.shot("undone", cx);

    r.click(&confirm, cx).await;
    let up = motion::in_air();
    r.click(&undo, cx).await;
    r.check(
        "the photo was in the air when the undo came",
        up == 1,
        up.to_string(),
    );
    expect(r, "undone in the flight", (EATEN, vec![Waiting], 3), cx);
    r.pause(1200, cx).await;
    expect(
        r,
        "the landing of an undone draft changes nothing",
        (EATEN, vec![Waiting], 3),
        cx,
    );
    r.shot("undone-in-flight", cx);

    // The film: a picture takes a while here, so each one is a confirm of its own, looked at `ms` after the tap.
    for ms in [60, 160, 260, 360, 460, 560, 700, 850, 1050, 1400] {
        r.click(&confirm, cx).await;
        let start = std::time::Instant::now();
        while start.elapsed().as_millis() < ms {
            r.pause(12, cx).await;
        }
        let _ = r.save(&format!("fly-{ms:04}"), cx);
        r.click(&undo, cx).await;
        r.pause(900, cx).await;
    }
    expect(r, "ten quick undos later", (EATEN, vec![Waiting], 3), cx);

    // Left alone it goes out, once.
    r.click(&confirm, cx).await;
    r.wait("the meal on the day", 12, cx, |env, cx| {
        let t = env.stores.today.read(cx);
        t.day.meals.len() == 4 && t.rows().is_empty()
    })
    .await;
    r.pause(900, cx).await;
    expect(
        r,
        "sent and answered: one meal more, counted once",
        (EATEN + KCAL, vec![], 4),
        cx,
    );
    r.shot("answered", cx);
    let asked = motion::frames_asked();
    r.pause(300, cx).await;
    r.pause(300, cx).await;
    let more = motion::frames_asked() - asked;
    r.check(
        "nothing asks for frames at rest",
        more == 0,
        more.to_string(),
    );

    // `GetDay` comes before the answer: the same meal is not counted twice.
    fresh_day(r, cx);
    r.pause(100, cx).await;
    let today = r.env.stores.today.clone();
    cx.update(|cx| {
        today.update(cx, |t, cx| {
            t.confirm_draft(DRAFT, cx);
            t.flush(cx);
            let mut day = mock::today();
            let d = day.drafts.remove(0);
            day.plate.eaten += d.kcal;
            day.meals.push(hz_ui::model::day::MealRow {
                id: 1000 + d.id,
                title: d.title,
                at: d.at,
                meal: d.meal,
                kcal: d.kcal,
                photo: d.photo,
            });
            t.set_day(day, cx);
        })
    });
    let first = state(r, cx).0;
    r.pause(700, cx).await;
    let after = state(r, cx);
    r.check(
        "a fresh day before the answer counts the meal once",
        first == EATEN + KCAL && after == (EATEN + KCAL, vec![], 4),
        format!("{first}, then {after:?}"),
    );

    // The server says no: the number goes back.
    fresh_day(r, cx);
    cx.update(|cx| {
        today.update(cx, |t, cx| {
            t.confirm_draft(DRAFT, cx);
            t.flush(cx);
            t.confirm_failed(DRAFT, cx);
        })
    });
    let failed = state(r, cx).0;
    r.check(
        t!("не вышло: число прежнее", "failed: the number is back"),
        failed == EATEN,
        failed.to_string(),
    );
    r.pause(700, cx).await;

    both_screens(r, cx).await;

    r.report();
    println!("e2e: {}", if r.failed { "FAILED" } else { "PASSED" });
    !r.failed
}
