use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui_image::picker::Picker;

use peek::app::App;
use peek::format::Format;
use peek::theme::{Theme, ThemeName};
use peek::viewers::DocumentTab;
use peek::viewers::csv::CsvViewer;
use peek::viewers::csv::parser::parse_numeric;
use peek::viewers::csv::stats::compute_column_stats;
use peek::viewers::markdown::MarkdownViewer;
use peek::viewers::markdown::parser::{MdBlock, parse_markdown};
use peek::viewers::text::{TextViewer, highlight_line_in_place, highlight_search_in_line};
use peek::viewers::tree::TreeViewer;
use peek::viewers::tree::model::TreeData;
use peek::viewers::tree::path::format_jsonpath;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn buf_str(terminal: &Terminal<TestBackend>) -> String {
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
fn test_tiny_and_extreme_terminal_sizes_never_panic() {
    let sizes = [
        (1, 1),
        (5, 2),
        (12, 4),
        (20, 6),
        (25, 7),
        (35, 10),
        (80, 24),
        (220, 50),
    ];
    let theme = Theme::catppuccin_mocha();

    for (w, h) in sizes {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).expect("test backend");

        // 1. App with Help overlay open
        let tab = DocumentTab::from_memory(
            "doc.md".into(),
            "# Title\n\nSome paragraph\n\n| A | B |\n|---|---|\n| 1 | `code` |\n",
            Some(Format::Markdown),
            None,
            Picker::halfblocks(),
            false,
        );
        let mut app = App::new(vec![tab], ThemeName::CatppuccinMocha, false);
        app.handle_key(key(KeyCode::Char('?')));
        terminal.draw(|f| app.render(f)).expect("render help");

        // 2. CsvViewer with Cell modal + Stats drawer + Filter bar
        let mut csv = CsvViewer::new("a,b,c\n1,2,3\n4,5,6\n", false);
        let _ = csv.handle_key(key(KeyCode::Char('i')), &theme);
        let _ = csv.handle_key(key(KeyCode::Enter), &theme);
        terminal
            .draw(|f| csv.render(f, f.area(), &theme))
            .expect("render csv modal");
        let _ = csv.handle_key(key(KeyCode::Esc), &theme);
        let _ = csv.handle_key(key(KeyCode::Char('f')), &theme);
        terminal
            .draw(|f| csv.render(f, f.area(), &theme))
            .expect("render csv filter");

        // 3. MarkdownViewer with Image modal + ToC + Search
        let mut md = MarkdownViewer::new(
            "# H1\n## H2\n![Alt](missing.png)\n",
            None,
            Picker::halfblocks(),
            false,
        );
        let _ = md.handle_key(key(KeyCode::Char('i')), &theme);
        terminal
            .draw(|f| md.render(f, f.area(), &theme))
            .expect("render md image modal");
        let _ = md.handle_key(key(KeyCode::Esc), &theme);
        let _ = md.handle_key(key(KeyCode::Char('/')), &theme);
        let _ = md.handle_key(key(KeyCode::Char('H')), &theme);
        terminal
            .draw(|f| md.render(f, f.area(), &theme))
            .expect("render md search");

        // 4. TreeViewer in Tree mode, Search mode, and Raw mode
        let mut tree = TreeViewer::new(r#"{"a":{"b":[1,2,3]}}"#, Format::Json);
        let _ = tree.handle_key(key(KeyCode::Char('/')), &theme);
        let _ = tree.handle_key(key(KeyCode::Char('b')), &theme);
        terminal
            .draw(|f| tree.render(f, f.area(), &theme))
            .expect("render tree search");
        let _ = tree.handle_key(key(KeyCode::Esc), &theme);
        let _ = tree.handle_key(key(KeyCode::Char('r')), &theme);
        terminal
            .draw(|f| tree.render(f, f.area(), &theme))
            .expect("render tree raw");
    }
}

#[test]
fn test_utf8_case_folding_cyrillic_emoji_search_never_panics() {
    let theme = Theme::tokyo_night();
    // Turkish dotted İ (2 bytes -> 3 bytes lowercase) + Kelvin sign K (3 bytes -> 1 byte lowercase)
    // and Cyrillic + CJK + emoji
    let tricky_strings = [
        "İK hello İK",
        "Привет мир 🚀 Hello ПРИВЕТ",
        "日本語テスト 🦀 Rust",
        "Straße ß SS İİİ",
        "",
    ];

    for text in tricky_strings {
        for q in ["i", "k", "привет", "rust", "🚀", "ß", "hello", ""] {
            let spans = highlight_search_in_line(
                text,
                q,
                0,
                Some((0, 0, q.len())),
                Style::default(),
                &theme,
            );
            assert!(!spans.is_empty() || text.is_empty());

            let line = Line::from(vec![Span::raw("    "), Span::raw(text.to_string())]);
            let hl = highlight_line_in_place(&line, q, true, &theme);
            assert!(!hl.spans.is_empty());
        }
    }

    // TextViewer search with horizontal scroll on Cyrillic text
    let mut tv = TextViewer::new(
        "Очень длинная русская строка с ключом Привет в конце 🚀",
        "txt",
    );
    let _ = tv.handle_key(key(KeyCode::Char('l')), &theme);
    let _ = tv.handle_key(key(KeyCode::Char('l')), &theme);
    let _ = tv.handle_key(key(KeyCode::Char('/')), &theme);
    for c in "привет".chars() {
        let _ = tv.handle_key(key(KeyCode::Char(c)), &theme);
    }
    let _ = tv.handle_key(key(KeyCode::Enter), &theme);
    let mut terminal = Terminal::new(TestBackend::new(60, 10)).expect("backend");
    terminal
        .draw(|f| tv.render(f, f.area(), &theme))
        .expect("render tv");
}

#[test]
fn test_empty_and_malformed_inputs_all_formats() {
    let formats = [
        Format::Markdown,
        Format::Csv,
        Format::Tsv,
        Format::Json,
        Format::Jsonl,
        Format::Yaml,
        Format::Toml,
        Format::Text,
    ];
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("backend");

    for fmt in formats {
        for payload in ["", "   \n\n  ", "{{{broken:::[[[", "\0\x01\x02"] {
            let tab = DocumentTab::from_memory(
                "weird".into(),
                payload,
                Some(fmt),
                None,
                Picker::halfblocks(),
                false,
            );
            let mut app = App::new(vec![tab], ThemeName::Kitty, false);
            terminal.draw(|f| app.render(f)).expect("render weird");
        }
    }
}

#[test]
fn test_csv_signed_currency_single_eq_ragged_and_extreme_floats() {
    assert_eq!(parse_numeric("-$50.25"), Some(-50.25));
    assert_eq!(parse_numeric("-€1,200.50"), Some(-1200.50));
    assert_eq!(parse_numeric("+$99.00"), Some(99.0));
    assert_eq!(parse_numeric("42.5%"), Some(42.5));
    assert_eq!(parse_numeric("NaN"), None);
    assert_eq!(parse_numeric("inf"), None);

    // Extreme IEEE-754 floats (span overflows to INFINITY) must not panic in histogram
    let extreme = ["-1e308", "1e308", "0", "42", "NaN", "inf", ""];
    let st = compute_column_stats("extreme", extreme.iter().copied());
    let num = st.numeric.expect("numeric stats");
    assert!(!num.bins.is_empty());
    assert!(!num.sparkline.is_empty());

    // Cyrillic headers + single '=' filter + ragged rows + multiline quoted cell
    let csv_src = "город,сумма,товар\nМосква,-$50.25,\"Клавиатура\nвторая строка\"\nБерлин,$1200\nТокио,$300,Монитор,extra_col\n";
    let mut viewer = CsvViewer::new(csv_src, false);
    assert_eq!(viewer.column_count(), 4);
    viewer.apply_filter("город = Москва");
    assert_eq!(viewer.visible_row_count(), 1);

    viewer.apply_filter("сумма < 0");
    assert_eq!(viewer.visible_row_count(), 1);

    let theme = Theme::light();
    let mut terminal = Terminal::new(TestBackend::new(100, 24)).expect("backend");
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .expect("render cyrillic csv");
    assert!(buf_str(&terminal).contains("Москва"));
}

#[test]
fn test_markdown_nested_blockquotes_badge_in_table_tabs_and_corrupt_png() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let bad_png = tmp.path().join("corrupt.png");
    std::fs::write(&bad_png, b"not actually a png file").expect("write corrupt");

    let md = r#"
# Заголовок ![Badge](badge.svg)

> Outer quote
>> Nested quote line

- Loose item para 1

  Loose item para 2

| Tool | Badge | Command |
| :--- | :---: | ---: |
| Peek | ![CI](ci.svg) | `peek demo.md` |

![Corrupt](corrupt.png)

```rust
fn main() {
	let tab_indented = true;
}
```
"#;
    let parsed = parse_markdown(md);
    // Only the standalone image becomes MdBlock::Image; table & heading badges stay inline!
    assert_eq!(parsed.images.len(), 1);
    assert_eq!(parsed.images[0].url, "corrupt.png");

    // Nested blockquote did not drop inner text
    let bq_count = parsed
        .blocks
        .iter()
        .filter(|b| matches!(b, MdBlock::BlockQuote { .. }))
        .count();
    assert_eq!(bq_count, 1);

    // Loose list item preserves separator between paragraphs
    let list_text: String = parsed
        .blocks
        .iter()
        .find_map(|b| match b {
            MdBlock::ListItem { spans, .. } => {
                Some(spans.iter().map(|s| s.text.as_str()).collect())
            }
            _ => None,
        })
        .expect("list item");
    assert!(
        list_text.contains('\n'),
        "loose list item should keep paragraph break"
    );

    // Render with corrupt PNG -> graceful fallback box, zero panic
    let mut viewer = MarkdownViewer::new(md, Some(tmp.path()), Picker::halfblocks(), false);
    let theme = Theme::kitty();
    let mut terminal = Terminal::new(TestBackend::new(100, 32)).expect("backend");
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .expect("render md");
    let rendered = buf_str(&terminal);
    assert!(rendered.contains("Заголовок"));
    assert!(rendered.contains("Corrupt"));
    assert!(
        !rendered.contains('\t'),
        "tabs in code blocks should be expanded to spaces"
    );
}

