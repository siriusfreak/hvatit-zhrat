//! The fields over the keyboard on the mock (`HZ_E2E=keyboard hvatit --e2e <dir>`, DESIGN.md §9.8). A phone's keyboard
//! leaves a low window, so the window is that low: 375 × 387 (an SE), 320 × 300 (one with Display Zoom).
//!
//! S21: Return (the phones' line break) sends a correction and puts the keyboard away; what was counted stands above
//! the composer's band. Return is done with a field of one line. A save that fails in a sheet with a pinned action (S44, S22, S30's line, S12's manual targets) brings the
//! first wrong field and its message. At 320 × 300 the action of the text, feedback and grams sheets is in the window.
//! In S46 with more lines than fit the caret's line is in view.

use gpui::{
    AppContext as _, AsyncApp, Bounds, InputEvent as _, Modifiers, MouseButton, MouseDownEvent,
    MouseUpEvent, Pixels, Size, point, px, size,
};
use hz_ui::{
    Insets, keyboard, marks,
    screens::meal::grams::GramsOf,
    shell::routes::{Route, Sheet, TargetsStep},
    stores::Gate,
};

use crate::e2e::Run;

async fn window(r: &mut Run, to: Size<Pixels>, cx: &mut AsyncApp) {
    let h = r.handle;
    cx.update(|cx| {
        hz_ui::platform::set_insets(Insets::default(), cx);
        let _ = cx.update_window(h, |_, w, _| w.resize(to));
    });
    r.settle(1, cx).await;
}

fn viewport(r: &Run, cx: &mut AsyncApp) -> Size<Pixels> {
    let h = r.handle;
    cx.update(|cx| {
        cx.update_window(h, |_, w, _| w.viewport_size())
            .unwrap_or_default()
    })
}

fn dispatch(r: &Run, ev: gpui::PlatformInput, cx: &mut AsyncApp) {
    let h = r.handle;
    cx.update(|cx| {
        let _ = cx.update_window(h, |_, w, cx| w.dispatch_event(ev, cx));
    });
}

/// A tap where the mark is, without scrolling to it first.
async fn tap(r: &mut Run, mark: &str, cx: &mut AsyncApp) {
    r.draw(cx);
    let Some(b) = marks::bounds(mark) else {
        let names = marks::names().join(", ");
        return r.check(&format!("tap {mark}"), false, format!("there are: {names}"));
    };
    let position = b.center();
    let down = MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    };
    dispatch(r, down.to_platform_input(), cx);
    r.pause(16, cx).await;
    let up = MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count: 1,
    };
    dispatch(r, up.to_platform_input(), cx);
    r.settle(1, cx).await;
}

async fn wheel(r: &mut Run, dy: f32, cx: &mut AsyncApp) {
    let vp = viewport(r, cx);
    let ev = gpui::ScrollEvent {
        position: point(vp.width / 2., vp.height / 2.),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(dy))),
        modifiers: Modifiers::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    };
    dispatch(r, ev.to_platform_input(), cx);
    r.settle(1, cx).await;
}

fn inside(vp: Size<Pixels>, b: Option<Bounds<Pixels>>) -> bool {
    b.is_some_and(|b| b.top() >= px(0.) && b.bottom() <= vp.height)
}

fn place(b: Option<Bounds<Pixels>>) -> String {
    match b {
        Some(b) => format!("{:.0}…{:.0}", f32::from(b.top()), f32::from(b.bottom())),
        None => "not drawn".into(),
    }
}

/// `mark` lies in the window, whole.
fn in_view(r: &mut Run, what: &str, mark: &str, cx: &mut AsyncApp) {
    r.draw(cx);
    let (vp, b) = (viewport(r, cx), marks::bounds(mark));
    let detail = format!("{mark} {} of {:.0}", place(b), f32::from(vp.height));
    r.check(what, inside(vp, b), detail);
}

/// What the phones do on Return: true when it was Enter.
async fn press_return(r: &mut Run, cx: &mut AsyncApp) -> bool {
    let h = r.handle;
    let done = cx.update(|cx| {
        cx.update_window(h, |_, w, cx| keyboard::press_return(w, cx))
            .unwrap_or(false)
    });
    r.settle(1, cx).await;
    done
}

async fn push(r: &mut Run, route: Route, cx: &mut AsyncApp) {
    let nav = r.env.nav.clone();
    cx.update(|cx| nav.update(cx, |n, cx| n.push(route, cx)));
    r.settle(2, cx).await;
}

async fn open(r: &mut Run, sheet: Sheet, cx: &mut AsyncApp) {
    let nav = r.env.nav.clone();
    cx.update(|cx| nav.update(cx, |n, cx| n.open_sheet(sheet, cx)));
    r.settle(2, cx).await;
}

