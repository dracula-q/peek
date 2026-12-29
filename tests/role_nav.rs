//! Nav role regression tests.
//! Compiles `src/nav` through the standalone root so the suite runs before
//! the integrator exports `peek::nav`. After hookup the same sources are used.

use std::fs;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use tempfile::tempdir;

#[path = "../src/nav/standalone.rs"]
mod nav;

use nav::action::NavAction;
use nav::fuzzy::{fuzzy_match, fuzzy_score, rank};
use nav::gitignore::IgnoreIndex;
use nav::gitignore::exclusion_matches;
use nav::gitstatus::{GitMark, parse_porcelain_z};
use nav::palette::NavPalette;
use nav::pathutil::{find_project_root, resolve_under_root};
use nav::preview::load_preview_limited;
use nav::search::{SearchOptions, parse_exclusions, search_project};
use nav::symbols::{
    OutlineBackend, SymbolLang, extract_outline, extract_outline_from_path, extract_symbols,
    extract_symbols_heuristic, language_for_path,
};
use nav::tree::FileTree;
use nav::ui::NavViewer;
use nav::walk::{WalkOptions, index_files};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn fixture_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/role-nav")
}

fn write_file(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, body).unwrap();
}

fn sample_project() -> tempfile::TempDir {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_file(&root.join(".gitignore"), "*.log\nsecret.txt\nbuild/\n");
    write_file(&root.join("README.md"), "# demo\nhello nav\n");
    write_file(
        &root.join("src/main.rs"),
        "fn main() {\n    helper();\n}\nfn helper() {}\n",
    );
    write_file(
        &root.join("src/lib.py"),
        "def alpha():\n    return 1\nclass Box:\n    def open(self):\n        pass\n",
    );
    write_file(
        &root.join("web/app.js"),
        "function boot() {}\nclass Ui { render() {} }\n",
    );
    write_file(
        &root.join("cmd/main.go"),
        "package main\nfunc Hello() {}\ntype Item struct{}\n",
    );
    write_file(&root.join("skip.log"), "ignored\n");
    write_file(&root.join("secret.txt"), "nope\n");
    write_file(&root.join("build/out.txt"), "built\n");
    write_file(&root.join("notes.txt"), "alpha beta\nsearch-token-alpha\n");
    dir
}

#[test]
fn gitignore_star_negation_anchor_and_dir() {
    let dir = sample_project();
    let mut ign = IgnoreIndex::new(dir.path());
    assert!(ign.is_ignored("skip.log", false));
    assert!(ign.is_ignored("nested/skip.log", false));
    assert!(ign.is_ignored("secret.txt", false));
    assert!(ign.is_ignored("build", true));
    assert!(ign.is_ignored("build/out.txt", false));
    assert!(!ign.is_ignored("README.md", false));
    assert!(!ign.is_ignored("src/main.rs", false));
    assert!(ign.is_ignored(".git", true));
}

#[test]
fn gitignore_nested_and_unignore() {
    let dir = tempdir().unwrap();
    write_file(&dir.path().join(".gitignore"), "*.tmp\n");
    write_file(&dir.path().join("sub/.gitignore"), "!keep.tmp\n");
    write_file(&dir.path().join("sub/keep.tmp"), "ok");
    write_file(&dir.path().join("sub/drop.tmp"), "no");
    let mut ign = IgnoreIndex::new(dir.path());
    assert!(ign.is_ignored("drop.tmp", false));
    assert!(ign.is_ignored("sub/drop.tmp", false));
    assert!(!ign.is_ignored("sub/keep.tmp", false));
}

#[test]
fn gitignore_double_star_and_class() {
    assert!(nav::gitignore::glob_match("**/*.rs", "src/nav/mod.rs"));
    assert!(nav::gitignore::glob_match("*.rs", "main.rs"));
    assert!(!nav::gitignore::glob_match("*.rs", "main.py"));
    assert!(nav::gitignore::glob_match("file?.txt", "file1.txt"));
    assert!(nav::gitignore::glob_match("file[0-9].txt", "file7.txt"));
    assert!(!nav::gitignore::glob_match("file[0-9].txt", "filea.txt"));
}

#[test]
fn exclusion_globs_for_search() {
    assert!(exclusion_matches("*.lock", "Cargo.lock", false));
    assert!(exclusion_matches("target/**", "target/debug/peek", false));
    let pats = parse_exclusions("*.lock, target/** ; vendor");
    assert_eq!(pats, vec!["*.lock", "target/**", "vendor"]);
}

