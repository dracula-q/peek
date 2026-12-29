use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use ratatui_image::picker::Picker;

use peek::theme::Theme;
use peek::viewers::ViewerAction;
use peek::viewers::markdown::checkbox::{safe_write_if_unchanged, toggle_task_in_source};
use peek::viewers::markdown::export::{
    export_html_document, export_pdf_from_html, pdf_export_candidates, write_export_file,
};
use peek::viewers::markdown::frontmatter::split_frontmatter;
use peek::viewers::markdown::images::{ImageEntry, ImageManager, resolve_image_path};
use peek::viewers::markdown::layout::{build_layout, wrap_inline_spans_ex};
use peek::viewers::markdown::links::{
    HitKind, ResolvedLink, hit_test_line, open_http_url, resolve_link, slugify_heading,
};
use peek::viewers::markdown::mermaid::render_mermaid_unicode;
use peek::viewers::markdown::parser::parse_markdown;
use peek::viewers::markdown::preview::MarkdownPreview;
use peek::viewers::markdown::safety::{
    confine_document_path, sanitize_latex_for_render, sanitize_mermaid_for_render,
};
use peek::viewers::markdown::{MarkdownViewer, MdPendingNav};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn alt(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::ALT)
}

fn click(column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

fn examples_role() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/role-md")
}

fn draw(viewer: &mut MarkdownViewer, w: u16, h: u16) -> String {
    let theme = Theme::kitty();
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .unwrap();
    let buf = terminal.backend().buffer();
    let mut s = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            s.push_str(buf[(x, y)].symbol());
        }
        s.push('\n');
    }
    s
}

#[test]
fn parse_frontmatter_footnotes_tasks_and_slugs() {
    let md = "---\ntitle: Demo\n---\n# Hello World\n\nSee note[^a] and [rel](other.md).\n\n- [ ] todo\n- [x] done\n\n[^a]: Footnote body.\n";
    let (fm, body, off) = split_frontmatter(md);
    assert!(fm.is_some());
    assert!(body.starts_with("# Hello"));
    assert!(off > 0);

    let parsed = parse_markdown(md);
    assert_eq!(
        parsed
            .frontmatter
            .as_ref()
            .unwrap()
            .raw
            .contains("title: Demo"),
        true
    );
    assert_eq!(parsed.toc[0].slug, "hello-world");
    assert_eq!(parsed.footnotes.len(), 1);
    assert_eq!(parsed.footnotes[0].label, "a");
    assert!(parsed.footnotes[0].text.contains("Footnote body"));
    assert_eq!(parsed.tasks.len(), 2);
    assert!(!parsed.tasks[0].checked);
    assert!(parsed.tasks[1].checked);
    assert_eq!(slugify_heading("Hello World"), "hello-world");
}

#[test]
fn wrap_keeps_multiple_links_unicode_and_breaks() {
    let md =
        "See [альфа](a.md) and [beta](b.md) plus a verylonglinktext that wraps [gamma](c.md).\n";
    let parsed = parse_markdown(md);
    let spans = match &parsed.blocks[0] {
        peek::viewers::markdown::parser::MdBlock::Paragraph { spans } => spans.clone(),
        other => panic!("expected paragraph, got {other:?}"),
    };
    let theme = Theme::kitty();
    let wrapped = wrap_inline_spans_ex(&spans, 18, theme.base_style(), &theme);
    assert!(wrapped.len() >= 2, "expected wrap across lines");
    let mut urls = Vec::new();
    for line in &wrapped {
        for hit in &line.hits {
            if let HitKind::Link(url) = &hit.kind {
                urls.push(url.clone());
                assert!(hit.col_end > hit.col_start);
            }
        }
    }
    assert!(urls.iter().any(|u| u == "a.md"));
    assert!(urls.iter().any(|u| u == "b.md"));
    assert!(urls.iter().any(|u| u == "c.md"));
}

#[test]
fn layout_hit_test_distinguishes_two_links_on_one_line() {
    let md = "Go [one](one.md) or [two](two.md).\n";
    let parsed = parse_markdown(md);
    let mgr = peek::viewers::markdown::images::ImageManager::new(Picker::halfblocks());
    let layout = build_layout(&parsed, &mgr, 80, true, &Theme::kitty());
    let line = layout
        .lines
        .iter()
        .find(|l| l.plain.contains("one") && l.plain.contains("two"))
        .expect("both links on one visual line");
    let one = line
        .hits
        .iter()
        .find(|h| matches!(&h.kind, HitKind::Link(u) if u == "one.md"))
        .expect("one.md hit");
    let two = line
        .hits
        .iter()
        .find(|h| matches!(&h.kind, HitKind::Link(u) if u == "two.md"))
        .expect("two.md hit");
    assert!(one.col_end <= two.col_start || two.col_end <= one.col_start);
    assert!(matches!(
        hit_test_line(&line.hits, one.col_start).map(|h| &h.kind),
        Some(HitKind::Link(u)) if u == "one.md"
    ));
    assert!(matches!(
        hit_test_line(&line.hits, two.col_start).map(|h| &h.kind),
        Some(HitKind::Link(u)) if u == "two.md"
    ));
}