async fn close(r: &mut Run, cx: &mut AsyncApp) {
    let nav = r.env.nav.clone();
    cx.update(|cx| nav.update(cx, |n, cx| n.close_sheet(cx)));
    r.settle(2, cx).await;
}

/// Everything out of the focused field.
async fn clear(r: &mut Run, cx: &mut AsyncApp) {
    let h = r.handle;
    for key in ["cmd-a", "backspace"] {
        cx.update(|cx| {
            let _ = cx.update_window(h, |_, w, cx| {
                w.dispatch_keystroke(gpui::Keystroke::parse(key).expect("a key"), cx)
            });
        });
        r.pause(20, cx).await;
    }
}

async fn composer(r: &mut Run, cx: &mut AsyncApp) {
    push(r, Route::Meal { id: 3 }, cx).await;
    for (i, words) in ["Борща было меньше", "Хлеба не было"]
        .into_iter()
        .enumerate()
    {
        tap(r, "S21-composer", cx).await;
        r.type_text(words, cx).await;
        in_view(r, "S21: the composer while typing", "focused-field", cx);
        let before = r.read(cx, |env, cx| env.stores.meals.read(cx).edit_draft(3));
        let sent = press_return(r, cx).await;
        r.check("S21: Return sends the correction", sent, format!("{sent}"));
        let h = r.handle;
        let typing = cx.update(|cx| {
            cx.update_window(h, |_, w, cx| w.focused(cx).is_some())
                .unwrap_or(true)
        });
        r.check("S21: sent, the keyboard goes", !typing, format!("{typing}"));
        r.wait("the edit's card", 5, cx, move |env, cx| {
            let now = env.stores.meals.read(cx).edit_draft(3);
            matches!(now, Some(Some(_))) && (i > 0 || now != before)
        })
        .await;
        r.pause(400, cx).await;
        let edit = r
            .read(cx, |env, cx| env.stores.meals.read(cx).edit_draft(3))
            .flatten()
            .unwrap_or_default();
        in_view(
            r,
            "S21: what was counted stands above the composer",
            &format!("draft-{edit}-confirm"),
            cx,
        );
        r.shot(&format!("s21-sent-{}", i + 1), cx);
    }
}

/// A failed save: `field` has the focus and is in view with its message.
fn wrong(r: &mut Run, what: &str, field: &str, cx: &mut AsyncApp) {
    r.draw(cx);
    let (vp, b, focus) = (
        viewport(r, cx),
        marks::bounds(field),
        marks::bounds("focused-field"),
    );
    let same = b.zip(focus).is_some_and(|(b, f)| b.contains(&f.center()));
    r.check(
        what,
        same && inside(vp, b),
        format!("{field} {}, the focus {}", place(b), place(focus)),
    );
}

async fn failed_saves(r: &mut Run, cx: &mut AsyncApp) {
    open(r, Sheet::Container { target: None }, cx).await;
    r.scroll_into_view("S44-name", cx).await;
    tap(r, "S44-name", cx).await;
    r.type_text("Кружка", cx).await;
    in_view(r, "S44: «Сохранить» over the keyboard", "S44-save", cx);
    tap(r, "S44-save", cx).await;
    wrong(r, "S44: no volume, the field comes", "S44-volume", cx);
    r.shot("s44-wrong", cx);
    r.type_text("300", cx).await;
    let done = press_return(r, cx).await;
    r.draw(cx);
    let gone = marks::bounds("focused-field").is_none();
    r.check(
        "S44: Return is done with a field",
        done && gone,
        String::new(),
    );
    close(r, cx).await;

    let of = GramsOf::Meal { meal: 3, item: 0 };
    let meals = r.env.stores.meals.clone();
    cx.update(|cx| meals.update(cx, |m, _| m.open_by_hand = Some(of)));
    open(r, Sheet::Grams { meal: 3, item: 0 }, cx).await;
    r.scroll_into_view("S22-carbs", cx).await;
    tap(r, "S22-carbs", cx).await;
    clear(r, cx).await;
    r.type_text("1..2", cx).await;
    tap(r, "S22-name", cx).await;
    wheel(r, 400., cx).await;
    tap(r, "S22-save", cx).await;
    wrong(r, "S22: not a number, the field comes", "S22-carbs", cx);
    r.shot("s22-wrong", cx);
    close(r, cx).await;
    cx.update(|cx| meals.update(cx, |m, _| m.open_by_hand = None));

    let line = Sheet::ReceiptLine {
        receipt: 1,
        line: 4,
    };
    open(r, line, cx).await;
    r.scroll_into_view("S30-line-protein", cx).await;
    tap(r, "S30-line-protein", cx).await;
    clear(r, cx).await;
    r.type_text("99", cx).await;
    r.scroll_into_view("S30-line-carbs", cx).await;
    tap(r, "S30-line-carbs", cx).await;
    clear(r, cx).await;
    r.type_text("99", cx).await;
    tap(r, "S30-line-save", cx).await;
    wrong(r, "S30: too much, the macros come", "S30-line-protein", cx);
    r.shot("s30-wrong", cx);
    close(r, cx).await;

    open(r, Sheet::ManualTargets, cx).await;
    r.scroll_into_view("manual-kcal", cx).await;
    r.click_at("manual-kcal", 0.5, 0.75, cx).await;
    clear(r, cx).await;
    r.type_text("99", cx).await;
    r.click_at("manual-carbs", 0.5, 0.75, cx).await;
    tap(r, "manual-save", cx).await;
    wrong(r, "S12: 99 kcal, the field comes", "manual-kcal", cx);
    r.shot("manual-wrong", cx);
    close(r, cx).await;
}

