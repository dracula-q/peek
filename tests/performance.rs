//! Reproducible Linux PTY checks for first useful frame, RSS, sparse files,
//! live pipes, and a real Markdown link click. No network. Isolated HOME/XDG.

#![cfg(target_os = "linux")]

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const TERM_ROWS: u16 = 40;
const TERM_COLS: u16 = 120;
const RUNS: usize = 7;
const THREE_GIB: u64 = 3 * 1024 * 1024 * 1024;
const SPARSE_RSS_CAP_KIB: u64 = 512 * 1024;
const SMALL_RSS_CAP_KIB: u64 = 512 * 1024;
const FIRST_FRAME_CAP_MS: u128 = 8_000;
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(12);
const EXIT_TIMEOUT: Duration = Duration::from_secs(6);

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn fixture_dir() -> PathBuf {
    manifest_dir().join("tests/performance")
}

fn new_peek_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_peek"))
}

fn baseline_peek_bin() -> PathBuf {
    if let Ok(path) = std::env::var("PEEK_BASELINE")
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    let home = std::env::var_os("HOME").expect("HOME is required to locate ~/.local/bin/peek");
    PathBuf::from(home).join(".local/bin/peek")
}

fn copy_fixture(name: &str, dest_dir: &Path) -> PathBuf {
    let src = fixture_dir().join(name);
    let dest = dest_dir.join(name);
    fs::copy(&src, &dest).unwrap_or_else(|e| panic!("copy {}: {e}", src.display()));
    dest
}

fn isolated_env(cmd: &mut Command, home: &Path) {
    cmd.env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("PEEK_STATE_DIR", home.join("peek-state"))
        .env("TERM", "xterm-256color")
        .env("SHELL", "/bin/bash")
        .env("LANG", "C.UTF-8")
        .env("LC_ALL", "C.UTF-8")
        .env("PATH", "/usr/bin:/bin")
        .env("TMPDIR", home.join("tmp"));
}

fn prepare_home(home: &Path) {
    for name in ["config", "state", "cache", "data", "tmp", "peek-state"] {
        fs::create_dir_all(home.join(name)).unwrap();
    }
}

#[test]
fn performance_fixtures_are_present() {
    for name in ["README.md", "chapter.md", "plain.txt", "sample.json"] {
        let path = fixture_dir().join(name);
        let text =
            fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        assert!(!text.is_empty(), "{} is empty", path.display());
    }
    let readme = fs::read_to_string(fixture_dir().join("README.md")).unwrap();
    assert!(readme.contains("LINK_TO_CHAPTER_ANCHOR"));
    assert!(readme.contains("chapter.md#uniqueanchorheading"));
    assert!(readme.contains("README_PERF_MARKER"));
    let chapter = fs::read_to_string(fixture_dir().join("chapter.md")).unwrap();
    assert!(chapter.contains("## UniqueAnchorHeading"));
    assert!(chapter.contains("ANCHOR_BODY_MARKER"));
    assert!(chapter.contains("FILLER_TOP_MARKER"));
    let filler_lines = chapter
        .lines()
        .filter(|line| line.starts_with("filler "))
        .count();
    assert!(
        filler_lines >= 50,
        "chapter fixture needs enough filler to push the anchor below the first viewport"
    );
}

#[test]
fn performance_query_replies_cover_picker_and_cursor() {
    let kitty = b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\";
    let (len, reply) = match_query(kitty).expect("kitty graphics query");
    assert_eq!(len, kitty.len());
    assert!(
        !reply.windows(2).any(|w| w == b"OK"),
        "PTY harness must not claim Kitty graphics"
    );
    assert!(reply.starts_with(b"\x1b_Gi=31;"));

    let (_, da) = match_query(b"\x1b[c").expect("DA");
    assert_eq!(da, b"\x1b[?1;2c");
    let (_, cells) = match_query(b"\x1b[16t").expect("cell size");
    assert_eq!(cells, b"\x1b[6;16;8t");
    let (_, dsr) = match_query(b"\x1b[5n").expect("DSR");
    assert_eq!(dsr, b"\x1b[0n");
    let (_, cpr) = match_query(b"\x1b[6n").expect("CPR");
    assert_eq!(cpr, b"\x1b[1;1R");
    assert!(match_query(b"\x1b_Gi=31,s=1").is_none());
}