#[test]
fn resolve_relative_anchor_http_and_blocked_schemes() {
    let base = PathBuf::from("/docs/guide");
    match resolve_link("other.md#install", Some(&base), None) {
        ResolvedLink::Local { path, anchor } => {
            assert_eq!(path, base.join("other.md"));
            assert_eq!(anchor.as_deref(), Some("install"));
        }
        other => panic!("{other:?}"),
    }
    match resolve_link("#hello-world", Some(&base), None) {
        ResolvedLink::Anchor { name } => assert_eq!(name, "hello-world"),
        other => panic!("{other:?}"),
    }
    match resolve_link("https://example.com/a", Some(&base), None) {
        ResolvedLink::Http { url } => assert_eq!(url, "https://example.com/a"),
        other => panic!("{other:?}"),
    }
    match resolve_link("javascript:alert(1)", Some(&base), None) {
        ResolvedLink::Rejected { .. } => {}
        other => panic!("{other:?}"),
    }
    match resolve_link("../up.md", Some(&base), None) {
        ResolvedLink::Local { path, .. } => assert_eq!(path, base.join("../up.md")),
        other => panic!("{other:?}"),
    }
}

#[test]
fn click_second_link_sets_pending_and_status() {
    let md = "Go [one](one.md) or [two](https://example.com/two).\n";
    let mut viewer = MarkdownViewer::new(md, None, Picker::halfblocks(), true);
    viewer.set_host_handles_nav(true);
    let _ = draw(&mut viewer, 80, 12);
    let theme = Theme::kitty();
    let layout_line = {
        // Re-render already built layout; click near the second link by scanning hits via a second layout.
        let parsed = parse_markdown(md);
        let mgr = peek::viewers::markdown::images::ImageManager::new(Picker::halfblocks());
        let layout = build_layout(&parsed, &mgr, 80, true, &theme);
        layout
            .lines
            .iter()
            .enumerate()
            .find_map(|(i, l)| {
                l.hits.iter().find_map(|h| match &h.kind {
                    HitKind::Link(u) if u.starts_with("https://") => Some((i, h.col_start as u16)),
                    _ => None,
                })
            })
            .expect("https hit")
    };
    let action = viewer.handle_mouse(
        click(layout_line.1, layout_line.0 as u16),
        Rect::new(0, 0, 80, 12),
    );
    match action {
        ViewerAction::OpenUrl(url) => assert_eq!(url, "https://example.com/two"),
        other => panic!("expected OpenUrl, got {other:?}"),
    }
    match viewer.take_pending_nav() {
        Some(MdPendingNav::OpenUrl { url }) => assert_eq!(url, "https://example.com/two"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn relative_file_opens_and_history_returns() {
    let dir = examples_role();
    let start = std::fs::read_to_string(dir.join("links.md")).unwrap();
    let mut viewer =
        MarkdownViewer::new_with_path(&start, &dir.join("links.md"), Picker::halfblocks(), true);
    viewer.set_host_handles_nav(false);
    let _ = draw(&mut viewer, 90, 16);
    let parsed = parse_markdown(&start);
    let mgr = peek::viewers::markdown::images::ImageManager::new(Picker::halfblocks());
    let layout = build_layout(&parsed, &mgr, 90, true, &Theme::kitty());
    let hit = layout.lines.iter().enumerate().find_map(|(i, l)| {
        l.hits.iter().find_map(|h| match &h.kind {
            HitKind::Link(u) if u.contains("other.md") => Some((i as u16, h.col_start as u16)),
            _ => None,
        })
    });
    let (row, col) = hit.expect("relative link");
    let _ = viewer.handle_mouse(click(col, row), Rect::new(0, 0, 90, 16));
    assert!(viewer.source().contains("Other document"));
    let _ = viewer.handle_key(alt(KeyCode::Left), &Theme::kitty());
    assert!(viewer.source().contains("Links fixture"));
    let _ = viewer.handle_key(alt(KeyCode::Right), &Theme::kitty());
    assert!(viewer.source().contains("Other document"));
}

#[test]
fn anchor_jump_and_footnote_popup() {
    let md = "# Top\n\nIntro [^n]\n\n## Target Section\n\nBody\n\n[^n]: Hidden note text.\n";
    let mut viewer = MarkdownViewer::new(md, None, Picker::halfblocks(), true);
    let _ = draw(&mut viewer, 80, 16);
    assert!(viewer.goto_anchor("target-section"));
    let _ = draw(&mut viewer, 80, 16);
    let _ = viewer.handle_key(key(KeyCode::Char('f')), &Theme::kitty());
    assert!(viewer.is_capturing_input());
    let rendered = draw(&mut viewer, 80, 16);
    assert!(rendered.contains("Hidden note text") || rendered.contains("Footnote"));
}

#[test]
fn anchor_jump_before_first_draw_leaves_document_head() {
    let mut md = String::from("# Top marker HEAD_MARKER\n\n");
    for i in 1..=40 {
        md.push_str(&format!("filler {i:02}\n\n"));
    }
    md.push_str("## Target Section\n\nANCHOR_BODY_MARKER\n");
    let mut viewer = MarkdownViewer::new(&md, None, Picker::halfblocks(), true);
    assert!(viewer.goto_anchor("target-section"));
    let rendered = draw(&mut viewer, 80, 16);
    assert!(
        rendered.contains("ANCHOR_BODY_MARKER") || rendered.contains("Target Section"),
        "{rendered}"
    );
    assert!(
        !rendered.contains("HEAD_MARKER"),
        "anchor jump must leave the document head:\n{rendered}"
    );
}

#[test]
fn checkbox_toggle_saves_atomically_and_refuses_stale_write() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("tasks.md");
    std::fs::write(&path, "- [ ] alpha\n- [x] beta\n").unwrap();
    let content = std::fs::read_to_string(&path).unwrap();
    let mut viewer = MarkdownViewer::new_with_path(&content, &path, Picker::halfblocks(), true);
    let _ = draw(&mut viewer, 60, 10);
    let action = viewer.handle_key(key(KeyCode::Char(' ')), &Theme::kitty());
    match action {
        ViewerAction::Status(msg) => assert!(msg.contains("saved") || msg.contains("checkbox")),
        other => panic!("{other:?}"),
    }
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.contains("- [x] alpha"), "saved={saved}");

    let err = safe_write_if_unchanged(&path, "stale", "- [ ] alpha\n").unwrap_err();
    assert!(err.contains("changed on disk"));
}

#[test]
fn raw_preview_fold_frontmatter_and_html_export() {
    let md = "---\ntitle: X\n---\n# One\n\nSecret body\n\n## Two\n\nVisible\n";
    let mut viewer = MarkdownViewer::new(md, None, Picker::halfblocks(), true);
    let rendered = draw(&mut viewer, 80, 20);
    assert!(rendered.contains("YAML frontmatter"));
    let _ = viewer.handle_key(key(KeyCode::Char('F')), &Theme::kitty());
    let collapsed = draw(&mut viewer, 80, 20);
    assert!(!collapsed.contains("title: X") || collapsed.contains("YAML frontmatter"));

    let _ = viewer.handle_key(key(KeyCode::Char('z')), &Theme::kitty());
    let folded = draw(&mut viewer, 80, 20);
    assert!(!folded.contains("Secret body"));

    let _ = viewer.handle_key(key(KeyCode::Char('r')), &Theme::kitty());
    assert!(viewer.raw_mode());
    let raw = draw(&mut viewer, 80, 20);
    assert!(raw.contains("# One") || raw.contains("title: X"));

    let html = export_html_document(viewer.parsed(), "demo");
    assert!(html.contains("<h1"));
    assert!(html.contains("YAML frontmatter"));
}

#[test]
fn mermaid_and_latex_fallback_without_tools_still_renders() {
    let md = "# D\n\n```mermaid\ngraph TD; A-->B;\n```\n\n$$\na^2+b^2=c^2\n$$\n";
    let parsed = parse_markdown(md);
    assert!(parsed.diagrams.len() >= 1);
    let mut viewer = MarkdownViewer::new(md, None, Picker::halfblocks(), true);
    let rendered = draw(&mut viewer, 80, 24);
    assert!(
        rendered.contains("mermaid") || rendered.contains("latex") || rendered.contains("graph"),
        "{rendered}"
    );
}

#[test]
fn preview_widget_updates_from_editor_text() {
    let mut preview = MarkdownPreview::new("# Draft\n\nHello", None, Picker::halfblocks());
    preview.set_content("# Draft\n\nUpdated preview text", None);
    let theme = Theme::kitty();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    terminal
        .draw(|f| preview.render(f, f.area(), &theme))
        .unwrap();
    let buf = terminal.backend().buffer();
    let mut s = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            s.push_str(buf[(x, y)].symbol());
        }
    }
    assert!(s.contains("Updated preview text") || s.contains("Draft"));
}

