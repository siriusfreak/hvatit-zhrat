//! The capture, draft, meal and receipt flows on the mock, with real taps, keystrokes and touch input as gpui-pre
//! delivers it (`HZ_E2E=food hvatit --e2e <dir>`).
//!
//! «Нашлось»: the deck opens with a card that can be saved; a swipe to the right confirms it and «Вернуть» in the
//! header brings it back on top; a short slow swipe springs back, a fling decides by its speed, a left swipe is «Не
//! еда». Pans come as gpui's recognizer emits them (the first step just past the 8 pt slop, locked to its axis, then
//! the momentum of the fling at the start point): the momentum never moves the next card. Two confirms in a row keep
//! two undo windows; a long press opens a card's menu; pulling the card down refreshes the list; the pencil opens S16
//! with the composer focused, and back from it its card is on top.
//!
//! S16: the menu splits the lunch over 3 days, a typed correction goes to the AI and comes back as 517, a
//! refinement chip that asks the AI, one that applies at once (ADR-0004) and its «Отменить», the draft's grams
//! applied at once, a product from S42 «Добавить продукт» added at once, the composer's mic records and sends, a recording ends
//! when the screen is left, «Записать» returns to the inbox with its toast. S19 adds a container of water and sends a typed
//! meal; S20 asks for the microphone, records with a live transcript and sends, and a recording closed by the scrim
//! is thrown away. S22 saves 60 g of turkey and a held «+» stops when the finger lifts; S21's photo flick does not
//! scroll the page; «Сохранить правку» saves an edit of the meal on S21 and on its card in «Нашлось»; S21 deletes
//! the meal with «Вернуть». S30 shows every line, saves a line's fix and deletes the receipt through its dialog.
//! S17's «Что приготовить» opens S41: a typed pantry gets a recipe, a follow-up its own answer, «Другой запрос»
//! clears the thread and «Из купленного» cooks from the receipts.

use gpui::{
    AppContext as _, AsyncApp, InputEvent as _, LongPressEvent, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, TouchPhase, point, px,
};
use hz_ui::{
    marks,
    screens::capture::store::VoicePhase,
    shell::routes::Route,
    stores::{Intent, VoiceFor},
};

use crate::e2e::Run;

/// gpui-pre's touch slop: the first scroll step of a pan carries a little more than this.
const SLOP: f32 = 9.;

/// One scroll step of gpui's pan recognizer at `at`.
fn touch(r: &Run, at: Point<Pixels>, d: (f32, f32), phase: TouchPhase, cx: &mut AsyncApp) {
    let ev = gpui::ScrollEvent {
        position: at,
        delta: gpui::ScrollDelta::Pixels(point(px(d.0), px(d.1))),
        modifiers: Modifiers::default(),
        touch_phase: phase,
        source: gpui::ScrollSource::Touch,
    };
    let h = r.handle;
    cx.update(|cx| {
        let _ = cx.update_window(h, |_, window, cx| {
            window.dispatch_event(ev.to_platform_input(), cx)
        });
    });
}

fn long_press_event(r: &Run, at: Point<Pixels>, phase: TouchPhase, cx: &mut AsyncApp) {
    let ev = LongPressEvent {
        phase,
        start_position: at,
        position: at,
    };
    let h = r.handle;
    cx.update(|cx| {
        let _ = cx.update_window(h, |_, window, cx| {
            window.dispatch_event(ev.to_platform_input(), cx)
        });
    });
}

/// Where to touch `mark`: its centre, kept inside the list (above the tab bar and the dock).
async fn touch_point(r: &mut Run, mark: &str, cx: &mut AsyncApp) -> Option<Point<Pixels>> {
    r.scroll_into_view(mark, cx).await;
    // A swipe does not start while the list still moves.
    r.pause(200, cx).await;
    r.draw(cx);
    let Some(b) = marks::bounds(mark) else {
        r.check(&format!("touch {mark}"), false, marks::names().join(","));
        return None;
    };
    let top = f32::from(b.origin.y).max(150.);
    let bottom = f32::from(b.origin.y + b.size.height).min(600.);
    Some(point(b.center().x, px((top + bottom) / 2.)))
}

/// The old driver's pan: the first step already 30 px long, no momentum; the finger rests before it lifts, so that
/// only the way counts.
pub(crate) async fn pan(r: &mut Run, mark: &str, steps: &[(f32, f32)], cx: &mut AsyncApp) -> bool {
    pan_for(r, mark, steps, 150, cx).await
}

/// The same, thrown: the finger lifts while it moves.
async fn fling(r: &mut Run, mark: &str, steps: &[(f32, f32)], cx: &mut AsyncApp) -> bool {
    pan_for(r, mark, steps, 0, cx).await
}

async fn pan_for(
    r: &mut Run,
    mark: &str,
    steps: &[(f32, f32)],
    rest_ms: u64,
    cx: &mut AsyncApp,
) -> bool {
    let Some(at) = touch_point(r, mark, cx).await else {
        return false;
    };
    for (i, d) in steps.iter().enumerate() {
        let phase = if i == 0 {
            TouchPhase::Started
        } else {
            TouchPhase::Moved
        };
        touch(r, at, *d, phase, cx);
        // A thrown card: a slow debug frame between the steps would be a slow finger.
        if rest_ms > 0 {
            r.pause(16, cx).await;
        }
    }
    if rest_ms > 0 {
        r.pause(rest_ms, cx).await;
    }
    touch(r, at, (0., 0.), TouchPhase::Ended, cx);
    r.pause(40, cx).await;
    true
}

/// A pan as gpui-pre emits it at `at`: `dir` (a unit step) for `total` points, its first step just past the
/// slop, then `momentum` steps of the fling at the start point and the momentum's own end.
async fn pan_at(
    r: &mut Run,
    at: Point<Pixels>,
    dir: (f32, f32),
    total: f32,
    momentum: &[f32],
    cx: &mut AsyncApp,
) {
    let step = |v: f32| (dir.0 * v, dir.1 * v);
    touch(r, at, step(SLOP), TouchPhase::Started, cx);
    r.pause(16, cx).await;
    let mut left = total - SLOP;
    while left > 0. {
        let v = left.min(20.);
        touch(r, at, step(v), TouchPhase::Moved, cx);
        r.pause(16, cx).await;
        left -= v;
    }
    touch(r, at, (0., 0.), TouchPhase::Ended, cx);
    r.pause(16, cx).await;
    for v in momentum {
        touch(r, at, step(*v), TouchPhase::Moved, cx);
        r.pause(16, cx).await;
    }
    if !momentum.is_empty() {
        touch(r, at, (0., 0.), TouchPhase::Ended, cx);
    }
    r.pause(60, cx).await;
}

/// A press and release at `at` (a tap on the scrim, outside any mark).
async fn tap_at(r: &mut Run, at: Point<Pixels>, cx: &mut AsyncApp) {
    let h = r.handle;
    let send = |ev: gpui::PlatformInput, cx: &mut AsyncApp| {
        cx.update(|cx| {
            let _ = cx.update_window(h, |_, window, cx| window.dispatch_event(ev, cx));
        })
    };
    send(
        MouseMoveEvent {
            position: at,
            pressed_button: None,
            modifiers: Modifiers::default(),
        }
        .to_platform_input(),
        cx,
    );
    r.pause(16, cx).await;
    send(
        MouseDownEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        }
        .to_platform_input(),
        cx,
    );
    r.pause(16, cx).await;
    send(
        MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::default(),
            click_count: 1,
        }
        .to_platform_input(),
        cx,
    );
    r.pause(30, cx).await;
}

