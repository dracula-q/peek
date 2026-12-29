use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui_image::picker::Picker;

use peek::app::App;
use peek::format::Format;
use peek::highlight::detect_code_language;
use peek::theme::{Theme, ThemeName};
use peek::viewers::DocumentTab;
use peek::viewers::image::{ImageViewer, ZoomMode};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn buf_str(terminal: &Terminal<TestBackend>) -> String {
    let buf = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn project_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

// ============================================================================
// 1. Standalone Image Viewer Tests
// ============================================================================

#[test]
fn test_standalone_image_viewer_file_and_stdin_and_zoom() {
    let png_path = project_root().join("examples/banner.png");
    let tab = DocumentTab::from_file(png_path.clone(), None, Picker::halfblocks(), false)
        .expect("open banner.png");
    assert_eq!(tab.format, Format::Image);
    assert_eq!(tab.badge(), "PNG");

    let mut app = App::new(vec![tab], ThemeName::Kitty, false);
    let mut terminal = Terminal::new(TestBackend::new(110, 32)).expect("backend");
    terminal.draw(|f| app.render(f)).expect("render image");
    let screen = buf_str(&terminal);
    assert!(screen.contains("banner.png [PNG]"));
    assert!(screen.contains("720×240px"));

    // Zoom toggle, zoom in/out, pan, toggle info bar
    app.handle_key(key(KeyCode::Char('z')));
    app.handle_key(key(KeyCode::Char('+')));
    app.handle_key(key(KeyCode::Char('h')));
    app.handle_key(key(KeyCode::Char('j')));
    app.handle_key(key(KeyCode::Char('0')));
    app.handle_key(key(KeyCode::Char('i')));
    app.handle_key(key(KeyCode::Char('i')));
    terminal.draw(|f| app.render(f)).expect("render after zoom");

    // Attempting to edit binary image must not panic and must reject cleanly
    app.handle_key(key(KeyCode::Char('e')));
    assert!(app.pending_external_edit.is_none());
    app.handle_key(ctrl('e'));
    assert!(!app.active_tab().expect("tab").is_editing());

    // Piped stdin binary PNG magic-byte sniffing
    let png_bytes = std::fs::read(&png_path).expect("read png bytes");
    assert!(Format::is_image_bytes(&png_bytes));
    let stdin_tab =
        DocumentTab::from_stdin_bytes(&png_bytes, None, None, Picker::halfblocks(), false)
            .expect("stdin png");
    assert_eq!(stdin_tab.format, Format::Image);
    assert_eq!(stdin_tab.badge(), "PNG");

    // Corrupt image renders error cleanly without panic
    let mut bad = ImageViewer::from_bytes(b"not a real png", Picker::halfblocks());
    assert!(!bad.is_loaded());
    assert_eq!(bad.zoom, ZoomMode::Fit);
    terminal
        .draw(|f| bad.render(f, f.area(), &Theme::kitty()))
        .expect("render bad img");
    assert!(
        buf_str(&terminal).contains("Failed to decode")
            || buf_str(&terminal).contains("Unrecognized")
    );
}

// ============================================================================
// 2. Universal Source Code Syntax Highlighting Tests
// ============================================================================

#[test]
fn test_universal_code_language_detection_and_render() {
    assert_eq!(
        detect_code_language(Some(Path::new("src/main.rs")), ""),
        ("rs".into(), "RUST".into())
    );
    assert_eq!(
        detect_code_language(Some(Path::new("app.py")), ""),
        ("py".into(), "PYTHON".into())
    );
    assert_eq!(
        detect_code_language(Some(Path::new("index.ts")), ""),
        ("ts".into(), "TS".into())
    );
    assert_eq!(
        detect_code_language(Some(Path::new("config.fish")), ""),
        ("fish".into(), "FISH".into())
    );
    assert_eq!(
        detect_code_language(Some(Path::new("Makefile")), ""),
        ("Makefile".into(), "MAKE".into())
    );
    assert_eq!(
        detect_code_language(Some(Path::new("Dockerfile")), ""),
        ("Dockerfile".into(), "DOCKER".into())
    );
    // Shebang sniffing without extension
    assert_eq!(
        detect_code_language(None, "#!/usr/bin/env python3\nprint('hi')\n"),
        ("py".into(), "PYTHON".into())
    );
    assert_eq!(
        detect_code_language(None, "#!/usr/bin/env fish\necho hi\n"),
        ("sh".into(), "FISH".into())
    );

    // Open peek's own src/main.rs and verify RUST badge + rendered code
    let rs_path = project_root().join("src/main.rs");
    let tab = DocumentTab::from_file(rs_path, None, Picker::halfblocks(), false)
        .expect("open src/main.rs");
    assert_eq!(tab.format, Format::Text);
    assert_eq!(tab.badge(), "RUST");

    let mut app = App::new(vec![tab], ThemeName::TokyoNight, false);
    let mut terminal = Terminal::new(TestBackend::new(110, 30)).expect("backend");
    terminal.draw(|f| app.render(f)).expect("render rust file");
    let screen = buf_str(&terminal);
    assert!(screen.contains("main.rs [RUST]"));
    assert!(screen.contains("TerminalGuard"));
    app.handle_key(ctrl('d'));
    terminal
        .draw(|f| app.render(f))
        .expect("render after scroll");
    assert!(buf_str(&terminal).contains("fn main()"));
}

// ============================================================================
// 3. Built-in Inline Editor (Ctrl-e) & External $EDITOR (e) Tests
// ============================================================================

#[test]
fn test_inline_editor_cyrillic_undo_save_and_viewer_sync() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let json_path = tmp.path().join("settings.json");
    std::fs::write(&json_path, "{\n  \"name\": \"old\"\n}\n").expect("write");

    let tab = DocumentTab::from_file(json_path.clone(), None, Picker::halfblocks(), false)
        .expect("open json");
    let mut app = App::new(vec![tab], ThemeName::CatppuccinMocha, false);
    let mut terminal = Terminal::new(TestBackend::new(100, 26)).expect("backend");

    // Enter inline editor via Ctrl-e
    app.handle_key(ctrl('e'));
    assert!(app.active_tab().expect("tab").is_editing());
    terminal.draw(|f| app.render(f)).expect("render editor");
    assert!(buf_str(&terminal).contains("EDIT"));

    // Move to line 2, end of line, type Cyrillic + undo
    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::End));
    // Delete `"old"` -> replace with `"Привет"`
    for _ in 0..5 {
        app.handle_key(key(KeyCode::Backspace));
    }
    for ch in "\"Привет\"".chars() {
        app.handle_key(key(KeyCode::Char(ch)));
    }
    assert!(app.active_tab().expect("tab").is_dirty());

    // Test duplicate line (Ctrl-d) then undo (Ctrl-z)
    app.handle_key(ctrl('d'));
    app.handle_key(ctrl('z'));

    // First Esc with unsaved changes should prompt instead of discarding!
    app.handle_key(key(KeyCode::Esc));
    assert!(app.active_tab().expect("tab").is_editing());
    terminal
        .draw(|f| app.render(f))
        .expect("render discard prompt");
    assert!(buf_str(&terminal).contains("UNSAVED CHANGES"));

    // Save & Exit with Ctrl-x -> writes to disk AND updates JSON TreeViewer!
    app.handle_key(ctrl('x'));
    assert!(!app.active_tab().expect("tab").is_editing());

    let saved = std::fs::read_to_string(&json_path).expect("read saved");
    assert!(
        saved.contains("Привет"),
        "expected saved file to contain Привет, got: {saved}"
    );

    terminal
        .draw(|f| app.render(f))
        .expect("render updated json tree");
    assert!(buf_str(&terminal).contains("Привет"));
}