#[test]
fn fuzzy_ranks_filename_and_rejects_missing() {
    assert!(fuzzy_match("mnrs", "src/main.rs"));
    assert!(!fuzzy_match("zzz", "src/main.rs"));
    let a = fuzzy_score("main", "src/main.rs").unwrap();
    let b = fuzzy_score("main", "src/domain.rs").unwrap_or(i32::MIN);
    assert!(a > b);
    let items = ["readme.md", "src/main.rs", "src/lib.rs"];
    let hits = rank("lib", &items, |s| *s);
    assert_eq!(hits[0].index, 2);
}

#[test]
fn porcelain_z_parser_marks_files() {
    let raw = b" M src/main.rs\0?? notes.txt\0A  added.rs\0D  gone.rs\0R  new.rs\0old.rs\0UU conflict.rs\0";
    let marks = parse_porcelain_z(raw);
    assert_eq!(marks.get("src/main.rs"), Some(&GitMark::Modified));
    assert_eq!(marks.get("notes.txt"), Some(&GitMark::Untracked));
    assert_eq!(marks.get("added.rs"), Some(&GitMark::Added));
    assert_eq!(marks.get("gone.rs"), Some(&GitMark::Deleted));
    assert_eq!(marks.get("new.rs"), Some(&GitMark::Renamed));
    assert_eq!(marks.get("conflict.rs"), Some(&GitMark::Conflict));
}

#[test]
fn walk_respects_gitignore_and_skips_git_dir() {
    let dir = sample_project();
    fs::create_dir_all(dir.path().join(".git")).unwrap();
    write_file(&dir.path().join(".git/config"), "x");
    let mut ign = IgnoreIndex::new(dir.path());
    let idx = index_files(dir.path(), &mut ign, &WalkOptions::default());
    let rels: Vec<_> = idx.files.iter().map(|f| f.rel.as_str()).collect();
    assert!(rels.contains(&"README.md"));
    assert!(rels.contains(&"src/main.rs"));
    assert!(!rels.iter().any(|r| r.ends_with(".log")));
    assert!(!rels.contains(&"secret.txt"));
    assert!(!rels.iter().any(|r| r.starts_with("build/")));
    assert!(!rels.iter().any(|r| *r == ".git" || r.starts_with(".git/")));
}

#[test]
fn path_escape_is_rejected() {
    let root = Path::new("/tmp/project");
    assert!(resolve_under_root(root, Path::new("src/main.rs")).is_some());
    assert!(resolve_under_root(root, Path::new("../etc/passwd")).is_none());
    assert!(resolve_under_root(root, Path::new("/etc/passwd")).is_none());
}

#[test]
fn preview_truncates_and_detects_binary() {
    let dir = tempdir().unwrap();
    let text = dir.path().join("big.txt");
    let body: String = (0..50).map(|i| format!("line {i}\n")).collect();
    fs::write(&text, body).unwrap();
    let prev = load_preview_limited(&text, 10_000, 5);
    assert_eq!(prev.lines.len(), 5);
    assert!(prev.truncated);

    let bin = dir.path().join("blob.bin");
    fs::write(&bin, [0u8, 1, 2, 3]).unwrap();
    let prev = load_preview_limited(&bin, 100, 20);
    assert!(prev.binary);
}

#[test]
fn project_search_regex_exclusions_and_line_jump() {
    let dir = sample_project();
    let opts = SearchOptions {
        regex: true,
        case_sensitive: false,
        exclusions: vec!["notes.txt".into()],
        ..SearchOptions::default()
    };
    let found = search_project(dir.path(), "fn helper", &opts);
    assert!(found.error.is_none(), "{:?}", found.error);
    assert!(
        found
            .hits
            .iter()
            .any(|h| h.rel == "src/main.rs" && h.line == 4)
    );

    let skipped = search_project(dir.path(), "search-token-alpha", &opts);
    assert!(skipped.hits.is_empty());

    let bad = search_project(dir.path(), "(", &SearchOptions::default());
    assert!(bad.error.is_some());

    let lit = search_project(
        dir.path(),
        "search-token-alpha",
        &SearchOptions {
            regex: false,
            ..SearchOptions::default()
        },
    );
    assert_eq!(lit.hits.len(), 1);
    assert_eq!(lit.hits[0].line, 2);
}

#[test]
fn search_skips_ignored_and_binary() {
    let dir = sample_project();
    fs::write(dir.path().join("blob.bin"), [0u8, 9, 9]).unwrap();
    write_file(&dir.path().join("skip.log"), "search-token-alpha\n");
    let found = search_project(dir.path(), "search-token-alpha", &SearchOptions::default());
    assert!(found.hits.iter().all(|h| h.rel != "skip.log"));
    assert!(found.hits.iter().any(|h| h.rel == "notes.txt"));
}