#[test]
fn copy_button_hit_returns_copy_action() {
    let md = "```rust\nfn demo() {}\n```\n";
    let mut viewer = MarkdownViewer::new(md, None, Picker::halfblocks(), true);
    let _ = draw(&mut viewer, 80, 12);
    let parsed = parse_markdown(md);
    let mgr = peek::viewers::markdown::images::ImageManager::new(Picker::halfblocks());
    let layout = build_layout(&parsed, &mgr, 80, true, &Theme::kitty());
    let hit = layout.lines.iter().enumerate().find_map(|(i, l)| {
        l.hits.iter().find_map(|h| match h.kind {
            HitKind::CopyCode { .. } => Some((i as u16, h.col_start as u16)),
            _ => None,
        })
    });
    let (row, col) = hit.expect("copy button");
    match viewer.handle_mouse(click(col, row), Rect::new(0, 0, 80, 12)) {
        ViewerAction::Copy { text, .. } => assert!(text.contains("fn demo")),
        other => panic!("{other:?}"),
    }
}

#[test]
fn toggle_task_source_roundtrip() {
    let src = "- [ ] item\n";
    let parsed = parse_markdown(src);
    let next = toggle_task_in_source(src, &parsed.tasks[0]).unwrap();
    assert!(next.contains("[x]"));
}