#[test]
fn test_markdown_scrolled_toc_mouse_click() {
    let mut md = String::new();
    for i in 1..=40 {
        md.push_str(&format!("# Heading {i}\n\nParagraph {i}\n\n"));
    }
    let mut viewer = MarkdownViewer::new(&md, None, Picker::halfblocks(), false);
    let theme = Theme::kitty();
    let mut terminal = Terminal::new(TestBackend::new(100, 14)).expect("backend");

    // Focus ToC and scroll down past viewport height (12 inner rows)
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .expect("draw");
    let _ = viewer.handle_key(key(KeyCode::Tab), &theme);
    for _ in 0..20 {
        let _ = viewer.handle_key(key(KeyCode::Char('j')), &theme);
    }
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .expect("draw scrolled toc");

    // Click top border (row 0) should NOT jump to Heading 1
    let before = viewer.toc_selected;
    let _ = viewer.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 4,
            row: 0,
            modifiers: KeyModifiers::NONE,
        },
        ratatui::layout::Rect::new(0, 0, 100, 14),
    );
    assert_eq!(viewer.toc_selected, before);

    // Click first visible inner item (row 1) should select the scrolled offset, NOT 0
    let _ = viewer.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 4,
            row: 1,
            modifiers: KeyModifiers::NONE,
        },
        ratatui::layout::Rect::new(0, 0, 100, 14),
    );
    assert!(
        viewer.toc_selected > 0,
        "scrolled ToC click must respect scroll offset"
    );
}

