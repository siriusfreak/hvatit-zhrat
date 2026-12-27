//! `NativeBridge.nativeBackgroundRun(context, reason, deadlineMs)`: one headless pass of the core, blocking the
//! calling worker thread (WorkManager's `SyncWorker` and `ConfirmAllWorker`, the MediaStore job). Never touches
//! gpui: the process may have no Activity at all.
//!
//! Reasons Kotlin passes: `periodic` (the hourly work), `photos` (new pictures in MediaStore), `time_changed` (the
//! clock or the time zone moved: reminders are re-planned) run `hz_core::background::run`, one at a time per process
//! (each run builds its own `Core`, whose locks do not reach the others: two photo passes would export and upload the
//! same pictures side by side). `confirm_all:<payload>` («Подтвердить все» of a drafts notification) runs
//! `hz_core::background::handle_notification` with that notification's payload, so exactly the drafts it named are
//! confirmed; it does not wait for a pass (it neither scans nor uploads, and the person waits for its answer).
//! A bare `confirm_all` (work enqueued by an older build) confirms what this device's notifications named.
//!
//! The answer is a JSON object for Kotlin: the report with `"ok": true`, or an `{"error": …}`, and `"retry": true`
//! when running again soon may help (the deadline cut the run short, the network or the server failed, another pass
//! held the lock until the deadline).

use std::future::Future;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use hz_core::background::{self, ActionReport, Deadline, Report};
use serde_json::{Value, json};

/// Past the deadline the run gets this long to wind down before it is abandoned.
const GRACE: Duration = Duration::from_secs(5);
/// A pass that would get less than this after waiting for the one before it is not started.
const MIN_RUN: Duration = Duration::from_secs(10);
const CONFIRM_ALL: &str = "confirm_all";

/// The passes of this process, one at a time.
static PASSES: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

/// What a reason asks for.
#[derive(Debug, PartialEq)]
enum Job {
    Pass(String),
    /// «Подтвердить все» with the notification's payload, if Kotlin passed one.
    Confirm(Option<String>),
}

impl Job {
    fn parse(reason: &str) -> Job {
        match reason.strip_prefix(CONFIRM_ALL) {
            Some("") => Job::Confirm(None),
            Some(rest) => match rest.strip_prefix(':') {
                Some(payload) => Job::Confirm(Some(payload.to_owned())),
                None => Job::Pass(reason.to_owned()),
            },
            None => Job::Pass(reason.to_owned()),
        }
    }

    /// For logs and the report: the reason without the payload.
    fn label(&self) -> &str {
        match self {
            Job::Pass(reason) => reason,
            Job::Confirm(_) => CONFIRM_ALL,
        }
    }
}

pub(crate) fn run_blocking(reason: &str, deadline_ms: i64) -> String {
    let job = Job::parse(reason);
    let label = job.label().to_owned();
    let budget_ms = deadline_ms.saturating_sub(now_ms());
    if budget_ms <= 0 {
        log::warn!("background run '{label}': started after its deadline");
        return error(
            &label,
            "unavailable",
            "the deadline has already passed",
            false,
            0,
        )
        .to_string();
    }
    if let Job::Confirm(Some(payload)) = &job {
        log::info!(
            "background run '{label}': the notification names {} draft(s)",
            hz_core::reminders::named_drafts(payload).len()
        );
    }
    let started = Instant::now();
    let platform = super::platform::shared();
    let budget = Duration::from_millis(budget_ms as u64);
    let outcome = hz_core::rt::block_on(async move {
        tokio::time::timeout(budget + GRACE, async move {
            match job {
                Job::Confirm(Some(payload)) => Outcome::Action(
                    background::handle_notification(platform, CONFIRM_ALL, &payload).await,
                ),
                Job::Confirm(None) => Outcome::Action(
                    background::handle_notification_action(platform, CONFIRM_ALL).await,
                ),
                Job::Pass(reason) => {
                    let deadline = Deadline::from_epoch_ms(deadline_ms);
                    let pass = one_at_a_time(
                        budget.saturating_sub(MIN_RUN),
                        background::run(platform, &reason, deadline),
                    );
                    match pass.await {
                        Some(rep) => Outcome::Run(Box::new(rep)),
                        None => Outcome::Busy,
                    }
                }
            }
        })
        .await
    });
    let ms = started.elapsed().as_millis() as u64;
    let report = match outcome {
        Ok(Outcome::Run(rep)) => run_json(&rep, ms),
        Ok(Outcome::Action(rep)) => action_json(&label, &rep, ms),
        Ok(Outcome::Busy) => error(
            &label,
            "unavailable",
            "another background run held the pass until the deadline",
            true,
            ms,
        ),
        Err(_) => error(
            &label,
            "internal",
            "the run did not stop at its deadline",
            true,
            ms,
        ),
    };
    let verdict = match report["error"]["message"].as_str() {
        Some(message) => format!("error: {message}"),
        None => "ok".to_owned(),
    };
    log::info!("background run '{label}' finished in {ms} ms: {verdict}");
    report.to_string()
}

