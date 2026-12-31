//! «Сообщить о проблеме», the reports and the tour on the mock (ADR-0006), with real taps
//! (`HZ_E2E=feedback hvatit --e2e <dir>`, in Russian or with `--locale en` in English).
//!
//! Settings → «Сообщить о проблеме» opens S46 with the screenshot and the details (the mock collects them), the
//! details unfold, the screenshot goes, the text is typed and «Отправить» closes the sheet with «Спасибо! Отправил
//! — №…». The shake's question: «Сообщить» opens the sheet with its screenshot, «Не спрашивать» turns the setting
//! off, which Settings turns on again. The tour: replayed from Settings card by card, and shown once on its own
//! (skipped, then remembered). The admin: S35 → «Отзывы» → a new report, which opening makes «seen», «Готово».

use gpui::AsyncApp;
use hz_core::{feedback::Status, t};
use hz_ui::{marks, screens::feedback, shell::routes::Route, stores::Gate};

use crate::e2e::Run;

fn route(r: &Run, cx: &mut AsyncApp) -> Route {
    r.read(cx, |env, cx| {
        let gate = env.stores.session.read(cx).gate;
        env.nav.read(cx).current(gate)
    })
}

fn toast(r: &Run, cx: &mut AsyncApp) -> String {
    r.read(cx, |env, cx| {
        env.stores
            .toasts
            .read(cx)
            .current()
            .map(|t| t.text.to_string())
            .unwrap_or_default()
    })
}

fn sheet_open(r: &Run, cx: &mut AsyncApp) -> bool {
    r.read(cx, |env, cx| {
        env.nav.read(cx).sheet() == Some(&hz_ui::shell::routes::Sheet::Feedback)
    })
}

async fn push(r: &mut Run, route: Route, cx: &mut AsyncApp) {
    let nav = r.env.nav.clone();
    cx.update(|cx| nav.update(cx, |n, cx| n.push(route, cx)));
    r.settle(1, cx).await;
}

async fn report(r: &mut Run, cx: &mut AsyncApp) {
    push(r, Route::Settings, cx).await;
    r.scroll_into_view("settings-report", cx).await;
    r.shot("s32-help", cx);
    r.click("settings-report", cx).await;
    r.check("S32 → S46", sheet_open(r, cx), String::new());
    r.wait("the screenshot and the details", 5, cx, |env, cx| {
        env.stores
            .feedback
            .read(cx)
            .draft
            .as_ref()
            .is_some_and(|d| d.shot.is_some() && d.diagnostics.is_some())
    })
    .await;
    r.settle(1, cx).await;
    r.check(
        "S46: «Отправить» is off without a text",
        r.read(cx, |env, cx| {
            env.stores
                .feedback
                .read(cx)
                .draft
                .as_ref()
                .is_some_and(|d| !d.sendable())
        }),
        String::new(),
    );
    let text = t!(
        "Лента не обновилась после подтверждения",
        "The feed did not update after confirming"
    );
    r.click("S46-field", cx).await;
    r.type_text(text, cx).await;
    r.pause(100, cx).await;
    let typed = r.read(cx, |env, cx| {
        env.stores
            .feedback
            .read(cx)
            .draft
            .as_ref()
            .map(|d| d.text.clone())
            .unwrap_or_default()
    });
    r.check("S46: the text is the draft's", typed == text, typed.clone());
    r.shot("s46", cx);
    r.scroll_into_view("S46-details-show", cx).await;
    r.click("S46-details-show", cx).await;
    r.pause(100, cx).await;
    r.check(
        "S46: «Показать» unfolds the details",
        r.read(cx, |env, cx| {
            env.stores
                .feedback
                .read(cx)
                .draft
                .as_ref()
                .is_some_and(|d| d.details_open)
        }),
        String::new(),
    );
    r.shot("s46-details", cx);
    r.scroll_into_view("S46-shot-remove", cx).await;
    r.click("S46-shot-remove", cx).await;
    r.pause(100, cx).await;
    r.check(
        "S46: «Убрать снимок»",
        r.read(cx, |env, cx| {
            env.stores
                .feedback
                .read(cx)
                .draft
                .as_ref()
                .is_some_and(|d| d.shot.is_none() && d.shot_removed)
        }),
        String::new(),
    );
    r.scroll_into_view("S46-send", cx).await;
    r.click("S46-send", cx).await;
    r.pause(100, cx).await;
    r.check(
        "S46: «Отправить» closes the sheet",
        !sheet_open(r, cx),
        String::new(),
    );
    r.wait("the thanks toast", 5, cx, |env, cx| {
        env.stores
            .toasts
            .read(cx)
            .current()
            .is_some_and(|t| t.text.contains('4'))
    })
    .await;
    let t = toast(r, cx);
    r.check(
        "the toast names the report's number",
        t.contains(t!("Спасибо", "Thanks")) && t.contains("124"),
        t,
    );
    r.shot("s46-sent", cx);
}

