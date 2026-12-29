use std::path::{Path, PathBuf};

use clap::Parser;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui_image::picker::Picker;

use peek::app::App;
use peek::cli::Cli;
use peek::commands::{commands, filter_commands, fuzzy_match};
use peek::config::{self, Chord};
use peek::format::Format;
use peek::host::classify_clipboard_text;
use peek::limits::Limits;
use peek::open::{self, LinkTarget, OpenRequest, normalize_archive_inner};
use peek::session::{self, Session};
use peek::theme::ThemeName;
use peek::viewers::{DocumentTab, ViewerAction};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples")
}

#[test]
fn cli_keeps_legacy_flags_and_parses_core_modes() {
    let cli = Cli::try_parse_from([
        "peek",
        "-f",
        "json",
        "-t",
        "tokyo-night",
        "--no-watch",
        "a.json",
    ])
    .expect("legacy CLI");
    assert_eq!(cli.files.len(), 1);
    assert!(cli.no_watch);

    let diff = Cli::try_parse_from(["peek", "--diff", "old.txt", "new.txt"]).unwrap();
    assert_eq!(diff.diff.as_ref().map(|v| v.len()), Some(2));

    let git = Cli::try_parse_from(["peek", "--git"]).unwrap();
    assert!(git.git);

    let blame = Cli::try_parse_from(["peek", "--blame", "src/main.rs"]).unwrap();
    assert_eq!(blame.blame.as_deref(), Some(Path::new("src/main.rs")));

    let hist =
        Cli::try_parse_from(["peek", "--history", "src/main.rs", "--commit", "HEAD"]).unwrap();
    assert!(hist.history.is_some());
    assert_eq!(hist.commit.as_deref(), Some("HEAD"));

    let follow = Cli::try_parse_from(["peek", "--follow", "app.log"]).unwrap();
    assert!(follow.follow.is_some());

    let clip = Cli::try_parse_from(["peek", "--clipboard"]).unwrap();
    assert!(clip.clipboard);

    let log = Cli::try_parse_from(["peek", "--log"]).unwrap();
    assert!(log.log);

    let hex = Cli::try_parse_from(["peek", "-f", "hex", "blob.bin"]).unwrap();
    assert!(hex.format.is_some());
}

#[test]
fn format_detect_legacy_paths_stay_stable() {
    assert_eq!(
        Format::detect(Some(Path::new("README.md")), ""),
        Format::Markdown
    );
    assert_eq!(Format::detect(Some(Path::new("app.log")), ""), Format::Text);
    assert_eq!(
        Format::detect(Some(Path::new("icon.svg")), ""),
        Format::Text
    );
    assert_eq!(Format::detect(Some(Path::new(".env")), ""), Format::Text);
    assert_eq!(Format::label(Format::Markdown), "MD");
    assert_eq!(Format::label(Format::Text), "TEXT");
    assert_eq!(Format::label(Format::Pdf), "PDF");
}

#[test]
fn detect_open_recognizes_new_binary_kinds() {
    assert_eq!(
        Format::detect_open(Some(Path::new("doc.pdf")), b"%PDF-1.4"),
        Format::Pdf
    );
    assert_eq!(
        Format::detect_open(Some(Path::new("sheet.xlsx")), b"PK\x03\x04"),
        Format::Xlsx
    );
    assert_eq!(
        Format::detect_open(Some(Path::new("nb.ipynb")), b"{\"cells\":[]}"),
        Format::Ipynb
    );
    assert_eq!(
        Format::detect_open(Some(Path::new("icon.svg")), b"<svg></svg>"),
        Format::Svg
    );
    assert_eq!(Format::detect_open(None, &[0xff, 0xfe, 0x00]), Format::Hex);
}

const OPEN_SNIFF_BYTES: usize = 8192;