#[test]
fn performance_screen_reconstructs_cup_text() {
    let mut screen = TermScreen::new(TERM_ROWS as usize, TERM_COLS as usize);
    screen.feed(b"\x1b[?1049h\x1b[2J\x1b[3;5HREADME_PERF_MARKER\x1b[4;5HLINK_TO_CHAPTER_ANCHOR");
    assert!(screen.contains("README_PERF_MARKER"));
    assert_eq!(screen.find("LINK_TO_CHAPTER_ANCHOR"), Some((4, 3)));
}

#[test]
#[ignore]
fn performance_pty_first_frame_rss_sparse_stream_and_markdown_click() {
    let baseline = baseline_peek_bin();
    let new_bin = new_peek_bin();
    assert!(
        baseline.is_file(),
        "baseline peek missing: {} (set PEEK_BASELINE)",
        baseline.display()
    );
    assert!(new_bin.is_file(), "new peek missing: {}", new_bin.display());

    println!(
        "PERF baseline={} new={} runs={} term={}x{}",
        baseline.display(),
        new_bin.display(),
        RUNS,
        TERM_COLS,
        TERM_ROWS
    );

    let cases = [
        Case {
            name: "readme",
            fixture: "README.md",
            marker: "README_PERF_MARKER",
        },
        Case {
            name: "plain",
            fixture: "plain.txt",
            marker: "PLAIN_PERF_MARKER",
        },
        Case {
            name: "json",
            fixture: "sample.json",
            marker: "perf_json_marker",
        },
    ];

    for case in cases {
        let _ = measure_case(&baseline, case, true);
        let _ = measure_case(&new_bin, case, true);

        let mut base_frame = Vec::with_capacity(RUNS);
        let mut new_frame = Vec::with_capacity(RUNS);
        let mut base_rss = Vec::with_capacity(RUNS);
        let mut new_rss = Vec::with_capacity(RUNS);

        for run in 1..=RUNS {
            let b = measure_case(&baseline, case, false);
            let n = measure_case(&new_bin, case, false);
            println!(
                "PERF case={} run={} baseline_first_frame_ms={:.3} baseline_peak_rss_kib={} new_first_frame_ms={:.3} new_peak_rss_kib={}",
                case.name, run, b.first_frame_ms, b.peak_rss_kib, n.first_frame_ms, n.peak_rss_kib
            );
            base_frame.push(b.first_frame_ms);
            new_frame.push(n.first_frame_ms);
            base_rss.push(b.peak_rss_kib as f64);
            new_rss.push(n.peak_rss_kib as f64);
        }

        let base_frame_med = median(&base_frame);
        let new_frame_med = median(&new_frame);
        let base_rss_med = median(&base_rss);
        let new_rss_med = median(&new_rss);
        println!(
            "PERF case={} metric=first_frame_ms baseline_median={:.3} new_median={:.3} ratio={:.3} runs={}",
            case.name,
            base_frame_med,
            new_frame_med,
            ratio(new_frame_med, base_frame_med),
            RUNS
        );
        println!(
            "PERF case={} metric=peak_rss_kib baseline_median={:.0} new_median={:.0} ratio={:.3} runs={}",
            case.name,
            base_rss_med,
            new_rss_med,
            ratio(new_rss_med, base_rss_med),
            RUNS
        );

        assert!(
            new_frame_med <= FIRST_FRAME_CAP_MS as f64,
            "{} new first-frame median {new_frame_med:.3} ms exceeds {FIRST_FRAME_CAP_MS} ms",
            case.name
        );
        assert!(
            (new_rss_med as u64) <= SMALL_RSS_CAP_KIB,
            "{} new peak RSS median {new_rss_med:.0} KiB exceeds {SMALL_RSS_CAP_KIB} KiB",
            case.name
        );
        assert!(base_frame_med > 0.0 && new_frame_med > 0.0);
        assert!(base_rss_med > 0.0 && new_rss_med > 0.0);
    }

    check_sparse_3gib(&new_bin);
    check_stream_before_eof(&new_bin);
    check_markdown_click_and_back(&new_bin);
}

#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    fixture: &'static str,
    marker: &'static str,
}

struct Sample {
    first_frame_ms: f64,
    peak_rss_kib: u64,
}

