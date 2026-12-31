//! `log` → os_log (through Swift's `Logger`, so Console.app and `log stream` show it with the app's subsystem),
//! mirrored to stderr when it is a terminal (`xcrun simctl launch --console-pty`). Panics are logged as faults.
use std::io::{IsTerminal, Write};
use std::sync::Once;

use log::{Level, LevelFilter, Log, Metadata, Record};

use super::sys;

struct IosLogger {
    max: LevelFilter,
    stderr: bool,
}

static INIT: Once = Once::new();

/// Idempotent: AppDelegate calls it first, background entry points again.
pub fn init() {
    INIT.call_once(|| {
        let max = match std::env::var("HZ_LOG").ok().as_deref() {
            Some("trace") => LevelFilter::Trace,
            Some("debug") => LevelFilter::Debug,
            Some("warn") => LevelFilter::Warn,
            Some("error") => LevelFilter::Error,
            _ => LevelFilter::Info,
        };
        let logger = IosLogger {
            max,
            stderr: std::io::stderr().is_terminal(),
        };
        if log::set_boxed_logger(Box::new(logger)).is_ok() {
            log::set_max_level(max);
        }
        install_panic_hook();
    });
}

/// The level codes `hz_ios_log` understands (Swift maps them to `OSLogType`).
pub fn level_code(level: Level) -> i32 {
    match level {
        Level::Error => 4,
        Level::Warn => 3,
        Level::Info => 2,
        Level::Debug => 1,
        Level::Trace => 0,
    }
}

/// Code for a panic: `OSLogType.fault`.
const FAULT: i32 = 5;

/// Crates that log every frame, GPU call or connection at info level, or what the person types and opens: only
/// their warnings and errors pass, whatever `HZ_LOG` says. gpui-mobile logs each text input (`Text input: "…"`),
/// key and opened link (`Received deep link: <url>`, import and authorization codes included) at info, and every
/// Rust line reaches os_log as public text.
fn quiet(target: &str) -> bool {
    const QUIET: [&str; 14] = [
        "wgpu",
        "wgpu_core",
        "wgpu_hal",
        "wgpu_types",
        "naga",
        "gpui_wgpu",
        "gpui_mobile",
        "rustls",
        "h2",
        "hyper",
        "hyper_util",
        "tower",
        "tonic",
        "reqwest",
    ];
    let krate = target.split("::").next().unwrap_or(target);
    QUIET.contains(&krate)
}

impl Log for IosLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        let level = metadata.level();
        level <= self.max && (level <= Level::Warn || !quiet(metadata.target()))
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!("[{}] {}", record.target(), record.args());
        sys::os_log(level_code(record.level()), &line);
        // The app's recent log of «Сообщить о проблеме» (scrubbed there, ADR-0006 §3.2).
        hz_core::diag::record(
            record.level(),
            record.target(),
            &format!("{}", record.args()),
        );
        if self.stderr {
            let _ = writeln!(std::io::stderr().lock(), "{:<5} {line}", record.level());
        }
    }

    fn flush(&self) {
        let _ = std::io::stderr().flush();
    }
}

fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        hz_core::diag::record_panic(info);
        let thread = std::thread::current();
        let msg = format!(
            "panic in thread {}: {info}",
            thread.name().unwrap_or("<unnamed>")
        );
        sys::os_log(FAULT, &msg);
        // The default hook prints the message (and a backtrace with RUST_BACKTRACE=1) to stderr.
        default(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noisy_targets_are_quiet_at_info() {
        assert!(quiet("wgpu"));
        assert!(quiet("wgpu_core::device"));
        assert!(!quiet("wgpu_like"));
        assert!(!quiet("hvatit_mobile::ios"));
        assert!(!quiet("hz_core::auth"));
    }

    /// gpui-mobile's info lines carry typed text and opened links: only its warnings reach os_log.
    #[test]
    fn gpui_mobile_input_and_links_stay_out_of_the_log() {
        let logger = IosLogger {
            max: LevelFilter::Trace,
            stderr: false,
        };
        for target in ["gpui_mobile::ios::ffi", "gpui_mobile::ios::window"] {
            for level in [Level::Info, Level::Debug, Level::Trace] {
                let metadata = Metadata::builder().level(level).target(target).build();
                assert!(!logger.enabled(&metadata), "{target} at {level}");
            }
            let warning = Metadata::builder()
                .level(Level::Warn)
                .target(target)
                .build();
            assert!(logger.enabled(&warning), "{target} warnings pass");
        }
        let ours = Metadata::builder()
            .level(Level::Info)
            .target("hvatit_mobile::ios")
            .build();
        assert!(logger.enabled(&ours));
    }

    #[test]
    fn levels_map_to_os_log_types() {
        assert_eq!(level_code(Level::Error), 4);
        assert_eq!(level_code(Level::Info), 2);
        assert!(FAULT > level_code(Level::Error));
    }
}