/// S10: «Дальше» with the sex not chosen, which the keyboard scrolled away: it comes back, the keyboard goes.
async fn wizard(r: &mut Run, cx: &mut AsyncApp) {
    let account = r.env.stores.account.clone();
    push(r, Route::Targets(TargetsStep::About), cx).await;
    cx.update(|cx| account.update(cx, |a, cx| a.edit_draft(|d| d.sex = None, cx)));
    r.settle(1, cx).await;
    r.scroll_into_view("targets-weight", cx).await;
    r.click_at("targets-weight", 0.3, 0.6, cx).await;
    r.click("targets-next", cx).await;
    in_view(r, "S10: no sex chosen, the choice comes", "targets-sex", cx);
    r.draw(cx);
    r.check(
        "S10: the keyboard goes",
        marks::bounds("focused-field").is_none(),
        String::new(),
    );
    cx.update(|cx| {
        account.update(cx, |a, cx| {
            a.edit_draft(
                |d| {
                    d.sex = Some(hz_ui::screens::settings::model::Sex::Male);
                    d.age = None
                },
                cx,
            )
        })
    });
    r.click("targets-next", cx).await;
    wrong(r, "S10: no age, the field comes", "targets-age", cx);
    r.shot("s10-wrong", cx);
}

async fn actions(r: &mut Run, size: &str, cx: &mut AsyncApp) {
    open(r, Sheet::Text, cx).await;
    in_view(r, &format!("{size}: the text's field"), "focused-field", cx);
    in_view(
        r,
        &format!("{size}: the text's «Отправить»"),
        "S19-text-send",
        cx,
    );
    r.type_text("борщ", cx).await;
    let done = press_return(r, cx).await;
    r.check(
        "S19: Return is a new line of the text",
        !done,
        format!("{done}"),
    );
    r.shot(&format!("s19-{size}"), cx);
    let capture = r.env.stores.capture.clone();
    cx.update(|cx| capture.update(cx, |c, cx| c.set_text(String::new(), cx)));
    close(r, cx).await;

    let env = r.env.clone();
    cx.update(|cx| hz_ui::screens::feedback::open_from_settings(&env, cx));
    r.settle(2, cx).await;
    in_view(
        r,
        &format!("{size}: the report's «Отправить»"),
        "S46-send",
        cx,
    );
    in_view(
        r,
        &format!("{size}: the report's caret"),
        "focused-caret",
        cx,
    );
    r.shot(&format!("s46-{size}"), cx);
    for _ in 0..9 {
        r.type_text("строка", cx).await;
        r.press_enter(cx).await;
    }
    in_view(
        r,
        &format!("{size}: the caret's line, last"),
        "focused-caret",
        cx,
    );
    let h = r.handle;
    for _ in 0..9 {
        cx.update(|cx| {
            let _ = cx.update_window(h, |_, w, cx| {
                w.dispatch_keystroke(gpui::Keystroke::parse("up").expect("a key"), cx)
            });
        });
        r.pause(20, cx).await;
    }
    in_view(
        r,
        &format!("{size}: the caret's line, first"),
        "focused-caret",
        cx,
    );
    r.shot(&format!("s46-first-line-{size}"), cx);
    close(r, cx).await;

    open(r, Sheet::Grams { meal: 3, item: 0 }, cx).await;
    in_view(
        r,
        &format!("{size}: the grams' «Сохранить»"),
        "S22-save",
        cx,
    );
    tap(r, "S22-name", cx).await;
    in_view(r, &format!("{size}: the grams' name"), "focused-field", cx);
    in_view(r, &format!("{size}: «Сохранить» with it"), "S22-save", cx);
    r.shot(&format!("s22-{size}"), cx);
    close(r, cx).await;
}

