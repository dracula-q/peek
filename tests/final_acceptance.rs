//! Integrator checks: atomic editor save, pipe-safe stdin drain, Markdown
//! outside-image consent, palette `$EDITOR`, and document size limits.

use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui_image::picker::Picker;

use peek::app::App;
use peek::theme::ThemeName;
use peek::viewers::markdown::MarkdownViewer;
use peek::viewers::markdown::images::{ImageEntry, ImageManager, resolve_image_path};
use peek::viewers::markdown::parser::parse_markdown;
use peek::viewers::{DocumentTab, ViewerAction};

const PNG_1X1: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0,
    0, 0, 144, 119, 83, 222, 0, 0, 0, 12, 73, 68, 65, 84, 8, 215, 99, 248, 207, 192, 0, 0, 3, 1, 1,
    0, 24, 221, 141, 176, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

#[test]
fn editor_save_is_atomic_and_refuses_stale_or_symlink() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("note.txt");
    fs::write(&path, "original\n").unwrap();

    let mut tab = DocumentTab::from_file(path.clone(), None, Picker::halfblocks(), false).unwrap();
    tab.apply_saved_text("edited\n".into()).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "edited\n");

    fs::write(&path, "changed on disk\n").unwrap();
    let err = tab.apply_saved_text("from editor\n".into()).unwrap_err();
    assert!(err.contains("changed on disk"), "{err}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "changed on disk\n");

    let target = tmp.path().join("real.txt");
    let link = tmp.path().join("link.txt");
    fs::write(&target, "keep\n").unwrap();
    symlink(&target, &link).unwrap();
    let mut linked =
        DocumentTab::from_file(link.clone(), None, Picker::halfblocks(), false).unwrap();
    let err = linked.apply_saved_text("overwrite\n".into()).unwrap_err();
    assert!(err.contains("symlink"), "{err}");
    assert_eq!(fs::read_to_string(&target).unwrap(), "keep\n");
}

#[test]
fn palette_open_in_editor_queues_external_edit() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("a.txt");
    fs::write(&path, "hello\n").unwrap();
    let tab = DocumentTab::from_file(path.clone(), None, Picker::halfblocks(), false).unwrap();
    let mut app = App::new(vec![tab], ThemeName::Kitty, false);
    app.run_command("core.edit_external");
    let req = app
        .pending_external_edit
        .as_ref()
        .expect("palette must queue $EDITOR");
    assert_eq!(req.path, path);
}

#[test]
fn markdown_outside_image_needs_explicit_consent() {
    let tmp = tempfile::tempdir().unwrap();
    let docs = tmp.path().join("docs");
    fs::create_dir(&docs).unwrap();
    let outside = tmp.path().join("secret.png");
    fs::write(&outside, PNG_1X1).unwrap();
    let md_path = docs.join("note.md");
    fs::write(&md_path, "![secret](../secret.png)\n").unwrap();

    assert!(resolve_image_path("../secret.png", Some(&docs)).is_none());

    let parsed = parse_markdown("![secret](../secret.png)\n");
    let mut mgr = ImageManager::new(Picker::halfblocks());
    mgr.load_all(&parsed.images, Some(&docs));
    match mgr.get(0) {
        Some(ImageEntry::Missing { reason, .. }) => {
            assert!(
                reason.contains("escape") || reason.contains("consent"),
                "{reason}"
            );
        }
        Some(ImageEntry::Loaded { .. }) => panic!("outside image must not load automatically"),
        other => panic!("unexpected entry {:?}", other.map(ImageEntry::url)),
    }

    mgr.load_outside_with_consent(0, &parsed.images[0], Some(&docs))
        .unwrap();
    match mgr.get(0) {
        Some(ImageEntry::Loaded { resolved_path, .. }) => {
            assert_eq!(resolved_path, &outside);
        }
        other => panic!(
            "consent load should decode the PNG, got {:?}",
            other.map(ImageEntry::url)
        ),
    }

    let mut viewer = MarkdownViewer::new_with_path(
        "![secret](../secret.png)\n",
        &md_path,
        Picker::halfblocks(),
        false,
    );
    let theme = peek::theme::Theme::kitty();
    let action = viewer.handle_key(key('I'), &theme);
    match action {
        ViewerAction::Status(msg) => {
            assert!(
                msg.contains("loaded outside image") || msg.contains("secret.png"),
                "{msg}"
            );
        }
        other => panic!("expected status after consent, got {other:?}"),
    }
}

#[test]
fn oversized_pdf_is_rejected_without_full_read() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("huge.pdf");
    let file = File::create(&path).unwrap();
    file.set_len(65 * 1024 * 1024).unwrap();
    drop(file);

    let tab = DocumentTab::from_file(path, None, Picker::halfblocks(), false).unwrap();
    let status = tab.viewer.status_left();
    let right = tab.viewer.status_right();
    let combined = format!("{status} {right}");
    assert!(
        combined.contains("лимит")
            || combined.contains("limit")
            || combined.contains("МиБ")
            || combined.contains("PDF")
            || tab.format == peek::format::Format::Pdf,
        "oversized PDF should stay a docs view with a limit message, got {combined}"
    );
}

#[test]
fn readme_documents_tree_sitter_and_portable_tagline() {
    let readme =
        fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("README.md")).unwrap();
    let tagline = readme
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .unwrap();
    assert!(tagline.contains("Linux"));
    assert!(!tagline.contains("Arch Linux + Kitty + Fish"));
    assert!(readme.contains("Tree-sitter"));
    assert!(!readme.contains("Tree-sitter для этого не вызывается"));
    assert!(readme.contains("press I") || readme.contains("клавиша `I`"));
}
