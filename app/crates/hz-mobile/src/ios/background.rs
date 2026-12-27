//! Headless work on the tokio runtime, never touching gpui: a BGTask (`ru.siriusfrk.hvatit.refresh` / `.scan`)
//! runs `hz_core::background::run`; «Подтвердить все» from a notification runs
//! `hz_core::background::handle_notification`. Both are bounded, so Swift always gets its `hz_ios_bg_done`.
use std::time::Duration;

use hz_core::background::{self, Deadline};
use hz_core::platform::Platform;

/// Past the deadline a run gets this long to wind down before it is abandoned (iOS expires the task anyway).
const GRACE: Duration = Duration::from_secs(3);
/// Confirming drafts from a notification: iOS gives a background launch about 30 s.
const ACTION_BUDGET: Duration = Duration::from_secs(25);

/// One background pass; true when it finished without errors (Swift completes the BGTask with it).
pub async fn run(platform: Platform, task_id: &str, deadline_ms: i64) -> bool {
    let budget_ms = deadline_ms.saturating_sub(now_ms());
    if budget_ms <= 0 {
        log::warn!("background task {task_id}: started after its deadline");
        return false;
    }
    log::info!("background task {task_id}: {budget_ms} ms");
    let hard_stop = Duration::from_millis(budget_ms as u64) + GRACE;
    match tokio::time::timeout(
        hard_stop,
        background::run(platform, task_id, Deadline::from_epoch_ms(deadline_ms)),
    )
    .await
    {
        Ok(report) => {
            log::info!(
                "background task {task_id}: {} ms, signed in {}, open drafts {}, announced {}, stopped early {}{}",
                report.elapsed_ms,
                report.signed_in,
                report.open_drafts,
                report.notified.len(),
                report.stopped_early,
                if report.errors.is_empty() {
                    String::new()
                } else {
                    format!(", errors: {}", report.errors.join("; "))
                }
            );
            report.ok()
        }
        Err(_) => {
            log::error!("background task {task_id}: did not stop by its deadline, abandoned");
            false
        }
    }
}

/// A notification action headless (the app has no scene in front). Only `confirm_all` does anything.
pub async fn notification_action(platform: Platform, action: &str, payload: &str) -> bool {
    if action != "confirm_all" {
        return true;
    }
    match tokio::time::timeout(
        ACTION_BUDGET,
        background::handle_notification(platform, action, payload),
    )
    .await
    {
        Ok(report) => {
            log::info!(
                "notification action {action}: confirmed {}, failed {}, left {}{}",
                report.confirmed,
                report.failed,
                report.left,
                if report.errors.is_empty() {
                    String::new()
                } else {
                    format!(", errors: {}", report.errors.join("; "))
                }
            );
            report.errors.is_empty() && report.failed == 0
        }
        Err(_) => {
            log::error!(
                "notification action {action}: no answer in {} s",
                ACTION_BUDGET.as_secs()
            );
            false
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}
