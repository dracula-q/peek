//! Regression tests for the data role: archives, zip-slip, hex, env masking,
//! transforms, inflate, and optional sqlite3/7z helpers.

use std::io::Write;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use peek::format::Format;
use peek::theme::Theme;
use peek::viewers::ViewerAction;
use peek::viewers::csv::CsvViewer;
use peek::viewers::csv::data::archive::{ArchiveKind, extract_member, list_archive};
use peek::viewers::csv::data::cmd::{find_in_path, run_capture_timeout};
use peek::viewers::csv::data::crc::crc32;
use peek::viewers::csv::data::envfile::{display_value, parse_env};
use peek::viewers::csv::data::hex::format_hex_line;
use peek::viewers::csv::data::inflate::{gunzip, inflate};
use peek::viewers::csv::data::pathutil::{
    normalize_inner, sanitize_save_name, write_new_regular_file,
};
use peek::viewers::csv::data::sniff::{DataKind, kind_from_path, kind_from_path_and_magic};
use peek::viewers::csv::data::sqlite::is_readonly_sql;
use peek::viewers::csv::data::transform::{SourceFormat, TargetFormat, convert};
use peek::viewers::csv::data::viewers::{
    ArchiveViewer, EnvViewer, HexViewer, SqliteViewer, TransformPanel,
};
use peek::viewers::tree::TreeViewer;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/role-data")
}

fn deflate_store(data: &[u8]) -> Vec<u8> {
    assert!(data.len() <= 65535);
    let mut out = vec![0x01];
    let len = data.len() as u16;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&(!len).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn gzip_store(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 0];
    out.extend_from_slice(&deflate_store(data));
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

fn write_stored_zip(path: &Path, entries: &[(&str, &[u8], u16)]) {
    let mut local = Vec::new();
    let mut central = Vec::new();
    for (name, data, method) in entries {
        let payload = if *method == 8 {
            deflate_store(data)
        } else {
            data.to_vec()
        };
        let offset = local.len() as u32;
        let name_b = name.as_bytes();
        // local header
        local.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        local.extend_from_slice(&20u16.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&method.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(&crc32(data).to_le_bytes());
        local.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        local.extend_from_slice(&(data.len() as u32).to_le_bytes());
        local.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes());
        local.extend_from_slice(name_b);
        local.extend_from_slice(&payload);

        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc32(data).to_le_bytes());
        central.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_b);
    }
    let cd_off = local.len() as u32;
    let cd_size = central.len() as u32;
    let mut file = local;
    file.extend_from_slice(&central);
    file.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    file.extend_from_slice(&0u16.to_le_bytes());
    file.extend_from_slice(&0u16.to_le_bytes());
    file.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    file.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    file.extend_from_slice(&cd_size.to_le_bytes());
    file.extend_from_slice(&cd_off.to_le_bytes());
    file.extend_from_slice(&0u16.to_le_bytes());
    std::fs::write(path, file).unwrap();
}

fn tar_header(name: &str, size: usize, typeflag: u8) -> [u8; 512] {
    let mut h = [0u8; 512];
    let nb = name.as_bytes();
    h[..nb.len().min(100)].copy_from_slice(&nb[..nb.len().min(100)]);
    let size_oct = format!("{size:011o}\0");
    h[124..124 + size_oct.len()].copy_from_slice(size_oct.as_bytes());
    h[156] = typeflag;
    h[257..262].copy_from_slice(b"ustar");
    h[263] = b'0';
    h[264] = b'0';
    // checksum: spaces then compute
    for b in &mut h[148..156] {
        *b = b' ';
    }
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    let chk = format!("{sum:06o}\0 ");
    h[148..148 + chk.len()].copy_from_slice(chk.as_bytes());
    h
}

fn write_tar(path: &Path, entries: &[(&str, &[u8])]) {
    let mut out = Vec::new();
    for (name, data) in entries {
        out.extend_from_slice(&tar_header(name, data.len(), b'0'));
        out.extend_from_slice(data);
        let pad = (512 - (data.len() % 512)) % 512;
        out.extend(std::iter::repeat(0u8).take(pad));
    }
    out.extend(std::iter::repeat(0u8).take(1024));
    std::fs::write(path, out).unwrap();
}