fn measure_case(bin: &Path, case: Case, warmup: bool) -> Sample {
    let home = tempfile::tempdir().expect("temp home");
    prepare_home(home.path());
    let work = home.path().join("work");
    fs::create_dir_all(&work).unwrap();
    let file = copy_fixture(case.fixture, &work);
    if case.fixture == "README.md" {
        copy_fixture("chapter.md", &work);
    }

    let started = Instant::now();
    let mut session = PtySession::spawn(
        bin,
        home.path(),
        &[file.to_str().unwrap()],
        StdinMode::Pty,
        LAUNCH_TIMEOUT,
    );
    session
        .wait_for_marker(case.marker, LAUNCH_TIMEOUT)
        .unwrap_or_else(|err| {
            panic!(
                "{} {} first useful frame missing ({err}). screen:\n{}\nstripped:\n{}",
                bin.display(),
                case.name,
                session.screen_text(),
                session.stripped_transcript()
            )
        });
    let first_frame_ms = started.elapsed().as_secs_f64() * 1000.0;
    session.sample_rss();
    session.send(b"q");
    let clean = session.wait_exit(EXIT_TIMEOUT);
    session.sample_rss();
    let peak = session.peak_rss_kib;
    assert!(
        clean,
        "{} {} did not exit after q. screen:\n{}",
        bin.display(),
        case.name,
        session.screen_text()
    );
    assert!(
        peak > 0,
        "{} {} peak RSS was not sampled from /proc",
        bin.display(),
        case.name
    );
    if warmup {
        println!(
            "PERF warmup bin={} case={} first_frame_ms={:.3} peak_rss_kib={}",
            bin.display(),
            case.name,
            first_frame_ms,
            peak
        );
    }
    Sample {
        first_frame_ms,
        peak_rss_kib: peak,
    }
}

fn check_sparse_3gib(bin: &Path) {
    let home = tempfile::tempdir().expect("temp home");
    prepare_home(home.path());
    let path = home.path().join("sparse-3g.txt");
    write_sparse_text(&path);

    let meta = fs::metadata(&path).unwrap();
    assert_eq!(meta.len(), THREE_GIB, "sparse file length");
    let allocated = meta.blocks().saturating_mul(512);
    assert!(
        allocated < 8 * 1024 * 1024,
        "sparse file allocated {allocated} bytes; refusing to keep a fully written 3 GiB file"
    );

    let started = Instant::now();
    let mut session = PtySession::spawn(
        bin,
        home.path(),
        &[path.to_str().unwrap()],
        StdinMode::Pty,
        Duration::from_secs(15),
    );
    session
        .wait_for_marker("SPARSE_HEAD_MARKER", Duration::from_secs(15))
        .unwrap_or_else(|err| {
            panic!(
                "sparse 3 GiB first frame missing ({err}). screen:\n{}\nstripped:\n{}",
                session.screen_text(),
                session.stripped_transcript()
            )
        });
    let first_frame_ms = started.elapsed().as_secs_f64() * 1000.0;
    session.sample_rss();
    let screen = session.screen_text();
    assert!(
        screen.contains("SPARSE_HEAD_MARKER"),
        "sparse viewer did not show the file head"
    );
    session.send(b"q");
    let clean = session.wait_exit(EXIT_TIMEOUT);
    session.sample_rss();
    println!(
        "PERF sparse_3gib first_frame_ms={:.3} peak_rss_kib={} cap_kib={} allocated_bytes={} exited={}",
        first_frame_ms, session.peak_rss_kib, SPARSE_RSS_CAP_KIB, allocated, clean
    );
    assert!(clean, "sparse peek did not exit");
    assert!(
        session.peak_rss_kib > 0 && session.peak_rss_kib <= SPARSE_RSS_CAP_KIB,
        "sparse 3 GiB peak RSS {} KiB exceeds cap {} KiB",
        session.peak_rss_kib,
        SPARSE_RSS_CAP_KIB
    );
}

fn write_sparse_text(path: &Path) {
    let mut file = File::create(path).unwrap();
    let mut header = String::from("SPARSE_HEAD_MARKER\n");
    while header.len() < 64 * 1024 {
        header.push_str("sparse window line without nul bytes\n");
    }
    file.write_all(header.as_bytes()).unwrap();
    file.set_len(THREE_GIB).unwrap();
    file.flush().unwrap();
}

fn check_stream_before_eof(bin: &Path) {
    let home = tempfile::tempdir().expect("temp home");
    prepare_home(home.path());
    let mut session = PtySession::spawn(
        bin,
        home.path(),
        &[],
        StdinMode::Pipe,
        Duration::from_secs(12),
    );
    session.write_pipe(b"STREAM_BEFORE_EOF_MARKER\n");
    let started = Instant::now();
    session
        .wait_for_marker("STREAM_BEFORE_EOF_MARKER", Duration::from_secs(8))
        .unwrap_or_else(|err| {
            panic!(
                "stream text did not appear before EOF ({err}). screen:\n{}\nstripped:\n{}",
                session.screen_text(),
                session.stripped_transcript()
            )
        });
    let wait_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert!(
        session.pipe_still_open(),
        "pipe was closed before the stream marker appeared"
    );
    println!(
        "PERF stream appeared_before_eof=true wait_ms={:.3} pipe_open=true",
        wait_ms
    );
    session.close_pipe();
    session.send(b"q");
    let clean = session.wait_exit(EXIT_TIMEOUT);
    assert!(clean, "stream peek did not exit after EOF and q");
}