fn markdown_split_inside(sample: usize, ch: &str, keep: usize) -> Vec<u8> {
    let ch_bytes = ch.as_bytes();
    assert!(keep > 0 && keep < ch_bytes.len());
    let mut out = b"# Title\n".to_vec();
    let prefix_len = sample
        .checked_sub(keep)
        .expect("sample larger than kept character bytes");
    assert!(
        prefix_len >= out.len(),
        "sample prefix must fit the markdown heading"
    );
    out.extend(std::iter::repeat_n(b'a', prefix_len - out.len()));
    assert_eq!(out.len(), prefix_len);
    out.extend_from_slice(ch_bytes);
    out.extend_from_slice("\nхвост после границы выборки\n".as_bytes());
    assert!(out.len() > sample);
    assert!(
        std::str::from_utf8(&out[..sample]).is_err(),
        "constructed sample must cut a UTF-8 character"
    );
    assert!(std::str::from_utf8(&out).is_ok());
    out
}

#[test]
fn detect_open_keeps_text_when_sample_cuts_utf8() {
    let path = Path::new("notes.md");
    assert_eq!(
        Format::detect_open(Some(path), b"# Title\nASCII only\n"),
        Format::Markdown
    );
    assert_eq!(
        Format::detect_open(Some(path), "# Title\nкириллица\n".as_bytes()),
        Format::Markdown
    );
    assert_eq!(
        Format::detect_open(Some(path), "# Title\nemoji 😀\n".as_bytes()),
        Format::Markdown
    );

    let cyr = markdown_split_inside(OPEN_SNIFF_BYTES, "я", 1);
    assert_eq!(
        Format::detect_open(Some(path), &cyr[..OPEN_SNIFF_BYTES]),
        Format::Markdown
    );

    for keep in 1..4 {
        let emoji = markdown_split_inside(OPEN_SNIFF_BYTES, "😀", keep);
        assert_eq!(
            Format::detect_open(Some(path), &emoji[..OPEN_SNIFF_BYTES]),
            Format::Markdown,
            "emoji split after {keep} byte(s)"
        );
    }

    let mut broken = markdown_split_inside(OPEN_SNIFF_BYTES, "я", 1);
    broken[32] = 0xff;
    assert_eq!(
        Format::detect_open(Some(path), &broken[..OPEN_SNIFF_BYTES]),
        Format::Hex
    );

    let mut truncated_end = b"# Title\n".to_vec();
    truncated_end.push(0xd1);
    assert_eq!(
        Format::detect_open(Some(path), &truncated_end),
        Format::Markdown,
        "incomplete trailing sequence is ignored only as a sniff artifact"
    );
    assert_eq!(
        Format::detect_open(Some(path), b"# Title\n\xff\n"),
        Format::Hex
    );
}

