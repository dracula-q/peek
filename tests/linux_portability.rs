//! Portability checks that must pass without Fish and without Kitty.
//! No network. PTY uses POSIX/libc only.

#![cfg(target_os = "linux")]

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use clap::Parser;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui_image::picker::{Picker, ProtocolType};

use peek::app::App;
use peek::cli::{Cli, generate_completions};
use peek::clipboard::format_osc52;
use peek::theme::{Theme, ThemeName};
use peek::viewers::DocumentTab;
use peek::viewers::image::ImageViewer;
use peek::viewers::markdown::MarkdownViewer;
use peek::viewers::markdown::images::{ImageEntry, ImageManager};

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn peek_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_peek"))
}

fn examples_dir() -> PathBuf {
    manifest_dir().join("examples")
}

fn isolated_env(cmd: &mut Command, home: &Path) {
    cmd.env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("PEEK_STATE_DIR", home.join("peek-state"))
        .env("TERM", "xterm-256color")
        .env("SHELL", "/bin/bash")
        .env_remove("KITTY_WINDOW_ID")
        .env_remove("KITTY_PID")
        .env_remove("KITTY_INSTALLATION_DIR")
        .env_remove("FISH_VERSION")
        .env_remove("FISH_PID")
        .env_remove("WEZTERM_EXECUTABLE")
        .env_remove("KONSOLE_VERSION");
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

fn read_to_string(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn image_entry_kind(entry: &ImageEntry) -> &'static str {
    match entry {
        ImageEntry::Loaded { .. } => "loaded",
        ImageEntry::Remote { .. } => "remote",
        ImageEntry::Missing { .. } => "missing",
    }
}

#[test]
fn docs_linux_states_portable_linux_terminals() {
    let text = read_to_string(&manifest_dir().join("docs/linux.md"));
    assert!(
        text.contains("большинстве Linux-терминалов"),
        "docs/linux.md must state that peek runs on most Linux terminals"
    );
    assert!(text.contains("Fish, Kitty и Arch Linux не обязательны"));
    assert!(text.contains("```bash"));
    assert!(text.contains("Автодополнения Zsh"));
    assert!(
        text.contains("```fish"),
        "Fish examples must stay available"
    );
    assert!(text.contains("halfblocks"));
    assert!(text.contains("wl-paste"));
    assert!(text.contains("OSC 52"));
    assert!(text.contains("которые здесь не запускались"));
    assert!(
        !text.lines().any(|line| line.contains("| `mmdc` |")),
        "docs/linux.md must not list mmdc as an optional tool"
    );
    assert!(text.contains("встроенной Unicode-схемой"));
    assert!(text.contains("без `mmdc`, Chromium"));
    assert!(text.contains("Открытие PDF может запустить"));
}

#[test]
fn readme_tagline_is_not_arch_kitty_fish_exclusive() {
    let readme = read_to_string(&manifest_dir().join("README.md"));
    let tagline = readme
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .expect("README tagline");
    assert!(
        !tagline.contains("Arch Linux + Kitty + Fish"),
        "integrator must rewrite the README tagline; current: {tagline}"
    );
    assert!(
        tagline.contains("Linux"),
        "README tagline should mention Linux terminals; current: {tagline}"
    );
    assert!(
        !readme.lines().any(|line| line.contains("| `mmdc` |")),
        "README must not list mmdc as an optional tool"
    );
    assert!(readme.contains("Mermaid рисуется внутри Peek"));
    assert!(readme.contains("Внешние `mmdc`"));
    assert!(readme.contains("Открытие PDF — запрос просмотра этого документа"));
    assert!(readme.contains("docs/role-md.md"));
}

#[test]
fn cli_help_does_not_require_kitty_or_fish() {
    let out = Command::new(peek_bin())
        .arg("--help")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("peek --help");
    assert!(
        out.status.success(),
        "peek --help failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(
        !help.contains("Arch Linux + Kitty + Fish"),
        "CLI help still claims Arch + Kitty + Fish"
    );
    assert!(
        !help.contains("for Kitty"),
        "CLI about still says the viewer is for Kitty only"
    );
    assert!(help.contains("peek") || help.contains("Usage") || help.contains("FILE"));
}

#[test]
fn version_and_help_work_without_tty_fish_or_kitty() {
    let home = tempfile::tempdir().unwrap();
    for arg in ["--help", "--version"] {
        let mut cmd = Command::new(peek_bin());
        isolated_env(&mut cmd, home.path());
        let out = cmd
            .arg(arg)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap_or_else(|e| panic!("spawn peek {arg}: {e}"));
        assert!(
            out.status.success(),
            "peek {arg} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(!stdout.is_empty(), "peek {arg} printed nothing");
    }
}

#[test]
fn completions_bash_zsh_and_fish_without_those_shells() {
    let home = tempfile::tempdir().unwrap();
    let cases = [
        ("bash", &["_peek", "complete"][..]),
        ("zsh", &["#compdef peek"][..]),
        ("fish", &["complete -c peek"][..]),
    ];
    for (shell, needles) in cases {
        let mut cmd = Command::new(peek_bin());
        isolated_env(&mut cmd, home.path());
        let out = cmd
            .args(["--completions", shell])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap_or_else(|e| panic!("peek --completions {shell}: {e}"));
        assert!(
            out.status.success(),
            "completions {shell} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let script = String::from_utf8_lossy(&out.stdout);
        for needle in needles {
            assert!(
                script.contains(needle),
                "completions {shell} missing {needle:?}"
            );
        }
        assert!(script.contains("format") || script.contains("--format") || script.contains("-f"));
    }

    let bash = generate_completions(clap_complete::Shell::Bash);
    let zsh = generate_completions(clap_complete::Shell::Zsh);
    let fish = generate_completions(clap_complete::Shell::Fish);
    assert!(bash.contains("peek"));
    assert!(zsh.contains("peek"));
    assert!(fish.contains("complete -c peek"));
}

#[test]
fn tui_requires_terminal_stdout_with_clear_error() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("note.txt");
    fs::write(&file, "portable text\n").unwrap();
    let mut cmd = Command::new(peek_bin());
    isolated_env(&mut cmd, home.path());
    let out = cmd
        .arg(&file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn peek without tty");
    assert!(!out.status.success());
    let err = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        err.contains("interactive terminal"),
        "expected terminal error, got: {err}"
    );
}

#[test]
fn cli_parses_without_fish_specific_syntax() {
    let cli = Cli::try_parse_from(["peek", "README.md", "src/main.rs"]).expect("plain files");
    assert_eq!(cli.files.len(), 2);
    let cli = Cli::try_parse_from(["peek", "--completions", "bash"]).expect("bash completions");
    assert!(cli.completions.is_some());
}

#[test]
fn halfblocks_is_the_non_kitty_image_fallback() {
    let picker = Picker::halfblocks();
    assert_eq!(picker.protocol_type(), ProtocolType::Halfblocks);

    let png = examples_dir().join("banner.png");
    let viewer = ImageViewer::from_file(&png, picker);
    assert!(viewer.is_loaded(), "banner.png should load without Kitty");
    assert_eq!(viewer.protocol_label(), "Halfblocks");

    let tab = DocumentTab::from_file(png, None, Picker::halfblocks(), false).expect("open banner");
    let mut app = App::new(vec![tab], ThemeName::Kitty, false);
    let mut terminal = Terminal::new(TestBackend::new(110, 32)).unwrap();
    terminal.draw(|frame| app.render(frame)).unwrap();
    let screen = buffer_text(&terminal);
    assert!(
        screen.contains("banner.png") && screen.contains("PNG"),
        "halfblocks image UI missing banner metadata: {screen}"
    );
}

#[test]
fn markdown_and_text_render_on_halfblocks_without_kitty() {
    let md = "# Portable\n\nHello from a dumb terminal.\n\n![x](https://example.invalid/a.png)\n";
    let mut viewer = MarkdownViewer::new(md, None, Picker::halfblocks(), true);
    let theme = Theme::kitty();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| viewer.render(frame, frame.area(), &theme))
        .unwrap();
    let screen = buffer_text(&terminal);
    assert!(
        screen.contains("Portable"),
        "markdown heading missing: {screen}"
    );
    assert!(screen.contains("Hello from a dumb terminal."));

    let tab = DocumentTab::from_file(
        manifest_dir().join("README.md"),
        None,
        Picker::halfblocks(),
        false,
    )
    .expect("README.md opens as a local file");
    assert_eq!(tab.format, peek::format::Format::Markdown);
    assert!(tab.viewer.is_markdown());
    let mut app = App::new(vec![tab], ThemeName::Kitty, false);
    let mut app_term = Terminal::new(TestBackend::new(100, 30)).unwrap();
    app_term.draw(|frame| app.render(frame)).unwrap();
    let screen = buffer_text(&app_term);
    assert!(!screen.trim().is_empty());
    assert!(
        screen.contains("[MD]"),
        "README.md must render in Markdown mode: {screen}"
    );
    assert!(
        !screen.contains("[HEX]"),
        "README.md must not open as hex: {screen}"
    );
}

#[test]
fn markdown_remote_image_is_not_fetched() {
    let mut mgr = ImageManager::new(Picker::halfblocks());
    let parsed = peek::viewers::markdown::parser::parse_markdown(
        "![remote](https://example.invalid/never.png)\n",
    );
    mgr.load_all(&parsed.images, None);
    match mgr.get(0) {
        Some(entry @ ImageEntry::Remote { url, .. }) => {
            assert_eq!(image_entry_kind(entry), "remote");
            assert!(url.starts_with("https://example.invalid/"));
        }
        Some(entry) => panic!(
            "expected remote image placeholder, got {}",
            image_entry_kind(entry)
        ),
        None => panic!("expected remote image placeholder, got none"),
    }
    assert_eq!(mgr.protocol_label(), "Halfblocks");
}

#[test]
fn osc52_copy_fallback_does_not_need_kitty() {
    let seq = format_osc52("portable");
    assert!(seq.starts_with("\u{1b}]52;c;"));
    assert!(seq.ends_with('\u{7}'));
    assert!(!seq.to_ascii_lowercase().contains("kitty"));
}

#[test]
fn default_theme_name_kitty_is_a_color_scheme() {
    assert_eq!(ThemeName::Kitty.label(), "kitty");
    let theme = Theme::kitty();
    assert_eq!(theme.name, ThemeName::Kitty);
}

#[test]
fn pty_text_file_starts_and_quits_without_kitty_or_fish() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("plain.txt");
    fs::write(&file, "hello portable linux terminal\nsecond line\n").unwrap();
    let output = pty_run(
        home.path(),
        &[file.to_str().unwrap()],
        Duration::from_secs(8),
        PtyPath::default(),
    );
    assert!(
        output.started,
        "TUI did not start on PTY without Kitty/Fish. output:\n{}",
        output.transcript
    );
    assert!(
        output.exited_ok,
        "peek did not quit cleanly. status={:?} output:\n{}",
        output.status, output.transcript
    );
}