#[test]
fn host_mode_relative_link_returns_open_request() {
    let dir = examples_role();
    let start = std::fs::read_to_string(dir.join("links.md")).unwrap();
    let mut viewer =
        MarkdownViewer::new_with_path(&start, &dir.join("links.md"), Picker::halfblocks(), true);
    let _ = draw(&mut viewer, 90, 16);
    let parsed = parse_markdown(&start);
    let mgr = peek::viewers::markdown::images::ImageManager::new(Picker::halfblocks());
    let layout = build_layout(&parsed, &mgr, 90, true, &Theme::kitty());
    let hit = layout.lines.iter().enumerate().find_map(|(i, l)| {
        l.hits.iter().find_map(|h| match &h.kind {
            HitKind::Link(u) if u.contains("other.md") => Some((i as u16, h.col_start as u16)),
            _ => None,
        })
    });
    let (row, col) = hit.expect("relative link");
    match viewer.handle_mouse(click(col, row), Rect::new(0, 0, 90, 16)) {
        ViewerAction::Open(req) => {
            assert!(req.new_tab);
            assert_eq!(req.anchor.as_deref(), Some("install"));
            match req.source {
                peek::open::DocSource::Path(p) => assert!(p.ends_with("other.md")),
                other => panic!("{other:?}"),
            }
        }
        other => panic!("expected Open, got {other:?}"),
    }
}

#[test]
fn html_export_key_writes_sidecar_file() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("note.md");
    std::fs::write(&path, "# Title\n\nBody\n").unwrap();
    let content = std::fs::read_to_string(&path).unwrap();
    let mut viewer = MarkdownViewer::new_with_path(&content, &path, Picker::halfblocks(), true);
    match viewer.handle_key(key(KeyCode::Char('x')), &Theme::kitty()) {
        ViewerAction::Status(msg) => assert!(msg.contains("HTML exported")),
        other => panic!("{other:?}"),
    }
    let html = std::fs::read_to_string(tmp.path().join("note.md.peek.html")).unwrap();
    assert!(html.contains("<h1"));
    assert!(html.contains("Title"));
}

fn click_hit(md: &str, url_pred: impl Fn(&str) -> bool, width: u16) -> (u16, u16) {
    let parsed = parse_markdown(md);
    let mgr = ImageManager::new(Picker::halfblocks());
    let layout = build_layout(&parsed, &mgr, width as usize, true, &Theme::kitty());
    layout
        .lines
        .iter()
        .enumerate()
        .find_map(|(i, l)| {
            l.hits.iter().find_map(|h| match &h.kind {
                HitKind::Link(u) if url_pred(u) => Some((i as u16, h.col_start as u16)),
                _ => None,
            })
        })
        .expect("link hit")
}

#[test]
fn click_first_and_second_link_on_one_line() {
    let md = "Go [one](one.md) or [two](two.md).\n";
    let mut viewer = MarkdownViewer::new(md, None, Picker::halfblocks(), true);
    viewer.set_host_handles_nav(true);
    let _ = draw(&mut viewer, 80, 12);

    let (row, col) = click_hit(md, |u| u == "one.md", 80);
    match viewer.handle_mouse(click(col, row), Rect::new(0, 0, 80, 12)) {
        ViewerAction::Open(req) => match req.source {
            peek::open::DocSource::Path(p) => assert!(p.ends_with("one.md")),
            other => panic!("{other:?}"),
        },
        other => panic!("expected Open one.md, got {other:?}"),
    }

    let (row, col) = click_hit(md, |u| u == "two.md", 80);
    match viewer.handle_mouse(click(col, row), Rect::new(0, 0, 80, 12)) {
        ViewerAction::Open(req) => match req.source {
            peek::open::DocSource::Path(p) => assert!(p.ends_with("two.md")),
            other => panic!("{other:?}"),
        },
        other => panic!("expected Open two.md, got {other:?}"),
    }
}

#[test]
fn click_unicode_links_and_wrapped_targets() {
    let md = "See [альфа](alpha.md) and [бета](beta.md) plus padding so the line wraps [гамма](gamma.md).\n";
    let parsed = parse_markdown(md);
    let spans = match &parsed.blocks[0] {
        peek::viewers::markdown::parser::MdBlock::Paragraph { spans } => spans.clone(),
        other => panic!("expected paragraph, got {other:?}"),
    };
    let wrapped = wrap_inline_spans_ex(&spans, 18, Theme::kitty().base_style(), &Theme::kitty());
    assert!(wrapped.len() >= 2);
    let mut seen = Vec::new();
    for line in &wrapped {
        for hit in &line.hits {
            if let HitKind::Link(url) = &hit.kind {
                seen.push(url.clone());
                assert!(hit.col_end > hit.col_start);
            }
        }
    }
    assert!(seen.iter().any(|u| u == "alpha.md"));
    assert!(seen.iter().any(|u| u == "beta.md"));
    assert!(seen.iter().any(|u| u == "gamma.md"));

    let mut viewer = MarkdownViewer::new(md, None, Picker::halfblocks(), true);
    let _ = draw(&mut viewer, 80, 12);
    let (row, col) = click_hit(md, |u| u == "beta.md", 80);
    match viewer.handle_mouse(click(col, row), Rect::new(0, 0, 80, 12)) {
        ViewerAction::Open(req) => match req.source {
            peek::open::DocSource::Path(p) => assert!(p.ends_with("beta.md")),
            other => panic!("{other:?}"),
        },
        other => panic!("expected Open beta.md, got {other:?}"),
    }
}

#[test]
fn click_anchor_jumps_inside_document() {
    let md = "Jump to [section](#target-section).\n\n## Target Section\n\nAnchored body.\n";
    let mut viewer = MarkdownViewer::new(md, None, Picker::halfblocks(), true);
    let _ = draw(&mut viewer, 80, 16);
    let (row, col) = click_hit(md, |u| u == "#target-section", 80);
    match viewer.handle_mouse(click(col, row), Rect::new(0, 0, 80, 16)) {
        ViewerAction::Status(msg) => assert!(msg.contains("target-section"), "{msg}"),
        other => panic!("expected anchor status, got {other:?}"),
    }
    assert!(viewer.goto_anchor("якорь") || viewer.goto_anchor("target-section"));
}