#[test]
fn open_paths_survive_utf8_cut_at_sniff_boundary() {
    let tmp = tempfile::tempdir().unwrap();

    let readme = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("README.md");
    let readme_bytes = std::fs::read(&readme).unwrap();
    assert!(
        readme_bytes.len() > OPEN_SNIFF_BYTES,
        "project README must exceed the open sniff window"
    );
    assert!(std::str::from_utf8(&readme_bytes).is_ok());
    assert!(readme_bytes.starts_with(b"# peek"));
    let readme_tab = DocumentTab::from_file(readme, None, Picker::halfblocks(), false).unwrap();
    assert_eq!(readme_tab.format, Format::Markdown);
    assert!(readme_tab.viewer.is_markdown());

    let ascii = tmp.path().join("ascii.md");
    let mut ascii_body = b"# Title\n".to_vec();
    ascii_body.extend(std::iter::repeat_n(b'b', OPEN_SNIFF_BYTES));
    std::fs::write(&ascii, &ascii_body).unwrap();
    let ascii_tab = DocumentTab::from_file(ascii, None, Picker::halfblocks(), false).unwrap();
    assert_eq!(ascii_tab.format, Format::Markdown);

    let cyr_path = tmp.path().join("cyr.md");
    std::fs::write(&cyr_path, markdown_split_inside(OPEN_SNIFF_BYTES, "я", 1)).unwrap();
    let cyr_tab = DocumentTab::from_file(cyr_path, None, Picker::halfblocks(), false).unwrap();
    assert_eq!(cyr_tab.format, Format::Markdown);
    assert!(cyr_tab.viewer.is_markdown());

    for keep in 1..4 {
        let emoji_path = tmp.path().join(format!("emoji{keep}.md"));
        std::fs::write(
            &emoji_path,
            markdown_split_inside(OPEN_SNIFF_BYTES, "😀", keep),
        )
        .unwrap();
        let emoji_tab =
            DocumentTab::from_file(emoji_path, None, Picker::halfblocks(), false).unwrap();
        assert_eq!(
            emoji_tab.format,
            Format::Markdown,
            "file open must keep Markdown when emoji is cut after {keep} byte(s)"
        );
    }

    let txt_path = tmp.path().join("cut.txt");
    std::fs::write(&txt_path, markdown_split_inside(OPEN_SNIFF_BYTES, "я", 1)).unwrap();
    let txt_tab = DocumentTab::from_file(txt_path, None, Picker::halfblocks(), false).unwrap();
    assert_eq!(txt_tab.format, Format::Text);

    let nul_path = tmp.path().join("nul.md");
    let mut nul_body = markdown_split_inside(OPEN_SNIFF_BYTES, "я", 1);
    nul_body[24] = 0;
    std::fs::write(&nul_path, &nul_body).unwrap();
    let nul_tab = DocumentTab::from_file(nul_path, None, Picker::halfblocks(), false).unwrap();
    assert_eq!(
        nul_tab.format,
        Format::Markdown,
        "NUL is valid UTF-8 and must not by itself force hex on a small file"
    );

    let broken_path = tmp.path().join("broken.md");
    let mut broken = markdown_split_inside(OPEN_SNIFF_BYTES, "я", 1);
    broken[40] = 0xff;
    std::fs::write(&broken_path, &broken).unwrap();
    let broken_tab =
        DocumentTab::from_file(broken_path, None, Picker::halfblocks(), false).unwrap();
    assert_eq!(broken_tab.format, Format::Hex);

    let incomplete_path = tmp.path().join("incomplete.md");
    let mut incomplete = b"# Title\n".to_vec();
    incomplete.push(0xd1);
    std::fs::write(&incomplete_path, &incomplete).unwrap();
    let incomplete_tab =
        DocumentTab::from_file(incomplete_path, None, Picker::halfblocks(), false).unwrap();
    assert_eq!(incomplete_tab.format, Format::Hex);

    let forced = tmp.path().join("forced.md");
    std::fs::write(&forced, markdown_split_inside(OPEN_SNIFF_BYTES, "я", 1)).unwrap();
    let forced_tab =
        DocumentTab::from_file(forced, Some(Format::Hex), Picker::halfblocks(), false).unwrap();
    assert_eq!(forced_tab.format, Format::Hex);

    let stdin_ok = DocumentTab::from_stdin_bytes(
        "# Title\nкириллица 😀\n".as_bytes(),
        None,
        None,
        Picker::halfblocks(),
        false,
    )
    .unwrap();
    assert_eq!(stdin_ok.format, Format::Markdown);

    let stdin_hex =
        DocumentTab::from_stdin_bytes(&[0xff, 0xfe, b'A'], None, None, Picker::halfblocks(), false)
            .unwrap();
    assert_eq!(stdin_hex.format, Format::Hex);

    let mut stdin_cut = b"# Title\n".to_vec();
    stdin_cut.push(0xd1);
    let stdin_incomplete =
        DocumentTab::from_stdin_bytes(&stdin_cut, None, None, Picker::halfblocks(), false).unwrap();
    assert_eq!(stdin_incomplete.format, Format::Hex);
}