/// A long press on `mark`: Started at its centre, `hold_ms` of frames, then Ended.
pub(crate) async fn long_press(r: &mut Run, mark: &str, hold_ms: u64, cx: &mut AsyncApp) -> bool {
    r.scroll_into_view(mark, cx).await;
    r.draw(cx);
    let Some(b) = marks::bounds(mark) else {
        r.check(
            &format!("long press {mark}"),
            false,
            marks::names().join(","),
        );
        return false;
    };
    let at = b.center();
    long_press_event(r, at, TouchPhase::Started, cx);
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_millis(hold_ms) {
        r.pause(16, cx).await;
    }
    long_press_event(r, at, TouchPhase::Ended, cx);
    r.pause(16, cx).await;
    true
}

fn y_of(mark: &str) -> Option<f32> {
    marks::bounds(mark).map(|b| f32::from(b.origin.y))
}

fn visible(r: &Run, cx: &mut AsyncApp) -> Vec<i64> {
    r.read(cx, |env, cx| {
        env.stores
            .inbox
            .read(cx)
            .visible()
            .iter()
            .map(|d| d.id)
            .collect()
    })
}

fn toast(r: &Run, cx: &mut AsyncApp) -> Option<String> {
    r.read(cx, |env, cx| {
        env.stores
            .toasts
            .read(cx)
            .current()
            .map(|t| t.text.to_string())
    })
}

fn voice(r: &Run, cx: &mut AsyncApp) -> Option<(VoiceFor, VoicePhase)> {
    r.read(cx, |env, cx| {
        env.stores
            .capture
            .read(cx)
            .voice()
            .map(|v| (v.purpose, v.phase.clone()))
    })
}

fn thread_len(r: &Run, id: i64, cx: &mut AsyncApp) -> usize {
    r.read(cx, |env, cx| {
        env.stores
            .capture
            .read(cx)
            .detail(id)
            .map_or(0, |d| d.thread.len())
    })
}

async fn push(r: &mut Run, route: Route, cx: &mut AsyncApp) {
    let nav = r.env.nav.clone();
    cx.update(|cx| nav.update(cx, |n, cx| n.push(route, cx)));
    r.settle(3, cx).await;
}

async fn back(r: &mut Run, cx: &mut AsyncApp) {
    let nav = r.env.nav.clone();
    cx.update(|cx| {
        nav.update(cx, |n, cx| {
            n.back(cx);
        })
    });
    r.settle(2, cx).await;
}

async fn noon(r: &mut Run, cx: &mut AsyncApp) {
    cx.update(|cx| {
        let env = r.env.clone();
        hz_ui::mock::MockStores::apply(hz_ui::mock::Moment::Noon, &env.stores, cx);
    });
    r.settle(2, cx).await;
}

async fn wait_ai(r: &mut Run, id: i64, cx: &mut AsyncApp) {
    r.wait("the AI answers", 5, cx, |env, cx| {
        env.stores
            .capture
            .read(cx)
            .detail(id)
            .is_some_and(|d| !d.recounting)
    })
    .await;
}

/// Puts the card of draft `id` on top of the deck of «Нашлось», as a notification or its S16 does.
pub(crate) async fn on_top(r: &mut Run, id: i64, cx: &mut AsyncApp) {
    let inbox = r.env.stores.inbox.clone();
    cx.update(|cx| {
        inbox.update(cx, |s, cx| {
            s.focus(id);
            cx.notify();
        })
    });
    r.pause(500, cx).await;
}

/// The draft on top of the deck.
fn top(r: &mut Run, cx: &mut AsyncApp) -> Option<i64> {
    r.draw(cx);
    marks::names().iter().find_map(|n| {
        n.strip_prefix("S13-swipe-")
            .or(n.strip_prefix("S13-card-"))
            .and_then(|id| id.parse().ok())
    })
}

/// «Вернуть» in the header of «Нашлось», and the card's way back.
pub(crate) async fn undo(r: &mut Run, cx: &mut AsyncApp) -> bool {
    let there = r.click("S13-undo", cx).await;
    r.pause(700, cx).await;
    there
}

