//! Regression tests for the logs viewer and host wiring.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui_image::picker::Picker;

use peek::format::Format;
use peek::limits::Limits;
use peek::logs::{
    LogLimits, LogRing, LogViewer, detect_level, extract_json, parse_log_line, search_file_bounded,
    stdin_keeps_snapshot, strip_ansi,
};
use peek::theme::Theme;
use peek::viewers::DocumentTab;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/role-logs")
}

#[test]
fn parse_levels_ansi_and_embedded_json() {
    assert_eq!(
        detect_level("2026-01-01 ERROR boom"),
        peek::logs::LogLevel::Error
    );
    assert_eq!(
        detect_level("plain line without severity"),
        peek::logs::LogLevel::Unknown
    );
    let stripped = strip_ansi("\u{1b}[31mERROR\u{1b}[0m failed");
    assert_eq!(stripped, "ERROR failed");
    let json = extract_json(r#"prefix {"level":"warn","msg":"disk"} suffix"#).unwrap();
    assert!(json.contains("\"level\":\"warn\""));
    let parsed = parse_log_line(r#"{"level":"error","msg":"nope"}"#);
    assert_eq!(parsed.level, peek::logs::LogLevel::Error);
    assert!(parsed.json.is_some());
}

#[test]
fn ring_evicts_old_lines_and_caps_bytes() {
    let limits = LogLimits::for_tests();
    let mut ring = LogRing::new(&limits);
    for i in 0..200 {
        ring.push_raw(format!("INFO line {i} {}", "x".repeat(40)), None);
    }
    assert!(ring.len() <= limits.max_lines);
    assert!(ring.payload_bytes() <= limits.max_bytes);
    assert!(ring.dropped() > 0);
}

#[test]
fn long_line_is_split_by_assembler() {
    let limits = LogLimits::for_tests();
    let mut assembler = peek::logs::LineAssembler::new(limits.max_line_bytes);
    let mut out = Vec::new();
    assembler.push(&vec![b'a'; limits.max_line_bytes + 20], &mut out);
    assembler.finish(&mut out);
    assert!(out.len() >= 2);
    assert!(out.iter().all(|line| line.len() <= limits.max_line_bytes));
}

#[test]
fn follow_file_reads_tail_then_growth() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("grow.log");
    fs::write(&path, "INFO first\nINFO second\n").unwrap();
    let limits = Limits::default();
    let mut viewer = LogViewer::from_file(&path, &limits);
    assert!(viewer.retained_lines() >= 2);

    let mut file = OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(file, "ERROR third").unwrap();
    file.flush().unwrap();
    viewer.tick();
    assert!(viewer.retained_lines() >= 3);
    assert!(viewer.error_count() >= 1);
}

#[test]
fn large_relative_file_search_stays_bounded() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("window.log");
    let mut body = String::from("INFO needle-at-start unique-token\n");
    for i in 0..400 {
        body.push_str(&format!("INFO filler line {i}\n"));
    }
    fs::write(&path, body).unwrap();

    let mut limits = LogLimits::for_tests();
    limits.window_bytes = 256;
    limits.tail_bytes = 256;
    limits.tick_budget = 128;
    let hits = search_file_bounded(&path, "unique-token", &limits).unwrap();
    assert!(!hits.is_empty());
    assert_eq!(hits[0].line_no, 1);

    let mut core = Limits::default();
    core.log_ring_lines = 32;
    let mut viewer = LogViewer::open_path_with_limits(&path, limits, true);
    for _ in 0..20 {
        viewer.tick();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(viewer.retained_payload_bytes() < 64 * 1024);
    let _ = core;
}

#[test]
fn snapshot_helper_keeps_short_finished_stdin() {
    assert!(stdin_keeps_snapshot(true, 128, 16 * 1024 * 1024));
    assert!(!stdin_keeps_snapshot(false, 128, 16 * 1024 * 1024));
    assert!(!stdin_keeps_snapshot(
        true,
        20 * 1024 * 1024,
        16 * 1024 * 1024
    ));
}

#[test]
fn viewer_keys_pause_filter_json_and_search() {
    let path = examples_dir().join("json.log");
    let mut viewer = LogViewer::from_log_file(&path, &Limits::default());
    let theme = Theme::kitty();

    let pause = viewer.handle_key(key(KeyCode::Char(' ')), &theme);
    assert!(matches!(pause, peek::viewers::ViewerAction::Status(_)));

    viewer.handle_key(key(KeyCode::Char('F')), &theme);
    viewer.handle_key(key(KeyCode::Char('0')), &theme);
    viewer.handle_key(key(KeyCode::Char('g')), &theme);
    viewer.handle_key(key(KeyCode::Char('J')), &theme);
    viewer.handle_key(key(KeyCode::Char('/')), &theme);
    assert!(viewer.is_capturing_input());
    for ch in "error".chars() {
        viewer.handle_key(key(KeyCode::Char(ch)), &theme);
    }
    viewer.handle_key(key(KeyCode::Enter), &theme);
    viewer.handle_key(key(KeyCode::Char('n')), &theme);
    viewer.handle_key(key(KeyCode::Esc), &theme);
    assert!(!viewer.is_capturing_input());
}

#[test]
fn viewer_renders_on_test_backend() {
    let path = examples_dir().join("app.log");
    let mut viewer = LogViewer::from_log_file(&path, &Limits::default());
    let theme = Theme::kitty();
    let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
    terminal
        .draw(|frame| viewer.render(frame, frame.area(), &theme))
        .unwrap();
    let buf = terminal.backend().buffer();
    let mut screen = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            screen.push_str(buf[(x, y)].symbol());
        }
    }
    assert!(
        screen.contains("ERROR") || screen.contains("INFO") || screen.contains("server"),
        "log render missing fixture text: {screen}"
    );
}

#[test]
fn ordinary_dot_log_stays_text_and_cli_log_uses_log_viewer() {
    let path = examples_dir().join("app.log");
    let text = DocumentTab::from_file(path.clone(), None, Picker::halfblocks(), false).unwrap();
    assert_eq!(text.format, Format::Text);

    let log = DocumentTab::from_file(path.clone(), Some(Format::Log), Picker::halfblocks(), false)
        .unwrap();
    assert_eq!(log.format, Format::Log);
    assert_eq!(log.badge(), "LOG");

    let follow = DocumentTab::from_follow_file(path, &Limits::default());
    assert_eq!(follow.format, Format::Log);
    assert!(follow.viewer.status_left().contains("LOG"));
}

#[test]
fn repeats_fixture_can_fold() {
    let path = examples_dir().join("repeats.log");
    let mut viewer = LogViewer::from_log_file(&path, &Limits::default());
    let theme = Theme::kitty();
    viewer.handle_key(key(KeyCode::Char('z')), &theme);
    viewer.handle_key(key(KeyCode::Char('z')), &theme);
    assert!(viewer.status_left().contains("fold") || viewer.status_left().contains("unfold"));
}