/// Runs `pass` once no other pass of this process runs; None when that did not happen within `wait` (the pass is
/// then not started at all).
async fn one_at_a_time<T>(wait: Duration, pass: impl Future<Output = T>) -> Option<T> {
    let _one = tokio::time::timeout(wait, PASSES.lock()).await.ok()?;
    Some(pass.await)
}

enum Outcome {
    Run(Box<Report>),
    Action(ActionReport),
    Busy,
}

/// Whether running again soon may help: the deadline cut the run, or a step other than Health failed (the network,
/// the server). Health's own errors wait for the next period: a read Health Connect refuses in the background fails
/// the same way until the person opens the app, and retrying the whole pass for it only drains the battery.
fn retry_soon(rep: &Report) -> bool {
    let health_errors = rep.health.as_ref().map_or(0, |h| h.errors.len());
    rep.stopped_early || rep.errors.len() > health_errors
}

fn run_json(rep: &Report, ms: u64) -> Value {
    let mut out = json!({
        "reason": rep.reason,
        "ms": ms,
        "signed_in": rep.signed_in,
        "open_drafts": rep.open_drafts,
        "notified": rep.notified,
        "reminders": rep.reminders,
        "scheduled_next": rep.scheduled_next,
        "stopped_early": rep.stopped_early,
        "photos": rep.photos.as_ref().map(|p| json!({
            "scanned": p.scanned, "kept": p.kept, "uploaded": p.uploaded, "submitted": p.submitted,
            "pending": p.pending, "errors": p.errors,
        })),
        "health": rep.health.as_ref().map(|h| json!({
            "meals_written": h.meals_written, "meals_deleted": h.meals_deleted, "water_written": h.water_written,
            "weights_sent": h.weights_sent, "workouts_sent": h.workouts_sent, "skipped": h.skipped,
            "errors": h.errors,
        })),
    });
    if rep.ok() {
        out["ok"] = json!(true);
    } else {
        out["error"] = json!({ "code": "internal", "message": rep.errors.join("; ") });
        out["errors"] = json!(rep.errors);
    }
    out["retry"] = json!(retry_soon(rep));
    out
}

fn action_json(reason: &str, rep: &ActionReport, ms: u64) -> Value {
    let mut out = json!({
        "reason": reason,
        "ms": ms,
        "confirmed": rep.confirmed,
        "failed": rep.failed,
        "left": rep.left,
        "open_count": rep.open_count,
    });
    if rep.errors.is_empty() {
        out["ok"] = json!(true);
    } else {
        out["error"] = json!({ "code": "internal", "message": rep.errors.join("; ") });
        out["retry"] = json!(true);
    }
    out
}