/// The swipes and the other gestures of «Нашлось».
async fn inbox(r: &mut Run, cx: &mut AsyncApp) {
    let first = top(r, cx);
    r.check(
        "the deck opens with a card that can be saved, what is on its way is a line",
        matches!(first, Some(101 | 102)) && marks::bounds("S13-way").is_some(),
        format!("{first:?} {}", marks::names().join(",")),
    );
    // What is on its way: unfolded, folded again.
    r.click("S13-way", cx).await;
    r.pause(100, cx).await;
    let open = marks::bounds("S13-card-103").is_some();
    r.shot("way-open", cx);
    r.click("S13-way", cx).await;
    r.pause(100, cx).await;
    r.check(
        "the line of what is on its way opens and closes",
        open && marks::bounds("S13-card-103").is_none(),
        marks::names().join(","),
    );
    // The edge of the next card puts the top one off; twice round it is back.
    let a = top(r, cx);
    r.click("S13-next", cx).await;
    r.pause(600, cx).await;
    let b = top(r, cx);
    r.click("S13-next", cx).await;
    r.pause(600, cx).await;
    let c = top(r, cx);
    r.check(
        "the edge of the next card puts the top one off",
        a != b && a == c,
        format!("{a:?} → {b:?} → {c:?}"),
    );
    // A right swipe past 96 confirms the lunch; «Вернуть» in the header brings it back on top.
    on_top(r, 102, cx).await;
    pan(r, "S13-swipe-102", &[(30., 0.), (40., 0.), (40., 0.)], cx).await;
    r.shot("swipe-leaving", cx);
    r.pause(400, cx).await;
    let v = visible(r, cx);
    r.check(
        "swipe right confirms the lunch",
        !v.contains(&102),
        format!("{v:?}"),
    );
    let t = toast(r, cx);
    r.check(
        "it says «Записал обед · 553 ккал», in the header and over no button",
        t.as_deref()
            == Some(hz_core::t!(
                "Записал обед · 553\u{00A0}ккал",
                "Logged lunch · 553\u{00A0}kcal"
            ))
            && marks::bounds("S13-undo").is_some()
            && marks::bounds("toast-action").is_none(),
        format!("{t:?}"),
    );
    r.shot("swipe-confirmed", cx);
    undo(r, cx).await;
    let v = visible(r, cx);
    let now = top(r, cx);
    r.check(
        "«Вернуть» returns it on top",
        v.contains(&102) && now == Some(102),
        format!("{v:?} top {now:?}"),
    );
    // Short of the threshold and slow: nothing happens.
    pan(r, "S13-swipe-102", &[(30., 0.), (30., 0.), (0., 0.)], cx).await;
    r.pause(700, cx).await;
    let v = visible(r, cx);
    r.check(
        "a short swipe springs back",
        v.contains(&102),
        format!("{v:?}"),
    );
    // As short, but thrown.
    fling(r, "S13-swipe-102", &[(20., 0.), (20., 0.), (20., 0.)], cx).await;
    let v = visible(r, cx);
    r.check(
        "a fling decides by its speed",
        !v.contains(&102),
        format!("{v:?}"),
    );
    undo(r, cx).await;
    // A vertical pan is not a swipe.
    on_top(r, 101, cx).await;
    pan(r, "S13-swipe-101", &[(0., -30.), (0., -60.)], cx).await;
    let v = visible(r, cx);
    r.check(
        "a vertical pan is not a swipe",
        v.contains(&101),
        format!("{v:?}"),
    );
    // Left = «Не еда».
    pan(r, "S13-swipe-101", &[(-30., 0.), (-90., 0.)], cx).await;
    let v = visible(r, cx);
    let t = toast(r, cx);
    r.check(
        "swipe left: «Не еда»",
        !v.contains(&101)
            && t.as_deref()
                == Some(hz_core::t!(
                    "Не еда — убрал. Это фото больше не загружу",
                    "Not food — removed. I won't upload this photo again"
                )),
        format!("{v:?} {t:?}"),
    );
    undo(r, cx).await;
    let v = visible(r, cx);
    let t = toast(r, cx);
    r.check(
        "«Вернуть» brings it back, the word of it goes",
        v.contains(&101) && t.is_none() && marks::bounds("S13-undo").is_none(),
        format!("{v:?} {t:?}"),
    );

    // gpui's own pans: a sideways one past the threshold confirms, and its momentum moves nothing of the next card.
    on_top(r, 102, cx).await;
    let Some(at) = touch_point(r, "S13-swipe-102", cx).await else {
        return;
    };
    pan_at(r, at, (1., 0.), 110., &[], cx).await;
    r.pause(600, cx).await;
    let v = visible(r, cx);
    let x0 = marks::bounds("S13-swipe-101");
    for _ in 0..3 {
        touch(r, at, (40., 0.), TouchPhase::Moved, cx);
        r.pause(16, cx).await;
    }
    touch(r, at, (0., 0.), TouchPhase::Ended, cx);
    r.pause(200, cx).await;
    let x1 = marks::bounds("S13-swipe-101");
    r.check(
        "gpui's swipe past 96 confirms, its momentum moves nothing",
        !v.contains(&102) && visible(r, cx).contains(&101) && x0.is_some() && x0 == x1,
        format!("{v:?} {x0:?} → {x1:?}"),
    );
    undo(r, cx).await;

    // Two decisions in a row: each keeps its undo window, «Вернуть» takes back the last one first.
    on_top(r, 101, cx).await;
    r.click("draft-101-confirm", cx).await;
    r.pause(100, cx).await;
    r.click("draft-102-confirm", cx).await;
    r.pause(100, cx).await;
    let v = visible(r, cx);
    r.check(
        "two confirms: both cards wait",
        !v.contains(&101) && !v.contains(&102),
        format!("{v:?}"),
    );
    undo(r, cx).await;
    let v = visible(r, cx);
    r.check(
        "«Вернуть» takes back the last one",
        v.contains(&102) && !v.contains(&101),
        format!("{v:?}"),
    );
    undo(r, cx).await;
    let v = visible(r, cx);
    r.check(
        "and then the one before",
        v.contains(&102) && v.contains(&101),
        format!("{v:?}"),
    );
    // The first window ends on its own while the second goes on.
    on_top(r, 101, cx).await;
    r.click("draft-101-confirm", cx).await;
    r.pause(2500, cx).await;
    r.click("draft-102-confirm", cx).await;
    r.wait("the first window ends", 9, cx, |env, cx| {
        !env.stores.inbox.read(cx).drafts.iter().any(|d| d.id == 101)
    })
    .await;
    let (sent_101, kept_102) = r.read(cx, |env, cx| {
        let s = env.stores.inbox.read(cx);
        (
            !s.drafts.iter().any(|d| d.id == 101),
            s.is_held(102) && s.drafts.iter().any(|d| d.id == 102),
        )
    });
    r.check(
        "the first went out when its window ended, the second still waits",
        sent_101 && kept_102,
        format!("101 sent {sent_101}, 102 held {kept_102}"),
    );
    r.shot("second-undo-window", cx);
    undo(r, cx).await;
    let v = visible(r, cx);
    r.check(
        "«Вернуть» of the second brings it back",
        v.contains(&102),
        format!("{v:?}"),
    );
    noon(r, cx).await;

    // A long press opens the card's menu; «Не моё» with «Вернуть».
    on_top(r, 102, cx).await;
    long_press(r, "S13-swipe-102", 50, cx).await;
    r.pause(100, cx).await;
    let menu = [
        "S13-menu-split",
        "S13-menu-time",
        "S13-menu-later",
        "S13-menu-not-mine",
        "S13-menu-delete",
    ]
    .iter()
    .all(|m| marks::bounds(m).is_some());
    r.check(
        "long press: the card's menu",
        menu,
        marks::names().join(","),
    );
    r.shot("card-menu", cx);
    r.click("S13-menu-not-mine", cx).await;
    let t = toast(r, cx);
    r.check(
        "«Не моё» from the menu",
        t.as_deref() == Some(hz_core::t!("Не моё — убрал", "Not mine — removed"))
            && !visible(r, cx).contains(&102),
        format!("{t:?}"),
    );
    undo(r, cx).await;

    // Pull to refresh: the card pulled down.
    let list = point(px(200.), px(400.));
    pan_at(r, list, (0., 1.), 140., &[], cx).await;
    let refreshing = r.read(cx, |env, cx| env.stores.inbox.read(cx).refreshing);
    r.shot("pull-refresh", cx);
    r.check(
        "pull to refresh asks for the list",
        refreshing,
        String::new(),
    );
    r.wait("the list arrives", 5, cx, |env, cx| {
        !env.stores.inbox.read(cx).refreshing
    })
    .await;

    // The pencil opens S16 with the composer focused: what is typed goes out as a correction.
    let n0 = thread_len(r, 102, cx);
    on_top(r, 102, cx).await;
    r.click("draft-102-correct", cx).await;
    r.settle(2, cx).await;
    r.type_text("Сметаны было две ложки", cx).await;
    r.press_enter(cx).await;
    let n1 = thread_len(r, 102, cx);
    r.check(
        "the pencil focuses S16's composer",
        n1 == n0 + 1,
        format!("{n0} → {n1}"),
    );
    wait_ai(r, 102, cx).await;
    back(r, cx).await;
    let now = top(r, cx);
    r.check(
        "back from its S16 the draft is on top",
        now == Some(102),
        format!("{now:?}"),
    );
    noon(r, cx).await;
    // The mic of a card's question: S16 opens with its session going (the microphone primer of the first use);
    // leaving S16 ends it.
    on_top(r, 101, cx).await;
    r.click("draft-101-voice", cx).await;
    r.settle(2, cx).await;
    let v0 = voice(r, cx);
    let on_s16 = r.read(cx, |env, cx| {
        let gate = env.stores.session.read(cx).gate;
        env.nav.read(cx).current(gate) == Route::Draft { id: 101 }
    });
    back(r, cx).await;
    let v1 = voice(r, cx);
    r.check(
        "the question's mic opens S16 with its session, leaving ends it",
        on_s16
            && v0
                .as_ref()
                .is_some_and(|v| v.0 == VoiceFor::Amend { id: 101 })
            && v1.is_none(),
        format!("{on_s16} {v0:?} → {v1:?}"),
    );
    // A changed draft (STALE_VERSION) is out of «Записать все» until it has been on screen for a moment.
    let inbox = r.env.stores.inbox.clone();
    cx.update(|cx| {
        inbox.update(cx, |s, cx| {
            if let Some(fresh) = s.drafts.iter().find(|d| d.id == 102).cloned() {
                s.mark_stale(fresh, 560, cx);
            }
        })
    });
    let all = |r: &Run, cx: &mut AsyncApp| {
        r.read(cx, |env, cx| {
            env.stores
                .inbox
                .read(cx)
                .confirmable_all()
                .map_or(0, |a| a.items.len())
        })
    };
    let n0 = all(r, cx);
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_millis(1800) {
        r.pause(50, cx).await;
    }
    let n1 = all(r, cx);
    r.shot("stale-card", cx);
    r.check(
        "a STALE card rejoins «Записать все» after a look",
        n0 == 1 && n1 == 2,
        format!("{n0} → {n1}"),
    );
    noon(r, cx).await;
}