async fn shake(r: &mut Run, cx: &mut AsyncApp) {
    let store = r.env.stores.feedback.clone();
    let ask = |cx: &mut AsyncApp| {
        let store = store.clone();
        cx.update(|cx| store.update(cx, |s, cx| s.ask(Some(feedback::mock::shot()), cx)));
    };
    let nav = r.env.nav.clone();
    cx.update(|cx| nav.update(cx, |n, cx| n.select(hz_ui::shell::routes::Tab::Today, cx)));
    r.settle(1, cx).await;
    ask(cx);
    r.settle(1, cx).await;
    r.check(
        "S46b: the question",
        marks::bounds("S46b-report").is_some(),
        marks::names().join(","),
    );
    r.shot("s46b", cx);
    r.click("S46b-report", cx).await;
    r.settle(1, cx).await;
    let (source, shot) = r.read(cx, |env, cx| {
        env.stores
            .feedback
            .read(cx)
            .draft
            .as_ref()
            .map(|d| (Some(d.source), d.shot.is_some()))
            .unwrap_or((None, false))
    });
    r.check(
        "S46b → S46 with the shake's screenshot",
        sheet_open(r, cx) && source == Some(hz_core::feedback::Source::Shake) && shot,
        format!("{source:?} {shot}"),
    );
    cx.update(|cx| nav.update(cx, |n, cx| n.close_sheet(cx)));
    r.settle(1, cx).await;
    ask(cx);
    r.settle(1, cx).await;
    r.click("S46b-never", cx).await;
    r.pause(100, cx).await;
    let off = r.read(cx, |env, cx| !env.stores.feedback.read(cx).shake_on);
    r.check("«Не спрашивать» turns the shake off", off, toast(r, cx));
    push(r, Route::Settings, cx).await;
    r.scroll_into_view("settings-shake", cx).await;
    r.click("settings-shake", cx).await;
    r.pause(100, cx).await;
    let on = r.read(cx, |env, cx| env.stores.feedback.read(cx).shake_on);
    r.check("Settings turns it on again", on, String::new());
}