/// S16 with a keyboard over the window (an inset, as on both phones): who was at the newest turn stays there, who
/// scrolled up does too; left with the keyboard up, «Нашлось» is as tall as without it.
async fn insets(r: &mut Run, cx: &mut AsyncApp) {
    use hz_ui::screens::capture::store::{DraftDetail, Turn};
    async fn keyboard_up(r: &mut Run, up: bool, cx: &mut AsyncApp) {
        let mut ins = Insets::IPHONE;
        if up {
            ins.bottom = 336.;
        }
        cx.update(|cx| hz_ui::platform::set_insets(ins, cx));
        r.settle(2, cx).await;
    }
    fn at_end(r: &mut Run, what: &str, want: bool, cx: &mut AsyncApp) {
        r.draw(cx);
        let (thread, band) = (marks::bounds("S16-thread"), marks::bounds("S16-band"));
        let gap = thread
            .zip(band)
            .map(|(t, b)| f32::from(b.top() - t.bottom()));
        let end = gap.is_some_and(|g| (0. ..40.).contains(&g));
        r.check(what, end == want, format!("{gap:?} over the band"));
    }
    window(r, size(px(390.), px(844.)), cx).await;
    keyboard_up(r, false, cx).await;
    let nav = r.env.nav.clone();
    let tab = hz_ui::shell::routes::Tab::Inbox;
    cx.update(|cx| nav.update(cx, |n, cx| n.select(tab, cx)));
    r.settle(2, cx).await;
    r.pause(600, cx).await;
    r.draw(cx);
    let deck = marks::bounds("S13-deck");
    let id = 102;
    let capture = r.env.stores.capture.clone();
    let turn = |i: usize| match i % 2 {
        0 => Turn::Me {
            text: "Сметаны было две ложки".into(),
            voice_secs: None,
        },
        _ => Turn::Ai {
            text: "Понял, сметаны 50 г. Весь обед теперь 585 ккал.".into(),
        },
    };
    let detail = DraftDetail {
        thread: (0..6).map(turn).collect(),
        ..Default::default()
    };
    cx.update(|cx| capture.update(cx, |c, cx| c.set_detail(id, detail, cx)));
    push(r, Route::Draft { id }, cx).await;
    at_end(r, "S16 opens at the newest turn", true, cx);
    tap(r, "S16-composer", cx).await;
    keyboard_up(r, true, cx).await;
    at_end(
        r,
        "S16: the keyboard comes, the newest turn stays",
        true,
        cx,
    );
    r.shot("s16-keyboard", cx);
    keyboard_up(r, false, cx).await;
    at_end(r, "S16: the keyboard goes, the newest turn stays", true, cx);
    wheel(r, 300., cx).await;
    keyboard_up(r, true, cx).await;
    at_end(r, "S16: who scrolled up stays there", false, cx);
    cx.update(|cx| {
        nav.update(cx, |n, cx| {
            n.back(cx);
        })
    });
    r.settle(2, cx).await;
    r.draw(cx);
    let now = marks::bounds("S13-deck");
    r.check(
        "S13: the keyboard of S16 does not squeeze the deck",
        deck.is_some() && deck == now,
        format!("{} → {}", place(deck), place(now)),
    );
    r.shot("s13-after-keyboard", cx);
    keyboard_up(r, false, cx).await;
}

pub async fn scenario(mut r: Run, cx: &mut AsyncApp) -> bool {
    let r = &mut r;
    r.settle(5, cx).await;
    r.click("login", cx).await;
    r.wait("signed in", 10, cx, |env, cx| {
        env.stores.session.read(cx).gate == Gate::Ready
    })
    .await;
    insets(r, cx).await;
    window(r, size(px(375.), px(387.)), cx).await;
    composer(r, cx).await;
    failed_saves(r, cx).await;
    actions(r, "375x387", cx).await;
    wizard(r, cx).await;
    window(r, size(px(320.), px(300.)), cx).await;
    let vp = viewport(r, cx);
    r.check(
        "the window is 320 × 300",
        vp.height == px(300.),
        format!("{vp:?}"),
    );
    actions(r, "320x300", cx).await;
    cx.update(|cx| hz_ui::design::set_text_scale(1.4, cx));
    r.settle(1, cx).await;
    actions(r, "320x300-large", cx).await;
    r.report();
    println!("e2e: {}", if r.failed { "FAILED" } else { "PASSED" });
    !r.failed
}