/// S16: the menu, corrections by text, chip, grams and voice, leaving while recording, confirming.
async fn draft(r: &mut Run, cx: &mut AsyncApp) {
    // One photo and a name too long for two lines beside it: the name is whole.
    push(r, Route::Draft { id: 101 }, cx).await;
    r.shot("s16-long-name", cx);
    back(r, cx).await;
    push(r, Route::Draft { id: 102 }, cx).await;
    let have = [
        "S16-confirm",
        "S16-notfood",
        "S16-composer",
        "S16-composer-send",
        "S16-menu",
        "S16-item-3",
    ]
    .iter()
    .all(|m| marks::bounds(m).is_some());
    r.check("S16 marks", have, marks::names().join(","));
    r.shot("s16", cx);
    r.click("S16-menu", cx).await;
    r.pause(100, cx).await;
    let menu = [
        "S16-menu-split",
        "S16-menu-time",
        "S16-menu-not-mine",
        "S16-menu-duplicate",
        "S16-menu-delete",
    ]
    .iter()
    .all(|m| marks::bounds(m).is_some());
    r.check("S16 menu items", menu, marks::names().join(","));
    r.shot("s16-menu", cx);
    r.click("S16-menu-split", cx).await;
    r.settle(2, cx).await;
    r.click("S16-split-plus", cx).await;
    r.shot("s16-split", cx);
    r.click("S16-split-save", cx).await;
    let days = r.read(cx, |env, cx| {
        env.stores
            .capture
            .read(cx)
            .detail(102)
            .map(|d| d.split_days)
    });
    r.check("split over 3 days", days == Some(3), format!("{days:?}"));
    r.shot("s16-split-done", cx);
    // A typed correction: the thread grows, the AI answers (mock: 1,5 s).
    r.click("S16-composer", cx).await;
    r.type_text("Это была индейка, а не сельдь", cx).await;
    r.press_enter(cx).await;
    r.pause(100, cx).await;
    let rec = r.read(cx, |env, cx| {
        env.stores
            .capture
            .read(cx)
            .detail(102)
            .map(|d| (d.thread.len(), d.recounting))
    });
    r.check(
        "the correction goes out, the AI re-runs",
        rec == Some((1, true)),
        format!("{rec:?}"),
    );
    r.shot("s16-recounting", cx);
    wait_ai(r, 102, cx).await;
    let kcal = r.read(cx, |env, cx| {
        env.stores
            .inbox
            .read(cx)
            .drafts
            .iter()
            .find(|d| d.id == 102)
            .and_then(|d| d.proposal.as_ref().map(|p| p.kcal))
    });
    r.check(
        "517 after the turkey",
        kcal == Some(517),
        format!("{kcal:?}"),
    );
    r.shot("s16-answered", cx);
    // A refinement chip: the AI re-runs with it.
    let inbox = r.env.stores.inbox.clone();
    cx.update(|cx| {
        inbox.update(cx, |s, cx| {
            if let Some(d) = s.drafts.iter_mut().find(|d| d.id == 102) {
                d.refinements = vec!["порция больше".into()];
            }
            cx.notify();
        })
    });
    r.pause(100, cx).await;
    r.click("S16-refine-0", cx).await;
    let sent = r.read(cx, |env, cx| {
        env.stores
            .inbox
            .read(cx)
            .drafts
            .iter()
            .find(|d| d.id == 102)
            .is_some_and(|d| matches!(d.status, hz_ui::model::draft::Status::Processing { .. }))
    });
    r.check("a refinement chip re-runs the AI", sent, String::new());
    r.wait("the refinement is in", 5, cx, |env, cx| {
        env.stores
            .inbox
            .read(cx)
            .drafts
            .iter()
            .any(|d| d.id == 102 && d.status == hz_ui::model::draft::Status::Ready)
    })
    .await;
    // ADR-0004: a chip that carries its correction applies at once (no AI run), «Отменить» brings it back.
    let shown = |r: &Run, cx: &mut AsyncApp| {
        r.read(cx, |env, cx| {
            env.stores.inbox.read(cx).shown_draft(102).map(|d| {
                (
                    d.proposal.as_ref().map(|p| p.kcal).unwrap_or(0),
                    d.version,
                    matches!(d.status, hz_ui::model::draft::Status::Processing { .. }),
                    d.refinements.len(),
                )
            })
        })
    };
    cx.update(|cx| {
        inbox.update(cx, |s, cx| {
            if let Some(d) = s.drafts.iter_mut().find(|d| d.id == 102) {
                let pr = d.proposal.clone().unwrap();
                let key = pr.meal_pb().items[1].key.clone();
                d.refinements = vec!["Сметаны 60 г".into()];
                d.refinement_patches = vec![hz_ui::mock::instant(
                    &pr,
                    "r0",
                    "Сметаны 60 г",
                    vec![hz_core::patch::set_grams(&key, 60.)],
                )];
            }
            cx.notify();
        })
    });
    r.pause(100, cx).await;
    let before = shown(r, cx);
    r.shot("s16-instant-chip", cx);
    r.click("S16-refine-0", cx).await;
    let now = shown(r, cx);
    r.check(
        "an instant chip changes the total at once, no AI run, the chip goes",
        matches!((before, now), (Some((k0, v0, _, 1)), Some((k1, v1, false, 0))) if k1 > k0 && v1 == v0),
        format!("{before:?} → {now:?}"),
    );
    let t = toast(r, cx);
    r.check(
        "its undo toast names it and the new total",
        t.as_deref()
            .is_some_and(|t| t.starts_with(hz_core::t!("Учёл: сметаны 60", "Applied: сметаны 60"))),
        format!("{t:?}"),
    );
    r.shot("s16-instant-applied", cx);
    r.wait("the server's answer (version + 1)", 3, cx, |env, cx| {
        env.stores
            .inbox
            .read(cx)
            .drafts
            .iter()
            .any(|d| d.id == 102 && d.version > before.map(|b| b.1).unwrap_or(0) && d.can_undo)
    })
    .await;
    r.click("toast-action", cx).await;
    r.pause(600, cx).await;
    let undone = shown(r, cx);
    r.check(
        "«Отменить» brings the total back",
        matches!((before, undone), (Some((k0, ..)), Some((k2, ..))) if k0 == k2),
        format!("{before:?} → {undone:?}"),
    );
    // The draft's item sheet: +5 g applies at once (no AI run, the thread stays).
    let n0 = thread_len(r, 102, cx);
    let k0 = shown(r, cx).map(|s| s.0).unwrap_or(0);
    r.click("S16-item-3", cx).await;
    r.settle(2, cx).await;
    r.click("S16-grams-plus", cx).await;
    r.shot("s16-grams", cx);
    r.click("S16-grams-save", cx).await;
    let n1 = thread_len(r, 102, cx);
    let k1 = shown(r, cx).map(|s| s.0).unwrap_or(0);
    r.check(
        "the grams of a draft apply at once, without the AI",
        n1 == n0 && k1 > k0,
        format!("thread {n0} → {n1}, kcal {k0} → {k1}"),
    );
    r.pause(600, cx).await;
    // S42: a product from the history at its usual portion, then «Добавить».
    r.click("S16-add", cx).await;
    r.settle(2, cx).await;
    r.wait("the frequent products", 3, cx, |env, cx| {
        !env.stores.meals.read(cx).foods.foods.is_empty()
    })
    .await;
    r.shot("s42", cx);
    let have = ["S42-query", "S42-food-0", "S42-manual"]
        .iter()
        .all(|m| marks::bounds(m).is_some());
    r.check("S42 marks", have, marks::names().join(","));
    r.click("S42-food-2", cx).await;
    r.settle(2, cx).await;
    r.shot("s42-new-item", cx);
    let k2 = shown(r, cx).map(|s| s.0).unwrap_or(0);
    r.click("S16-new-save", cx).await;
    let added = r.read(cx, |env, cx| {
        env.stores
            .inbox
            .read(cx)
            .shown_draft(102)
            .and_then(|d| d.proposal)
            .map(|p| {
                let name = hz_core::t!("Творог", "Cottage cheese");
                (p.kcal, p.items.iter().any(|i| i.name.starts_with(name)))
            })
    });
    r.check(
        "a product from S42 joins the draft at once",
        added.is_some_and(|(k, has)| has && k > k2),
        format!("{k2} → {added:?}"),
    );
    r.pause(600, cx).await;
    // The composer's mic: the primer, recording, «send» → the transcript as a correction.
    let n0 = thread_len(r, 102, cx);
    r.click("S16-composer-send", cx).await;
    r.pause(100, cx).await;
    r.click("S16-mic-primer-allow", cx).await;
    r.pause(700, cx).await;
    let v = voice(r, cx);
    r.check(
        "S16's mic records for the draft",
        v == Some((VoiceFor::Amend { id: 102 }, VoicePhase::Recording)),
        format!("{v:?}"),
    );
    r.shot("s16-recording", cx);
    r.click("S16-composer-send", cx).await;
    r.wait("the voice correction", 5, cx, |env, cx| {
        env.stores.capture.read(cx).voice().is_none()
    })
    .await;
    wait_ai(r, 102, cx).await;
    let n1 = thread_len(r, 102, cx);
    r.check(
        "the recording goes as a correction, the AI answers",
        n1 == n0 + 2,
        format!("{n0} → {n1}"),
    );
    // Recording, then back: the recording ends with the screen.
    r.click("S16-composer-send", cx).await;
    r.pause(300, cx).await;
    let v0 = voice(r, cx);
    back(r, cx).await;
    r.pause(300, cx).await;
    let v1 = voice(r, cx);
    r.check(
        "leaving S16 while recording throws the recording away",
        v0.as_ref().is_some_and(|v| v.1 == VoicePhase::Recording) && v1.is_none(),
        format!("{v0:?} → {v1:?}"),
    );
    // Confirm from S16: back to the inbox with the undo toast.
    push(r, Route::Draft { id: 102 }, cx).await;
    r.click("S16-confirm", cx).await;
    r.settle(2, cx).await;
    let t = toast(r, cx);
    r.check(
        "confirm from S16",
        t.as_deref().is_some_and(|t| {
            t.starts_with(hz_core::t!("Записал обед на 3", "Logged lunch over 3"))
        }),
        format!("{t:?}"),
    );
}