#[test]
fn unicode_anchor_in_other_document_resolves() {
    let dir = examples_role();
    match resolve_link("other.md#якорь", Some(&dir), None) {
        ResolvedLink::Local { path, anchor } => {
            assert_eq!(path, dir.join("other.md"));
            assert_eq!(anchor.as_deref(), Some("якорь"));
        }
        other => panic!("{other:?}"),
    }
    let other = std::fs::read_to_string(dir.join("other.md")).unwrap();
    let mut viewer = MarkdownViewer::new(&other, Some(&dir), Picker::halfblocks(), true);
    assert!(viewer.goto_anchor("якорь"));
}

#[test]
fn latex_and_mermaid_refuse_external_and_file_commands() {
    assert!(sanitize_latex_for_render(r"\input{/etc/passwd}").is_err());
    assert!(sanitize_latex_for_render(r"\includegraphics{/etc/passwd}").is_err());
    assert!(sanitize_latex_for_render(r"\write18{id}").is_err());
    assert!(sanitize_latex_for_render(r"\documentclass{article}").is_err());
    assert!(sanitize_latex_for_render(r"a^2+b^2=c^2").is_ok());
    assert!(sanitize_latex_for_render(r"\frac{1}{2}").is_ok());

    assert!(sanitize_mermaid_for_render("graph TD; A-->B;").is_ok());
    assert!(sanitize_mermaid_for_render("flowchart LR; A-->B;").is_ok());
    assert!(sanitize_mermaid_for_render("graph TD; A-->B;\nclick A https://evil.example").is_err());
    assert!(
        sanitize_mermaid_for_render("%%{init: {'securityLevel':'loose'}}%%\ngraph TD; A-->B;")
            .is_err()
    );
}

#[test]
fn html_export_blocks_remote_fetch_and_live_image_src() {
    let md = "![r](https://evil.example/x.png)\n\n![l](/etc/passwd)\n\n[x](javascript:alert(1))\n\n[ok](https://example.com)\n";
    let parsed = parse_markdown(md);
    let html = export_html_document(&parsed, "demo");
    assert!(html.contains("Content-Security-Policy"));
    assert!(html.contains("remote image not fetched"));
    assert!(!html.contains("<img "));
    assert!(!html.contains("src=\"https://"));
    assert!(!html.contains("src=\"/etc/passwd\""));
    assert!(!html.contains("javascript:"));
    assert!(html.contains("href=\"#\""));
    assert!(html.contains("href=\"https://example.com\""));
}

fn markdown_runtime_sources() -> [(&'static str, &'static str); 12] {
    [
        (
            "checkbox.rs",
            include_str!("../src/viewers/markdown/checkbox.rs"),
        ),
        (
            "diagrams.rs",
            include_str!("../src/viewers/markdown/diagrams.rs"),
        ),
        (
            "export.rs",
            include_str!("../src/viewers/markdown/export.rs"),
        ),
        (
            "frontmatter.rs",
            include_str!("../src/viewers/markdown/frontmatter.rs"),
        ),
        (
            "images.rs",
            include_str!("../src/viewers/markdown/images.rs"),
        ),
        (
            "layout.rs",
            include_str!("../src/viewers/markdown/layout.rs"),
        ),
        ("links.rs", include_str!("../src/viewers/markdown/links.rs")),
        (
            "mermaid.rs",
            include_str!("../src/viewers/markdown/mermaid.rs"),
        ),
        ("mod.rs", include_str!("../src/viewers/markdown/mod.rs")),
        (
            "parser.rs",
            include_str!("../src/viewers/markdown/parser.rs"),
        ),
        (
            "preview.rs",
            include_str!("../src/viewers/markdown/preview.rs"),
        ),
        (
            "safety.rs",
            include_str!("../src/viewers/markdown/safety.rs"),
        ),
    ]
}

fn assert_no_browser_or_mmdc_launch(src: &str, label: &str) {
    let lower = src.to_ascii_lowercase();
    for needle in [
        "mmdc",
        "puppeteer",
        "chromium",
        "google-chrome",
        "chromium-browser",
        "wkhtmltopdf",
        "chrome",
        "headless",
        "--print-to-pdf",
        "find_bin(\"mmdc\")",
        "command::new(\"mmdc\")",
    ] {
        assert!(!lower.contains(needle), "{label} still mentions {needle}");
    }
}

#[test]
fn markdown_sources_never_invoke_mmdc_or_browser_engines() {
    for (name, src) in markdown_runtime_sources() {
        assert_no_browser_or_mmdc_launch(src, name);
    }
    let candidates = pdf_export_candidates();
    assert_eq!(candidates, &["pandoc", "weasyprint"]);
    for name in candidates {
        let lower = name.to_ascii_lowercase();
        assert!(!lower.contains("chrom"));
        assert!(!lower.contains("wkhtml"));
        assert_ne!(lower, "chrome");
        assert_ne!(lower, "mmdc");
        assert_ne!(lower, "puppeteer");
    }
}