fn check_markdown_click_and_back(bin: &Path) {
    let home = tempfile::tempdir().expect("temp home");
    prepare_home(home.path());
    let work = home.path().join("docs");
    fs::create_dir_all(&work).unwrap();
    let readme = copy_fixture("README.md", &work);
    copy_fixture("chapter.md", &work);

    let mut session = PtySession::spawn(
        bin,
        home.path(),
        &[readme.to_str().unwrap()],
        StdinMode::Pty,
        Duration::from_secs(12),
    );
    session
        .wait_for_marker("LINK_TO_CHAPTER_ANCHOR", Duration::from_secs(10))
        .unwrap_or_else(|err| {
            panic!(
                "README link text missing ({err}). screen:\n{}\nstripped:\n{}",
                session.screen_text(),
                session.stripped_transcript()
            )
        });
    session.pump_for(Duration::from_millis(80));
    let (col, row) = session
        .find_on_screen("LINK_TO_CHAPTER_ANCHOR")
        .unwrap_or_else(|| {
            panic!(
                "could not locate link on reconstructed screen:\n{}",
                session.screen_text()
            )
        });
    let click_col = col.saturating_add(2);
    session.click(click_col, row);
    session
        .wait_for_marker("ANCHOR_BODY_MARKER", Duration::from_secs(8))
        .unwrap_or_else(|err| {
            panic!(
                "click did not open chapter anchor ({err}). screen:\n{}\nstripped:\n{}",
                session.screen_text(),
                session.stripped_transcript()
            )
        });
    let after_click = session.screen_text();
    assert!(
        after_click.contains("ANCHOR_BODY_MARKER"),
        "anchor body missing after click"
    );
    assert!(
        !after_click.contains("FILLER_TOP_MARKER"),
        "anchor jump did not leave the chapter head; screen:\n{after_click}"
    );

    session.send(b"\x1b[1;3D");
    session
        .wait_for_marker("README_HOME_MARKER", Duration::from_secs(8))
        .unwrap_or_else(|err| {
            panic!(
                "Alt+Left did not return to README ({err}). screen:\n{}\nstripped:\n{}",
                session.screen_text(),
                session.stripped_transcript()
            )
        });
    let after_back = session.screen_text();
    assert!(
        after_back.contains("README_HOME_MARKER") && after_back.contains("LINK_TO_CHAPTER_ANCHOR"),
        "back navigation did not restore README"
    );
    assert!(
        !after_back.contains("ANCHOR_BODY_MARKER"),
        "chapter anchor body still visible after back"
    );
    println!(
        "PERF md_click opened_anchor=true back=true click_col={} click_row={}",
        click_col, row
    );
    session.send(b"q");
    let clean = session.wait_exit(EXIT_TIMEOUT);
    assert!(clean, "markdown click peek did not exit");
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    sorted[sorted.len() / 2]
}

fn ratio(new: f64, baseline: f64) -> f64 {
    if baseline == 0.0 { 0.0 } else { new / baseline }
}

enum StdinMode {
    Pty,
    Pipe,
}

struct PtySession {
    child: Child,
    master: File,
    pipe_writer: Option<File>,
    screen: TermScreen,
    transcript: Vec<u8>,
    answered: HashSet<usize>,
    peak_rss_kib: u64,
    timeout: Duration,
    started: Instant,
    exited: bool,
}

