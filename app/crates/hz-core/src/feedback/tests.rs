use std::sync::{Arc, Mutex};

use super::*;

#[derive(Default)]
struct Fake {
    /// What the next calls answer, in order; empty = a report id.
    answers: Mutex<Vec<Result<(), ApiError>>>,
    seen: Mutex<Vec<pb::SubmitFeedbackRequest>>,
}

impl Remote for Arc<Fake> {
    fn submit(
        &self,
        req: pb::SubmitFeedbackRequest,
    ) -> BoxFuture<'static, Result<pb::SubmitFeedbackResponse, ApiError>> {
        let mut seen = self.seen.lock().unwrap();
        seen.push(req.clone());
        let n = seen.len() as i64;
        let next = {
            let mut a = self.answers.lock().unwrap();
            if a.is_empty() { Ok(()) } else { a.remove(0) }
        };
        let dup = seen
            .iter()
            .filter(|r| r.client_feedback_id == req.client_feedback_id)
            .count()
            > 1;
        Box::pin(async move {
            next.map(|_| pb::SubmitFeedbackResponse {
                feedback_id: 100 + n,
                duplicate: dup,
            })
        })
    }
}

fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    (dir, store)
}

fn info() -> AppInfo {
    AppInfo {
        platform: "ios".into(),
        os_version: "27.2".into(),
        app_version: "1.0.0".into(),
        build: "42".into(),
        device_model: "iPhone17,1".into(),
        locale: "ru_RU".into(),
        timezone: "Europe/Berlin".into(),
        installation_id: "secret-install".into(),
        ..Default::default()
    }
}

fn queued(text: &str) -> Queued {
    Queued::new(Kind::Bug, Source::Settings, text.into(), None, None)
}

#[test]
fn the_text_is_checked_as_the_server_does() {
    crate::i18n::with_locale(crate::i18n::Locale::Ru, || {
        assert_eq!(check_text("  Не грузится  "), Ok("Не грузится".into()));
        assert_eq!(check_text(" \n "), Err("Напиши, что случилось"));
        assert!(check_text(&"я".repeat(MAX_TEXT)).is_ok());
        assert_eq!(
            check_text(&"я".repeat(MAX_TEXT + 1)),
            Err("Не длиннее 4000 знаков")
        );
    });
    crate::i18n::with_locale(crate::i18n::Locale::En, || {
        assert_eq!(check_text(""), Err("Tell what happened"));
    });
}

#[test]
fn a_server_and_a_screen_lose_what_is_private() {
    assert_eq!(
        server_origin("https://user:pw@hvatit.example.org/path?code=1"),
        "https://hvatit.example.org"
    );
    assert_eq!(
        server_origin("http://192.168.1.10:9090"),
        "http://192.168.1.10:9090"
    );
    assert_eq!(server_origin("not a url"), "");
    assert_eq!(screen_without_ids("/inbox/draft/102"), "/inbox/draft/:id");
    assert_eq!(screen_without_ids("/day/2026-12-25"), "/day/:id");
    assert_eq!(screen_without_ids("/today"), "/today");
}

#[test]
fn the_diagnostics_hold_no_installation_id_and_survive_the_wire() {
    let ctx = Context {
        server_url: "https://hvatit.example.org/".into(),
        user_id: 412,
        screen: "/inbox/draft/7".into(),
        online: true,
        queued_writes: 2,
        queued_uploads: 1,
        last_sync_ms: Some(1_767_000_000_000),
    };
    let lines = vec![
        diag::Line {
            at_ms: 1_767_000_000_000,
            level: "warn".into(),
            target: "hz_core::sync".into(),
            message: "token eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.abc retry".into(),
        },
        diag::Line {
            at_ms: 1_767_000_000_001,
            level: "info".into(),
            target: "hz_core::x".into(),
            message: "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.abc".into(),
        },
    ];
    let d = Diagnostics::with_log(&info(), &ctx, lines, 3);
    assert_eq!(d.screen, "/inbox/draft/:id");
    assert_eq!(d.log.len(), 1, "the line of only a token is left out");
    assert_eq!(d.log[0].message, "token <token> retry");
    assert_eq!(d.log_dropped, 4);
    assert_eq!(d.api_revision, crate::API_REVISION);
    let text = d.preview();
    assert!(!text.contains("secret-install"));
    assert!(text.contains("1.0.0 (42)"));
    assert!(text.contains("iOS 27.2"));
    let back = Diagnostics::from_pb(&d.to_pb());
    assert_eq!(back, d);
}

#[tokio::test]
async fn the_queue_sends_in_order_and_keeps_what_waits_for_the_network() {
    let (_d, store) = store();
    let fake = Arc::new(Fake::default());
    enqueue(&store, queued("первый")).unwrap();
    enqueue(&store, queued("второй")).unwrap();
    fake.answers
        .lock()
        .unwrap()
        .push(Err(ApiError::new(Code::Unavailable, "offline")));
    let out = flush(&fake, &store).await;
    assert!(out.sent.is_empty());
    assert!(out.stopped.is_some());
    assert_eq!(out.waiting, 2);
    assert_eq!(
        store.load::<Outbox>().items[0].attempts,
        0,
        "offline does not count"
    );
    let out = flush(&fake, &store).await;
    assert_eq!(out.sent.len(), 2);
    assert_eq!(out.waiting, 0);
    let seen = fake.seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    assert_eq!(
        seen[0].client_feedback_id, seen[1].client_feedback_id,
        "the same id again"
    );
    assert_eq!(seen[1].text, "первый");
    assert_eq!(seen[2].text, "второй");
}