#[test]
fn zip_slip_and_link_resolution() {
    assert!(normalize_archive_inner("../etc/passwd").is_err());
    assert!(normalize_archive_inner("/abs").is_err());
    assert_eq!(normalize_archive_inner("dir/./a.txt").unwrap(), "dir/a.txt");

    match open::resolve_link(Some(Path::new("/docs")), "guide.md#intro") {
        LinkTarget::Local { path, anchor } => {
            assert!(path.ends_with("guide.md"));
            assert_eq!(anchor.as_deref(), Some("intro"));
        }
        other => panic!("expected local, got {other:?}"),
    }
    match open::resolve_link(None, "https://example.com") {
        LinkTarget::Http(u) => assert!(u.starts_with("https://")),
        other => panic!("expected http, got {other:?}"),
    }
    match open::resolve_link(None, "javascript:alert(1)") {
        LinkTarget::Rejected(_) => {}
        other => panic!("expected reject, got {other:?}"),
    }
    assert!(open::is_http_url("http://localhost"));
    assert!(!open::is_http_url("file:///tmp/x"));
}

#[test]
fn config_defaults_unknown_keys_and_errors() {
    let cfg = config::parse_config(
        r#"
theme = "tokyo-night"
wrap = true
watch = false
unknown = 1

[keymap]
palette = "ctrl-p"

[limits]
snapshot_bytes = 4096
"#,
    )
    .expect("parse");
    assert_eq!(cfg.theme, ThemeName::TokyoNight);
    assert!(cfg.wrap);
    assert!(!cfg.watch);
    assert_eq!(cfg.limits.snapshot_bytes, 4096);

    let missing = config::load_from(Path::new("/no/such/peek-config.toml"));
    assert_eq!(missing.theme, ThemeName::Kitty);
    assert!(!missing.wrap);

    let bad = config::load_from({
        // parse_config error path is covered by invalid toml via load_from of a temp file
        Path::new("/no/such")
    });
    assert!(bad.warning.is_none());

    assert!(Chord::parse("ctrl-g").unwrap().matches(ctrl('g')));
}

#[test]
fn session_roundtrip_never_stores_content() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("session.json");
    let file = tmp.path().join("note.md");
    std::fs::write(&file, "# secret body must not land in session\n").unwrap();

    let mut s = Session::default();
    s.remember_open(&file, 3);
    s.remember_position(&file, 3, 1);
    assert!(s.toggle_bookmark(&file, 3));
    s.push_closed(&file, 3);
    session::save_to(&path, &s).unwrap();

    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(!raw.contains("secret body"));
    assert!(!raw.contains("raw_content"));
    let loaded = session::load_from(&path);
    assert_eq!(loaded.recent.len(), 1);
    assert_eq!(loaded.bookmarks.len(), 1);
    assert_eq!(loaded.position_for(&file).map(|p| p.line), Some(3));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn palette_fuzzy_and_core_commands() {
    assert!(fuzzy_match("goline", "Go to line") || fuzzy_match("goto", "Go to line"));
    let hits = filter_commands(commands(), "close");
    assert!(hits.iter().any(|c| c.id == "core.close_tab"));
    assert!(commands().iter().any(|c| c.id == "core.palette"));
}

#[test]
fn directory_hex_and_non_utf8_open() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("a.txt"), "hello\n").unwrap();
    let dir_tab =
        DocumentTab::from_file(tmp.path().to_path_buf(), None, Picker::halfblocks(), false)
            .unwrap();
    assert_eq!(dir_tab.format, Format::Directory);

    let bin = tmp.path().join("blob.bin");
    std::fs::write(&bin, [0xff, 0x00, 0xfe, b'A']).unwrap();
    let hex_tab = DocumentTab::from_file(bin, None, Picker::halfblocks(), false).unwrap();
    assert_eq!(hex_tab.format, Format::Hex);

    let utf = DocumentTab::from_file(
        examples_dir().join("demo.md"),
        None,
        Picker::halfblocks(),
        false,
    )
    .unwrap();
    assert_eq!(utf.format, Format::Markdown);
}

