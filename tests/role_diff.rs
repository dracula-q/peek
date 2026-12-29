//! Regression tests for the diff role. Requires `pub mod diff;` in `src/lib.rs`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use peek::diff::algo::{AlignKind, compute_alignment, intra_line_spans};
use peek::diff::git::{
    GutterKind, parse_blame_porcelain, parse_history, parse_porcelain_z, parse_unified_gutter,
    validate_rev,
};
use peek::diff::io::load_path;
use peek::diff::structural::{
    StructFormat, StructKind, parse_structured, structural_diff, structurally_equal,
};
use peek::diff::viewer::{DiffRequest, DiffViewer};
use peek::diff::{commands, open_files};
use peek::theme::{Theme, ThemeName};
use peek::viewers::ViewerAction;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn theme() -> Theme {
    Theme::from_name(ThemeName::Kitty)
}

fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/role-diff")
}

fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
    let buf = terminal.backend().buffer();
    let area = buf.area;
    let mut out = String::new();
    for y in 0..area.height {
        for x in 0..area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn git_in(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .expect("spawn git");
    assert!(status.success(), "git {args:?} failed");
}

fn init_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    git_in(dir.path(), &["init", "-b", "main"]);
    git_in(
        dir.path(),
        &["config", "user.email", "peek-diff@example.com"],
    );
    git_in(dir.path(), &["config", "user.name", "peek-diff"]);
    dir
}

#[test]
fn identical_texts_have_no_hunks() {
    let (rows, stats) = compute_alignment("a\nb\nc\n", "a\nb\nc\n");
    assert_eq!(stats.hunks, 0);
    assert!(rows.iter().all(|r| r.kind == AlignKind::Equal));
}

#[test]
fn detects_replace_and_insert() {
    let (rows, stats) = compute_alignment("one\ntwo\nthree\n", "one\nTWO\nthree\nfour\n");
    assert_eq!(stats.replaced, 1);
    assert_eq!(stats.added, 1);
    assert!(rows.iter().any(|r| r.kind == AlignKind::Replace));
    assert!(rows.iter().any(|r| r.kind == AlignKind::Insert));
}

#[test]
fn intra_line_highlights_changed_span() {
    let (left, right) = intra_line_spans("hello world", "hello rust");
    assert!(left.iter().any(|s| s.changed));
    assert!(right.iter().any(|s| s.changed));
    let unchanged_left: String = "hello world"
        .chars()
        .enumerate()
        .filter(|(i, _)| {
            left.iter()
                .any(|s| !s.changed && *i >= s.start && *i < s.end)
        })
        .map(|(_, c)| c)
        .collect();
    assert!(unchanged_left.contains("hello"));
}