#[test]
fn ordinary_markdown_read_does_not_render_or_spawn_diagrams() {
    let md = "# D\n\n```mermaid\ngraph TD; A-->B;\n```\n\n$$\na^2+b^2=c^2\n$$\n";
    let mut viewer = MarkdownViewer::new(md, None, Picker::halfblocks(), true);
    let rendered = draw(&mut viewer, 80, 24);
    viewer.tick();
    let after_tick = draw(&mut viewer, 80, 24);
    let _ = viewer.handle_key(key(KeyCode::Char('j')), &Theme::kitty());
    let after_scroll = draw(&mut viewer, 80, 24);
    assert!(viewer.diagram_is_idle(0), "mermaid must stay idle on open");
    assert!(viewer.diagram_is_idle(1), "latex must stay idle on open");
    assert!(
        rendered.contains("A-->B") || rendered.contains("graph TD"),
        "{rendered}"
    );
    assert!(
        after_tick.contains("A-->B") || after_tick.contains("graph TD"),
        "{after_tick}"
    );
    assert!(
        after_scroll.contains("A-->B") || after_scroll.contains("graph TD"),
        "{after_scroll}"
    );
    assert!(
        after_tick.contains("a^2+b^2=c^2") || after_tick.contains("latex"),
        "{after_tick}"
    );
    assert!(
        !after_tick.contains('┌') && !after_tick.contains('▼'),
        "unicode render must wait for explicit action: {after_tick}"
    );

    let mut preview = MarkdownPreview::new(md, None, Picker::halfblocks());
    let theme = Theme::kitty();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|f| preview.render(f, f.area(), &theme))
        .unwrap();
    preview.viewer_mut().tick();
    assert!(
        preview.viewer().diagram_is_idle(0),
        "preview must not render mermaid on open"
    );
    assert!(
        preview.viewer().diagram_is_idle(1),
        "preview must not render latex on open"
    );
}

#[test]
fn explicit_d_renders_flowchart_unicode_without_external_tools() {
    let md = "```mermaid\ngraph TD;\n  A[Start] --> B[Stop];\n```\n";
    let mut viewer = MarkdownViewer::new(md, None, Picker::halfblocks(), true);
    let before = draw(&mut viewer, 80, 20);
    assert!(before.contains("A[Start]") || before.contains("Start"));
    assert!(viewer.diagram_is_idle(0));
    match viewer.handle_key(key(KeyCode::Char('d')), &Theme::kitty()) {
        ViewerAction::Status(msg) => assert!(msg.contains("rendered"), "{msg}"),
        other => panic!("{other:?}"),
    }
    let rendered = draw(&mut viewer, 80, 20);
    assert!(!viewer.diagram_is_idle(0));
    assert!(rendered.contains("Start"), "{rendered}");
    assert!(rendered.contains("Stop"), "{rendered}");
    assert!(
        rendered.contains('┌') || rendered.contains('│') || rendered.contains('▼'),
        "{rendered}"
    );
}

#[test]
fn mermaid_unicode_flowchart_and_sequence_and_fallback() {
    let flow = render_mermaid_unicode("graph LR\nA[Begin] --> B[End]\n").unwrap();
    let flow_text = flow.join("\n");
    assert!(flow_text.contains("Begin"), "{flow_text}");
    assert!(flow_text.contains("End"), "{flow_text}");
    assert!(
        flow_text.contains('►') || flow_text.contains('▶') || flow_text.contains('─'),
        "{flow_text}"
    );

    let seq =
        render_mermaid_unicode("sequenceDiagram\nAlice->>Bob: Hello\nBob-->>Alice: Hi\n").unwrap();
    let seq_text = seq.join("\n");
    assert!(seq_text.contains("Alice"), "{seq_text}");
    assert!(seq_text.contains("Bob"), "{seq_text}");
    assert!(seq_text.contains("Hello"), "{seq_text}");
    assert!(seq_text.contains("Hi"), "{seq_text}");

    let err = render_mermaid_unicode("pie title Pets\n\"Dogs\": 1\n").unwrap_err();
    assert!(
        err.contains("unsupported") || err.contains("source"),
        "{err}"
    );
}

#[test]
fn unsupported_mermaid_keeps_source_after_explicit_render() {
    let md = "```mermaid\npie title Pets\n  \"Dogs\" : 386\n```\n";
    let mut viewer = MarkdownViewer::new(md, None, Picker::halfblocks(), true);
    let _ = draw(&mut viewer, 80, 16);
    let action = viewer.handle_key(key(KeyCode::Char('d')), &Theme::kitty());
    match action {
        ViewerAction::Status(msg) => {
            assert!(
                msg.contains("unsupported") || msg.contains("source") || msg.contains("Mermaid"),
                "{msg}"
            );
        }
        other => panic!("{other:?}"),
    }
    let rendered = draw(&mut viewer, 80, 16);
    assert!(rendered.contains("pie title Pets"), "{rendered}");
    assert!(rendered.contains("Dogs"), "{rendered}");
}