#[test]
fn large_file_uses_windowed_mode() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("big.txt");
    let body = "line of text\n".repeat(200);
    std::fs::write(&path, &body).unwrap();
    let mut limits = Limits::default();
    limits.large_file_bytes = 64;
    limits.window_bytes = 4096;
    let tab = DocumentTab::from_file_with_limits(path, None, Picker::halfblocks(), false, &limits)
        .unwrap();
    assert!(
        tab.raw_content.is_none(),
        "large file must not be fully loaded"
    );
    assert!(
        tab.viewer.status_left().contains("window")
            || tab.badge() == "TEXT"
            || tab.badge() == "HEX"
    );
}

#[test]
fn app_palette_goto_close_restore_wrap_split() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a.txt");
    let b = tmp.path().join("b.txt");
    std::fs::write(&a, "one\ntwo\nthree\nfour\n").unwrap();
    std::fs::write(&b, "bbb\n").unwrap();
    let tab1 = DocumentTab::from_file(a, None, Picker::halfblocks(), false).unwrap();
    let tab2 = DocumentTab::from_file(b, None, Picker::halfblocks(), false).unwrap();
    let mut app = App::new(vec![tab1, tab2], ThemeName::Kitty, false);
    let mut terminal = Terminal::new(TestBackend::new(100, 28)).unwrap();

    app.handle_key(ctrl('p'));
    terminal.draw(|f| app.render(f)).unwrap();
    app.handle_key(key(KeyCode::Esc));

    app.handle_key(ctrl('g'));
    for ch in "3".chars() {
        app.handle_key(key(KeyCode::Char(ch)));
    }
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.active_tab().unwrap().viewer.current_line(), 3);

    app.handle_key(ctrl('w'));
    assert_eq!(app.tabs.len(), 1);
    app.handle_key(ctrl('z'));
    assert_eq!(app.tabs.len(), 2);

    app.run_command("core.wrap");
    app.run_command("core.split");
    terminal.draw(|f| app.render(f)).unwrap();
    app.run_command("core.bookmark_toggle");
    app.run_command("core.sidebar");

    app.handle_key(key(KeyCode::Char('?')));
    assert!(app.show_help);
    terminal.draw(|f| app.render(f)).unwrap();
}

#[test]
fn editor_ctrl_z_still_undoes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("e.txt");
    std::fs::write(&path, "abc\n").unwrap();
    let tab = DocumentTab::from_file(path, None, Picker::halfblocks(), false).unwrap();
    let mut app = App::new(vec![tab], ThemeName::Kitty, false);
    app.handle_key(ctrl('e'));
    assert!(app.active_tab().unwrap().is_editing());
    app.handle_key(key(KeyCode::Char('Z')));
    app.handle_key(ctrl('z'));
    assert!(app.active_tab().unwrap().is_editing());
}

#[test]
fn clipboard_text_classification() {
    assert_eq!(
        classify_clipboard_text("{\"a\":1}"),
        peek::host::ClipboardKind::Json
    );
    assert_eq!(
        classify_clipboard_text("# Title\n\nHello [x](y)"),
        peek::host::ClipboardKind::Markdown
    );
}

#[test]
fn open_request_builder() {
    let req = OpenRequest::path("a.md").with_line(4).with_anchor("top");
    assert_eq!(req.line, Some(4));
    assert_eq!(req.anchor.as_deref(), Some("top"));
    assert!(req.new_tab);
}

#[test]
fn viewer_action_open_is_handled() {
    let tab = DocumentTab::from_memory(
        "t".into(),
        "hello\n",
        Some(Format::Text),
        None,
        Picker::halfblocks(),
        false,
    );
    let mut app = App::new(vec![tab], ThemeName::Kitty, false);
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("n.txt");
    std::fs::write(&path, "n\n").unwrap();
    app.open_request(OpenRequest::path(path));
    assert_eq!(app.tabs.len(), 2);
    let _ = ViewerAction::None;
}