#[test]
fn symbols_rust_python_js_go() {
    let rust = extract_symbols(
        SymbolLang::Rust,
        "pub struct Engine {}\nimpl Engine {\n    pub fn start(&self) {}\n}\nfn helper() {}\nconst LIMIT: usize = 1;\n",
    );
    assert!(
        rust.iter()
            .any(|s| s.kind == "struct_item" && s.name == "Engine")
    );
    assert!(rust.iter().any(|s| s.kind == "impl_item"));
    assert!(rust.iter().any(|s| s.name == "start" && s.line == 3));
    assert!(rust.iter().any(|s| s.name == "helper" && s.line == 5));
    assert!(
        rust.iter()
            .any(|s| s.kind == "const_item" && s.name == "LIMIT")
    );

    let py = extract_symbols(
        SymbolLang::Python,
        "class App:\n    def run(self):\n        def inner():\n            pass\n\ndef main():\n    pass\n",
    );
    assert!(
        py.iter()
            .any(|s| s.kind == "class_definition" && s.name == "App")
    );
    assert!(py.iter().any(|s| s.name == "run" && s.depth == 1));
    assert!(py.iter().any(|s| s.name == "inner" && s.depth == 2));
    assert!(py.iter().any(|s| s.name == "main" && s.line == 6));

    let js = extract_symbols(
        SymbolLang::JavaScript,
        "export function boot() {}\nclass Widget {\n  render() {}\n}\nconst tick = () => 2;\n",
    );
    assert!(js.iter().any(|s| s.name == "boot"));
    assert!(
        js.iter()
            .any(|s| s.kind == "class_declaration" && s.name == "Widget")
    );
    assert!(
        js.iter()
            .any(|s| s.kind == "method_definition" && s.name == "render")
    );
    assert!(js.iter().any(|s| s.name == "tick"));

    let go = extract_symbols(
        SymbolLang::Go,
        "package main\ntype Server struct{}\nfunc NewServer() *Server { return nil }\nfunc (s *Server) Start() {}\n",
    );
    assert!(
        go.iter()
            .any(|s| s.kind == "type_spec" && s.name == "Server")
    );
    assert!(go.iter().any(|s| s.name == "NewServer"));
    assert!(
        go.iter()
            .any(|s| s.kind == "method_declaration" && s.name == "Start")
    );

    assert_eq!(language_for_path(Path::new("a.rs")), Some(SymbolLang::Rust));
    assert_eq!(
        language_for_path(Path::new("a.ts")),
        Some(SymbolLang::JavaScript)
    );
    assert!(language_for_path(Path::new("a.md")).is_none());

    for lang in [
        SymbolLang::Rust,
        SymbolLang::Python,
        SymbolLang::JavaScript,
        SymbolLang::Go,
    ] {
        let src = match lang {
            SymbolLang::Rust => "fn main() {}\n",
            SymbolLang::Python => "def main():\n    pass\n",
            SymbolLang::JavaScript => "function main() {}\n",
            SymbolLang::Go => "package main\nfunc main() {}\n",
        };
        let outline = extract_outline(lang, src);
        assert_eq!(
            outline.backend,
            OutlineBackend::TreeSitter,
            "{} outline must use Tree-sitter",
            lang.label()
        );
        assert!(outline.symbols.iter().any(|s| s.name == "main"));
    }
}

#[test]
fn symbols_ignore_matches_inside_strings_and_comments() {
    let rust = extract_symbols(
        SymbolLang::Rust,
        "// fn fake() {}\nfn real() {\n    let s = \"fn also_fake()\";\n}\n",
    );
    assert!(rust.iter().any(|s| s.name == "real"));
    assert!(
        !rust
            .iter()
            .any(|s| s.name == "fake" || s.name == "also_fake")
    );
}

#[test]
fn tree_sitter_outline_ignores_python_docstring_defs() {
    let src = "def real():\n    \"\"\"\n    def fake():\n        pass\n    \"\"\"\n    return 1\n";
    let outline = extract_outline(SymbolLang::Python, src);
    assert_eq!(outline.backend, OutlineBackend::TreeSitter);
    assert!(outline.symbols.iter().any(|s| s.name == "real"));
    assert!(
        !outline.symbols.iter().any(|s| s.name == "fake"),
        "Tree-sitter must not treat a docstring as a definition: {:?}",
        outline.symbols
    );

    let heuristic = extract_symbols_heuristic(SymbolLang::Python, src);
    assert!(
        heuristic.iter().any(|s| s.name == "fake"),
        "heuristic fallback is a separate scanner and may see docstring lines"
    );
}

