//! Host helpers: clipboard read, URL open, stdin pump, role hook registry.

use std::fs::File;
use std::io::{self, IsTerminal, Read};
use std::os::unix::io::{AsRawFd, FromRawFd};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use crate::commands::CommandSpec;
use crate::format::Format;
use crate::limits::{Limits, STDIN_SNAPSHOT_WAIT_MS};
use crate::open::is_http_url;

/// Role command slices registered by the integrator.
pub fn role_command_slices() -> Vec<&'static [CommandSpec]> {
    vec![
        crate::nav::commands(),
        crate::diff::commands(),
        crate::viewers::markdown::commands(),
        crate::docs::commands(),
        crate::logs::commands(),
        DATA_COMMANDS.as_slice(),
        MEDIA_COMMANDS.as_slice(),
    ]
}

fn convert_data_commands() -> Vec<CommandSpec> {
    crate::data::commands()
        .iter()
        .map(|c| CommandSpec {
            id: c.id,
            title: c.title,
            keys: c.keys,
        })
        .collect()
}

fn convert_media_commands() -> Vec<CommandSpec> {
    crate::media::commands()
        .iter()
        .map(|c| CommandSpec {
            id: c.id,
            title: c.title,
            keys: c.keys,
        })
        .collect()
}

static DATA_COMMANDS: std::sync::LazyLock<Vec<CommandSpec>> =
    std::sync::LazyLock::new(convert_data_commands);
static MEDIA_COMMANDS: std::sync::LazyLock<Vec<CommandSpec>> =
    std::sync::LazyLock::new(convert_media_commands);

/// Open an http(s) URL with the system handler. No shell interpolation.
pub fn open_url(url: &str) -> Result<(), String> {
    let url = url.trim();
    if !is_http_url(url) {
        return Err("only http:// and https:// URLs can be opened in a browser".into());
    }
    if let Ok(browser) = std::env::var("BROWSER") {
        let bin = browser.split_whitespace().next().unwrap_or("").trim();
        if !bin.is_empty() {
            let status = Command::new(bin)
                .arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|e| format!("Failed to launch BROWSER ({bin}): {e}"))?;
            if status.success() {
                return Ok(());
            }
            return Err(format!("BROWSER ({bin}) exited with {status}"));
        }
    }
    let status = Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("Failed to launch xdg-open: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("xdg-open exited with {status}"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardPayload {
    Image { mime: String, bytes: Vec<u8> },
    Text(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardKind {
    Image,
    Json,
    Markdown,
    Code,
    Text,
}

pub fn classify_clipboard_text(text: &str) -> ClipboardKind {
    match Format::sniff(text) {
        Format::Json | Format::Jsonl => ClipboardKind::Json,
        Format::Markdown => ClipboardKind::Markdown,
        Format::Yaml | Format::Toml | Format::Csv | Format::Tsv => ClipboardKind::Code,
        Format::Text => {
            if looks_like_code(text) {
                ClipboardKind::Code
            } else {
                ClipboardKind::Text
            }
        }
        _ => ClipboardKind::Text,
    }
}

fn looks_like_code(text: &str) -> bool {
    let sample: String = text.lines().take(30).collect::<Vec<_>>().join("\n");
    sample.contains("fn ")
        || sample.contains("def ")
        || sample.contains("function ")
        || sample.contains("#include")
        || sample.contains("package ")
        || sample.contains("impl ")
}

/// Read the local clipboard via `wl-paste`, then X11 `xclip`/`xsel`. No network.
pub fn read_clipboard(limits: &Limits) -> Result<ClipboardPayload, String> {
    if which("wl-paste").is_some() {
        return read_clipboard_wayland(limits);
    }
    if std::env::var_os("DISPLAY").is_some() {
        if which("xclip").is_some() {
            return read_clipboard_xclip(limits);
        }
        if which("xsel").is_some() {
            return read_clipboard_xsel(limits);
        }
    }
    Err("clipboard reader not found: install wl-clipboard (wl-paste) or xclip/xsel for X11".into())
}

fn read_clipboard_wayland(limits: &Limits) -> Result<ClipboardPayload, String> {
    if let Ok(bytes) = wl_paste_type("image/png", limits.clipboard_bytes)
        && !bytes.is_empty()
        && Format::is_image_bytes(&bytes)
    {
        return Ok(ClipboardPayload::Image {
            mime: "image/png".into(),
            bytes,
        });
    }
    for mime in ["image/jpeg", "image/webp", "image/gif", "image/bmp"] {
        if let Ok(bytes) = wl_paste_type(mime, limits.clipboard_bytes)
            && !bytes.is_empty()
            && Format::is_image_bytes(&bytes)
        {
            return Ok(ClipboardPayload::Image {
                mime: mime.into(),
                bytes,
            });
        }
    }
    let bytes = wl_paste_type("text/plain", limits.clipboard_bytes)
        .or_else(|_| wl_paste_type("text", limits.clipboard_bytes))
        .or_else(|_| wl_paste_plain(limits.clipboard_bytes))?;
    if bytes.len() > limits.clipboard_bytes {
        return Err(format!(
            "clipboard payload exceeds {} bytes",
            limits.clipboard_bytes
        ));
    }
    if Format::is_image_bytes(&bytes) {
        return Ok(ClipboardPayload::Image {
            mime: "image".into(),
            bytes,
        });
    }
    let text =
        String::from_utf8(bytes).map_err(|_| "clipboard is not valid UTF-8 text".to_string())?;
    Ok(ClipboardPayload::Text(text))
}

fn wl_paste_type(mime: &str, max: usize) -> Result<Vec<u8>, String> {
    let output = Command::new("wl-paste")
        .args(["--no-newline", "--type", mime])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!("wl-paste --type {mime} failed"));
    }
    if output.stdout.len() > max {
        return Err(format!("clipboard payload exceeds {max} bytes"));
    }
    Ok(output.stdout)
}

