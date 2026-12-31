//! The app's own recent log for «Сообщить о проблеме» (docs/app/ADR-0006-feedback-and-tour.md §3.2–3.3).
//!
//! - [`record`] takes every line the process logs (the phones' loggers and the desktop's [`Tee`] call it after
//!   their own filters): our crates from `info`, everything else from `warn`. A line is [`scrub`]bed before it is
//!   kept, so neither the ring nor the file ever holds a token, a code or a meal's name.
//! - The ring holds the newest [`RING`] lines in memory; [`set_dir`] adds a file `logs/recent.log` in the data
//!   directory (two files of ≤ 128 KB in turn, JSON lines), so the errors of the previous run reach a report too.
//! - [`snapshot`] is what a report attaches: the newest ≤ [`SEND`] lines, oldest first, and how many were left out.
//! - [`clear`] (a sign-out, a deleted account): the ring and the files go, so one person's log never reaches
//!   another's report.
//!
//! The rule for code stays: people's texts and the AI's answers are never logged. The scrubber is a safety net,
//! not a permission.

use std::{
    collections::VecDeque,
    fs,
    io::{BufRead as _, Write as _},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock, PoisonError},
};

use serde::{Deserialize, Serialize};

/// Lines kept in memory.
pub const RING: usize = 400;
/// Lines a report attaches.
pub const SEND: usize = 200;
/// The longest line kept (characters); longer ones are cut with «…».
pub const MAX_LINE: usize = 300;
/// One log file's size before it is turned over to `recent.log.1`.
const FILE_MAX: u64 = 128 * 1024;
/// Our crates: logged from `info` (everything else only from `warn`).
const OWN: [&str; 6] = [
    "hz_core",
    "hz_ui",
    "hz_mobile",
    "hvatit_mobile",
    "hz_desktop",
    "hvatit",
];

/// One kept line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    /// Unix ms.
    pub at_ms: i64,
    /// `error` | `warn` | `info`.
    pub level: String,
    /// The Rust module (`hz_core::sync`).
    pub target: String,
    pub message: String,
}

impl Line {
    /// An error or a warning (the preview and the admin screen draw them in `bad_ink`).
    pub fn is_error(&self) -> bool {
        self.level == "error"
    }
}

#[derive(Default)]
struct Ring {
    lines: VecDeque<Line>,
    /// Lines the scrubber removed since the last [`clear`].
    dropped: u32,
    dir: Option<PathBuf>,
    file: Option<fs::File>,
    file_bytes: u64,
}

fn ring() -> std::sync::MutexGuard<'static, Ring> {
    static R: OnceLock<Mutex<Ring>> = OnceLock::new();
    R.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn log_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

/// The target of a panic's own message in the system log (a panic hook logs it there): never kept here, the
/// ring gets [`record_panic`]'s place instead.
pub const PANIC_TARGET: &str = "hz_panic";

/// Whether a line of `target` at `level` is kept: our crates from `info`, the rest from `warn`.
pub fn wanted(level: log::Level, target: &str) -> bool {
    if target == PANIC_TARGET {
        return false;
    }
    let krate = target.split("::").next().unwrap_or(target);
    level <= log::Level::Warn || (level <= log::Level::Info && OWN.contains(&krate))
}

/// A line of the process's log (after the logger's own filters).
pub fn record(level: log::Level, target: &str, message: &str) {
    if !wanted(level, target) {
        return;
    }
    let level = match level {
        log::Level::Error => "error",
        log::Level::Warn => "warn",
        _ => "info",
    };
    push(Line {
        at_ms: crate::time::now_ms(),
        level: level.into(),
        target: clip(target, 80),
        message: message.to_string(),
    });
}

/// A `log::Record` as [`record`] takes it.
pub fn record_log(r: &log::Record) {
    if !wanted(r.level(), r.target()) {
        return;
    }
    record(r.level(), r.target(), &r.args().to_string());
}