#[test]
fn pty_project_readme_opens_as_markdown_without_format_flag() {
    let home = tempfile::tempdir().unwrap();
    let readme = manifest_dir().join("README.md");
    let bytes = fs::read(&readme).expect("read project README.md");
    assert!(
        bytes.len() > 8192,
        "README.md must be larger than the open sniff window"
    );
    assert!(bytes.starts_with(b"# peek"));
    assert!(std::str::from_utf8(&bytes).is_ok());

    let output = pty_run(
        home.path(),
        &[readme.to_str().unwrap()],
        Duration::from_secs(10),
        PtyPath::default(),
    );
    assert!(
        output.started,
        "README TUI did not start. output:\n{}",
        output.transcript
    );
    assert!(
        output.exited_ok,
        "README peek did not quit. status={:?} output:\n{}",
        output.status, output.transcript
    );
    assert!(
        output.transcript.contains("[MD]"),
        "README.md must open in Markdown mode without -f. output:\n{}",
        output.transcript
    );
    assert!(
        !output.transcript.contains("[HEX]"),
        "README.md must not open as hex. output:\n{}",
        output.transcript
    );
}

#[test]
fn pty_markdown_falls_back_without_kitty_graphics() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("note.md");
    fs::write(&file, "# Fallback heading\n\nBody without Kitty.\n").unwrap();
    let output = pty_run(
        home.path(),
        &[file.to_str().unwrap()],
        Duration::from_secs(10),
        PtyPath::default(),
    );
    assert!(
        output.started,
        "Markdown TUI did not start without Kitty. output:\n{}",
        output.transcript
    );
    assert!(
        output.exited_ok,
        "Markdown peek did not quit. status={:?} output:\n{}",
        output.status, output.transcript
    );
}