/// S19 and S20.
async fn capture(r: &mut Run, cx: &mut AsyncApp) {
    // S19: the water row adds and closes the sheet.
    r.click("tab-add", cx).await;
    r.settle(2, cx).await;
    let tiles = [
        "S19-camera",
        "S19-gallery",
        "S19-text",
        "S19-voice",
        "S19-repeat",
        "S19-receipt",
        "S19-water-other",
        "S19-close",
    ]
    .iter()
    .all(|m| marks::bounds(m).is_some());
    r.check("S19 marks", tiles, marks::names().join(","));
    let before = r.read(cx, |env, cx| env.stores.today.read(cx).day.water.ml);
    // The person's own containers stand there once there are any.
    let (water, ml) = r.read(cx, |env, cx| {
        env.stores
            .containers
            .read(cx)
            .quick(3)
            .first()
            .map_or((String::new(), 0), |c| {
                (format!("S19-container-{}", c.id), i64::from(c.volume_ml))
            })
    });
    r.click(&water, cx).await;
    let after = r.read(cx, |env, cx| env.stores.today.read(cx).day.water.ml);
    r.check(
        "S19: a tap on a container adds it",
        ml > 0 && after == before + ml,
        format!("{before} → {after}"),
    );
    // S19 → text sheet → send.
    r.click("tab-add", cx).await;
    r.settle(2, cx).await;
    r.click("S19-text", cx).await;
    r.settle(2, cx).await;
    r.click("S19-text-field", cx).await;
    r.type_text("два яйца и тост", cx).await;
    r.shot("s19-text", cx);
    let n0 = r.read(cx, |env, cx| env.stores.inbox.read(cx).drafts.len());
    r.click("S19-text-send", cx).await;
    let n1 = r.read(cx, |env, cx| env.stores.inbox.read(cx).drafts.len());
    let t = toast(r, cx);
    r.check(
        "S19 text goes out as a draft",
        n1 == n0 + 1
            && t.as_deref()
                == Some(hz_core::t!(
                    "Отправил — черновик появится в «Нашлось»",
                    "Sent — the draft will show up in Found"
                )),
        format!("{n0}→{n1} {t:?}"),
    );
    // S20: the microphone primer of the first use, recording with a live transcript, sending.
    let capture = r.env.stores.capture.clone();
    cx.update(|cx| capture.update(cx, |c, _| c.mic_primer_seen = false));
    r.click("tab-add", cx).await;
    r.settle(2, cx).await;
    r.click("S19-voice", cx).await;
    r.settle(2, cx).await;
    let primer = voice(r, cx);
    r.check(
        "S20 asks for the microphone first",
        primer == Some((VoiceFor::NewDraft, VoicePhase::Primer)),
        format!("{primer:?}"),
    );
    r.click("S20-allow", cx).await;
    r.pause(1500, cx).await;
    let rec = r.read(cx, |env, cx| {
        env.stores
            .capture
            .read(cx)
            .voice()
            .map(|v| (v.phase.clone(), v.transcript.clone()))
    });
    r.check(
        "S20 records with a live transcript",
        rec.as_ref()
            .is_some_and(|(p, t)| *p == VoicePhase::Recording && !t.is_empty()),
        format!("{rec:?}"),
    );
    r.shot("s20-recording", cx);
    r.click("S20-send", cx).await;
    r.wait("sent", 5, cx, |env, cx| {
        env.stores.capture.read(cx).voice().is_none()
    })
    .await;
    r.settle(1, cx).await;
    let t = toast(r, cx);
    r.check(
        "S20 sends and closes",
        t.as_deref()
            == Some(hz_core::t!(
                "Отправил — черновик появится в «Нашлось»",
                "Sent — the draft will show up in Found"
            )),
        format!("{t:?}"),
    );
    // S20 closed by its scrim while recording: nothing records on, nothing goes out.
    r.click("tab-add", cx).await;
    r.settle(2, cx).await;
    r.click("S19-voice", cx).await;
    r.settle(2, cx).await;
    let v0 = voice(r, cx);
    let n0 = r.read(cx, |env, cx| env.stores.inbox.read(cx).drafts.len());
    tap_at(r, point(px(195.), px(150.)), cx).await;
    r.pause(1200, cx).await;
    let sheet = r.read(cx, |env, cx| env.nav.read(cx).sheet().cloned());
    let v1 = voice(r, cx);
    let n1 = r.read(cx, |env, cx| env.stores.inbox.read(cx).drafts.len());
    r.check(
        "S20 closed by the scrim: the recording is thrown away",
        v0.as_ref().is_some_and(|v| v.1 == VoicePhase::Recording)
            && sheet.is_none()
            && v1.is_none()
            && n1 == n0,
        format!("{v0:?} → sheet {sheet:?}, {v1:?}, drafts {n0}→{n1}"),
    );
}