/// A panic: an `error` with its place, never its message (it may quote a person's text).
pub fn record_panic(info: &std::panic::PanicHookInfo) {
    let place = info
        .location()
        .map(|l| format!("{}:{}", l.file(), l.line()))
        .unwrap_or_else(|| "?".into());
    push(Line {
        at_ms: crate::time::now_ms(),
        level: "error".into(),
        target: "panic".into(),
        message: format!("panic at {place}"),
    });
}

fn push(mut line: Line) {
    let Some(message) = scrub(&line.message) else {
        ring().dropped += 1;
        return;
    };
    line.message = message;
    ring().push(line);
}

impl Ring {
    fn push(&mut self, line: Line) {
        if self.lines.len() >= RING {
            self.lines.pop_front();
        }
        self.lines.push_back(line.clone());
        self.write_line(&line);
    }

    fn write_line(&mut self, line: &Line) {
        let Some(dir) = self.dir.clone() else { return };
        if self.file_bytes > FILE_MAX {
            self.file = None;
            let _ = fs::rename(dir.join("recent.log"), dir.join("recent.log.1"));
            self.file_bytes = 0;
        }
        if self.file.is_none() {
            self.file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("recent.log"))
                .ok();
        }
        let Some(f) = self.file.as_mut() else { return };
        if let Ok(mut s) = serde_json::to_string(line) {
            s.push('\n');
            if f.write_all(s.as_bytes()).is_ok() {
                self.file_bytes += s.len() as u64;
            }
        }
    }

    fn set_dir(&mut self, dir: PathBuf) {
        if self.dir.as_deref() == Some(dir.as_path()) {
            return;
        }
        let mut old = read_file(&dir.join("recent.log.1"));
        old.extend(read_file(&dir.join("recent.log")));
        // This run's lines (logged before the core knew its directory) go after the old ones and into the file.
        let now: Vec<Line> = self.lines.drain(..).collect();
        for l in old.into_iter().rev().take(RING).rev() {
            self.lines.push_back(l);
        }
        self.file_bytes = fs::metadata(dir.join("recent.log"))
            .map(|m| m.len())
            .unwrap_or(0);
        self.dir = Some(dir);
        self.file = None;
        for l in now {
            self.push(l);
        }
    }

    fn snapshot(&self, n: usize) -> (Vec<Line>, u32) {
        let skip = self.lines.len().saturating_sub(n);
        (
            self.lines.iter().skip(skip).cloned().collect(),
            self.dropped + skip as u32,
        )
    }

    fn clear(&mut self) {
        self.lines.clear();
        self.dropped = 0;
        self.file = None;
        self.file_bytes = 0;
        if let Some(dir) = self.dir.clone() {
            let _ = fs::remove_file(dir.join("recent.log"));
            let _ = fs::remove_file(dir.join("recent.log.1"));
        }
    }
}

fn read_file(path: &Path) -> Vec<Line> {
    let Ok(f) = fs::File::open(path) else {
        return vec![];
    };
    std::io::BufReader::new(f)
        .lines()
        .map_while(Result::ok)
        .filter_map(|l| serde_json::from_str::<Line>(&l).ok())
        .collect()
}

/// The log's files go under `<data_dir>/logs/`: what the previous runs left there comes first in the ring.
pub fn set_dir(data_dir: &Path) {
    let dir = log_dir(data_dir);
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    ring().set_dir(dir);
}

/// The newest ≤ `n` lines, oldest first, and how many were left out (older ones and what the scrubber removed).
pub fn snapshot(n: usize) -> (Vec<Line>, u32) {
    ring().snapshot(n)
}

/// Everything of the log goes: the ring and the files (a sign-out, a deleted account).
pub fn clear() {
    ring().clear()
}

/// A logger that also keeps what it logs in the ring (the desktop: `Tee(env_logger)`).
pub struct Tee<L: log::Log>(pub L);

impl<L: log::Log> log::Log for Tee<L> {
    fn enabled(&self, m: &log::Metadata) -> bool {
        self.0.enabled(m) || wanted(m.level(), m.target())
    }