#[test]
fn pty_piped_stdin_starts_without_opening_dev_tty() {
    let home = tempfile::tempdir().unwrap();
    let output = pty_run_piped_stdin(
        home.path(),
        b"PIPE_STDIN_MARKER live line\n",
        Duration::from_secs(10),
    );
    assert!(
        !output.transcript.contains("Permission denied")
            && !output
                .transcript
                .contains("Failed to enable terminal raw mode"),
        "piped stdin must not fail raw mode via /dev/tty. output:\n{}",
        output.transcript
    );
    assert!(
        output.started,
        "piped stdin TUI did not start. output:\n{}",
        output.transcript
    );
    assert!(
        output.transcript.contains("PIPE_STDIN_MARKER"),
        "piped stdin text missing before quit. output:\n{}",
        output.transcript
    );
    assert!(
        output.exited_ok,
        "piped stdin peek did not quit cleanly. status={:?} output:\n{}",
        output.status, output.transcript
    );
}

#[test]
fn clipboard_without_wl_paste_fails_clearly_on_pty() {
    let home = tempfile::tempdir().unwrap();
    let empty_path = home.path().join("empty-bin");
    fs::create_dir_all(&empty_path).unwrap();
    let output = pty_run(
        home.path(),
        &["--clipboard"],
        Duration::from_secs(6),
        PtyPath {
            path: Some(empty_path),
            send_quit: false,
        },
    );
    let text = output.transcript.to_ascii_lowercase();
    assert!(
        text.contains("wl-paste") || text.contains("clipboard") || text.contains("wl-clipboard"),
        "expected clipboard helper error, got:\n{}",
        output.transcript
    );
    assert!(
        output.exited,
        "peek --clipboard without wl-paste should exit, not hang"
    );
}