async fn tour(r: &mut Run, cx: &mut AsyncApp) {
    r.scroll_into_view("settings-tour", cx).await;
    r.click("settings-tour", cx).await;
    r.settle(1, cx).await;
    r.check(
        "«Показать тур снова» → S48",
        route(r, cx) == Route::Tour,
        format!("{:?}", route(r, cx)),
    );
    for i in 1..5 {
        r.check(
            &format!("S48: card {i}"),
            marks::bounds(&format!("S48-card-{i}")).is_some(),
            marks::names().join(","),
        );
        if i == 1 {
            r.shot("s48a", cx);
        }
        r.click("S48-next", cx).await;
        r.settle(1, cx).await;
    }
    r.shot("s48e", cx);
    r.click("S48-done", cx).await;
    r.settle(1, cx).await;
    r.check(
        "«Понятно» returns to Settings",
        route(r, cx) == Route::Settings,
        format!("{:?}", route(r, cx)),
    );
    // A device that has not seen this version of the tour: shown once over «Сегодня», «Пропустить» remembers it.
    let env = r.env.clone();
    cx.update(|cx| {
        env.stores
            .feedback
            .update(cx, |s, cx| s.set_tour_seen(0, cx));
        feedback::tour::maybe_show(&env, cx);
    });
    r.settle(1, cx).await;
    r.check(
        "the tour shows once by itself",
        route(r, cx) == Route::Tour,
        format!("{:?}", route(r, cx)),
    );
    r.click("S48-skip", cx).await;
    r.settle(1, cx).await;
    let seen = r.read(cx, |env, cx| env.stores.feedback.read(cx).tour_seen);
    r.check(
        "«Пропустить»: remembered, «Сегодня» under it",
        seen == hz_core::TOUR_VERSION && route(r, cx) == Route::Today,
        format!("{seen} {:?}", route(r, cx)),
    );
    let env = r.env.clone();
    cx.update(|cx| feedback::tour::maybe_show(&env, cx));
    r.settle(1, cx).await;
    r.check(
        "…and not again",
        route(r, cx) == Route::Today,
        format!("{:?}", route(r, cx)),
    );
}

async fn admin(r: &mut Run, cx: &mut AsyncApp) {
    push(r, Route::Settings, cx).await;
    push(r, Route::AdminUsers, cx).await;
    r.scroll_into_view("admin-users-feedback", cx).await;
    r.shot("s35-feedback-row", cx);
    r.click("admin-users-feedback", cx).await;
    r.settle(1, cx).await;
    r.check(
        "S35 → S47",
        route(r, cx) == Route::AdminFeedback,
        format!("{:?}", route(r, cx)),
    );
    r.wait("the reports", 5, cx, |env, cx| {
        env.stores.feedback.read(cx).loaded
    })
    .await;
    r.settle(1, cx).await;
    r.shot("s47", cx);
    let before = r.read(cx, |env, cx| env.stores.feedback.read(cx).new_count);
    r.click("S47-report-123", cx).await;
    r.settle(1, cx).await;
    let status = |r: &Run, cx: &mut AsyncApp| {
        r.read(cx, |env, cx| {
            env.stores.feedback.read(cx).report(123).map(|x| x.status)
        })
    };
    r.check(
        "S47b: opening a new report makes it «seen»",
        route(r, cx) == Route::AdminReport { id: 123 } && status(r, cx) == Some(Status::Seen),
        format!("{:?} {:?}", route(r, cx), status(r, cx)),
    );
    r.shot("s47b", cx);
    r.scroll_into_view("S47b-done", cx).await;
    r.click("S47b-done", cx).await;
    r.pause(100, cx).await;
    let after = r.read(cx, |env, cx| env.stores.feedback.read(cx).new_count);
    r.check(
        "S47b «Готово»",
        status(r, cx) == Some(Status::Done) && after == before - 1,
        format!("{:?} new {before} → {after}", status(r, cx)),
    );
}

/// The scenario of `HZ_E2E=feedback`.
pub async fn scenario(mut r: Run, cx: &mut AsyncApp) -> bool {
    r.settle(5, cx).await;
    if r.click("login", cx).await {
        r.wait("signed in", 10, cx, |env, cx| {
            env.stores.session.read(cx).gate == Gate::Ready
        })
        .await;
    }
    r.settle(3, cx).await;
    report(&mut r, cx).await;
    shake(&mut r, cx).await;
    tour(&mut r, cx).await;
    admin(&mut r, cx).await;
    r.report();
    println!(
        "e2e feedback: {}",
        if r.failed { "FAILED" } else { "PASSED" }
    );
    !r.failed
}