#[test]
fn tree_sitter_outline_finds_unicode_rust_fn_and_jump_target() {
    let src = "fn привет() {}\nfn main() {\n    привет();\n}\n";
    let outline = extract_outline(SymbolLang::Rust, src);
    assert_eq!(outline.backend, OutlineBackend::TreeSitter);
    let hello = outline
        .symbols
        .iter()
        .find(|s| s.name == "привет")
        .expect("unicode function name");
    assert_eq!(hello.kind, "function_item");
    assert_eq!(hello.line, 1);
    assert!(hello.column >= 1);
    let main = outline
        .symbols
        .iter()
        .find(|s| s.name == "main")
        .expect("main");
    assert_eq!(main.line, 2);
}

#[test]
fn tree_sitter_outline_js_template_and_go_raw_string() {
    let js = extract_outline(
        SymbolLang::JavaScript,
        "const s = `\nfunction fake() {}\n`;\nfunction real() {}\n",
    );
    assert_eq!(js.backend, OutlineBackend::TreeSitter);
    assert!(js.symbols.iter().any(|s| s.name == "real"));
    assert!(!js.symbols.iter().any(|s| s.name == "fake"));

    let go = extract_outline(
        SymbolLang::Go,
        "package main\nvar s = `\nfunc Fake() {}\n`\nfunc Real() {}\n",
    );
    assert_eq!(go.backend, OutlineBackend::TreeSitter);
    assert!(go.symbols.iter().any(|s| s.name == "Real"));
    assert!(!go.symbols.iter().any(|s| s.name == "Fake"));
}

#[test]
fn typescript_outline_from_path_uses_tree_sitter() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("app.ts");
    write_file(
        &path,
        "interface Box { n: number }\nfunction open(): void {}\nclass Ui { render(): void {} }\n",
    );
    let outline = extract_outline_from_path(&path).unwrap();
    assert_eq!(outline.backend, OutlineBackend::TreeSitter);
    assert!(
        outline
            .symbols
            .iter()
            .any(|s| s.kind == "interface_declaration" && s.name == "Box")
    );
    assert!(outline.symbols.iter().any(|s| s.name == "open"));
    assert!(outline.symbols.iter().any(|s| s.name == "Ui"));
    assert!(outline.symbols.iter().any(|s| s.name == "render"));
}

#[test]
fn fixture_outline_files_parse() {
    let root = fixture_root();
    let rs = nav::symbols::extract_symbols_from_path(&root.join("src/lib.rs")).unwrap();
    assert!(rs.iter().any(|s| s.name == "Engine"));
    let py = nav::symbols::extract_symbols_from_path(&root.join("src/app.py")).unwrap();
    assert!(py.iter().any(|s| s.name == "App"));
    let js = nav::symbols::extract_symbols_from_path(&root.join("web/index.js")).unwrap();
    assert!(js.iter().any(|s| s.name == "boot"));
    let go = nav::symbols::extract_symbols_from_path(&root.join("cmd/main.go")).unwrap();
    assert!(go.iter().any(|s| s.name == "Server"));
}

#[test]
fn file_tree_expand_preview_and_hide_ignored() {
    let dir = sample_project();
    let mut tree = FileTree::open(dir.path());
    let names: Vec<_> = tree.rows().iter().map(|r| r.name.clone()).collect();
    assert!(names.iter().any(|n| n == "src"));
    assert!(!names.iter().any(|n| n == "skip.log"));
    let src_idx = tree.rows().iter().position(|r| r.name == "src").unwrap();
    tree.selected = src_idx;
    tree.expand_selected();
    assert!(tree.rows().iter().any(|r| r.rel == "src/main.rs"));
    tree.reveal(&dir.path().join("src/main.rs"));
    assert_eq!(tree.selected_row().unwrap().rel, "src/main.rs");
}