fn wl_paste_plain(max: usize) -> Result<Vec<u8>, String> {
    let output = Command::new("wl-paste")
        .args(["--no-newline"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("wl-paste failed (is a Wayland clipboard available?)".into());
    }
    if output.stdout.len() > max {
        return Err(format!("clipboard payload exceeds {max} bytes"));
    }
    Ok(output.stdout)
}

fn read_clipboard_xclip(limits: &Limits) -> Result<ClipboardPayload, String> {
    if let Ok(bytes) = run_capture(
        "xclip",
        &["-selection", "clipboard", "-t", "image/png", "-o"],
    ) && !bytes.is_empty()
        && Format::is_image_bytes(&bytes)
    {
        if bytes.len() > limits.clipboard_bytes {
            return Err(format!(
                "clipboard payload exceeds {} bytes",
                limits.clipboard_bytes
            ));
        }
        return Ok(ClipboardPayload::Image {
            mime: "image/png".into(),
            bytes,
        });
    }
    let bytes = run_capture("xclip", &["-selection", "clipboard", "-o"])?;
    clipboard_bytes_to_payload(bytes, limits)
}

fn read_clipboard_xsel(limits: &Limits) -> Result<ClipboardPayload, String> {
    let bytes = run_capture("xsel", &["--clipboard", "--output"])?;
    clipboard_bytes_to_payload(bytes, limits)
}

fn clipboard_bytes_to_payload(bytes: Vec<u8>, limits: &Limits) -> Result<ClipboardPayload, String> {
    if bytes.len() > limits.clipboard_bytes {
        return Err(format!(
            "clipboard payload exceeds {} bytes",
            limits.clipboard_bytes
        ));
    }
    if Format::is_image_bytes(&bytes) {
        return Ok(ClipboardPayload::Image {
            mime: "image".into(),
            bytes,
        });
    }
    let text =
        String::from_utf8(bytes).map_err(|_| "clipboard is not valid UTF-8 text".to_string())?;
    Ok(ClipboardPayload::Text(text))
}

fn run_capture(bin: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("{bin} failed: {e}"))?;
    if !output.status.success() {
        return Err(format!("{bin} exited with {}", output.status));
    }
    Ok(output.stdout)
}

pub fn which(bin: &str) -> Option<std::path::PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths).find_map(|dir| {
        let candidate = dir.join(bin);
        candidate.is_file().then_some(candidate)
    })
}

/// Run a local helper with an argument array. Never uses a shell.
pub fn run_local(bin: &str, args: &[&str]) -> Result<String, String> {
    if which(bin).is_none() {
        return Err(format!("{bin} not found in PATH"));
    }
    let output = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("failed to run {bin}: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("{bin} failed: {err}"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub enum StdinDecision {
    Snapshot(Vec<u8>),
    Follow(StdinPump),
}

/// Saved pipe after stdin is rebound to the stdout TTY for keyboard input.
static PIPED_STDIN: Mutex<Option<File>> = Mutex::new(None);

/// Keep a piped stdin readable and make the process stdin a TTY for crossterm.
///
/// `cat file | peek` leaves stdin as a pipe, so crossterm opens `/dev/tty` for
/// keys. Some sandboxes deny that open with EACCES. Duplicating the pipe and
/// pointing fd 0 at the stdout TTY keeps pipe bytes and lets raw mode use stdin.
pub fn prepare_piped_stdio() -> Result<(), String> {
    if io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Ok(());
    }
    let stdin_fd = io::stdin().as_raw_fd();
    let stdout_fd = io::stdout().as_raw_fd();
    let saved = unsafe { libc::dup(stdin_fd) };
    if saved < 0 {
        return Err(format!(
            "failed to keep piped stdin: {}",
            io::Error::last_os_error()
        ));
    }
    unsafe {
        let flags = libc::fcntl(saved, libc::F_GETFD);
        if flags >= 0 {
            let _ = libc::fcntl(saved, libc::F_SETFD, flags | libc::FD_CLOEXEC);
        }
    }
    let pipe = unsafe { File::from_raw_fd(saved) };
    if unsafe { libc::dup2(stdout_fd, stdin_fd) } < 0 {
        return Err(format!(
            "failed to attach keyboard TTY for piped stdin: {}",
            io::Error::last_os_error()
        ));
    }
    *PIPED_STDIN
        .lock()
        .map_err(|_| "piped stdin lock poisoned".to_string())? = Some(pipe);
    Ok(())
}