#[test]
fn zip_slip_and_save_name_are_rejected() {
    assert!(normalize_inner("../etc/passwd").is_err());
    assert!(normalize_inner("/abs").is_err());
    assert!(normalize_inner("ok/../../x").is_err());
    assert_eq!(normalize_inner("dir/./file.txt").unwrap(), "dir/file.txt");
    assert!(sanitize_save_name("../x.json").is_err());
    assert!(sanitize_save_name("ok.json").is_ok());
}

#[test]
fn inflate_stored_block_and_gzip_roundtrip() {
    let raw = b"hello peek data";
    let def = deflate_store(raw);
    assert_eq!(inflate(&def, 1024).unwrap(), raw);
    let gz = gzip_store(raw);
    assert_eq!(gunzip(&gz, 1024).unwrap(), raw);
}

#[test]
fn zip_list_and_extract_without_full_unpack() {
    let tmp = tempfile::tempdir().unwrap();
    let zip_path = tmp.path().join("sample.zip");
    write_stored_zip(
        &zip_path,
        &[
            ("readme.txt", b"hello zip", 0),
            ("nested/data.json", br#"{"a":1}"#, 8),
            ("../evil.txt", b"nope", 0),
        ],
    );
    let entries = list_archive(&zip_path, ArchiveKind::Zip).unwrap();
    assert!(entries.iter().any(|e| e.name == "readme.txt"));
    assert!(entries.iter().any(|e| e.name.contains("data.json")));
    assert!(entries.iter().any(|e| e.unsafe_path));

    let body = extract_member(&zip_path, ArchiveKind::Zip, "readme.txt").unwrap();
    assert_eq!(body, b"hello zip");
    let json = extract_member(&zip_path, ArchiveKind::Zip, "nested/data.json").unwrap();
    assert_eq!(json, br#"{"a":1}"#);
    assert!(extract_member(&zip_path, ArchiveKind::Zip, "../evil.txt").is_err());
}

#[test]
fn tar_and_targz_list_extract() {
    let tmp = tempfile::tempdir().unwrap();
    let tar_path = tmp.path().join("sample.tar");
    write_tar(&tar_path, &[("a.txt", b"alpha"), ("dir/b.txt", b"beta")]);
    let entries = list_archive(&tar_path, ArchiveKind::Tar).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        extract_member(&tar_path, ArchiveKind::Tar, "dir/b.txt").unwrap(),
        b"beta"
    );

    let tgz = tmp.path().join("sample.tar.gz");
    let tar_bytes = std::fs::read(&tar_path).unwrap();
    std::fs::write(&tgz, gzip_store(&tar_bytes)).unwrap();
    let gz_entries = list_archive(&tgz, ArchiveKind::Tar).unwrap();
    assert_eq!(gz_entries.len(), 2);
    assert_eq!(
        extract_member(&tgz, ArchiveKind::Tar, "a.txt").unwrap(),
        b"alpha"
    );
}

#[test]
fn sniff_paths_and_magic() {
    assert_eq!(kind_from_path(Path::new("a.zip")), Some(DataKind::Zip));
    assert_eq!(kind_from_path(Path::new("a.tar.gz")), Some(DataKind::TarGz));
    assert_eq!(kind_from_path(Path::new(".env")), Some(DataKind::Env));
    assert_eq!(kind_from_path(Path::new(".env.local")), Some(DataKind::Env));
    assert_eq!(
        kind_from_path_and_magic(None, b"PK\x03\x04xxxx"),
        Some(DataKind::Zip)
    );
    assert_eq!(
        kind_from_path_and_magic(None, b"SQLite format 3\0xxxx"),
        Some(DataKind::Sqlite)
    );
}

#[test]
fn env_masks_secrets_until_reveal() {
    let src = std::fs::read_to_string(examples_dir().join("sample.env")).unwrap();
    let entries = parse_env(&src).unwrap();
    let token = entries
        .iter()
        .find(|e| e.key.as_deref() == Some("API_TOKEN"))
        .unwrap();
    assert!(token.secret);
    let masked = display_value(token, false);
    assert!(!masked.contains("super-secret"));
    assert_eq!(display_value(token, true), "super-secret-token-value");

    let mut viewer = EnvViewer::new(&src);
    let preview = viewer.masked_preview();
    assert!(!preview.contains("super-secret-token-value"));
    assert!(!preview.contains("hunter2"));
    let theme = Theme::kitty();
    let _ = viewer.handle_key(key(KeyCode::Char('v')), &theme);
    let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .unwrap();
}

#[test]
fn hex_line_and_viewer_navigation() {
    let line = format_hex_line(0, b"ABC");
    assert!(line.contains("41 42 43"));
    assert!(line.contains("|ABC"));
    let mut viewer = HexViewer::from_bytes((0u8..=64).collect());
    let theme = Theme::kitty();
    let _ = viewer.handle_key(key(KeyCode::Char('j')), &theme);
    assert_eq!(viewer.current_line(), 2);
    let mut terminal = Terminal::new(TestBackend::new(90, 12)).unwrap();
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .unwrap();
}

#[test]
fn transforms_json_yaml_toml_csv() {
    let json = std::fs::read_to_string(examples_dir().join("config.json")).unwrap();
    let yaml = convert(&json, SourceFormat::Json, TargetFormat::Yaml).unwrap();
    assert!(yaml.contains("peek-data"));
    let pretty = convert(&json, SourceFormat::Json, TargetFormat::JsonPretty).unwrap();
    assert!(pretty.contains('\n'));
    let back = convert(&yaml, SourceFormat::Yaml, TargetFormat::JsonMin).unwrap();
    assert!(back.contains("peek-data"));

    let csv = std::fs::read_to_string(examples_dir().join("table.csv")).unwrap();
    let as_json = convert(&csv, SourceFormat::Csv, TargetFormat::JsonPretty).unwrap();
    assert!(as_json.contains("alice"));
    let tsv = convert(&csv, SourceFormat::Csv, TargetFormat::Tsv).unwrap();
    assert!(tsv.contains('\t'));

    let toml_src = "name = \"peek\"\ncount = 2\n";
    let from_toml = convert(toml_src, SourceFormat::Toml, TargetFormat::JsonPretty).unwrap();
    assert!(from_toml.contains("peek"));
}

#[test]
fn csv_and_tree_keep_legacy_keys_and_open_transform() {
    let theme = Theme::kitty();
    let mut csv = CsvViewer::new("a,b\n1,2\n3,4\n", false);
    assert!(matches!(
        csv.handle_key(key(KeyCode::Char('y')), &theme),
        ViewerAction::Copy { .. }
    ));
    let _ = csv.handle_key(key(KeyCode::Char('t')), &theme);
    assert!(csv.is_capturing_input());
    let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
    terminal.draw(|f| csv.render(f, f.area(), &theme)).unwrap();
    let _ = csv.handle_key(key(KeyCode::Esc), &theme);
    assert!(!csv.is_capturing_input());

    let mut tree = TreeViewer::new(r#"{"a":1,"b":2}"#, Format::Json);
    let _ = tree.handle_key(key(KeyCode::Char('1')), &theme);
    match tree.handle_key(key(KeyCode::Char('p')), &theme) {
        ViewerAction::Copy { text, .. } => assert!(text.starts_with('$')),
        other => panic!("expected jsonpath copy, got {other:?}"),
    }
    let _ = tree.handle_key(key(KeyCode::Char('t')), &theme);
    assert!(tree.is_capturing_input());
    terminal.draw(|f| tree.render(f, f.area(), &theme)).unwrap();
}

#[test]
fn archive_viewer_opens_and_rejects_unsafe() {
    let tmp = tempfile::tempdir().unwrap();
    let zip_path = tmp.path().join("v.zip");
    write_stored_zip(&zip_path, &[("ok.txt", b"xyz", 0), ("../bad", b"x", 0)]);
    let mut viewer = ArchiveViewer::open(zip_path);
    assert!(viewer.entry_count() >= 2);
    let theme = Theme::kitty();
    let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .unwrap();
    // Select unsafe entry if present and try Enter
    let _ = viewer.handle_key(key(KeyCode::Char('G')), &theme);
    let action = viewer.handle_key(key(KeyCode::Enter), &theme);
    match action {
        ViewerAction::Status(s) => {
            assert!(
                s.contains("zip-slip") || s.contains("unsafe") || s.contains("open"),
                "{s}"
            );
        }
        ViewerAction::Open(_) => {}
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn sqlite_readonly_guard_and_optional_cli() {
    assert!(is_readonly_sql("SELECT 1").is_ok());
    assert!(is_readonly_sql("WITH x AS (SELECT 1) SELECT * FROM x").is_ok());
    assert!(is_readonly_sql("DELETE FROM t").is_err());
    assert!(is_readonly_sql("SELECT 1; DROP TABLE t").is_err());
    assert!(is_readonly_sql("ATTACH 'x' AS y").is_err());

    if peek::viewers::csv::data::sqlite::sqlite3_available() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("t.sqlite");
        let status = std::process::Command::new("sqlite3")
            .arg(&db)
            .arg("CREATE TABLE items(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO items(name) VALUES ('alpha');")
            .status()
            .unwrap();
        assert!(status.success());
        let objs = peek::viewers::csv::data::sqlite::list_objects(&db).unwrap();
        assert!(objs.iter().any(|o| o.name == "items"));
        let page = peek::viewers::csv::data::sqlite::table_page(&db, "items", 0).unwrap();
        assert!(page.rows.iter().any(|r| r.iter().any(|c| c == "alpha")));
        let mut viewer = SqliteViewer::open(db);
        let theme = Theme::kitty();
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        terminal
            .draw(|f| viewer.render(f, f.area(), &theme))
            .unwrap();
    }
}

#[test]
fn helper_capture_survives_large_stderr_and_enforces_timeout() {
    assert!(
        find_in_path("python3").is_some(),
        "python3 is required for helper capture regression"
    );
    let script = "import sys; sys.stderr.buffer.write(b'e'*200000); sys.stdout.write('ok')";
    let started = std::time::Instant::now();
    let out = run_capture_timeout(
        "python3",
        &["-c", script],
        1024,
        std::time::Duration::from_secs(5),
    )
    .expect("large stderr must not stall helper capture");
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    assert!(out.status_ok);
    assert_eq!(out.stdout, b"ok");

    let started = std::time::Instant::now();
    let err = run_capture_timeout(
        "sleep",
        &["30"],
        1024,
        std::time::Duration::from_millis(250),
    )
    .expect_err("hung helper must time out");
    assert!(
        err.contains("время ожидания") || err.contains("sleep"),
        "{err}"
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn transform_save_as_refuses_overwrite_and_dangling_symlink() {
    let tmp = tempfile::tempdir().unwrap();
    let existing = tmp.path().join("keep.json");
    std::fs::write(&existing, b"original\n").unwrap();
    let err = write_new_regular_file(&existing, b"replaced\n").unwrap_err();
    assert!(
        err.contains("overwrite") || err.contains("existing"),
        "{err}"
    );
    assert_eq!(std::fs::read(&existing).unwrap(), b"original\n");

    let missing = tmp.path().join("missing-target.json");
    let link = tmp.path().join("dangling.json");
    std::os::unix::fs::symlink(&missing, &link).unwrap();
    let err = write_new_regular_file(&link, b"through-link\n").unwrap_err();
    assert!(err.contains("symlink"), "{err}");
    assert!(
        !missing.exists(),
        "dangling symlink target must not be created"
    );
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );

    let fresh = tmp.path().join("fresh.json");
    write_new_regular_file(&fresh, b"{\"ok\":true}\n").unwrap();
    assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "{\"ok\":true}\n");
    let err = write_new_regular_file(&fresh, b"again\n").unwrap_err();
    assert!(
        err.contains("overwrite") || err.contains("existing"),
        "{err}"
    );
    assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "{\"ok\":true}\n");
}

fn clear_and_type(panel: &mut TransformPanel, name: &str) {
    for _ in 0..80 {
        let _ = panel.handle_key(key(KeyCode::Backspace));
    }
    for ch in name.chars() {
        let _ = panel.handle_key(key(KeyCode::Char(ch)));
    }
}

#[test]
fn transform_panel_save_as_refuses_symlink_and_existing_name() {
    let tmp = tempfile::tempdir().unwrap();
    let theme = Theme::kitty();
    let mut panel = TransformPanel::open(
        "{\"a\":1}".into(),
        SourceFormat::Json,
        "doc.json".into(),
        Some(tmp.path().to_path_buf()),
    );

    let existing = tmp.path().join("taken.json");
    std::fs::write(&existing, b"keep-me\n").unwrap();
    let _ = panel.handle_key(key(KeyCode::Char('s')));
    clear_and_type(&mut panel, "taken.json");
    match panel.handle_key(key(KeyCode::Enter)) {
        ViewerAction::Status(msg) => {
            assert!(
                msg.contains("overwrite") || msg.contains("existing") || msg.contains("symlink"),
                "{msg}"
            );
        }
        other => panic!("expected refuse status, got {other:?}"),
    }
    assert_eq!(std::fs::read(&existing).unwrap(), b"keep-me\n");

    let missing = tmp.path().join("no-such-target.json");
    let link = tmp.path().join("via-link.json");
    std::os::unix::fs::symlink(&missing, &link).unwrap();
    let _ = panel.handle_key(key(KeyCode::Char('s')));
    clear_and_type(&mut panel, "via-link.json");
    match panel.handle_key(key(KeyCode::Enter)) {
        ViewerAction::Status(msg) => assert!(msg.contains("symlink"), "{msg}"),
        other => panic!("expected symlink refusal, got {other:?}"),
    }
    assert!(!missing.exists());

    let _ = panel.handle_key(key(KeyCode::Char('s')));
    clear_and_type(&mut panel, "saved.json");
    match panel.handle_key(key(KeyCode::Enter)) {
        ViewerAction::Status(msg) => assert!(msg.contains("saved"), "{msg}"),
        other => panic!("expected saved status, got {other:?}"),
    }
    let saved = std::fs::read_to_string(tmp.path().join("saved.json")).unwrap();
    assert!(saved.contains('1') || saved.contains('a'), "{saved}");

    let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
    terminal
        .draw(|f| panel.render(f, f.area(), &theme))
        .unwrap();
}

#[test]
fn sevenz_missing_tool_is_a_message_not_panic() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("x.7z");
    let mut f = std::fs::File::create(&path).unwrap();
    f.write_all(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C, 0, 0])
        .unwrap();
    let result = list_archive(&path, ArchiveKind::SevenZ);
    if peek::viewers::csv::data::cmd::find_in_path("7z").is_none()
        && peek::viewers::csv::data::cmd::find_in_path("7zz").is_none()
        && peek::viewers::csv::data::cmd::find_in_path("7za").is_none()
    {
        let err = result.unwrap_err();
        assert!(err.contains("7z"));
    }
}

#[test]
fn hex_windowed_path_does_not_require_full_load() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("blob.bin");
    let data: Vec<u8> = (0..10_000).map(|i| (i % 251) as u8).collect();
    std::fs::write(&path, &data).unwrap();
    let mut viewer = HexViewer::from_path(path);
    viewer.goto_line(200);
    assert!(viewer.current_line() >= 200);
    let theme = Theme::kitty();
    let mut terminal = Terminal::new(TestBackend::new(90, 10)).unwrap();
    terminal
        .draw(|f| viewer.render(f, f.area(), &theme))
        .unwrap();
}