fn error(reason: &str, code: &str, message: &str, retry: bool, ms: u64) -> Value {
    json!({ "reason": reason, "ms": ms, "error": { "code": code, "message": message }, "retry": retry })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use hz_core::health::HealthReport;

    use super::*;

    #[test]
    fn reasons_name_a_pass_or_the_confirm_action() {
        assert_eq!(Job::parse("periodic"), Job::Pass("periodic".into()));
        assert_eq!(Job::parse("photos"), Job::Pass("photos".into()));
        assert_eq!(Job::parse("confirm_all"), Job::Confirm(None));
        assert_eq!(
            Job::parse("confirm_all:hvatit://inbox?drafts=12:3,15:1"),
            Job::Confirm(Some("hvatit://inbox?drafts=12:3,15:1".into()))
        );
        assert_eq!(
            Job::parse("confirm_all:"),
            Job::Confirm(Some(String::new()))
        );
        // Not the action, only a reason that starts like it.
        assert_eq!(Job::parse("confirm_allx"), Job::Pass("confirm_allx".into()));
        assert_eq!(
            Job::parse("confirm_all:hvatit://inbox?drafts=1:2").label(),
            "confirm_all"
        );
    }

    #[test]
    fn reports_become_json_for_the_workers() {
        let ok = Report {
            reason: "periodic".into(),
            signed_in: true,
            ..Default::default()
        };
        let v = run_json(&ok, 12);
        assert_eq!(v["ok"], json!(true));
        assert_eq!(v["retry"], json!(false));
        assert!(v.get("error").is_none());

        let cut = Report {
            stopped_early: true,
            ..Default::default()
        };
        assert_eq!(run_json(&cut, 1)["retry"], json!(true));

        let failed = Report {
            errors: vec!["no network".into()],
            ..Default::default()
        };
        let v = run_json(&failed, 1);
        assert_eq!(v["error"]["message"], json!("no network"));
        assert_eq!(v["retry"], json!(true));

        let done = ActionReport {
            confirmed: 2,
            ..Default::default()
        };
        let v = action_json("confirm_all", &done, 5);
        assert_eq!(v["ok"], json!(true));
        assert_eq!(v["confirmed"], json!(2));
        let broken = ActionReport {
            errors: vec!["signed out".into()],
            ..Default::default()
        };
        assert_eq!(action_json("confirm_all", &broken, 5)["retry"], json!(true));
    }

    #[test]
    fn health_errors_alone_wait_for_the_next_period() {
        let refused =
            "weight: Health Connect отдаёт данные только открытому приложению".to_string();
        let health_only = Report {
            health: Some(HealthReport {
                errors: vec![refused.clone()],
                ..Default::default()
            }),
            errors: vec![refused.clone()],
            ..Default::default()
        };
        let v = run_json(&health_only, 1);
        assert!(v.get("error").is_some(), "still reported");
        assert_eq!(v["retry"], json!(false));

        let with_drafts = Report {
            health: Some(HealthReport {
                errors: vec![refused.clone()],
                ..Default::default()
            }),
            errors: vec![refused, "drafts: сервер недоступен".into()],
            ..Default::default()
        };
        assert_eq!(run_json(&with_drafts, 1)["retry"], json!(true));
    }

    #[test]
    fn a_run_past_its_deadline_is_refused() {
        let v: Value = serde_json::from_str(&run_blocking("periodic", now_ms() - 1)).unwrap();
        assert_eq!(v["error"]["code"], json!("unavailable"));
        assert_eq!(v["retry"], json!(false));
        let v: Value =
            serde_json::from_str(&run_blocking("confirm_all:hvatit://inbox", now_ms() - 1))
                .unwrap();
        assert_eq!(v["reason"], json!("confirm_all"));
    }

    #[test]
    fn passes_run_one_at_a_time() {
        let inside = Arc::new(AtomicU32::new(0));
        let overlaps = Arc::new(AtomicU32::new(0));
        let pass = |inside: Arc<AtomicU32>, overlaps: Arc<AtomicU32>| async move {
            if inside.fetch_add(1, Ordering::SeqCst) > 0 {
                overlaps.fetch_add(1, Ordering::SeqCst);
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
            inside.fetch_sub(1, Ordering::SeqCst);
        };
        let (a, b) = (inside.clone(), overlaps.clone());
        let (c, d) = (inside.clone(), overlaps.clone());
        let both = hz_core::rt::block_on(async move {
            let first = tokio::spawn(one_at_a_time(Duration::from_secs(5), pass(a, b)));
            let second = tokio::spawn(one_at_a_time(Duration::from_secs(5), pass(c, d)));
            (first.await.unwrap(), second.await.unwrap())
        });
        assert_eq!(both, (Some(()), Some(())));
        assert_eq!(overlaps.load(Ordering::SeqCst), 0);

        // A pass that cannot get its turn in time is not started.
        let started = Arc::new(AtomicU32::new(0));
        let s = started.clone();
        let refused = hz_core::rt::block_on(async move {
            let _held = PASSES.lock().await;
            one_at_a_time(Duration::from_millis(20), async move {
                s.fetch_add(1, Ordering::SeqCst);
            })
            .await
        });
        assert_eq!(refused, None);
        assert_eq!(started.load(Ordering::SeqCst), 0);
    }
}