#[test]
fn nav_viewer_keys_fuzzy_search_outline_and_open() {
    let dir = sample_project();
    let mut view = NavViewer::open_directory(dir.path());
    assert!(!view.is_capturing_input());

    // Move onto src and expand.
    let src_idx = view
        .tree
        .rows()
        .iter()
        .position(|r| r.name == "src")
        .unwrap();
    view.tree.selected = src_idx;
    let _ = view.handle_key(key(KeyCode::Char('l')));
    assert!(view.tree.rows().iter().any(|r| r.rel == "src/main.rs"));

    view.tree.reveal(&dir.path().join("src/main.rs"));
    let action = view.handle_key(key(KeyCode::Enter));
    match action {
        NavAction::OpenPath {
            path,
            new_tab,
            preview,
            ..
        } => {
            assert!(path.ends_with("src/main.rs"));
            assert!(new_tab);
            assert!(!preview);
        }
        other => panic!("expected open, got {other:?}"),
    }

    let _ = view.handle_key(key(KeyCode::Char('/')));
    assert!(view.is_capturing_input());
    for c in "main".chars() {
        let _ = view.handle_key(key(KeyCode::Char(c)));
    }
    let action = view.handle_key(key(KeyCode::Enter));
    match action {
        NavAction::OpenPath { path, .. } => assert!(path.ends_with("main.rs")),
        other => panic!("fuzzy open failed: {other:?}"),
    }

    let _ = view.handle_key(key(KeyCode::Char('f')));
    assert!(view.is_capturing_input());
    for c in "fn helper".chars() {
        let _ = view.handle_key(key(KeyCode::Char(c)));
    }
    let status = view.handle_key(key(KeyCode::Enter));
    match status {
        NavAction::Status(msg) => assert!(msg.contains("hit"), "{msg}"),
        other => panic!("search run failed: {other:?}"),
    }
    let jump = view.handle_key(key(KeyCode::Enter));
    match jump {
        NavAction::OpenPath { line, path, .. } => {
            assert!(path.ends_with("main.rs"));
            assert_eq!(line, Some(4));
        }
        other => panic!("search jump failed: {other:?}"),
    }
    let _ = view.handle_key(key(KeyCode::Esc));

    view.tree.reveal(&dir.path().join("src/main.rs"));
    let _ = view.handle_key(key(KeyCode::Char('o')));
    let jump = view.handle_key(key(KeyCode::Enter));
    match jump {
        NavAction::Jump { line, path, .. } => {
            assert!(path.ends_with("main.rs"));
            assert!(line >= 1);
        }
        other => panic!("outline jump failed: {other:?}"),
    }
}

#[test]
fn nav_viewer_renders_tree_and_preview() {
    let dir = sample_project();
    let mut view = NavViewer::open_directory(dir.path());
    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| view.render(frame, frame.area(), &NavPalette::default()))
        .unwrap();
    let buf = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            text.push_str(buf[(x, y)].symbol());
        }
        text.push('\n');
    }
    assert!(text.contains("files"), "{text}");
    assert!(text.contains("src") || text.contains("README"), "{text}");
}

#[test]
fn mouse_click_selects_tree_row() {
    let dir = sample_project();
    let mut view = NavViewer::open_directory(dir.path());
    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| view.render(frame, frame.area(), &NavPalette::default()))
        .unwrap();
    let mouse = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 3,
        row: 2,
        modifiers: KeyModifiers::NONE,
    };
    let _ = view.handle_mouse(mouse, ratatui::layout::Rect::new(0, 0, 80, 24));
    assert!(view.tree.selected_row().is_some());
}

#[test]
fn find_project_root_prefers_git() {
    let dir = tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".git")).unwrap();
    write_file(&dir.path().join("src/a.rs"), "fn a() {}");
    let root = find_project_root(&dir.path().join("src/a.rs"));
    assert_eq!(root, dir.path());
}

#[test]
fn nav_commands_are_stable() {
    let cmds = nav::cmds::nav_commands();
    assert!(cmds.iter().any(|c| c.id == "nav.fuzzy"));
    assert!(cmds.iter().any(|c| c.id == "nav.search"));
    assert!(cmds.iter().any(|c| c.id == "nav.outline"));
}

#[test]
fn git_status_missing_or_repo_does_not_panic() {
    let dir = sample_project();
    let map = nav::gitstatus::load_git_status(dir.path());
    // Temp dir is usually not a repo; either way the tree must stay usable.
    let _ = map.available;
    let _ = map.mark_for("README.md");
}

#[test]
fn large_search_file_is_skipped_by_cap() {
    let dir = tempdir().unwrap();
    write_file(&dir.path().join("small.txt"), "needle\n");
    let big = dir.path().join("big.txt");
    let mut body = String::from("needle\n");
    body.push_str(&"x".repeat(4096));
    fs::write(&big, body).unwrap();
    let found = search_project(
        dir.path(),
        "needle",
        &SearchOptions {
            max_file_bytes: 64,
            regex: false,
            ..SearchOptions::default()
        },
    );
    assert!(found.hits.iter().any(|h| h.rel == "small.txt"));
    assert!(found.hits.iter().all(|h| h.rel != "big.txt"));
    assert!(found.files_skipped >= 1);
}