#[test]
fn test_inline_editor_discard_and_external_editor_request_and_tiny_sizes() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let md_path = tmp.path().join("note.md");
    std::fs::write(&md_path, "# Original\n\nLine 2\nLine 3\n").expect("write");

    let tab = DocumentTab::from_file(md_path.clone(), None, Picker::halfblocks(), false)
        .expect("open md");
    let mut app = App::new(vec![tab], ThemeName::Kitty, false);

    // Move down and press 'e' -> queues external $EDITOR request with exact line
    app.handle_key(key(KeyCode::Char('e')));
    let req = app
        .pending_external_edit
        .take()
        .expect("external edit request");
    assert_eq!(req.path, md_path);
    assert_eq!(req.line, 1);

    // Simulate external editor saving new content
    std::fs::write(&md_path, "# Edited In Nvim\n\nUpdated!\n").expect("write external");
    app.finish_external_edit(req.tab_idx, None);
    assert!(
        app.current_toast()
            .is_some_and(|t| t.contains("edited & reloaded"))
    );

    // Enter inline editor, make an edit, press Esc twice -> discards without changing file
    app.handle_key(ctrl('e'));
    app.handle_key(key(KeyCode::Char('X')));
    app.handle_key(key(KeyCode::Esc));
    app.handle_key(key(KeyCode::Esc));
    assert!(!app.active_tab().expect("tab").is_editing());
    assert!(
        std::fs::read_to_string(&md_path)
            .expect("read")
            .starts_with("# Edited In Nvim")
    );

    // Tiny sizes never panic in inline editor or image viewer
    app.handle_key(ctrl('e'));
    for (w, h) in [(1, 1), (8, 3), (20, 6)] {
        let mut t = Terminal::new(TestBackend::new(w, h)).expect("tiny");
        t.draw(|f| app.render(f)).expect("tiny editor render");
    }
}
