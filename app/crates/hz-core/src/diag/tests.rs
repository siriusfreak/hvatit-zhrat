use super::*;

#[derive(serde::Deserialize)]
struct Case {
    #[serde(rename = "in")]
    input: String,
    out: Option<String>,
}

/// The golden cases of both scrubbers: this crate's and the server's (`internal/feedback/scrub.go`), whose tests
/// read both files too. The same answers, line for line.
const GOLDEN: [(&str, &str); 2] = [
    ("diag/scrub_golden.json", include_str!("scrub_golden.json")),
    (
        "internal/feedback/testdata/scrub_golden.json",
        include_str!("../../../../../internal/feedback/testdata/scrub_golden.json"),
    ),
];

fn golden() -> Vec<(&'static str, Case)> {
    GOLDEN
        .iter()
        .flat_map(|(name, json)| {
            let cases: Vec<Case> = serde_json::from_str(json).unwrap();
            assert!(cases.len() >= 20, "{name}: only {} cases", cases.len());
            cases.into_iter().map(move |c| (*name, c))
        })
        .collect()
}

#[test]
fn the_scrubber_matches_the_golden_cases() {
    for (name, c) in golden() {
        assert_eq!(scrub(&c.input), c.out, "{name}: {:?}", c.input);
    }
}

#[test]
fn scrubbing_twice_changes_nothing() {
    for (_, c) in golden() {
        if let Some(once) = scrub(&c.input) {
            assert_eq!(scrub(&once).as_deref(), Some(once.as_str()), "{once:?}");
        }
    }
}

#[test]
fn long_lines_are_cut() {
    let line = "word ".repeat(100);
    let s = scrub(&line).unwrap();
    assert_eq!(s.chars().count(), MAX_LINE);
    assert!(s.ends_with('…'));
}

#[test]
fn only_our_crates_log_info() {
    assert!(wanted(log::Level::Info, "hz_core::photos"));
    assert!(wanted(log::Level::Info, "hz_ui::live"));
    assert!(wanted(log::Level::Info, "hvatit_mobile::ios"));
    assert!(!wanted(log::Level::Info, "gpui_mobile::ios"));
    assert!(!wanted(log::Level::Debug, "hz_core::photos"));
    assert!(wanted(log::Level::Warn, "wgpu_core"));
    assert!(wanted(log::Level::Error, "h2"));
}

/// The ring and the file: lines survive a restart (the file), a sign-out clears both. A ring of its own: the
/// process's is shared by every test.
#[test]
fn the_ring_keeps_the_newest_lines_and_the_file_outlives_a_run() {
    let dir = tempfile::tempdir().unwrap();
    let logs = dir.path().join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let line = |i: usize| Line {
        at_ms: i as i64,
        level: "info".into(),
        target: "hz_core::test".into(),
        message: format!("line {i}"),
    };
    let mut r = Ring::default();
    r.push(line(0));
    r.set_dir(logs.clone());
    for i in 1..(RING + 10) {
        r.push(line(i));
    }
    r.dropped += 1;
    let (lines, dropped) = r.snapshot(SEND);
    assert_eq!(lines.len(), SEND);
    assert_eq!(lines.last().unwrap().message, format!("line {}", RING + 9));
    assert_eq!(
        dropped,
        (RING - SEND) as u32 + 1,
        "older lines and a scrubbed one"
    );
    assert_eq!(read_file(&logs.join("recent.log")).len(), RING + 10);
    // Another run reads them back.
    let mut next = Ring::default();
    next.set_dir(logs.clone());
    let (lines, _) = next.snapshot(5);
    assert_eq!(lines.last().unwrap().message, format!("line {}", RING + 9));
    next.clear();
    assert!(next.snapshot(SEND).0.is_empty());
    assert!(!logs.join("recent.log").exists());
}

#[test]
fn the_file_turns_over() {
    let dir = tempfile::tempdir().unwrap();
    let mut r = Ring::default();
    r.set_dir(dir.path().to_path_buf());
    let long = "x ".repeat(140);
    for i in 0..1200 {
        r.push(Line {
            at_ms: i,
            level: "info".into(),
            target: "hz_core::t".into(),
            message: long.clone(),
        });
    }
    assert!(dir.path().join("recent.log.1").exists());
    let len = std::fs::metadata(dir.path().join("recent.log"))
        .unwrap()
        .len();
    assert!(len <= FILE_MAX + 1024);
}
