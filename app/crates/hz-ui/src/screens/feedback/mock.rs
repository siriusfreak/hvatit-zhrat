//! The design's reports and the states of S46–S48 for the gallery, and the mock server's answers to the feedback
//! intents (a report gets the next number, the list filters, the status changes).

use gpui::App;
use hz_core::{
    diag::Line,
    feedback::{Context as DiagContext, Diagnostics, Kind, Report, Source, Status},
    platform::AppInfo,
};

use super::store::{FeedbackIntent, Filter, SendResult, ShotView};
use crate::{
    shell::routes::ScreenId,
    stores::{Stores, WeakStores},
};

/// The report of S47b.
pub const REPORT: i64 = 123;

/// The mock screenshot (a phone's «Сегодня»).
pub fn shot() -> ShotView {
    ShotView {
        key: crate::photo::mock_key("appshot"),
        width: 1080,
        height: 2337,
        shot: None,
    }
}

/// The app's details as the mock phone collects them.
pub fn diagnostics(screen: &str, now_ms: i64) -> Diagnostics {
    let info = AppInfo {
        platform: "ios".into(),
        os_version: "27.2".into(),
        app_version: "1.0.0".into(),
        build: "42".into(),
        device_model: "iPhone17,1".into(),
        locale: if hz_core::i18n::current() == hz_core::i18n::Locale::En {
            "en_GB".into()
        } else {
            "ru_RU".into()
        },
        timezone: "Europe/Berlin".into(),
        ..Default::default()
    };
    let ctx = DiagContext {
        server_url: "https://hvatit.example.org".into(),
        user_id: 412,
        screen: screen.into(),
        online: true,
        queued_writes: 0,
        queued_uploads: 1,
        last_sync_ms: Some(now_ms - 95_000),
    };
    let l = |ago_s: i64, level: &str, target: &str, m: &str| Line {
        at_ms: now_ms - ago_s * 1000,
        level: level.into(),
        target: target.into(),
        message: m.into(),
    };
    let log = vec![
        l(
            540,
            "info",
            "hz_ui::live",
            "live: core ready (server https://hvatit.example.org, zone Europe/Berlin)",
        ),
        l(
            420,
            "info",
            "hz_core::photos",
            "photos: scan 14 new, 3 food, 1 group",
        ),
        l(
            300,
            "warn",
            "hz_core::api",
            "api: GetDay Unavailable, retry in 2 s",
        ),
        l(240, "info", "hz_core::photos", "photos: upload <file> done"),
        l(
            120,
            "error",
            "hz_ui::live",
            "live: ConfirmDraft failed (FailedPrecondition, STALE_VERSION)",
        ),
        l(
            95,
            "info",
            "hz_ui::live",
            "live: draft 102 titled «…» (27) confirmed",
        ),
    ];
    Diagnostics::with_log(&info, &ctx, log, 0)
}

/// The reports of S47, the newest first.
pub fn reports(now_ms: i64) -> Vec<Report> {
    let r = |id: i64,
             ago_min: i64,
             name: &str,
             user: &str,
             uid: i64,
             kind: Kind,
             source: Source,
             text: &str,
             shot: bool,
             status: Status| Report {
        id,
        received_ms: now_ms - ago_min * 60_000,
        created_ms: Some(now_ms - ago_min * 60_000 - 4000),
        user_id: uid,
        display_name: name.into(),
        username: user.into(),
        kind,
        source: Some(source),
        text: text.into(),
        diagnostics: Some(diagnostics("/inbox/draft/:id", now_ms - ago_min * 60_000)),
        has_screenshot: shot,
        screenshot_width: 1080,
        screenshot_height: 2337,
        status,
        status_ms: None,
        status_by: 0,
    };
    vec![
        r(
            123,
            12,
            t!("Таня", "Tanya"),
            "tanya_k",
            412,
            Kind::Bug,
            Source::Shake,
            t!(
                "Записала обед, а он снова появился во «Нашлось» с тем же фото. Второй раз уже.",
                "I confirmed lunch and it showed up again in «Found» with the same photo. Second time now."
            ),
            true,
            Status::New,
        ),
        r(
            122,
            95,
            t!("Мама", "Mum"),
            "",
            388,
            Kind::Idea,
            Source::Settings,
            t!(
                "Хочу кнопку «как вчера» для завтрака — каждый день одно и то же ем.",
                "I'd like a «same as yesterday» button for breakfast — I eat the same every day."
            ),
            false,
            Status::New,
        ),
        r(
            121,
            60 * 26,
            t!("Саша", "Sasha"),
            "sasha",
            7,
            Kind::Other,
            Source::Settings,
            t!(
                "Спасибо за приложение! Шрифт в настройках мелковат на маленьком телефоне.",
                "Thanks for the app! The font in Settings is a bit small on a small phone."
            ),
            true,
            Status::Done,
        ),
    ]
}

fn now_ms(cx: &App) -> i64 {
    crate::platform::now(cx).timestamp().as_millisecond()
}

/// Everything of the feedback for the mock: a server with reports, a phone that can tell a shake, the tour seen.
pub fn apply(stores: &Stores, cx: &mut App) {
    let now = now_ms(cx);
    stores.feedback.update(cx, |s, cx| {
        s.forget(cx);
        s.set_supported(true, true, cx);
        s.set_shake(true, true, cx);
        s.set_tour_seen(hz_core::TOUR_VERSION, cx);
        s.filter = Filter::New;
        s.set_reports(Filter::New, 0, reports(now), 2, 0, cx);
        s.set_screenshot(123, crate::photo::mock_key("appshot"), false, cx);
        s.set_screenshot(121, crate::photo::mock_key("appshot"), false, cx);
    });
}