    fn log(&self, r: &log::Record) {
        if self.0.enabled(r.metadata()) {
            self.0.log(r);
        }
        record_log(r);
    }

    fn flush(&self) {
        self.0.flush()
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The scrubber (§3.3). The same rules run in Go (`internal/feedback/scrub.go`); both test against both golden
// files, `diag/scrub_golden.json` here and `internal/feedback/testdata/scrub_golden.json` there.
// ---------------------------------------------------------------------------------------------------------------

// The patterns are Go's, character for character, with two translations so that both engines match the same
// text: Go's `\b` and `\s` are ASCII (`(?-u:\b)` and `[\t\n\f\r ]` here; control characters are spaces by
// then anyway), and so is its `\d` (`[0-9]`).

/// The name of a secret-looking key: `token`, `refresh_token`, `offline_token`, `refreshToken`, `client_secret`,
/// `password`, `passwd`, `api_key`, `apiKey`, `x-api-key`, `session`, `session_id`, `sessionId`, `key`, ….
const SECRET_NAME: &str = r"(?:[a-z0-9]+[_-])*(?:[a-z0-9]*(?-i:[a-z0-9](?:Token|Secret|Password|Passwd|Key|Session))|token|secret|password|passwd|api_?key|key|session)(?:[_-][a-z0-9]+|(?-i:[A-Z][a-z0-9]*))*";

struct Rules {
    bearer: regex::Regex,
    jwt: regex::Regex,
    api_key: regex::Regex,
    header: regex::Regex,
    secret_key: regex::Regex,
    query_key: regex::Regex,
    json_key: regex::Regex,
    userinfo: regex::Regex,
    query: regex::Regex,
    code: regex::Regex,
    email: regex::Regex,
    file: regex::Regex,
    blob: regex::Regex,
    dquote: regex::Regex,
    gquote: regex::Regex,
    squote: regex::Regex,
    label: regex::Regex,
}

fn rules() -> &'static Rules {
    static R: OnceLock<Rules> = OnceLock::new();
    R.get_or_init(|| {
        let re = |p: &str| regex::Regex::new(p).expect("scrubber pattern");
        Rules {
            bearer: re(r"(?i)(?-u:\b)bearer[\t\n\f\r ]+[A-Za-z0-9._~+/=-]+"),
            jwt: re(r"(?-u:\b)eyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]*"),
            api_key: re(r"(?-u:\b)sk-(?:[a-z0-9]+-[A-Za-z0-9_-]{8,}|[A-Za-z0-9]{20,})"),
            header: re(
                r#"(?i)(?-u:\b)(authorization|proxy-authorization|cookie|set-cookie|x-api-key)("?[\t\n\f\r ]*[:=][\t\n\f\r ]*"?)([^\t\n\f\r ",;}]+)"#,
            ),
            secret_key: re(&format!(
                r#"(?i)"?(?-u:\b)({SECRET_NAME})(?-u:\b)"?[\t\n\f\r ]*[:=][\t\n\f\r ]*("[^"]*"|'[^']*'|[^\t\n\f\r &,;)}}\]]+)"#
            )),
            query_key: re(r#"(?i)(?-u:\b)(code|state)=[^\t\n\f\r &#"']+"#),
            json_key: re(r#"(?i)("(?:code|state)"[\t\n\f\r ]*:[\t\n\f\r ]*)"[^"]*""#),
            userinfo: re(r"(?i)(?-u:\b)([a-z][a-z0-9+.-]*://)[^/\t\n\f\r @]+@"),
            query: re(
                r#"(?i)((?:(?-u:\b)[a-z][a-z0-9+.-]*://|/)[^\t\n\f\r ?#"'<>]*)[?#][^\t\n\f\r "']+"#,
            ),
            code: re(r"(?-u:\b)[A-Z0-9]{4}-[A-Z0-9]{4}(?:-[A-Z0-9]{4})?(?-u:\b)"),
            email: re(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}"),
            file: re(
                r#"[^\t\n\f\r "'<>()=,;]+\.(?i:jpe?g|heic|heif|png|webp|gif|m4a|mp3|mp4|mov|wav|aac|caf|ogg|opus)(?-u:\b)"#,
            ),
            blob: re(r"[A-Za-z0-9+/_=]{33,}"),
            dquote: re(r#""([^"]{13,})""#),
            gquote: re(r"«([^»]{13,})»"),
            squote: re(r"(^|[^\p{L}\p{N}])'([^']{13,})'"),
            label: re(r"<token>|<redacted>|<code>|<email>|<file>|<blob [0-9]+>|«…» \([0-9]+\)"),
        }
    })
}

/// `n` characters at most; a longer text is cut to `n - 1` with «…» (as Go's `feedback.Clip`).
fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let head: String = s.chars().take(n.saturating_sub(1)).collect();
    format!("{}…", head.trim_end_matches([' ', '\n', '\t']))
}

fn quoted(inner: &str) -> String {
    format!("«…» ({})", inner.chars().count())
}

/// One log line made safe for a report, or None when it is empty or more than half labels after scrubbing.
/// The steps and their order are those of `internal/feedback/scrub.go` (its comment lists them).
pub fn scrub(line: &str) -> Option<String> {
    let r = rules();
    let s: String = line
        .chars()
        .map(|c| {
            if c == char::REPLACEMENT_CHARACTER || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    let s = s.trim();
    if s.is_empty() {
        return None;
    }

    let s = r.bearer.replace_all(s, "<token>");
    let s = r.jwt.replace_all(&s, "<token>");
    let s = r.api_key.replace_all(&s, "<token>");
    let s = r.header.replace_all(&s, "${1}: <token>");

    let s = r
        .secret_key
        .replace_all(&s, |c: &regex::Captures| {
            let (m, name, value) = (&c[0], &c[1], &c[2]);
            if m.starts_with('"') && value.starts_with('"') {
                // JSON stays JSON: "access_token":"<redacted>"
                format!("{}\"<redacted>\"", &m[..m.len() - value.len()])
            } else {
                format!("{name}=<redacted>")
            }
        })
        .into_owned();
    let s = r.query_key.replace_all(&s, "${1}=<redacted>");
    let s = r.json_key.replace_all(&s, "${1}\"<redacted>\"");

    let s = r.userinfo.replace_all(&s, "${1}<redacted>@");
    let s = r.query.replace_all(&s, "${1}?<redacted>");

    let s = r.code.replace_all(&s, |c: &regex::Captures| {
        let m = &c[0];
        if m.chars().any(|c| c.is_ascii_uppercase()) {
            "<code>".to_string()
        } else {
            m.to_string() // 2025-2026, 1234-5678: numbers, not a code
        }
    });
    let s = r.email.replace_all(&s, "<email>");
    let s = r.file.replace_all(&s, "<file>");
    let s = r.blob.replace_all(&s, |c: &regex::Captures| {
        let m = &c[0];
        if !m.chars().any(|c| c.is_ascii_digit()) || !m.chars().any(char::is_alphabetic) {
            m.to_string()
        } else {
            format!("<blob {}>", m.len())
        }
    });

    let s = r
        .dquote
        .replace_all(&s, |c: &regex::Captures| quoted(&c[1]));
    let s = r
        .gquote
        .replace_all(&s, |c: &regex::Captures| quoted(&c[1]));
    let s = r
        .squote
        .replace_all(&s, |c: &regex::Captures| {
            format!("{}{}", &c[1], quoted(&c[2]))
        })
        .into_owned();

    let s = clip(&s, MAX_LINE);
    let total = s.chars().count();
    let labels: usize = r
        .label
        .find_iter(&s)
        .map(|m| m.as_str().chars().count())
        .sum();
    (labels * 2 <= total).then_some(s)
}

#[cfg(test)]
mod tests;