/// S21 and S22.
async fn meal(r: &mut Run, cx: &mut AsyncApp) {
    // S21 / S22: +10 g of turkey.
    push(r, Route::Meal { id: 3 }, cx).await;
    r.shot("s21", cx);
    r.click("S21-item-3", cx).await;
    r.settle(2, cx).await;
    r.click("S22-plus", cx).await;
    r.click("S22-plus", cx).await;
    r.shot("s22", cx);
    r.click("S22-save", cx).await;
    let g = r.read(cx, |env, cx| {
        env.stores
            .meals
            .read(cx)
            .meal(3)
            .map(|m| (m.items[3].grams, m.kcal()))
    });
    r.check(
        "S22 saves 60 g (lunch 531)",
        g == Some((60., 531)),
        format!("{g:?}"),
    );
    // A held «+» repeats while held and stops when the finger lifts.
    r.click("S21-item-0", cx).await;
    r.settle(2, cx).await;
    let grams = |r: &Run, cx: &mut AsyncApp| {
        r.read(cx, |env, cx| {
            env.stores.meals.read(cx).choosing.map(|c| c.1)
        })
    };
    let g0 = grams(r, cx);
    long_press(r, "S22-plus", 700, cx).await;
    let g1 = grams(r, cx);
    r.pause(800, cx).await;
    let g2 = grams(r, cx);
    r.check(
        "a long press on «+» repeats and stops at the release",
        g1.zip(g0.or(Some(350.))).is_some_and(|(a, b)| a > b) && g1 == g2,
        format!("{g0:?} → held {g1:?} → after {g2:?}"),
    );
    r.click("S22-close", cx).await;
    r.settle(1, cx).await;
    // A sideways flick on the photos goes through them; the page does not scroll.
    let y0 = y_of("S21-item-0");
    pan_at(
        r,
        point(px(195.), px(150.)),
        (-1., 0.),
        70.,
        &[40., 40., 40.],
        cx,
    )
    .await;
    let y1 = y_of("S21-item-0");
    r.check(
        "S21: a photo flick does not scroll the page",
        y0.is_some() && y0 == y1,
        format!("{y0:?} → {y1:?}"),
    );
    // «Сохранить правку» on S21: held with its toast, «Отменить» brings the card back; the meal changes when
    // the window ends (here: the navigation away sends it).
    r.click("S21-composer", cx).await;
    r.type_text("Борща было меньше", cx).await;
    r.press_enter(cx).await;
    r.wait("the EDIT draft", 5, cx, |env, cx| {
        matches!(env.stores.meals.read(cx).edit_draft(3), Some(Some(_)))
    })
    .await;
    let edit = r
        .read(cx, |env, cx| env.stores.meals.read(cx).edit_draft(3))
        .flatten()
        .unwrap_or_default();
    r.settle(1, cx).await;
    r.shot("s21-edit", cx);
    r.click(&format!("draft-{edit}-confirm"), cx).await;
    let t = toast(r, cx);
    let held = r.read(cx, |env, cx| env.stores.inbox.read(cx).is_held(edit));
    r.check(
        "S21 «Сохранить правку» holds the edit with its toast",
        held && t
            .as_deref()
            .is_some_and(|t| t.starts_with(hz_core::t!("Поправил обед", "Fixed lunch"))),
        format!("{t:?} held {held}"),
    );
    r.pause(500, cx).await;
    r.shot("s21-edit-saving", cx);
    let (toast_at, band) = (marks::bounds("toast-action"), marks::bounds("S21-band"));
    r.check(
        "the toast stands above S21's composer",
        toast_at
            .zip(band)
            .is_some_and(|(t, b)| t.origin.y + t.size.height <= b.origin.y),
        format!("{toast_at:?} over {band:?}"),
    );
    r.click("toast-action", cx).await;
    r.pause(200, cx).await;
    let back_again = r.read(cx, |env, cx| {
        env.stores
            .inbox
            .read(cx)
            .visible()
            .iter()
            .any(|d| d.id == edit)
    });
    r.check(
        "«Отменить» puts the edit back on S21",
        back_again && marks::bounds(&format!("draft-{edit}-confirm")).is_some(),
        String::new(),
    );
    r.click(&format!("draft-{edit}-confirm"), cx).await;
    let k0 = r.read(cx, |env, cx| {
        env.stores.meals.read(cx).meal(3).map(|m| m.kcal())
    });
    back(r, cx).await;
    r.pause(300, cx).await;
    let (k1, state, row) = r.read(cx, |env, cx| {
        let m = env.stores.meals.read(cx);
        let row = env
            .stores
            .today
            .read(cx)
            .day
            .meals
            .iter()
            .find(|r| r.id == 3)
            .map(|r| r.kcal);
        (m.meal(3).map(|m| m.kcal()), m.edit_draft(3), row)
    });
    r.check(
        "the saved edit changes the meal and «Сегодня»",
        k1.zip(k0).is_some_and(|(a, b)| a < b) && state.is_none() && row == k1,
        format!("{k0:?} → {k1:?}, edit {state:?}, row {row:?}"),
    );
    // The same from the EDIT card in «Нашлось».
    push(r, Route::Meal { id: 3 }, cx).await;
    r.click("S21-composer", cx).await;
    r.type_text("Хлеба не было, половина", cx).await;
    r.press_enter(cx).await;
    r.wait("the second EDIT draft", 5, cx, |env, cx| {
        matches!(env.stores.meals.read(cx).edit_draft(3), Some(Some(_)))
    })
    .await;
    let edit = r
        .read(cx, |env, cx| env.stores.meals.read(cx).edit_draft(3))
        .flatten()
        .unwrap_or_default();
    let nav = r.env.nav.clone();
    cx.update(|cx| nav.update(cx, |n, cx| n.select(hz_ui::shell::routes::Tab::Inbox, cx)));
    r.settle(2, cx).await;
    on_top(r, edit, cx).await;
    let on_inbox = marks::bounds(&format!("S13-swipe-{edit}"))
        .or(marks::bounds(&format!("S13-card-{edit}")))
        .is_some();
    r.check(
        "the EDIT card waits in «Нашлось»",
        on_inbox,
        marks::names().join(","),
    );
    r.shot("s13-edit-card", cx);
    r.click(&format!("draft-{edit}-confirm"), cx).await;
    let t = toast(r, cx);
    let held = r.read(cx, |env, cx| env.stores.inbox.read(cx).is_held(edit));
    r.check(
        "«Сохранить правку» on the card in «Нашлось»",
        held && t
            .as_deref()
            .is_some_and(|t| t.starts_with(hz_core::t!("Поправил обед", "Fixed lunch"))),
        format!("{t:?} held {held}"),
    );
    let intent = r.read(cx, |env, cx| {
        env.stores.inbox.read(cx).held_intent(edit).cloned()
    });
    r.check(
        "it holds the EDIT draft's ConfirmDraft",
        matches!(intent, Some(Intent::ConfirmDraft { id, .. }) if id == edit),
        format!("{intent:?}"),
    );
    r.click("S13-undo", cx).await;
    r.click("tab-today", cx).await;
    r.settle(1, cx).await;

    // The menu: delete with undo. A draft confirmed in «Нашлось» above is a meal of the day by now.
    let meals = r.read(cx, |env, cx| env.stores.today.read(cx).day.meals.len());
    push(r, Route::Meal { id: 3 }, cx).await;
    r.click("S21-menu", cx).await;
    r.pause(100, cx).await;
    r.click("S21-menu-delete", cx).await;
    r.settle(1, cx).await;
    let (t, kcal) = (
        toast(r, cx),
        r.read(cx, |env, cx| {
            env.stores.meals.read(cx).meal(3).map(|m| m.kcal())
        }),
    );
    let rows = r.read(cx, |env, cx| env.stores.today.read(cx).day.meals.len());
    r.check(
        "S21 delete: undo toast, the row leaves «Сегодня»",
        kcal.is_some_and(|k| {
            t == Some(hz_core::tf!(
                "Удалил обед · {k}\u{00A0}ккал",
                "Deleted lunch · {k}\u{00A0}kcal"
            ))
        }) && rows + 1 == meals,
        format!("{t:?} {rows} of {meals}"),
    );
    r.click("toast-action", cx).await;
    let rows = r.read(cx, |env, cx| env.stores.today.read(cx).day.meals.len());
    r.check(
        "«Вернуть» puts the meal back",
        rows == meals,
        format!("{rows} of {meals}"),
    );
    // Two deletions in a row: each keeps its own window, «Вернуть» of the second works after the first ends.
    push(r, Route::Meal { id: 3 }, cx).await;
    r.click("S21-menu", cx).await;
    r.pause(100, cx).await;
    r.click("S21-menu-delete", cx).await;
    r.pause(2500, cx).await;
    push(r, Route::Meal { id: 1 }, cx).await;
    r.click("S21-menu", cx).await;
    r.pause(100, cx).await;
    r.click("S21-menu-delete", cx).await;
    r.wait("the first deletion goes out", 9, cx, |env, cx| {
        env.stores.meals.read(cx).meal(3).is_none()
    })
    .await;
    let (gone3, waits1) = r.read(cx, |env, cx| {
        let m = env.stores.meals.read(cx);
        (m.meal(3).is_none(), m.deleting(1) && m.meal(1).is_some())
    });
    r.check(
        "the first deletion went out when its window ended, the second still waits",
        gone3 && waits1,
        format!("3 gone {gone3}, 1 waits {waits1}"),
    );
    r.click("toast-action", cx).await;
    let back1 = r.read(cx, |env, cx| {
        env.stores
            .today
            .read(cx)
            .day
            .meals
            .iter()
            .any(|r| r.id == 1)
    });
    r.check("«Вернуть» of the second deletion", back1, String::new());
}