struct PtyPath {
    path: Option<PathBuf>,
    send_quit: bool,
}

impl Default for PtyPath {
    fn default() -> Self {
        Self {
            path: None,
            send_quit: true,
        }
    }
}

struct PtyOutcome {
    started: bool,
    exited: bool,
    exited_ok: bool,
    status: Option<std::process::ExitStatus>,
    transcript: String,
}

fn pty_run(home: &Path, args: &[&str], timeout: Duration, opts: PtyPath) -> PtyOutcome {
    let mut pty = LinuxPty::open().expect("allocate Linux PTY");
    pty.set_winsize(40, 120).expect("TIOCSWINSZ");

    let slave = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(0x100) // O_NOCTTY: do not steal the test runner's controlling terminal
            .open(&pty.slave_path)
            .unwrap_or_else(|e| panic!("open slave {}: {e}", pty.slave_path.display()))
    };
    let slave_out = slave.try_clone().unwrap();
    let slave_err = slave.try_clone().unwrap();

    let mut cmd = Command::new(peek_bin());
    isolated_env(&mut cmd, home);
    cmd.args(args)
        .stdin(Stdio::from(slave))
        .stdout(Stdio::from(slave_out))
        .stderr(Stdio::from(slave_err))
        .env_remove("WAYLAND_DISPLAY");
    if let Some(path) = &opts.path {
        cmd.env("PATH", path);
    }

    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            unsafe {
                if linux_pty::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if linux_pty::ioctl(0, linux_pty::TIOCSCTTY, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }

    let mut child = cmd.spawn().expect("spawn peek on PTY");
    let mut master = pty.into_master_file();
    linux_pty::set_nonblocking(master_fd(&master)).expect("nonblocking master");

    let start = Instant::now();
    let mut transcript = Vec::new();
    let mut started = false;
    let mut sent_quit = false;
    let mut status = None;
    let mut answered_dsr = 0usize;

    while start.elapsed() < timeout {
        drain_master(&mut master, &mut transcript);
        answer_cursor_queries(&mut master, &transcript, &mut answered_dsr);
        let text = String::from_utf8_lossy(&transcript);
        if !started && tui_started(&text) {
            started = true;
            if opts.send_quit && !sent_quit {
                let _ = master.write_all(b"q");
                let _ = master.flush();
                sent_quit = true;
            }
        }
        match child.try_wait() {
            Ok(Some(st)) => {
                status = Some(st);
                break;
            }
            Ok(None) => {}
            Err(err) => panic!("wait peek: {err}"),
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    drain_master(&mut master, &mut transcript);
    if status.is_none() {
        let _ = child.kill();
        status = child.wait().ok();
    } else {
        let _ = child.wait();
    }
    drain_master(&mut master, &mut transcript);

    let transcript = String::from_utf8_lossy(&transcript).into_owned();
    let exited = status.is_some();
    let exited_ok = status.as_ref().is_some_and(|s| s.success());
    PtyOutcome {
        started,
        exited,
        exited_ok,
        status,
        transcript,
    }
}

fn pty_run_piped_stdin(home: &Path, payload: &[u8], timeout: Duration) -> PtyOutcome {
    let mut pty = LinuxPty::open().expect("allocate Linux PTY");
    pty.set_winsize(40, 120).expect("TIOCSWINSZ");

    let slave = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(0x100)
            .open(&pty.slave_path)
            .unwrap_or_else(|e| panic!("open slave {}: {e}", pty.slave_path.display()))
    };
    let slave_out = slave.try_clone().unwrap();
    let slave_err = slave.try_clone().unwrap();
    drop(slave);

    let mut cmd = Command::new(peek_bin());
    isolated_env(&mut cmd, home);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::from(slave_out))
        .stderr(Stdio::from(slave_err))
        .env_remove("WAYLAND_DISPLAY");

    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            unsafe {
                if linux_pty::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                // stdin is a pipe, so the controlling TTY must be stdout.
                if linux_pty::ioctl(1, linux_pty::TIOCSCTTY, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }

    let mut child = cmd.spawn().expect("spawn peek with piped stdin");
    let mut pipe = Some(child.stdin.take().expect("piped stdin"));
    {
        let writer = pipe.as_mut().expect("piped stdin");
        writer.write_all(payload).expect("write pipe payload");
        writer.flush().expect("flush pipe payload");
    }

    let mut master = pty.into_master_file();
    linux_pty::set_nonblocking(master_fd(&master)).expect("nonblocking master");

    let start = Instant::now();
    let mut transcript = Vec::new();
    let mut started = false;
    let mut sent_quit = false;
    let mut status = None;
    let mut answered_dsr = 0usize;
    let marker = String::from_utf8_lossy(payload)
        .lines()
        .next()
        .unwrap_or("PIPE_STDIN_MARKER")
        .split_whitespace()
        .next()
        .unwrap_or("PIPE_STDIN_MARKER")
        .to_string();

    while start.elapsed() < timeout {
        drain_master(&mut master, &mut transcript);
        answer_cursor_queries(&mut master, &transcript, &mut answered_dsr);
        let text = String::from_utf8_lossy(&transcript);
        if !started && (tui_started(&text) || text.contains(&marker)) {
            started = true;
        }
        if started && text.contains(&marker) && !sent_quit {
            let _ = master.write_all(b"q");
            let _ = master.flush();
            sent_quit = true;
            pipe.take();
        }
        match child.try_wait() {
            Ok(Some(st)) => {
                status = Some(st);
                break;
            }
            Ok(None) => {}
            Err(err) => panic!("wait peek: {err}"),
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    drain_master(&mut master, &mut transcript);
    if status.is_none() {
        let _ = child.kill();
        status = child.wait().ok();
    } else {
        let _ = child.wait();
    }
    drain_master(&mut master, &mut transcript);

    let transcript = String::from_utf8_lossy(&transcript).into_owned();
    let exited = status.is_some();
    let exited_ok = status.as_ref().is_some_and(|s| s.success());
    PtyOutcome {
        started,
        exited,
        exited_ok,
        status,
        transcript,
    }
}

fn tui_started(text: &str) -> bool {
    text.contains("\u{1b}[?1049h")
        || text.contains("\u{1b}[?1049")
        || text.contains("plain.txt")
        || text.contains("note.md")
        || text.contains("Fallback heading")
        || text.contains("hello portable")
        || text.contains("PIPE_STDIN_MARKER")
        || text.contains("README.md")
}

fn answer_cursor_queries(master: &mut fs::File, transcript: &[u8], answered: &mut usize) {
    let mut seen = 0usize;
    let mut i = 0usize;
    while i + 3 < transcript.len() {
        if transcript[i] == 0x1b
            && transcript[i + 1] == b'['
            && transcript[i + 2] == b'6'
            && transcript[i + 3] == b'n'
        {
            seen += 1;
            i += 4;
            continue;
        }
        i += 1;
    }
    while *answered < seen {
        let _ = master.write_all(b"\x1b[1;1R");
        let _ = master.flush();
        *answered += 1;
    }
}

fn drain_master(master: &mut fs::File, out: &mut Vec<u8>) {
    let mut buf = [0u8; 4096];
    loop {
        match master.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

fn master_fd(file: &fs::File) -> i32 {
    use std::os::fd::AsRawFd;
    file.as_raw_fd()
}

struct LinuxPty {
    master_fd: i32,
    slave_path: PathBuf,
}

impl LinuxPty {
    fn open() -> std::io::Result<Self> {
        let master_fd = linux_pty::open_master()?;
        linux_pty::grant_pty(master_fd)?;
        linux_pty::unlock_pty(master_fd)?;
        let slave_path = linux_pty::slave_name(master_fd)?;
        Ok(Self {
            master_fd,
            slave_path,
        })
    }

    fn set_winsize(&self, rows: u16, cols: u16) -> std::io::Result<()> {
        linux_pty::set_winsize(self.master_fd, rows, cols)
    }

    fn into_master_file(&mut self) -> fs::File {
        use std::os::fd::FromRawFd;
        let fd = self.master_fd;
        self.master_fd = -1;
        unsafe { fs::File::from_raw_fd(fd) }
    }
}

impl Drop for LinuxPty {
    fn drop(&mut self) {
        if self.master_fd >= 0 {
            linux_pty::close_fd(self.master_fd);
        }
    }
}

mod linux_pty {
    use std::ffi::{CStr, c_char, c_int, c_ulong};
    use std::io;
    use std::path::PathBuf;

    pub const TIOCSCTTY: c_ulong = 0x540E;
    const TIOCSWINSZ: c_ulong = 0x5414;
    const O_RDWR: c_int = 0x2;
    const O_NOCTTY: c_int = 0x100;
    const F_GETFL: c_int = 3;
    const F_SETFL: c_int = 4;
    const O_NONBLOCK: c_int = 0x800;

    #[repr(C)]
    struct Winsize {
        ws_row: u16,
        ws_col: u16,
        ws_xpixel: u16,
        ws_ypixel: u16,
    }

    unsafe extern "C" {
        fn posix_openpt(flags: c_int) -> c_int;
        fn grantpt(fd: c_int) -> c_int;
        fn unlockpt(fd: c_int) -> c_int;
        fn ptsname_r(fd: c_int, buf: *mut c_char, buflen: usize) -> c_int;
        pub fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
        fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
        pub fn setsid() -> c_int;
        fn close(fd: c_int) -> c_int;
    }

    pub fn open_master() -> io::Result<c_int> {
        let fd = unsafe { posix_openpt(O_RDWR | O_NOCTTY) };
        if fd < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(fd)
        }
    }

    pub fn grant_pty(fd: c_int) -> io::Result<()> {
        if unsafe { grantpt(fd) } < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn unlock_pty(fd: c_int) -> io::Result<()> {
        if unsafe { unlockpt(fd) } < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn slave_name(fd: c_int) -> io::Result<PathBuf> {
        let mut buf = [0 as c_char; 128];
        let rc = unsafe { ptsname_r(fd, buf.as_mut_ptr(), buf.len()) };
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        let name = unsafe { CStr::from_ptr(buf.as_ptr()) };
        Ok(PathBuf::from(name.to_string_lossy().into_owned()))
    }

    pub fn set_winsize(fd: c_int, rows: u16, cols: u16) -> io::Result<()> {
        let ws = Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let rc = unsafe { ioctl(fd, TIOCSWINSZ, &ws) };
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn set_nonblocking(fd: c_int) -> io::Result<()> {
        let flags = unsafe { fcntl(fd, F_GETFL) };
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        let rc = unsafe { fcntl(fd, F_SETFL, flags | O_NONBLOCK) };
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn close_fd(fd: c_int) {
        unsafe {
            let _ = close(fd);
        }
    }
}