#[test]
fn json_structural_ignores_key_order() {
    let a = parse_structured(r#"{"b":2,"a":{"z":1,"y":2}}"#, StructFormat::Json).unwrap();
    let b = parse_structured(r#"{"a":{"y":2,"z":1},"b":2}"#, StructFormat::Json).unwrap();
    assert!(structurally_equal(&a, &b));
}

#[test]
fn json_structural_reports_value_and_array_changes() {
    let a = parse_structured(r#"{"a":1,"tags":["x"]}"#, StructFormat::Json).unwrap();
    let b = parse_structured(r#"{"a":2,"tags":["x","y"]}"#, StructFormat::Json).unwrap();
    let diff = structural_diff(&a, &b);
    assert!(
        diff.iter()
            .any(|c| c.path == "$.a" && c.kind == StructKind::Changed)
    );
    assert!(
        diff.iter()
            .any(|c| c.path == "$.tags[1]" && c.kind == StructKind::Added)
    );
}

#[test]
fn yaml_structural_ignores_key_order() {
    let a = parse_structured("b: 2\na: 1\n", StructFormat::Yaml).unwrap();
    let b = parse_structured("a: 1\nb: 2\n", StructFormat::Yaml).unwrap();
    assert!(structurally_equal(&a, &b));
}

#[test]
fn example_json_pair_is_structurally_different() {
    let old = fs::read_to_string(examples_dir().join("old.json")).unwrap();
    let new = fs::read_to_string(examples_dir().join("new.json")).unwrap();
    let a = parse_structured(&old, StructFormat::Json).unwrap();
    let b = parse_structured(&new, StructFormat::Json).unwrap();
    assert!(!structurally_equal(&a, &b));
    let mut viewer = DiffViewer::from_texts("old.json", old, "new.json", new);
    assert!(viewer.structural_available());
    assert!(!viewer.structural_equal());
    let _ = viewer.handle_key(key(KeyCode::Char('t')), &theme());
}

#[test]
fn example_text_pair_opens_and_renders() {
    let old = examples_dir().join("old.txt");
    let new = examples_dir().join("new.txt");
    let mut viewer = open_files(&old, &new);
    assert_eq!(viewer.screen_name(), "diff");
    assert!(viewer.stats().hunks >= 1);

    let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
    terminal
        .draw(|frame| viewer.render(frame, frame.area(), &theme()))
        .unwrap();
    let text = buffer_text(&terminal);
    assert!(
        text.contains("keep-me") || text.contains("changed-tail") || text.contains("unchanged"),
        "diff render should show content or fold, got:\n{text}"
    );

    let action = viewer.handle_key(key(KeyCode::Tab), &theme());
    assert!(matches!(action, ViewerAction::Status(_)));
    assert!(!viewer.orientation_is_side_by_side());

    terminal
        .draw(|frame| viewer.render(frame, frame.area(), &theme()))
        .unwrap();
    let unified = buffer_text(&terminal);
    assert!(
        unified.contains('+') || unified.contains('-') || unified.contains("changed-tail"),
        "unified view should mark changes, got:\n{unified}"
    );
}

#[test]
fn hunk_jump_and_copy_work() {
    let mut viewer = DiffViewer::from_texts("a", "a\nb\nc\n", "b", "a\nX\nc\nY\n");
    viewer.handle_key(key(KeyCode::Char('}')), &theme());
    let action = viewer.handle_key(key(KeyCode::Char('y')), &theme());
    match action {
        ViewerAction::Copy { text, .. } => assert!(!text.is_empty()),
        other => panic!("expected copy, got {other:?}"),
    }
}

#[test]
fn fold_hides_long_unchanged_context() {
    let mut old = String::new();
    let mut new = String::new();
    for i in 0..40 {
        old.push_str(&format!("line {i}\n"));
        new.push_str(&format!("line {i}\n"));
    }
    old.push_str("OLD\n");
    new.push_str("NEW\n");
    let mut viewer = DiffViewer::from_texts("old", old, "new", new);
    let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
    terminal
        .draw(|frame| viewer.render(frame, frame.area(), &theme()))
        .unwrap();
    let text = buffer_text(&terminal);
    assert!(
        text.contains("unchanged"),
        "folded context marker missing:\n{text}"
    );
    viewer.handle_key(key(KeyCode::Char('Z')), &theme());
    terminal
        .draw(|frame| viewer.render(frame, frame.area(), &theme()))
        .unwrap();
}

#[test]
fn oversized_file_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("big.txt");
    let mut body = String::new();
    for i in 0..200_010 {
        body.push_str(&format!("{i}\n"));
    }
    fs::write(&path, body).unwrap();
    let err = load_path(&path).unwrap_err();
    assert!(err.contains("limit"), "{err}");
}

#[test]
fn binary_file_is_flagged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bin.dat");
    fs::write(&path, b"abc\0def").unwrap();
    let loaded = load_path(&path).unwrap();
    assert!(loaded.binary);
}

#[test]
fn git_revision_validation() {
    assert!(validate_rev("HEAD~1").is_ok());
    assert!(validate_rev("main").is_ok());
    assert!(validate_rev("-evil").is_err());
    assert!(validate_rev("foo;rm").is_err());
}

#[test]
fn porcelain_and_blame_and_history_parsers() {
    let files = parse_porcelain_z(b" M src/lib.rs\0?? new.txt\0");
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].path, "src/lib.rs");
    assert!(files[1].is_untracked());

    let blame = b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 1 1 1\nauthor Ada\nauthor-mail <ada@example.com>\nauthor-time 1700000000\nauthor-tz +0000\ncommitter Ada\ncommitter-mail <ada@example.com>\ncommitter-time 1700000000\ncommitter-tz +0000\nsummary init\nfilename f.txt\n\thello\n";
    let lines = parse_blame_porcelain(blame).unwrap();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].author, "Ada");
    assert_eq!(lines[0].text, "hello");

    let hist = parse_history(b"abc\0abc\0Ada\x002026-01-02\0init\n");
    assert_eq!(hist.len(), 1);
    assert_eq!(hist[0].subject, "init");

    let marks = parse_unified_gutter("@@ -1 +1 @@\n-old\n+new\n");
    assert!(
        marks
            .iter()
            .any(|m| m.kind == GutterKind::Changed || m.kind == GutterKind::Added)
    );
}

#[test]
fn palette_commands_are_exported() {
    let ids: Vec<_> = commands().iter().map(|c| c.id).collect();
    assert!(ids.contains(&"diff.files"));
    assert!(ids.contains(&"diff.git"));
    assert!(ids.contains(&"diff.blame"));
    assert!(ids.contains(&"diff.history"));
}

#[test]
fn git_status_blame_history_roundtrip() {
    if !git_available() {
        return;
    }
    let repo = init_repo();
    let file = repo.path().join("note.txt");
    fs::write(&file, "one\ntwo\n").unwrap();
    git_in(repo.path(), &["add", "note.txt"]);
    git_in(repo.path(), &["commit", "-m", "init"]);
    fs::write(&file, "one\nTWO\nthree\n").unwrap();

    let mut git_view = DiffViewer::open(DiffRequest::Git {
        cwd: repo.path().to_path_buf(),
    });
    assert_eq!(git_view.screen_name(), "git");
    git_view.handle_key(key(KeyCode::Enter), &theme());
    assert_eq!(git_view.screen_name(), "diff");
    assert!(git_view.stats().hunks >= 1);

    let mut blame = DiffViewer::open(DiffRequest::Blame { path: file.clone() });
    assert_eq!(blame.screen_name(), "blame");
    let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
    terminal
        .draw(|frame| blame.render(frame, frame.area(), &theme()))
        .unwrap();
    let shown = buffer_text(&terminal);
    assert!(shown.contains("TWO") || shown.contains("one"), "{shown}");

    let mut history = DiffViewer::open(DiffRequest::History {
        path: file.clone(),
        commit: None,
    });
    assert_eq!(history.screen_name(), "history");
    history.handle_key(key(KeyCode::Enter), &theme());
    assert_eq!(history.screen_name(), "diff");

    let marks = peek::diff::gutter_marks_for_file(&file).expect("gutter");
    assert!(!marks.is_empty());
}

#[test]
fn missing_git_or_nongit_dir_shows_message_not_panic() {
    let dir = tempfile::tempdir().unwrap();
    let viewer = DiffViewer::open(DiffRequest::Git {
        cwd: dir.path().to_path_buf(),
    });
    assert_eq!(viewer.screen_name(), "message");
    assert!(!viewer.message().is_empty());
}