impl PtySession {
    fn spawn(
        bin: &Path,
        home: &Path,
        args: &[&str],
        stdin_mode: StdinMode,
        timeout: Duration,
    ) -> Self {
        let pty = LinuxPty::open().expect("allocate Linux PTY");
        pty.set_winsize(TERM_ROWS, TERM_COLS, TERM_COLS * 8, TERM_ROWS * 16)
            .expect("TIOCSWINSZ");

        let slave = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(0x100)
            .open(&pty.slave_path)
            .unwrap_or_else(|e| panic!("open slave {}: {e}", pty.slave_path.display()));
        let slave_out = slave.try_clone().unwrap();
        let slave_err = slave.try_clone().unwrap();

        let mut cmd = Command::new(bin);
        isolated_env(&mut cmd, home);
        cmd.args(args)
            .stdout(Stdio::from(slave_out))
            .stderr(Stdio::from(slave_err))
            .current_dir(home);

        let mut pipe_writer = None;
        match stdin_mode {
            StdinMode::Pty => {
                cmd.stdin(Stdio::from(slave));
            }
            StdinMode::Pipe => {
                drop(slave);
                let (reader, writer) = unix_pipe();
                cmd.stdin(Stdio::from(reader));
                pipe_writer = Some(writer);
            }
        }

        unsafe {
            cmd.pre_exec(|| {
                if linux_pty::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if linux_pty::ioctl(1, linux_pty::TIOCSCTTY, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                linux_pty::set_pdeathsig();
                Ok(())
            });
        }

        let child = cmd
            .spawn()
            .unwrap_or_else(|e| panic!("spawn {}: {e}", bin.display()));
        let master = pty.into_master_file();
        linux_pty::set_nonblocking(master_fd(&master)).expect("nonblocking master");

        let mut session = Self {
            child,
            master,
            pipe_writer,
            screen: TermScreen::new(TERM_ROWS as usize, TERM_COLS as usize),
            transcript: Vec::new(),
            answered: HashSet::new(),
            peak_rss_kib: 0,
            timeout,
            started: Instant::now(),
            exited: false,
        };
        session.pump();
        session
    }

    fn wait_for_marker(&mut self, marker: &str, timeout: Duration) -> Result<(), String> {
        let start = Instant::now();
        while start.elapsed() < timeout && self.started.elapsed() < self.timeout + timeout {
            self.pump();
            self.sample_rss();
            if self.screen.contains(marker) {
                return Ok(());
            }
            if let Ok(Some(_)) = self.child.try_wait() {
                self.exited = true;
                self.pump();
                if self.screen.contains(marker) {
                    return Ok(());
                }
                return Err("process exited before marker".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if self.screen.contains(marker) {
            Ok(())
        } else {
            Err("timeout".into())
        }
    }

    fn pump_for(&mut self, duration: Duration) {
        let start = Instant::now();
        while start.elapsed() < duration {
            self.pump();
            self.sample_rss();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn find_on_screen(&self, needle: &str) -> Option<(u16, u16)> {
        self.screen.find(needle)
    }

    fn screen_text(&self) -> String {
        self.screen.text()
    }

    fn stripped_transcript(&self) -> String {
        strip_ansi(&self.transcript)
    }

    fn send(&mut self, bytes: &[u8]) {
        write_all_retry(&mut self.master, bytes);
        self.pump();
    }

    fn click(&mut self, col: u16, row: u16) {
        let down = format!("\x1b[<0;{};{}M", col + 1, row + 1);
        let up = format!("\x1b[<0;{};{}m", col + 1, row + 1);
        self.send(down.as_bytes());
        std::thread::sleep(Duration::from_millis(30));
        self.send(up.as_bytes());
        self.pump_for(Duration::from_millis(50));
    }

    fn write_pipe(&mut self, bytes: &[u8]) {
        let writer = self.pipe_writer.as_mut().expect("pipe writer");
        writer.write_all(bytes).unwrap();
        writer.flush().unwrap();
    }

    fn pipe_still_open(&self) -> bool {
        self.pipe_writer.is_some()
    }

    fn close_pipe(&mut self) {
        self.pipe_writer.take();
    }

    fn wait_exit(&mut self, timeout: Duration) -> bool {
        let start = Instant::now();
        while start.elapsed() < timeout {
            self.pump();
            self.sample_rss();
            match self.child.try_wait() {
                Ok(Some(_)) => {
                    self.exited = true;
                    self.pump();
                    return true;
                }
                Ok(None) => {}
                Err(_) => break,
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if !self.exited {
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.exited = true;
        }
        false
    }

    fn sample_rss(&mut self) {
        if let Some(rss) = proc_kib(self.child.id(), "VmRSS") {
            self.peak_rss_kib = self.peak_rss_kib.max(rss);
        }
        if let Some(hwm) = proc_kib(self.child.id(), "VmHWM") {
            self.peak_rss_kib = self.peak_rss_kib.max(hwm);
        }
    }

    fn pump(&mut self) {
        drain_master(&mut self.master, &mut self.transcript, &mut self.screen);
        answer_terminal_queries(&mut self.master, &self.transcript, &mut self.answered);
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        self.pipe_writer.take();
        if !self.exited {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn proc_kib(pid: u32, key: &str) -> Option<u64> {
    let text = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(key) {
            let kib = rest
                .trim()
                .trim_start_matches(':')
                .split_whitespace()
                .next()?
                .parse()
                .ok()?;
            return Some(kib);
        }
    }
    None
}

fn unix_pipe() -> (File, File) {
    let mut fds = [0; 2];
    let rc = unsafe { linux_pty::pipe(fds.as_mut_ptr()) };
    assert!(rc == 0, "pipe() failed");
    use std::os::fd::FromRawFd;
    unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) }
}

fn drain_master(master: &mut File, out: &mut Vec<u8>, screen: &mut TermScreen) {
    let mut buf = [0u8; 8192];
    loop {
        match master.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                out.extend_from_slice(&buf[..n]);
                screen.feed(&buf[..n]);
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

fn write_all_retry(file: &mut File, bytes: &[u8]) {
    let mut rest = bytes;
    let start = Instant::now();
    while !rest.is_empty() && start.elapsed() < Duration::from_secs(2) {
        match file.write(rest) {
            Ok(0) => break,
            Ok(n) => rest = &rest[n..],
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    let _ = file.flush();
}

fn answer_terminal_queries(master: &mut File, transcript: &[u8], answered: &mut HashSet<usize>) {
    let mut i = 0;
    while i < transcript.len() {
        if transcript[i] != 0x1b {
            i += 1;
            continue;
        }
        if answered.contains(&i) {
            i += 1;
            continue;
        }
        if let Some((len, reply)) = match_query(&transcript[i..]) {
            write_all_retry(master, &reply);
            answered.insert(i);
            i += len;
            continue;
        }
        if incomplete_query(&transcript[i..]) {
            break;
        }
        i += 1;
    }
}

fn incomplete_query(bytes: &[u8]) -> bool {
    if bytes == b"\x1b" || bytes == b"\x1b[" || bytes == b"\x1b]" || bytes == b"\x1b_" {
        return true;
    }
    if bytes.starts_with(b"\x1b[") && !bytes.iter().skip(2).any(|b| b.is_ascii_alphabetic()) {
        return true;
    }
    if bytes.starts_with(b"\x1b]") && !bytes.contains(&0x07) && find_st(bytes).is_none() {
        return true;
    }
    if bytes.starts_with(b"\x1b_") && find_st(bytes).is_none() {
        return true;
    }
    false
}

fn match_query(bytes: &[u8]) -> Option<(usize, Vec<u8>)> {
    if bytes.starts_with(b"\x1b[6n") {
        return Some((4, b"\x1b[1;1R".to_vec()));
    }
    if bytes.starts_with(b"\x1b[5n") {
        return Some((4, b"\x1b[0n".to_vec()));
    }
    if bytes.starts_with(b"\x1b[c") {
        return Some((3, b"\x1b[?1;2c".to_vec()));
    }
    if bytes.starts_with(b"\x1b[0c") {
        return Some((4, b"\x1b[?1;2c".to_vec()));
    }
    if bytes.starts_with(b"\x1b[>c") {
        return Some((4, b"\x1b[>0;276;0c".to_vec()));
    }
    if bytes.starts_with(b"\x1b[>0c") {
        return Some((5, b"\x1b[>0;276;0c".to_vec()));
    }
    if bytes.starts_with(b"\x1b[>q") {
        return Some((4, b"\x1bP>|peek-pty\x1b\\".to_vec()));
    }
    if bytes.starts_with(b"\x1b[16t") {
        return Some((5, b"\x1b[6;16;8t".to_vec()));
    }
    if bytes.starts_with(b"\x1b[14t") {
        let reply = format!("\x1b[4;{};{}t", TERM_ROWS * 16, TERM_COLS * 8);
        return Some((5, reply.into_bytes()));
    }
    if bytes.starts_with(b"\x1b[18t") {
        let reply = format!("\x1b[8;{};{}t", TERM_ROWS, TERM_COLS);
        return Some((5, reply.into_bytes()));
    }
    if bytes.starts_with(b"\x1b[?u") {
        return Some((4, b"\x1b[?0u".to_vec()));
    }
    if bytes.starts_with(b"\x1b]11;?\x07") {
        return Some((7, b"\x1b]11;rgb:0000/0000/0000\x07".to_vec()));
    }
    if bytes.starts_with(b"\x1b]10;?\x07") {
        return Some((7, b"\x1b]10;rgb:ffff/ffff/ffff\x07".to_vec()));
    }
    if bytes.starts_with(b"\x1b_Gi=") {
        if let Some(end) = find_st(bytes) {
            let reply = if bytes.starts_with(b"\x1b_Gi=31") {
                b"\x1b_Gi=31;ENOTSUPPORTED:pty\x1b\\".to_vec()
            } else {
                b"\x1b_Gi=0;ENOTSUPPORTED:pty\x1b\\".to_vec()
            };
            return Some((end, reply));
        }
    }
    None
}

fn find_st(bytes: &[u8]) -> Option<usize> {
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == 0x1b && bytes[i + 1] == b'\\' {
            return Some(i + 2);
        }
        i += 1;
    }
    None
}

fn strip_ansi(bytes: &[u8]) -> String {
    let mut screen = TermScreen::new(TERM_ROWS as usize, TERM_COLS as usize);
    screen.feed(bytes);
    let mut text = screen.text();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(bytes));
    text
}

fn master_fd(file: &File) -> i32 {
    use std::os::fd::AsRawFd;
    file.as_raw_fd()
}

struct TermScreen {
    rows: usize,
    cols: usize,
    grid: Vec<Vec<char>>,
    row: usize,
    col: usize,
    saved_row: usize,
    saved_col: usize,
    state: ParseState,
    csi: String,
    utf8: Vec<u8>,
}

#[derive(Clone, Copy)]
enum ParseState {
    Ground,
    Esc,
    EscSkip,
    Csi,
    Osc,
    OscEsc,
    Apc,
    ApcEsc,
}

impl TermScreen {
    fn new(rows: usize, cols: usize) -> Self {
        Self {
            rows,
            cols,
            grid: vec![vec![' '; cols]; rows],
            row: 0,
            col: 0,
            saved_row: 0,
            saved_col: 0,
            state: ParseState::Ground,
            csi: String::new(),
            utf8: Vec::new(),
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.feed_byte(b);
        }
    }

    fn feed_byte(&mut self, b: u8) {
        match self.state {
            ParseState::Ground => self.ground(b),
            ParseState::Esc => self.esc(b),
            ParseState::EscSkip => self.state = ParseState::Ground,
            ParseState::Csi => self.csi_byte(b),
            ParseState::Osc => {
                if b == 0x07 {
                    self.state = ParseState::Ground;
                } else if b == 0x1b {
                    self.state = ParseState::OscEsc;
                }
            }
            ParseState::OscEsc => {
                self.state = ParseState::Ground;
            }
            ParseState::Apc => {
                if b == 0x1b {
                    self.state = ParseState::ApcEsc;
                } else if b == 0x07 {
                    self.state = ParseState::Ground;
                }
            }
            ParseState::ApcEsc => {
                self.state = ParseState::Ground;
            }
        }
    }

    fn ground(&mut self, b: u8) {
        if !self.utf8.is_empty() {
            self.utf8.push(b);
            if self.utf8.len() >= utf8_len(self.utf8[0]) {
                if let Ok(s) = std::str::from_utf8(&self.utf8)
                    && let Some(ch) = s.chars().next()
                {
                    self.put(ch);
                }
                self.utf8.clear();
            }
            return;
        }
        match b {
            0x1b => self.state = ParseState::Esc,
            b'\n' => {
                self.row = (self.row + 1).min(self.rows.saturating_sub(1));
            }
            b'\r' => self.col = 0,
            0x08 => self.col = self.col.saturating_sub(1),
            b'\t' => self.col = ((self.col / 8) + 1) * 8,
            0x00..=0x1f => {}
            0x20..=0x7e => self.put(b as char),
            _ => self.utf8.push(b),
        }
        if self.col >= self.cols {
            self.col = self.cols.saturating_sub(1);
        }
    }

    fn esc(&mut self, b: u8) {
        match b {
            b'[' => {
                self.csi.clear();
                self.state = ParseState::Csi;
            }
            b']' => self.state = ParseState::Osc,
            b'_' | b'P' | b'^' => self.state = ParseState::Apc,
            b'(' | b')' | b'*' | b'+' => self.state = ParseState::EscSkip,
            b'c' => {
                self.clear();
                self.state = ParseState::Ground;
            }
            b'7' => {
                self.saved_row = self.row;
                self.saved_col = self.col;
                self.state = ParseState::Ground;
            }
            b'8' => {
                self.row = self.saved_row;
                self.col = self.saved_col;
                self.state = ParseState::Ground;
            }
            _ => self.state = ParseState::Ground,
        }
    }

    fn csi_byte(&mut self, b: u8) {
        if (b as char).is_ascii_alphabetic() || b == b'~' || b == b'@' {
            self.apply_csi(b);
            self.state = ParseState::Ground;
            self.csi.clear();
        } else {
            self.csi.push(b as char);
        }
    }

    fn apply_csi(&mut self, cmd: u8) {
        let raw = self.csi.trim_start_matches('?');
        let parts: Vec<usize> = raw
            .split(';')
            .map(|p| p.parse::<usize>().unwrap_or(0))
            .collect();
        let n = |idx: usize, default: usize| -> usize {
            parts
                .get(idx)
                .copied()
                .filter(|v| *v != 0)
                .unwrap_or(default)
        };
        match cmd {
            b'H' | b'f' => {
                self.row = n(0, 1).saturating_sub(1).min(self.rows.saturating_sub(1));
                self.col = n(1, 1).saturating_sub(1).min(self.cols.saturating_sub(1));
            }
            b'A' => self.row = self.row.saturating_sub(n(0, 1)),
            b'B' => self.row = (self.row + n(0, 1)).min(self.rows.saturating_sub(1)),
            b'C' => self.col = (self.col + n(0, 1)).min(self.cols.saturating_sub(1)),
            b'D' => self.col = self.col.saturating_sub(n(0, 1)),
            b'G' => self.col = n(0, 1).saturating_sub(1).min(self.cols.saturating_sub(1)),
            b'd' => self.row = n(0, 1).saturating_sub(1).min(self.rows.saturating_sub(1)),
            b's' => {
                self.saved_row = self.row;
                self.saved_col = self.col;
            }
            b'u' => {
                self.row = self.saved_row;
                self.col = self.saved_col;
            }
            b'J' => {
                let mode = parts.first().copied().unwrap_or(0);
                if mode == 2 || mode == 3 {
                    self.clear();
                }
            }
            b'K' => {
                let mode = parts.first().copied().unwrap_or(0);
                if self.row < self.rows {
                    match mode {
                        1 => {
                            for c in 0..=self.col.min(self.cols.saturating_sub(1)) {
                                self.grid[self.row][c] = ' ';
                            }
                        }
                        2 => self.grid[self.row].fill(' '),
                        _ => {
                            for c in self.col..self.cols {
                                self.grid[self.row][c] = ' ';
                            }
                        }
                    }
                }
            }
            b'h' | b'l' if self.csi.starts_with('?') && raw.contains("1049") => {
                self.clear();
            }
            _ => {}
        }
    }

    fn put(&mut self, ch: char) {
        if self.row < self.rows && self.col < self.cols {
            self.grid[self.row][self.col] = ch;
        }
        self.col += 1;
        if self.col >= self.cols {
            self.col = 0;
            if self.row + 1 < self.rows {
                self.row += 1;
            }
        }
    }

    fn clear(&mut self) {
        for row in &mut self.grid {
            row.fill(' ');
        }
        self.row = 0;
        self.col = 0;
    }

    fn text(&self) -> String {
        self.grid
            .iter()
            .map(|row| row.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn contains(&self, needle: &str) -> bool {
        self.text().contains(needle)
    }

    fn find(&self, needle: &str) -> Option<(u16, u16)> {
        for (r, row) in self.grid.iter().enumerate() {
            let line: String = row.iter().collect();
            if let Some(byte_idx) = line.find(needle) {
                let col = line[..byte_idx].chars().count();
                return Some((col as u16, r as u16));
            }
        }
        None
    }
}

fn utf8_len(first: u8) -> usize {
    if first & 0b1000_0000 == 0 {
        1
    } else if first & 0b1110_0000 == 0b1100_0000 {
        2
    } else if first & 0b1111_0000 == 0b1110_0000 {
        3
    } else {
        4
    }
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

    fn set_winsize(&self, rows: u16, cols: u16, xpixel: u16, ypixel: u16) -> std::io::Result<()> {
        linux_pty::set_winsize(self.master_fd, rows, cols, xpixel, ypixel)
    }

    fn into_master_file(mut self) -> File {
        use std::os::fd::FromRawFd;
        let fd = self.master_fd;
        self.master_fd = -1;
        unsafe { File::from_raw_fd(fd) }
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
    const PR_SET_PDEATHSIG: c_int = 1;
    const SIGKILL: c_int = 9;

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
        pub fn pipe(fds: *mut c_int) -> c_int;
        fn prctl(option: c_int, ...) -> c_int;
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

    pub fn set_winsize(
        fd: c_int,
        rows: u16,
        cols: u16,
        xpixel: u16,
        ypixel: u16,
    ) -> io::Result<()> {
        let ws = Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: xpixel,
            ws_ypixel: ypixel,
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

    pub fn set_pdeathsig() {
        unsafe {
            let _ = prctl(PR_SET_PDEATHSIG, SIGKILL);
        }
    }

    pub fn close_fd(fd: c_int) {
        unsafe {
            let _ = close(fd);
        }
    }
}
