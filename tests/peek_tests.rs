use std::path::{Path, PathBuf};

use clap::Parser;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui_image::picker::Picker;

use peek::app::App;
use peek::cli::{Cli, FormatArg, ThemeArg, generate_completions};
use peek::clipboard::format_osc52;
use peek::format::Format;
use peek::theme::{Theme, ThemeName};
use peek::viewers::csv::filter::RowFilter;
use peek::viewers::csv::parser::{CsvData, detect_delimiter};
use peek::viewers::csv::stats::compute_column_stats;
use peek::viewers::csv::{CsvViewer, SortDir, compare_cells};
use peek::viewers::markdown::MarkdownViewer;
use peek::viewers::markdown::images::{ImageManager, resolve_image_path};
use peek::viewers::markdown::layout::build_layout;
use peek::viewers::markdown::parser::{CalloutKind, MdBlock, TableAlign, parse_markdown};
use peek::viewers::tree::TreeViewer;
use peek::viewers::tree::model::TreeData;
use peek::viewers::tree::path::{format_jsonpath, format_subtree_for_copy};
use peek::viewers::{DocumentTab, ViewerAction};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn key_mod(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, mods)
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

fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples")
}

// ============================================================================
// 1. CLI & Format Detection Tests
// ============================================================================

#[test]
fn test_cli_parsing_and_completions() {
    let cli = Cli::try_parse_from([
        "peek",
        "-f",
        "json",
        "-t",
        "tokyo-night",
        "--no-watch",
        "a.json",
        "b.yaml",
    ])
    .expect("valid CLI args");

    assert_eq!(cli.format, Some(FormatArg::Json));
    assert_eq!(cli.theme, ThemeArg::TokyoNight);
    assert!(cli.no_watch);
    assert_eq!(cli.files.len(), 2);

    let fish = generate_completions(clap_complete::Shell::Fish);
    assert!(fish.contains("complete -c peek"));
    assert!(fish.contains("format"));
    assert!(fish.contains("theme"));
}