#[tokio::test]
async fn an_old_server_and_the_limit_take_the_report_out_of_the_queue() {
    let (_d, store) = store();
    let fake = Arc::new(Fake::default());
    let shot = keep_shot(&store, &[0xFF, 0xD8, 0xFF, 1, 2, 3], 3, 4).unwrap();
    let mut q = queued("старый сервер");
    q.shot = Some(shot.clone());
    enqueue(&store, q).unwrap();
    enqueue(&store, queued("лимит")).unwrap();
    let mut limit = ApiError::new(Code::ResourceExhausted, "Уже 10 сообщений за сутки");
    limit.reason = pb::Reason::Limit;
    *fake.answers.lock().unwrap() =
        vec![Err(ApiError::new(Code::Unimplemented, "нет")), Err(limit)];
    let out = flush(&fake, &store).await;
    assert_eq!(out.unsupported.len(), 1);
    assert_eq!(out.unsupported[0].text, "старый сервер");
    assert_eq!(out.refused.len(), 1);
    assert_eq!(out.refused[0].message, "Уже 10 сообщений за сутки");
    assert_eq!(out.waiting, 0);
    assert!(!shot.path.exists(), "the screenshot goes with its report");
    let seen = fake.seen.lock().unwrap();
    assert_eq!(seen[0].screenshot.len(), 6);
    assert_eq!(seen[0].screenshot_mime, "image/jpeg");
}

#[tokio::test]
async fn a_report_that_keeps_failing_ends() {
    let (_d, store) = store();
    let fake = Arc::new(Fake::default());
    enqueue(&store, queued("сбой")).unwrap();
    for _ in 0..MAX_ATTEMPTS {
        fake.answers
            .lock()
            .unwrap()
            .push(Err(ApiError::new(Code::Internal, "boom")));
    }
    for i in 0..MAX_ATTEMPTS {
        let out = flush(&fake, &store).await;
        if i + 1 < MAX_ATTEMPTS {
            assert_eq!(out.waiting, 1);
        } else {
            assert_eq!(out.refused.len(), 1);
            assert_eq!(out.waiting, 0);
        }
    }
}

/// 200 lines of 300 Cyrillic characters are ~120 KB: the request leaves out the oldest so that a report with a
/// 2 MB screenshot stays under the server's cap; the sheet's preview keeps them all.
#[test]
fn the_diagnostics_on_the_wire_stay_bounded() {
    use prost::Message as _;
    let lines: Vec<diag::Line> = (0..diag::SEND)
        .map(|i| diag::Line {
            at_ms: i as i64,
            level: "error".into(),
            target: "hz_core::sync".into(),
            message: format!("{i} {}", "ошибка сервера ".repeat(20)),
        })
        .collect();
    let ctx = Context::default();
    let d = Diagnostics::with_log(&info(), &ctx, lines, 0);
    assert!(d.to_pb().encoded_len() > MAX_WIRE_DIAGNOSTICS);
    let mut q = queued("Не грузится");
    q.diagnostics = Some(d.clone());
    let sent = q.request().diagnostics.unwrap();
    assert!(sent.encoded_len() <= MAX_WIRE_DIAGNOSTICS);
    let cut = d.log.len() - sent.log.len();
    assert!(cut > 0);
    assert_eq!(sent.log_dropped, d.log_dropped + cut as i32);
    assert_eq!(
        sent.log.last().unwrap().message,
        d.log.last().unwrap().message,
        "the newest lines stay"
    );
    assert_eq!(q.diagnostics.unwrap().log.len(), d.log.len());
}

#[test]
fn a_report_of_the_admin_names_its_author() {
    let r = Report::from_pb(&pb::FeedbackReport {
        id: 123,
        user_id: 412,
        username: "@sasha_k".into(),
        kind: pb::FeedbackKind::Idea as i32,
        status: pb::FeedbackStatus::Done as i32,
        ..Default::default()
    });
    assert_eq!(r.author(), "@sasha_k");
    assert_eq!(r.telegram_url().as_deref(), Some("https://t.me/sasha_k"));
    assert_eq!(r.kind, Kind::Idea);
    assert_eq!(r.status, Status::Done);
    let r = Report::from_pb(&pb::FeedbackReport {
        user_id: -5,
        ..Default::default()
    });
    assert_eq!(r.author(), "id -5");
    assert_eq!(r.telegram_url(), None);
}

#[test]
fn a_sign_out_takes_the_queue_and_the_log() {
    let (_d, store) = store();
    enqueue(&store, queued("моё")).unwrap();
    let shot = keep_shot(&store, b"\x89PNG....", 1, 1).unwrap();
    assert!(shot.path.extension().is_some_and(|e| e == "png"));
    store.wipe_user_data().unwrap();
    assert!(store.load::<Outbox>().items.is_empty());
    assert!(!shot.path.exists());
}