/// The states of S46–S48.
pub fn stage(screen: ScreenId, stores: &Stores, cx: &mut App) {
    use ScreenId::*;
    apply(stores, cx);
    let now = now_ms(cx);
    let text = t!(
        "Записал обед, а он снова появился во «Нашлось». Перед этим добавил фото вручную.",
        "I confirmed lunch and it showed up again in «Found». Before that I added a photo by hand."
    );
    match screen {
        S46 | S46c | S46d => stores.feedback.update(cx, |s, cx| {
            s.begin(
                Source::Settings,
                crate::shell::routes::Route::Today,
                Some(None),
                cx,
            );
            s.edit(
                |d| {
                    d.text = text.into();
                    d.filled += 1;
                    d.diagnostics = Some(diagnostics("/today", now));
                    if screen != S46d {
                        d.shot = Some(shot());
                    }
                    d.details_open = screen == S46c;
                },
                cx,
            );
        }),
        S46b => stores.feedback.update(cx, |s, cx| s.ask(Some(shot()), cx)),
        S47c => stores
            .feedback
            .update(cx, |s, cx| s.set_reports(Filter::New, 0, vec![], 0, 0, cx)),
        S48a | S48b | S48c | S48d | S48e | S48f | S48g | S48h | S48i => {
            let card = match screen {
                S48a | S48i => 0,
                S48b => 1,
                S48c | S48f => 2,
                S48d => 3,
                _ => 4,
            };
            stores.feedback.update(cx, |s, cx| s.tour_go(card, cx));
            if screen == S48f {
                stores
                    .containers
                    .update(cx, |c, cx| c.set_supported(false, cx));
            }
            if screen == S48g {
                stores
                    .feedback
                    .update(cx, |s, cx| s.set_shake(true, false, cx));
            }
            if screen == S48i {
                stores.account.update(cx, |a, cx| {
                    a.settings.auto_import = false;
                    cx.notify();
                });
            }
            if screen == S48h {
                stores
                    .feedback
                    .update(cx, |s, cx| s.set_supported(false, true, cx));
            }
        }
        _ => {}
    }
}

/// The mock server's answers.
pub fn answer(f: FeedbackIntent, stores: &WeakStores, cx: &mut App) {
    let feedback = stores.feedback.clone();
    match f {
        FeedbackIntent::Prepare {
            client_id, screen, ..
        } => {
            let now = now_ms(cx);
            crate::screens::history::mock::later(cx, move |cx| {
                let _ = feedback.update(cx, |s, cx| {
                    s.prepared(&client_id, diagnostics(&screen, now), cx);
                    if s.draft.as_ref().is_some_and(|d| d.shot_pending) {
                        s.shot_taken(&client_id, Some(shot()), cx);
                    }
                });
            });
        }
        FeedbackIntent::Submit { report } => {
            let now = now_ms(cx);
            crate::screens::history::mock::later(cx, move |cx| {
                let _ = feedback.update(cx, |s, cx| {
                    let id = 124 + s.reports.len() as i64 - 3;
                    let r = Report {
                        id,
                        received_ms: now,
                        created_ms: Some(report.created_ms),
                        user_id: 412,
                        display_name: t!("Саша", "Sasha").into(),
                        username: "sasha".into(),
                        kind: report.kind,
                        source: Some(report.source),
                        text: report.text.clone(),
                        diagnostics: report.diagnostics.clone(),
                        has_screenshot: report.shot.is_some(),
                        screenshot_width: 0,
                        screenshot_height: 0,
                        status: Status::New,
                        status_ms: None,
                        status_by: 0,
                    };
                    let mut list = vec![r];
                    list.extend(s.reports.iter().cloned());
                    let n = s.new_count + 1;
                    let filter = s.filter;
                    s.set_reports(filter, 0, list, n, 0, cx);
                    s.sent(SendResult::Sent { feedback_id: id }, cx);
                });
            });
        }
        FeedbackIntent::LoadReports { filter, before_id } => {
            let now = now_ms(cx);
            crate::screens::history::mock::later(cx, move |cx| {
                let _ = feedback.update(cx, |s, cx| {
                    let mut all = reports(now);
                    // What this session changed stays.
                    for r in all.iter_mut() {
                        if let Some(x) = s.reports.iter().find(|x| x.id == r.id) {
                            r.status = x.status;
                        }
                    }
                    for x in s.reports.iter() {
                        if !all.iter().any(|r| r.id == x.id) {
                            all.insert(0, x.clone());
                        }
                    }
                    let new = all.iter().filter(|r| r.status == Status::New).count() as i32;
                    let list: Vec<Report> =
                        all.into_iter().filter(|r| filter.takes(r.status)).collect();
                    s.set_reports(filter, before_id, list, new, 0, cx);
                });
            });
        }
        FeedbackIntent::SetStatus { .. }
        | FeedbackIntent::LoadScreenshot { .. }
        | FeedbackIntent::Share { .. }
        | FeedbackIntent::OpenUrl { .. }
        | FeedbackIntent::Contact
        | FeedbackIntent::SetShake { .. }
        | FeedbackIntent::TourSeen => {}
    }
}