#[test]
fn test_format_detection_by_extension_and_sniffing() {
    assert_eq!(
        Format::detect(Some(Path::new("README.md")), ""),
        Format::Markdown
    );
    assert_eq!(
        Format::detect(Some(Path::new("sales.CSV")), ""),
        Format::Csv
    );
    assert_eq!(Format::detect(Some(Path::new("data.tsv")), ""), Format::Tsv);
    assert_eq!(
        Format::detect(Some(Path::new("pkg.json")), ""),
        Format::Json
    );
    assert_eq!(
        Format::detect(Some(Path::new("log.jsonl")), ""),
        Format::Jsonl
    );
    assert_eq!(
        Format::detect(Some(Path::new("log.ndjson")), ""),
        Format::Jsonl
    );
    assert_eq!(Format::detect(Some(Path::new("cfg.yml")), ""), Format::Yaml);
    assert_eq!(
        Format::detect(Some(Path::new("Cargo.toml")), ""),
        Format::Toml
    );

    // Content sniffing without filename (stdin)
    assert_eq!(Format::sniff(r#"{"ok": true, "n": 42}"#), Format::Json);
    assert_eq!(
        Format::sniff("{\"a\":1}\n{\"a\":2}\n{\"a\":3}\n"),
        Format::Jsonl
    );
    assert_eq!(
        Format::sniff("# Title\n\nSome text with **bold**\n```rust\nfn main() {}\n```"),
        Format::Markdown
    );
    assert_eq!(
        Format::sniff("name,age,city\nAlice,30,Berlin\nBob,25,Tokyo\n"),
        Format::Csv
    );
    assert_eq!(
        Format::sniff("name\tage\tcity\nAlice\t30\tBerlin\nBob\t25\tTokyo\n"),
        Format::Tsv
    );
    assert_eq!(
        Format::sniff("[package]\nname = \"demo\"\nversion = \"0.1.0\"\n"),
        Format::Toml
    );
    assert_eq!(
        Format::sniff("services:\n  api:\n    port: 8080\n"),
        Format::Yaml
    );
    assert_eq!(
        Format::sniff("just plain text without structure"),
        Format::Text
    );
}

#[test]
fn test_osc52_clipboard_format() {
    let seq = format_osc52("hello peek");
    assert_eq!(seq, "\x1b]52;c;aGVsbG8gcGVlaw==\x07");
}

// ============================================================================
// 2. Markdown Parser, Layout, Images & TestBackend Tests
// ============================================================================

#[test]
fn test_markdown_parsing_toc_callouts_tables_images() {
    let md = r#"
# Main Heading

![Banner](banner.png)

> [!WARNING]
> Watch out for nulls!

> [!NOTE]
> Helpful info here.

## Section Two

- [x] Done task
- [ ] Pending task

| Name | Score | Status |
| :--- | :---: | ---: |
| Alpha | 95 | OK |
| Beta | 80 | WARN |

```rust
fn hello() -> u32 { 42 }
```
"#;

    let parsed = parse_markdown(md);
    assert_eq!(parsed.toc.len(), 2);
    assert_eq!(parsed.toc[0].level, 1);
    assert_eq!(parsed.toc[0].text, "Main Heading");
    assert_eq!(parsed.toc[1].level, 2);
    assert_eq!(parsed.toc[1].text, "Section Two");

    assert_eq!(parsed.images.len(), 1);
    assert_eq!(parsed.images[0].alt, "Banner");
    assert_eq!(parsed.images[0].url, "banner.png");

    assert_eq!(parsed.code_blocks.len(), 1);
    assert_eq!(parsed.code_blocks[0].lang, "rust");
    assert!(parsed.code_blocks[0].code.contains("fn hello()"));

    let callouts: Vec<CalloutKind> = parsed
        .blocks
        .iter()
        .filter_map(|b| match b {
            MdBlock::BlockQuote { callout, .. } => *callout,
            _ => None,
        })
        .collect();
    assert_eq!(callouts, vec![CalloutKind::Warning, CalloutKind::Note]);

    let table_aligns = parsed.blocks.iter().find_map(|b| match b {
        MdBlock::Table { alignments, .. } => Some(alignments.clone()),
        _ => None,
    });
    assert_eq!(
        table_aligns,
        Some(vec![
            TableAlign::Left,
            TableAlign::Center,
            TableAlign::Right
        ])
    );
}

#[test]
fn test_markdown_local_image_resolution_and_layout() {
    let base = examples_dir();
    let local = resolve_image_path("banner.png", Some(&base));
    assert_eq!(local, Some(base.join("banner.png")));
    assert_eq!(
        resolve_image_path("https://example.com/a.png", Some(&base)),
        None
    );

    let md = "# Demo\n\n![Local Banner](banner.png)\n\nParagraph text.\n";
    let parsed = parse_markdown(md);
    let mut mgr = ImageManager::new(Picker::halfblocks());
    mgr.load_all(&parsed.images, Some(&base));

    let layout = build_layout(&parsed, &mgr, 100, false, &Theme::kitty());
    assert_eq!(
        layout.image_slots.len(),
        1,
        "local banner.png should reserve an inline image rendering slot"
    );
    assert!(layout.image_slots[0].target_size.height >= 2);
}

#[test]
fn test_markdown_viewer_testbackend_render_and_interactions() {
    let demo_path = examples_dir().join("demo.md");
    let content = std::fs::read_to_string(&demo_path).expect("read examples/demo.md");
    let mut viewer = MarkdownViewer::new(&content, demo_path.parent(), Picker::halfblocks(), false);
    let theme = Theme::catppuccin_mocha();

    let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .unwrap();

    let rendered = buffer_text(&terminal);
    assert!(rendered.contains("Outline"), "ToC sidebar should render");
    assert!(rendered.contains("PEEK"), "H1 title should render");
    assert!(rendered.contains("TIP"), "Callout header should render");

    // Toggle full width, copy code block, open image inspector modal, close it
    let _ = viewer.handle_key(key(KeyCode::Char('W')), &theme);
    assert!(viewer.full_width);

    let copy_act = viewer.handle_key(key(KeyCode::Char('y')), &theme);
    match copy_act {
        ViewerAction::Copy { text, .. } => assert!(text.contains("Format::detect")),
        other => panic!("Expected Copy action for code block, got {other:?}"),
    }

    let _ = viewer.handle_key(key(KeyCode::Char('i')), &theme);
    assert_eq!(viewer.inspecting_image, Some(0));
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .unwrap();
    let modal_text = buffer_text(&terminal);
    assert!(modal_text.contains("Image 1/1"));

    let _ = viewer.handle_key(key(KeyCode::Esc), &theme);
    assert_eq!(viewer.inspecting_image, None);
}

// ============================================================================
// 3. CSV / TSV Delimiter, Sorting, Expression Filter, Stats & TestBackend Tests
// ============================================================================

#[test]
fn test_csv_delimiter_detection() {
    assert_eq!(detect_delimiter("a,b,c\n1,2,3\n4,5,6"), b',');
    assert_eq!(detect_delimiter("a\tb\tc\n1\t2\t3\n4\t5\t6"), b'\t');
    assert_eq!(detect_delimiter("a;b;c\n1;2;3\n4;5;6"), b';');
    assert_eq!(detect_delimiter("a|b|c\n1|2|3\n4|5|6"), b'|');
}

#[test]
fn test_csv_smart_sorting_and_nulls_at_end() {
    assert!(compare_cells("9", "100", SortDir::Asc).is_lt());
    assert!(compare_cells("$1,200.50", "$950.00", SortDir::Desc).is_lt());
    // Nulls/empty always stay at the end regardless of direction
    assert!(compare_cells("", "10", SortDir::Asc).is_gt());
    assert!(compare_cells("", "10", SortDir::Desc).is_gt());
    assert!(compare_cells("N/A", "5", SortDir::Desc).is_gt());
}

#[test]
fn test_csv_expression_filter_parser() {
    let headers = vec![
        "country".to_string(),
        "amount".to_string(),
        "status".to_string(),
        "product".to_string(),
    ];
    let rows = [
        vec![
            "DE".into(),
            "750.00".into(),
            "completed".into(),
            "Keyboard Pro".into(),
        ],
        vec![
            "US".into(),
            "250.00".into(),
            "pending".into(),
            "USB Cable".into(),
        ],
        vec![
            "DE".into(),
            "1500.00".into(),
            "completed".into(),
            "4K Monitor".into(),
        ],
        vec![
            "JP".into(),
            "600.00".into(),
            "refunded".into(),
            "Keyboard Mini".into(),
        ],
    ];

    let f_gt = RowFilter::parse("amount > 500", &headers).unwrap();
    assert_eq!(rows.iter().filter(|r| f_gt.matches(r)).count(), 3);

    let f_eq = RowFilter::parse("country == DE", &headers).unwrap();
    assert_eq!(rows.iter().filter(|r| f_eq.matches(r)).count(), 2);

    let f_ne = RowFilter::parse("status != completed", &headers).unwrap();
    assert_eq!(rows.iter().filter(|r| f_ne.matches(r)).count(), 2);

    let f_tilde = RowFilter::parse("product ~ keyboard", &headers).unwrap();
    assert_eq!(rows.iter().filter(|r| f_tilde.matches(r)).count(), 2);

    let f_and = RowFilter::parse("country == DE && amount >= 1000", &headers).unwrap();
    assert_eq!(rows.iter().filter(|r| f_and.matches(r)).count(), 1);

    let f_re = RowFilter::parse("/monitor|cable/", &headers).unwrap();
    assert_eq!(rows.iter().filter(|r| f_re.matches(r)).count(), 2);

    let f_sub = RowFilter::parse("refunded", &headers).unwrap();
    assert_eq!(rows.iter().filter(|r| f_sub.matches(r)).count(), 1);
}

#[test]
fn test_csv_column_statistics_numeric_and_categorical() {
    let nums = ["10", "20", "30", "40", "", "N/A", "50"];
    let st = compute_column_stats("amount", nums.iter().copied());
    assert_eq!(st.total_rows, 7);
    assert_eq!(st.non_empty, 5);
    assert_eq!(st.nulls, 2);
    assert_eq!(st.unique, 5);
    let n = st.numeric.expect("numeric stats");
    assert!((n.min - 10.0).abs() < 1e-6);
    assert!((n.max - 50.0).abs() < 1e-6);
    assert!((n.mean - 30.0).abs() < 1e-6);
    assert!((n.median - 30.0).abs() < 1e-6);
    assert!(!n.sparkline.is_empty());

    let cats = ["EU", "NA", "EU", "APAC", "EU", "NA", ""];
    let cst = compute_column_stats("region", cats.iter().copied());
    assert!(cst.numeric.is_none());
    assert_eq!(cst.nulls, 1);
    assert_eq!(cst.top_values[0], ("EU".to_string(), 3));
    assert_eq!(cst.top_values[1], ("NA".to_string(), 2));
}

#[test]
fn test_csv_viewer_testbackend_sort_filter_stats_modal() {
    let csv_path = examples_dir().join("sales.csv");
    let content = std::fs::read_to_string(&csv_path).expect("read examples/sales.csv");
    let mut viewer = CsvViewer::new(&content, false);
    assert_eq!(viewer.delimiter(), b',');
    assert_eq!(viewer.total_row_count(), 48);

    // First render at col 0 to verify initial frozen header
    let theme = Theme::tokyo_night();
    let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .unwrap();
    assert!(buffer_text(&terminal).contains("order_id"));

    // Filter to EU orders > 1000
    viewer.apply_filter("region == EU && amount > 1000");
    assert!(viewer.visible_row_count() > 0 && viewer.visible_row_count() < 48);

    // Sort by amount descending (col 7) and open stats drawer
    viewer.apply_sort(7, SortDir::Desc);
    viewer.selected_col = 7;

    let _ = viewer.handle_key(key(KeyCode::Char('i')), &theme);
    assert!(viewer.show_stats);

    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .unwrap();

    let rendered = buffer_text(&terminal);
    assert!(rendered.contains("Column Stats"));
    assert!(rendered.contains("Sparkline"));
    assert!(rendered.contains("Histogram"));
    assert!(rendered.contains("amount ▼"));

    // Verify copy cell (y), copy row CSV (Y), and copy row JSON (J)
    assert!(matches!(
        viewer.handle_key(key(KeyCode::Char('y')), &theme),
        ViewerAction::Copy { .. }
    ));
    assert!(matches!(
        viewer.handle_key(key(KeyCode::Char('Y')), &theme),
        ViewerAction::Copy { .. }
    ));
    match viewer.handle_key(key(KeyCode::Char('J')), &theme) {
        ViewerAction::Copy { text, .. } => {
            let parsed: serde_json::Value = serde_json::from_str(&text).expect("valid row JSON");
            assert_eq!(parsed["region"], "EU");
        }
        other => panic!("Expected Copy row JSON, got {other:?}"),
    }

    // Toggle header mode with 'H'
    let _ = viewer.handle_key(key(KeyCode::Char('H')), &theme);
    let _ = viewer.handle_key(key(KeyCode::Char('H')), &theme);

    // Open cell modal with Enter
    let _ = viewer.handle_key(key(KeyCode::Enter), &theme);
    assert!(viewer.inspect_cell);
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .unwrap();
    assert!(buffer_text(&terminal).contains("Cell [amount"));

    let _ = viewer.handle_key(key(KeyCode::Esc), &theme);
    assert!(!viewer.inspect_cell);

    // Verify TSV data parses cleanly too
    let tsv = CsvData::parse("id\tval\n1\talpha\n2\tbeta\n", true, true);
    assert_eq!(tsv.delimiter, b'\t');
    assert_eq!(tsv.data_rows().len(), 2);
}

#[test]
fn test_large_csv_10k_rows_performance_and_render() {
    let mut csv = String::from("id,region,amount,status\n");
    for i in 0..10_000 {
        let region = match i % 3 {
            0 => "EU",
            1 => "NA",
            _ => "APAC",
        };
        let status = if i % 5 == 0 { "pending" } else { "completed" };
        csv.push_str(&format!(
            "{i},{region},{:.2},{status}\n",
            (i % 997) as f64 * 1.5
        ));
    }

    let mut viewer = CsvViewer::new(&csv, false);
    assert_eq!(viewer.total_row_count(), 10_000);
    viewer.apply_filter("region == EU && amount > 500");
    viewer.apply_sort(2, SortDir::Desc);
    assert!(viewer.visible_row_count() > 1000);

    let theme = Theme::kitty();
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .unwrap();
    assert!(buffer_text(&terminal).contains("EU"));
}

#[test]
fn test_all_example_fixtures_render_across_all_themes() {
    let dir = examples_dir();
    let files = [
        "demo.md",
        "sales.csv",
        "config.yaml",
        "package.json",
        "Cargo.example.toml",
        "events.jsonl",
    ];
    let themes = [
        ThemeName::Kitty,
        ThemeName::CatppuccinMocha,
        ThemeName::TokyoNight,
        ThemeName::Light,
    ];

    let mut terminal = Terminal::new(TestBackend::new(110, 32)).unwrap();
    for file in files {
        let path = dir.join(file);
        for theme in themes {
            let tab = DocumentTab::from_file(path.clone(), None, Picker::halfblocks(), false)
                .unwrap_or_else(|e| panic!("failed loading {file}: {e}"));
            let mut app = App::new(vec![tab], theme, false);
            terminal.draw(|f| app.render(f)).unwrap();
            let text = buffer_text(&terminal);
            assert!(
                text.contains(file),
                "expected tab bar to show {file} under theme {:?}",
                theme
            );
        }
    }
}

#[test]
fn test_markdown_toc_navigation_and_search() {
    let md = "# Intro\n\nBody 1\n\n".to_string()
        + &"filler line\n\n".repeat(40)
        + "## Deep Target\n\nFind the magic keyword quasar here.\n";

    let mut viewer = MarkdownViewer::new(&md, None, Picker::halfblocks(), false);
    let theme = Theme::kitty();
    let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .unwrap();

    // Focus ToC via Tab, move down to 'Deep Target', press Enter -> scroll_y jumps
    let _ = viewer.handle_key(key(KeyCode::Tab), &theme);
    assert!(viewer.toc_focused);
    let _ = viewer.handle_key(key(KeyCode::Char('j')), &theme);
    let _ = viewer.handle_key(key(KeyCode::Enter), &theme);
    assert!(!viewer.toc_focused);
    assert!(viewer.scroll_y > 10);

    // Jump back to top, then search '/quasar' + Enter -> jumps down again
    let _ = viewer.handle_key(key(KeyCode::Char('g')), &theme);
    assert_eq!(viewer.scroll_y, 0);
    let _ = viewer.handle_key(key(KeyCode::Char('/')), &theme);
    for ch in "quasar".chars() {
        let _ = viewer.handle_key(key(KeyCode::Char(ch)), &theme);
    }
    let _ = viewer.handle_key(key(KeyCode::Enter), &theme);
    assert!(viewer.scroll_y > 10);
}

#[test]
fn test_notify_file_watcher_detects_live_edit() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("watched.json");
    std::fs::write(&path, r#"{"version": 1}"#).unwrap();

    let mut watcher = peek::watcher::FileWatcher::new(std::slice::from_ref(&path), true);
    assert!(watcher.has_watched_files());
    assert!(watcher.watched_dir_count() >= 1);

    std::fs::write(&path, r#"{"version": 2}"#).unwrap();

    // Poll up to 1.5s for inotify + 120ms debounce
    let mut detected = false;
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        if !watcher.poll_reloads().is_empty() {
            detected = true;
            break;
        }
    }
    assert!(detected, "FileWatcher should detect live file modification");
}

// ============================================================================
// 4. JSON / JSONL / YAML / TOML Tree Viewer & TestBackend Tests
// ============================================================================

#[test]
fn test_tree_parsing_all_four_formats_and_jsonpath() {
    let dir = examples_dir();

    // YAML
    let yaml_src = std::fs::read_to_string(dir.join("config.yaml")).unwrap();
    let yaml_tree = TreeData::parse(&yaml_src, Format::Yaml).unwrap();
    let port_node = yaml_tree
        .nodes
        .iter()
        .find(|n| format_jsonpath(&yaml_tree, n.id) == "$.services.api.ports[0]")
        .expect("$.services.api.ports[0] must exist");
    assert_eq!(format_subtree_for_copy(&yaml_tree, port_node.id), "8080");

    // JSON
    let json_src = std::fs::read_to_string(dir.join("package.json")).unwrap();
    let json_tree = TreeData::parse(&json_src, Format::Json).unwrap();
    assert!(
        json_tree
            .nodes
            .iter()
            .any(|n| format_jsonpath(&json_tree, n.id) == "$.scripts.build")
    );
    // Special key containing colon uses bracket notation
    assert!(
        json_tree
            .nodes
            .iter()
            .any(|n| format_jsonpath(&json_tree, n.id) == r#"$.scripts["check:themes"]"#)
    );

    // TOML
    let toml_src = std::fs::read_to_string(dir.join("Cargo.example.toml")).unwrap();
    let toml_tree = TreeData::parse(&toml_src, Format::Toml).unwrap();
    assert!(
        toml_tree
            .nodes
            .iter()
            .any(|n| format_jsonpath(&toml_tree, n.id) == "$.package.name")
    );

    // JSONL
    let jsonl_src = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
    let jsonl_tree = TreeData::parse(&jsonl_src, Format::Jsonl).unwrap();
    assert!(
        jsonl_tree
            .nodes
            .iter()
            .any(|n| format_jsonpath(&jsonl_tree, n.id) == "$[0].service")
    );
    assert!(
        jsonl_tree
            .nodes
            .iter()
            .any(|n| format_jsonpath(&jsonl_tree, n.id) == "$[4].output.width")
    );
}

#[test]
fn test_tree_folding_deep_search_auto_expand_and_raw_toggle() {
    let yaml_src = std::fs::read_to_string(examples_dir().join("config.yaml")).unwrap();
    let mut viewer = TreeViewer::new(&yaml_src, Format::Yaml);
    let theme = Theme::kitty();

    // Collapse all -> only root + direct top-level keys visible
    viewer.collapse_all();
    let collapsed_count = viewer.visible_len();
    assert!(collapsed_count < 15);

    // Deep search for a deeply nested value ("letsencrypt") must auto-expand its ancestors!
    let hits = viewer.search_deep("letsencrypt");
    assert_eq!(hits, 1);
    assert_eq!(
        viewer.selected_jsonpath().as_deref(),
        Some("$.services.gateway.tls.cert_provider")
    );
    assert!(viewer.visible_len() > collapsed_count);

    // Copy JSONPath with 'p' and copy value with 'y'
    match viewer.handle_key(key(KeyCode::Char('p')), &theme) {
        ViewerAction::Copy { text, .. } => {
            assert_eq!(text, "$.services.gateway.tls.cert_provider");
        }
        other => panic!("Expected Copy JSONPath, got {other:?}"),
    }
    match viewer.handle_key(key(KeyCode::Char('y')), &theme) {
        ViewerAction::Copy { text, .. } => assert_eq!(text, "letsencrypt"),
        other => panic!("Expected Copy value, got {other:?}"),
    }

    // Fold depth with '1' and expand all with 'E'
    let _ = viewer.handle_key(key(KeyCode::Char('1')), &theme);
    let d1 = viewer.visible_len();
    let _ = viewer.handle_key(key(KeyCode::Char('E')), &theme);
    let all = viewer.visible_len();
    assert!(all > d1);

    // Render interactive Tree view onto TestBackend
    let mut terminal = Terminal::new(TestBackend::new(110, 30)).unwrap();
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .unwrap();
    let tree_screen = buffer_text(&terminal);
    assert!(tree_screen.contains("PATH"));
    assert!(tree_screen.contains("services"));

    // Toggle Raw mode with 'r' and verify syntax-highlighted source renders
    let _ = viewer.handle_key(key(KeyCode::Char('r')), &theme);
    assert!(viewer.raw_mode);
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .unwrap();
    let raw_screen = buffer_text(&terminal);
    assert!(raw_screen.contains("arch-kitty-eu-central"));
}

// ============================================================================
// 5. Multi-Tab App, Theme Switching, Help Overlay & Live-Reload Tests
// ============================================================================

#[test]
fn test_app_multitab_theme_help_mouse_and_live_reload() {
    let tmp = tempfile::tempdir().unwrap();
    let md_file = tmp.path().join("notes.md");
    std::fs::write(&md_file, "# First Version\n\nLine 1\nLine 2\nLine 3\n").unwrap();

    let tab1 = DocumentTab::from_file(md_file.clone(), None, Picker::halfblocks(), false).unwrap();
    let tab2 = DocumentTab::from_file(
        examples_dir().join("sales.csv"),
        None,
        Picker::halfblocks(),
        false,
    )
    .unwrap();
    let tab3 = DocumentTab::from_file(
        examples_dir().join("package.json"),
        None,
        Picker::halfblocks(),
        false,
    )
    .unwrap();

    let mut app = App::new(vec![tab1, tab2, tab3], ThemeName::Kitty, true);
    let mut terminal = Terminal::new(TestBackend::new(120, 34)).unwrap();

    // Render Tab 1 (Markdown)
    terminal.draw(|f| app.render(f)).unwrap();
    let out1 = buffer_text(&terminal);
    assert!(out1.contains("PEEK"));
    assert!(out1.contains("notes.md [MD]"));
    assert!(out1.contains("sales.csv [CSV]"));
    assert!(out1.contains("First Version"));

    // Switch to Tab 2 using ']' and render CSV
    app.handle_key(key(KeyCode::Char(']')));
    assert_eq!(app.active_tab, 1);
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(buffer_text(&terminal).contains("ORD-1001"));

    // Switch to Tab 3 using Alt+3 and render JSON tree
    app.handle_key(key_mod(KeyCode::Char('3'), KeyModifiers::ALT));
    assert_eq!(app.active_tab, 2);
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(buffer_text(&terminal).contains("@peek-labs/terminal-suite"));

    // Cycle theme with 'T'
    app.handle_key(key(KeyCode::Char('T')));
    assert_eq!(app.theme.name, ThemeName::CatppuccinMocha);
    app.handle_key(key(KeyCode::Char('T')));
    assert_eq!(app.theme.name, ThemeName::TokyoNight);
    app.handle_key(key(KeyCode::Char('T')));
    assert_eq!(app.theme.name, ThemeName::Light);

    // Open context-sensitive Help overlay '?'
    app.handle_key(key(KeyCode::Char('?')));
    assert!(app.show_help);
    terminal.draw(|f| app.render(f)).unwrap();
    let help_text = buffer_text(&terminal);
    assert!(help_text.contains("PEEK Help (JSON)"));
    assert!(help_text.contains("Global Keys"));

    // Click to dismiss help overlay
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 10,
        row: 10,
        modifiers: KeyModifiers::NONE,
    });
    assert!(!app.show_help);

    // Switch back to Tab 1 and simulate live-reload after editing file on disk
    app.handle_key(key(KeyCode::Char('[')));
    app.handle_key(key(KeyCode::Char('[')));
    assert_eq!(app.active_tab, 0);

    std::fs::write(&md_file, "# Updated Live Reload!\n\nFresh content.\n").unwrap();
    app.reload_paths(&[md_file]);
    assert!(
        app.current_toast()
            .is_some_and(|t| t.contains("[reloaded notes.md]"))
    );

    terminal.draw(|f| app.render(f)).unwrap();
    assert!(buffer_text(&terminal).contains("Updated Live Reload!"));
}