#[test]
fn pdf_export_never_launches_browser_engines() {
    let tmp = tempfile::tempdir().unwrap();
    let html = tmp.path().join("doc.html");
    let pdf = tmp.path().join("doc.pdf");
    std::fs::write(&html, "<html><body>ok</body></html>").unwrap();
    match export_pdf_from_html(&html, &pdf) {
        Ok(tool) => {
            let lower = tool.to_ascii_lowercase();
            assert!(
                lower == "pandoc" || lower == "weasyprint",
                "unexpected PDF tool {tool}"
            );
        }
        Err(err) => {
            let lower = err.to_ascii_lowercase();
            assert!(!lower.contains("chrom"), "{err}");
            assert!(!lower.contains("wkhtml"), "{err}");
            assert!(!lower.contains("mmdc"), "{err}");
            assert!(!lower.contains("puppeteer"), "{err}");
            assert!(
                lower.contains("pandoc") || lower.contains("weasyprint"),
                "{err}"
            );
        }
    }
}

fn click_kind(md: &str, width: u16, pred: impl Fn(&HitKind) -> bool) -> (u16, u16) {
    let parsed = parse_markdown(md);
    let mgr = ImageManager::new(Picker::halfblocks());
    let layout = build_layout(&parsed, &mgr, width as usize, true, &Theme::kitty());
    layout
        .lines
        .iter()
        .enumerate()
        .find_map(|(i, l)| {
            l.hits.iter().find_map(|h| {
                if pred(&h.kind) {
                    Some((i as u16, h.col_start as u16))
                } else {
                    None
                }
            })
        })
        .expect("hit")
}

#[test]
fn mermaid_directions_labels_and_copy_keep_source() {
    for src in [
        "graph TD\nA[Start] -->|go| B[Stop]\n",
        "graph LR\nA[Start] --> B[Stop]\n",
        "graph BT\nA[Start] --> B[Stop]\n",
        "flowchart RL\nA[Start] --> B[Stop]\n",
    ] {
        let lines = render_mermaid_unicode(src).unwrap_or_else(|e| panic!("{src}: {e}"));
        let text = lines.join("\n");
        assert!(text.contains("Start"), "{src}\n{text}");
        assert!(text.contains("Stop"), "{src}\n{text}");
        assert!(
            !text.contains("tratS"),
            "RL mirror must keep labels readable:\n{text}"
        );
        assert!(
            !text.contains("potS"),
            "RL mirror must keep labels readable:\n{text}"
        );
    }
    let labeled = render_mermaid_unicode("graph TD\nA[Start] -->|go| B[Stop]\n").unwrap();
    assert!(labeled.join("\n").contains("go"), "{labeled:?}");

    let md = "```mermaid\ngraph TD\nA[Start] --> B[Stop]\n```\n";
    let mut viewer = MarkdownViewer::new(md, None, Picker::halfblocks(), true);
    let _ = draw(&mut viewer, 80, 16);
    match viewer.handle_key(key(KeyCode::Char('y')), &Theme::kitty()) {
        ViewerAction::Copy { text, .. } => {
            assert!(text.contains("A[Start]"), "{text}");
            assert!(text.contains("B[Stop]"), "{text}");
        }
        other => panic!("expected copy of mermaid source, got {other:?}"),
    }
    let (row, col) = click_kind(md, 80, |k| matches!(k, HitKind::CopyCode { .. }));
    match viewer.handle_mouse(click(col, row), Rect::new(0, 0, 80, 16)) {
        ViewerAction::Copy { text, .. } => assert!(text.contains("graph TD"), "{text}"),
        other => panic!("expected copy click, got {other:?}"),
    }
}

#[test]
fn mermaid_limit_overflow_keeps_source_after_explicit_render() {
    let mut src = String::from("```mermaid\ngraph TD\n");
    for i in 0..70 {
        src.push_str(&format!("N{i}-->N{}\n", i + 1));
    }
    src.push_str("```\n");
    let mut viewer = MarkdownViewer::new(&src, None, Picker::halfblocks(), true);
    let _ = draw(&mut viewer, 80, 20);
    match viewer.handle_key(key(KeyCode::Char('d')), &Theme::kitty()) {
        ViewerAction::Status(msg) => {
            assert!(
                msg.contains("too many") || msg.contains("source") || msg.contains("Mermaid"),
                "{msg}"
            );
        }
        other => panic!("{other:?}"),
    }
    let rendered = draw(&mut viewer, 80, 20);
    assert!(rendered.contains("N0-->N1"), "{rendered}");
    assert!(rendered.contains("graph TD"), "{rendered}");
}