#[test]
fn test_tree_multidoc_yaml_reload_preserves_fold_and_recovers_from_syntax_error() {
    let multidoc = "---\nkind: Deployment\nmetadata:\n  name: api\n---\nkind: Service\nmetadata:\n  name: api-svc\n";
    let tree = TreeData::parse(multidoc, Format::Yaml).expect("multi-doc YAML");
    assert!(
        tree.nodes
            .iter()
            .any(|n| format_jsonpath(&tree, n.id) == "$[0].metadata.name")
    );
    assert!(
        tree.nodes
            .iter()
            .any(|n| format_jsonpath(&tree, n.id) == "$[1].metadata.name")
    );

    // Reload recovery from temporary syntax error & fold state preservation
    let valid_v1 = r#"{"a":{"b":{"c":{"deep":1}}},"x":2}"#;
    let mut viewer = TreeViewer::new(valid_v1, Format::Json);
    viewer.expand_all();
    let expanded_len = viewer.visible_len();
    assert!(expanded_len >= 6);

    // Reload valid v2 -> must preserve expanded deep branch!
    let valid_v2 = r#"{"a":{"b":{"c":{"deep":99}}},"x":2}"#;
    viewer.reload(valid_v2);
    assert_eq!(viewer.visible_len(), expanded_len);
    assert!(!viewer.raw_mode);

    // Simulate broken save -> falls back to raw_mode
    viewer.reload(r#"{"a": broken"#);
    assert!(viewer.raw_mode);

    // Simulate fixed save -> automatically recovers back to interactive tree!
    viewer.reload(valid_v2);
    assert!(!viewer.raw_mode);
    assert!(viewer.tree_data().is_some());
}

#[test]
fn test_scroll_clamping_never_overscrolls_past_bottom() {
    let theme = Theme::kitty();
    let mut terminal = Terminal::new(TestBackend::new(80, 20)).expect("backend");

    // CSV: 5 rows in 20-row viewport -> scroll_y must stay 0 even after Ctrl-d / ScrollDown
    let mut csv = CsvViewer::new("a,b\n1,2\n3,4\n5,6\n7,8\n9,10\n", false);
    terminal
        .draw(|f| csv.render(f, f.area(), &theme))
        .expect("draw");
    for _ in 0..10 {
        let _ = csv.handle_key(ctrl('d'), &theme);
    }
    assert_eq!(csv.scroll_y, 0);

    // Tree: 4 nodes in 20-row viewport -> scroll_y must stay 0
    let mut tree = TreeViewer::new(r#"{"a":1,"b":2,"c":3}"#, Format::Json);
    terminal
        .draw(|f| tree.render(f, f.area(), &theme))
        .expect("draw");
    for _ in 0..10 {
        let _ = tree.handle_key(ctrl('d'), &theme);
    }
    assert_eq!(tree.scroll_y, 0);

    // Text: 3 lines in 20-row viewport -> scroll_y must stay 0
    let mut tv = TextViewer::new("one\ntwo\nthree\n", "txt");
    terminal
        .draw(|f| tv.render(f, f.area(), &theme))
        .expect("draw");
    for _ in 0..10 {
        let _ = tv.handle_key(ctrl('d'), &theme);
    }
    assert_eq!(tv.scroll_y, 0);
}

#[test]
fn test_keybinding_fuzz_across_all_viewers() {
    let tabs = vec![
        DocumentTab::from_memory(
            "a.md".into(),
            "# Top\n\n> [!NOTE]\n> Hello\n\n```rs\nlet x = 1;\n```\n",
            Some(Format::Markdown),
            None,
            Picker::halfblocks(),
            false,
        ),
        DocumentTab::from_memory(
            "b.csv".into(),
            "k,v\nalpha,10\nbeta,20\n",
            Some(Format::Csv),
            None,
            Picker::halfblocks(),
            false,
        ),
        DocumentTab::from_memory(
            "c.json".into(),
            r#"{"nested":{"arr":[1,true,null,"hi"]}}"#,
            Some(Format::Json),
            None,
            Picker::halfblocks(),
            false,
        ),
        DocumentTab::from_memory(
            "d.txt".into(),
            "plain line 1\nplain line 2\n",
            Some(Format::Text),
            None,
            Picker::halfblocks(),
            false,
        ),
    ];

    let mut app = App::new(tabs, ThemeName::Kitty, false);
    let mut terminal = Terminal::new(TestBackend::new(90, 26)).expect("backend");

    let fuzz_keys = [
        KeyCode::Char('j'),
        KeyCode::Char('k'),
        KeyCode::Char('h'),
        KeyCode::Char('l'),
        KeyCode::Char('g'),
        KeyCode::Char('G'),
        KeyCode::Char('0'),
        KeyCode::Char('$'),
        KeyCode::Char('s'),
        KeyCode::Char('S'),
        KeyCode::Char('H'),
        KeyCode::Char('i'),
        KeyCode::Char('t'),
        KeyCode::Tab,
        KeyCode::Char('W'),
        KeyCode::Char('E'),
        KeyCode::Char('C'),
        KeyCode::Char('1'),
        KeyCode::Char('2'),
        KeyCode::Char('r'),
        KeyCode::Char('r'),
        KeyCode::Char('T'),
        KeyCode::Char('w'),
        KeyCode::Char('?'),
        KeyCode::Esc,
        KeyCode::Enter,
        KeyCode::Esc,
        KeyCode::Char('/'),
        KeyCode::Char('a'),
        KeyCode::Enter,
        KeyCode::Char('n'),
        KeyCode::Char('N'),
        KeyCode::Esc,
        KeyCode::PageDown,
        KeyCode::PageUp,
        KeyCode::Home,
        KeyCode::End,
    ];

    for tab_idx in 0..4 {
        app.active_tab = tab_idx;
        for &code in &fuzz_keys {
            app.handle_key(key(code));
            assert!(!app.should_quit);
            terminal.draw(|f| app.render(f)).expect("fuzz draw");
        }
        // Reset any modal/search before switching
        app.handle_key(key(KeyCode::Esc));
        app.handle_key(key(KeyCode::Esc));
    }
}