fn take_stdin_reader() -> StdinReader {
    if let Ok(mut guard) = PIPED_STDIN.lock()
        && let Some(file) = guard.take()
    {
        return StdinReader::File(file);
    }
    StdinReader::Stdin
}

enum StdinReader {
    File(File),
    Stdin,
}

impl Read for StdinReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::File(file) => file.read(buf),
            Self::Stdin => io::stdin().lock().read(buf),
        }
    }
}

/// In-flight pipe chunks kept before the UI thread drains them.
/// A bounded queue applies backpressure instead of dropping unread bytes.
const STDIN_QUEUE_CHUNKS: usize = 32;

pub struct StdinPump {
    rx: Receiver<StdinMsg>,
    pub buf: Vec<u8>,
    pub eof: bool,
}

enum StdinMsg {
    Chunk(Vec<u8>),
    Eof,
    Err,
}

impl StdinPump {
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::sync_channel(STDIN_QUEUE_CHUNKS);
        thread::spawn(move || {
            let mut stdin = take_stdin_reader();
            let mut tmp = [0u8; 8192];
            loop {
                match stdin.read(&mut tmp) {
                    Ok(0) => {
                        let _ = tx.send(StdinMsg::Eof);
                        break;
                    }
                    Ok(n) => {
                        if tx.send(StdinMsg::Chunk(tmp[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = err;
                        let _ = tx.send(StdinMsg::Err);
                        break;
                    }
                }
            }
        });
        Self {
            rx,
            buf: Vec::new(),
            eof: false,
        }
    }

    /// Drain every chunk that has already arrived. Unread bytes stay in `buf`
    /// until the caller takes them; the reader thread blocks on a full queue
    /// instead of discarding pipe data.
    pub fn poll(&mut self, _max_keep: usize) {
        loop {
            match self.rx.try_recv() {
                Ok(StdinMsg::Chunk(chunk)) => {
                    self.buf.extend_from_slice(&chunk);
                }
                Ok(StdinMsg::Eof) => {
                    self.eof = true;
                    break;
                }
                Ok(StdinMsg::Err) => {
                    self.eof = true;
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.eof = true;
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod stdin_pump_tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn poll_keeps_every_arrived_byte() {
        let (tx, rx) = mpsc::sync_channel(4);
        tx.send(StdinMsg::Chunk(b"hello ".to_vec())).unwrap();
        tx.send(StdinMsg::Chunk(b"pipe-data".to_vec())).unwrap();
        tx.send(StdinMsg::Eof).unwrap();
        let mut pump = StdinPump {
            rx,
            buf: Vec::new(),
            eof: false,
        };
        pump.poll(4);
        assert_eq!(pump.buf, b"hello pipe-data");
        assert!(pump.eof);
    }
}

/// Decide snapshot vs live follow for piped stdin without blocking the TUI forever.
pub fn decide_piped_stdin(limits: &Limits) -> Result<StdinDecision, String> {
    let mut pump = StdinPump::spawn();
    let start = Instant::now();
    let wait = Duration::from_millis(STDIN_SNAPSHOT_WAIT_MS);
    loop {
        pump.poll(limits.snapshot_bytes.saturating_mul(2));
        if pump.eof {
            if pump.buf.len() > limits.snapshot_bytes {
                return Ok(StdinDecision::Follow(pump));
            }
            return Ok(StdinDecision::Snapshot(pump.buf));
        }
        if pump.buf.len() > limits.snapshot_bytes {
            return Ok(StdinDecision::Follow(pump));
        }
        if start.elapsed() >= wait && !pump.buf.is_empty() {
            return Ok(StdinDecision::Follow(pump));
        }
        if start.elapsed() >= wait.saturating_mul(4) {
            // No data yet: still treat as live so `journalctl -f | peek` paints immediately.
            return Ok(StdinDecision::Follow(pump));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

pub fn file_len(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|m| m.len())
}

/// Marks drawn in the text gutter (diff/git roles emit these).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GutterMarkKind {
    Added,
    Removed,
    Changed,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GutterMark {
    /// 1-based line.
    pub line: usize,
    pub kind: GutterMarkKind,
}