/// S29 and S30.
async fn receipts(r: &mut Run, cx: &mut AsyncApp) {
    push(r, Route::Receipts, cx).await;
    r.shot("s29", cx);
    r.click("S29-receipt-1", cx).await;
    r.settle(2, cx).await;
    r.click("S30-all", cx).await;
    let exp = r.read(cx, |env, cx| env.stores.receipts.read(cx).expanded(1));
    r.check("S30 «Все 23 позиции»", exp, String::new());
    r.click("S30-line-4", cx).await;
    r.settle(2, cx).await;
    r.shot("s30-line", cx);
    r.click("S30-line-save", cx).await;
    let src = r.read(cx, |env, cx| {
        env.stores
            .receipts
            .read(cx)
            .receipt(1)
            .map(|r| r.lines[3].source)
    });
    r.check(
        "S30 line saved as «поправлено тобой»",
        src == Some(hz_ui::screens::receipts::model::LineSource::User),
        format!("{src:?}"),
    );
    r.click("S30-delete", cx).await;
    r.pause(100, cx).await;
    r.shot("s30-delete", cx);
    r.click("S30-delete-yes", cx).await;
    r.settle(1, cx).await;
    let n = r.read(cx, |env, cx| env.stores.receipts.read(cx).receipts().len());
    let t = toast(r, cx);
    r.check(
        "S30 deleted",
        n == 3
            && t.as_deref()
                == Some(hz_core::t!(
                    "Чек удалён — 23\u{00A0}позиции из журнала покупок",
                    "Receipt deleted: 23\u{00A0}items gone from the purchase log"
                )),
        format!("{n} {t:?}"),
    );
}

/// The answers of S41's thread and whether the AI is still at it.
fn recipe_thread(r: &Run, cx: &mut AsyncApp) -> (Vec<Option<String>>, bool) {
    r.read(cx, |env, cx| {
        let t = &env.stores.recipe.read(cx).thread;
        (
            t.turns.iter().map(|t| t.answer.clone()).collect(),
            t.thinking(),
        )
    })
}

async fn wait_recipe(r: &mut Run, cx: &mut AsyncApp) {
    r.wait("the recipe", 6, cx, |env, cx| {
        let t = &env.stores.recipe.read(cx).thread;
        !t.turns.is_empty() && !t.thinking()
    })
    .await;
    r.settle(1, cx).await;
}