#[cfg(unix)]
struct PathTrap {
    dir: tempfile::TempDir,
    marker_dir: tempfile::TempDir,
    old_path: Option<std::ffi::OsString>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[cfg(unix)]
static PATH_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(unix)]
impl PathTrap {
    fn install() -> Self {
        use std::os::unix::fs::PermissionsExt;

        let lock = PATH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let marker_dir = tempfile::tempdir().unwrap();
        for name in [
            "mmdc",
            "puppeteer",
            "chromium",
            "chromium-browser",
            "google-chrome",
            "chrome",
            "wkhtmltopdf",
        ] {
            let marker = marker_dir.path().join(name);
            let script = format!(
                "#!/bin/sh\nprintf invoked > '{}'\nexit 0\n",
                marker.display()
            );
            let path = dir.path().join(name);
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let old_path = std::env::var_os("PATH");
        let mut new_path = dir.path().as_os_str().to_os_string();
        if let Some(old) = &old_path {
            new_path.push(":");
            new_path.push(old);
        }
        unsafe {
            std::env::set_var("PATH", &new_path);
        }
        assert!(
            peek::viewers::markdown::links::find_bin("mmdc").is_some(),
            "trap mmdc must be visible on PATH"
        );
        Self {
            dir,
            marker_dir,
            old_path,
            _lock: lock,
        }
    }

    fn assert_untouched(&self) {
        for name in [
            "mmdc",
            "puppeteer",
            "chromium",
            "chromium-browser",
            "google-chrome",
            "chrome",
            "wkhtmltopdf",
        ] {
            let marker = self.marker_dir.path().join(name);
            assert!(
                !marker.exists(),
                "{name} was launched; marker {}",
                marker.display()
            );
        }
        let _ = &self.dir;
    }
}

#[cfg(unix)]
impl Drop for PathTrap {
    fn drop(&mut self) {
        unsafe {
            match &self.old_path {
                Some(value) => std::env::set_var("PATH", value),
                None => std::env::remove_var("PATH"),
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn ordinary_read_preview_render_and_pdf_never_launch_trapped_tools() {
    let trap = PathTrap::install();
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("diag.md");
    let md = "# D\n\n```mermaid\ngraph TD\nA[Start] --> B[Stop]\n```\n\n$$\na^2+b^2=c^2\n$$\n";
    std::fs::write(&path, md).unwrap();

    let mut viewer = MarkdownViewer::new_with_path(md, &path, Picker::halfblocks(), true);
    let opened = draw(&mut viewer, 80, 24);
    viewer.tick();
    let _ = viewer.handle_key(key(KeyCode::Char('j')), &Theme::kitty());
    let _ = draw(&mut viewer, 80, 24);
    assert!(
        opened.contains("A[Start]") || opened.contains("graph TD"),
        "{opened}"
    );
    assert!(viewer.diagram_is_idle(0));
    assert!(viewer.diagram_is_idle(1));
    trap.assert_untouched();

    let mut preview = MarkdownPreview::new(md, Some(tmp.path()), Picker::halfblocks());
    let theme = Theme::kitty();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|f| preview.render(f, f.area(), &theme))
        .unwrap();
    preview.viewer_mut().tick();
    trap.assert_untouched();

    match viewer.handle_key(key(KeyCode::Char('d')), &Theme::kitty()) {
        ViewerAction::Status(msg) => assert!(msg.contains("rendered"), "{msg}"),
        other => panic!("{other:?}"),
    }
    let rendered = draw(&mut viewer, 80, 24);
    assert!(rendered.contains("Start"), "{rendered}");
    trap.assert_untouched();

    let _ = viewer.handle_key(key(KeyCode::Char('X')), &Theme::kitty());
    trap.assert_untouched();

    let html = tmp.path().join("diag.md.peek.html");
    let pdf = tmp.path().join("diag.md.peek.pdf");
    if html.is_file() {
        let _ = export_pdf_from_html(&html, &pdf);
        trap.assert_untouched();
    }
}

#[test]
fn image_paths_cannot_escape_document_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let inside = tmp.path().join("pic.png");
    std::fs::write(&inside, b"not-a-real-png").unwrap();
    assert_eq!(
        resolve_image_path("pic.png", Some(tmp.path())),
        Some(tmp.path().join("pic.png"))
    );
    assert!(resolve_image_path("/etc/passwd", Some(tmp.path())).is_none());
    assert!(resolve_image_path("../secret.png", Some(tmp.path())).is_none());
    assert!(resolve_image_path("https://example.com/a.png", Some(tmp.path())).is_none());
    assert!(confine_document_path("/etc/passwd", Some(tmp.path())).is_err());

    let parsed = parse_markdown("![x](/etc/passwd)\n\n![y](https://example.invalid/a.png)\n");
    let mut mgr = ImageManager::new(Picker::halfblocks());
    mgr.load_all(&parsed.images, Some(tmp.path()));
    match mgr.get(0) {
        Some(ImageEntry::Missing { reason, .. }) => {
            assert!(
                reason.contains("escape") || reason.contains("document"),
                "{reason}"
            );
        }
        other => panic!(
            "expected confined miss, got {:?}",
            other.map(ImageEntry::url)
        ),
    }
    match mgr.get(1) {
        Some(ImageEntry::Remote { .. }) => {}
        other => panic!(
            "expected remote placeholder, got {:?}",
            other.map(ImageEntry::url)
        ),
    }
}

#[test]
fn export_and_checkbox_refuse_symlink_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("real.md");
    std::fs::write(&target, "- [ ] item\n").unwrap();
    let link = tmp.path().join("alias.md");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, &link).unwrap();
    #[cfg(unix)]
    {
        let err = safe_write_if_unchanged(&link, "- [ ] item\n", "- [x] item\n").unwrap_err();
        assert!(err.contains("symlink"), "{err}");
        let export_link = tmp.path().join("note.md.peek.html");
        std::os::unix::fs::symlink(&target, &export_link).unwrap();
        let err = write_export_file(&export_link, "<html></html>").unwrap_err();
        assert!(err.contains("symlink"), "{err}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "- [ ] item\n");
    }
}

#[test]
fn browser_open_rejects_non_http_without_spawning() {
    assert!(open_http_url("javascript:alert(1)").is_err());
    assert!(open_http_url("file:///etc/passwd").is_err());
    assert!(open_http_url("https://example.com/\n").is_err());
}