/// S17's «Что приготовить на 905 ккал? ›» → S41: a typed pantry, a follow-up on the answer, «Другой запрос»,
/// «Из купленного».
async fn recipe(r: &mut Run, cx: &mut AsyncApp) {
    let nav = r.env.nav.clone();
    cx.update(|cx| nav.update(cx, |n, cx| n.select(hz_ui::shell::routes::Tab::Today, cx)));
    r.settle(2, cx).await;
    r.scroll_into_view("today-recipe", cx).await;
    r.shot("s17-recipe-row", cx);
    r.click("today-recipe", cx).await;
    r.settle(2, cx).await;
    let route = r.read(cx, |env, cx| {
        env.nav.read(cx).current(hz_ui::stores::Gate::Ready)
    });
    r.check(
        "S17 «Что приготовить» opens S41",
        route == Route::Recipe,
        format!("{route:?}"),
    );
    r.wait("the remainder", 3, cx, |env, cx| {
        env.stores
            .recipe
            .read(cx)
            .context()
            .is_some_and(|c| c.kcal == 905)
    })
    .await;
    r.check(
        "S41: «Из купленного» offered",
        marks::bounds("S41-purchases").is_some(),
        marks::names().join(","),
    );
    r.shot("s41", cx);
    // What is at home, typed: «Думаю…», then the answer (mock: 1,2 s).
    r.click("S41-composer", cx).await;
    r.type_text(
        hz_core::t!("творог, яйца, кабачок", "cottage cheese, eggs, a zucchini"),
        cx,
    )
    .await;
    r.press_enter(cx).await;
    r.pause(100, cx).await;
    let (answers, thinking) = recipe_thread(r, cx);
    r.check(
        "S41: the ask goes out, the AI thinks, the composer is gone",
        answers == vec![None] && thinking && marks::bounds("S41-composer").is_none(),
        format!("{answers:?} {thinking}"),
    );
    r.shot("s41-thinking", cx);
    wait_recipe(r, cx).await;
    let (answers, _) = recipe_thread(r, cx);
    let first = answers.first().cloned().flatten().unwrap_or_default();
    r.check(
        "S41: the answer is on screen",
        first.contains(hz_core::t!(
            "Оладьи из кабачка",
            "Zucchini and cottage cheese fritters"
        )) && marks::bounds("S41-answer-0").is_some(),
        first.chars().take(80).collect(),
    );
    r.shot("s41-answer", cx);
    // A follow-up on it.
    r.click("S41-follow", cx).await;
    r.type_text(hz_core::t!("без духовки", "no oven"), cx).await;
    r.press_enter(cx).await;
    wait_recipe(r, cx).await;
    let (answers, _) = recipe_thread(r, cx);
    let second = answers.get(1).cloned().flatten().unwrap_or_default();
    r.check(
        "S41: the follow-up gets its own answer",
        answers.len() == 2
            && second.contains(hz_core::t!("без духовки", "no oven"))
            && marks::bounds("S41-answer-1").is_some(),
        format!("{} answers", answers.len()),
    );
    r.shot("s41-follow-up", cx);
    // «Другой запрос», then «Из купленного».
    r.click("S41-restart", cx).await;
    let (answers, _) = recipe_thread(r, cx);
    r.check(
        "S41: «Другой запрос» clears the thread",
        answers.is_empty() && marks::bounds("S41-purchases").is_some(),
        format!("{answers:?}"),
    );
    r.click("S41-purchases", cx).await;
    wait_recipe(r, cx).await;
    let (answers, _) = recipe_thread(r, cx);
    let bought = answers.first().cloned().flatten().unwrap_or_default();
    r.check(
        "S41: «Из купленного» cooks from the receipts",
        bought.contains(hz_core::t!("индейкой", "turkey")),
        bought.chars().take(80).collect(),
    );
    r.shot("s41-purchases", cx);
    back(r, cx).await;
}

/// The scenario of `HZ_E2E=food`: signs in, then the inbox, the draft, the sheets, the meal and the receipts.
pub async fn scenario(mut r: Run, cx: &mut AsyncApp) -> bool {
    r.settle(5, cx).await;
    if r.click("login", cx).await {
        r.wait("signed in", 10, cx, |env, cx| {
            env.stores.session.read(cx).gate == hz_ui::stores::Gate::Ready
        })
        .await;
    }
    r.settle(3, cx).await;
    noon(&mut r, cx).await;
    r.click("tab-inbox", cx).await;
    r.settle(3, cx).await;
    inbox(&mut r, cx).await;
    draft(&mut r, cx).await;
    capture(&mut r, cx).await;
    meal(&mut r, cx).await;
    receipts(&mut r, cx).await;
    recipe(&mut r, cx).await;
    r.report();
    println!("e2e food: {}", if r.failed { "FAILED" } else { "PASSED" });
    !r.failed
}

/// The scenario of `HZ_E2E=deck`: the movements of the deck and of S16 with motion on, as film strips to look at, and
/// that the deck comes to rest.
pub async fn film(mut r: Run, cx: &mut AsyncApp) -> bool {
    cx.update(|cx| {
        hz_ui::design::set_reduce_motion(false, cx);
        // Also when this computer asks for less motion.
        cx.set_reduce_motion(false);
    });
    r.settle(3, cx).await;
    r.click("login", cx).await;
    r.wait("signed in", 10, cx, |env, cx| {
        env.stores.session.read(cx).gate == hz_ui::stores::Gate::Ready
    })
    .await;
    noon(&mut r, cx).await;
    let inbox = r.env.stores.inbox.clone();
    // Nothing on its way: its spinner would never rest.
    cx.update(|cx| {
        inbox.update(cx, |s, cx| {
            let mut v = vec![
                hz_ui::mock::syrniki(),
                hz_ui::mock::lunch(),
                hz_ui::mock::dinner(),
            ];
            v[2].photos = hz_ui::mock::mug_needs_answer().photos;
            v[2].photo_count = 1;
            s.set_drafts(v, 3, cx)
        })
    });
    r.click("tab-inbox", cx).await;
    r.settle(4, cx).await;
    on_top(&mut r, 102, cx).await;
    async fn strip(r: &mut Run, name: &str, n: usize, cx: &mut AsyncApp) {
        for i in 0..n {
            r.shot(&format!("{name}-{i}"), cx);
            r.pause(16, cx).await;
        }
    }
    r.pause(900, cx).await;
    let Some(at) = touch_point(&mut r, "S13-swipe-102", cx).await else {
        return false;
    };
    touch(&r, at, (30., 0.), TouchPhase::Started, cx);
    r.shot("swipe-0", cx);
    for i in 1..4 {
        touch(&r, at, (32., 0.), TouchPhase::Moved, cx);
        r.shot(&format!("swipe-{i}"), cx);
    }
    touch(&r, at, (0., 0.), TouchPhase::Ended, cx);
    strip(&mut r, "saved", 5, cx).await;
    r.pause(900, cx).await;
    r.click("S13-undo", cx).await;
    strip(&mut r, "back", 6, cx).await;
    r.pause(1200, cx).await;
    r.click("draft-102-notfood", cx).await;
    strip(&mut r, "not-food", 5, cx).await;
    r.pause(900, cx).await;
    undo(&mut r, cx).await;
    r.pause(1200, cx).await;
    let asked = hz_ui::motion::frames_asked();
    r.pause(50, cx).await;
    let a = r
        .save("rest-a", cx)
        .ok()
        .and_then(|p| std::fs::read(p).ok());
    r.pause(400, cx).await;
    let b = r
        .save("rest-b", cx)
        .ok()
        .and_then(|p| std::fs::read(p).ok());
    let more = hz_ui::motion::frames_asked() - asked;
    r.check(
        "the deck is at rest: no frames asked for, the picture stands",
        more == 0 && a.is_some() && a == b,
        format!("{more} frames, same picture {}", a == b),
    );
    r.click("confirm-all", cx).await;
    strip(&mut r, "all", 8, cx).await;
    r.pause(900, cx).await;
    undo(&mut r, cx).await;
    r.pause(900, cx).await;
    let v = visible(&r, cx);
    r.check("all of them are back", v.len() == 3, format!("{v:?}"));
    push(&mut r, Route::Draft { id: 102 }, cx).await;
    r.click("S16-composer", cx).await;
    r.type_text("Это была индейка, а не сельдь", cx).await;
    r.press_enter(cx).await;
    strip(&mut r, "typing", 4, cx).await;
    wait_ai(&mut r, 102, cx).await;
    strip(&mut r, "counted", 5, cx).await;
    println!("e2e deck: {}", if r.failed { "FAILED" } else { "PASSED" });
    !r.failed
}
