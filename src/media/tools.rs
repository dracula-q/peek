//! Optional local helpers discovered on `PATH`. Never uses a shell.

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::limits::{MAX_TOOL_STDOUT, TOOL_TIMEOUT_MS};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Locate `bin` as a file on `PATH`. Does not execute it.
pub fn find_bin(bin: &str) -> Option<PathBuf> {
    if bin.is_empty() || bin.contains('/') || bin.contains('\\') {
        return None;
    }
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn find_first(bins: &[&str]) -> Option<(String, PathBuf)> {
    for bin in bins {
        if let Some(path) = find_bin(bin) {
            return Some(((*bin).to_string(), path));
        }
    }
    None
}

/// Run a helper with an argv array. `stdin_bytes` is written to the child stdin when present.
pub fn run_capture(
    bin: &Path,
    args: &[&OsStr],
    stdin_bytes: Option<&[u8]>,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(if stdin_bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to start {}: {e}", bin.display()))?;

    if let Some(bytes) = stdin_bytes
        && let Some(mut stdin) = child.stdin.take()
    {
        stdin
            .write_all(bytes)
            .map_err(|e| format!("failed to write helper stdin: {e}"))?;
    }

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_thread = std::thread::spawn(move || read_limited(stdout, MAX_TOOL_STDOUT));
    let err_thread = std::thread::spawn(move || read_limited(stderr, 64 * 1024));

    let status = wait_timeout(&mut child, timeout)?;
    let stdout_bytes = out_thread
        .join()
        .unwrap_or_else(|_| Err("helper stdout thread panicked".into()))?;
    let stderr_bytes = err_thread
        .join()
        .unwrap_or_else(|_| Err("helper stderr thread panicked".into()))?;

    if !status.success() {
        let err = String::from_utf8_lossy(&stderr_bytes);
        let snippet: String = err.chars().take(240).collect();
        return Err(format!("{} exited with {status}: {snippet}", bin.display()));
    }
    Ok(stdout_bytes)
}

pub fn default_timeout() -> Duration {
    Duration::from_millis(TOOL_TIMEOUT_MS)
}

fn wait_timeout(child: &mut Child, timeout: Duration) -> Result<std::process::ExitStatus, String> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {
                if start.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("helper process timed out".to_string());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(err) => return Err(format!("failed to wait for helper: {err}")),
        }
    }
}

fn read_limited(pipe: Option<impl Read>, limit: usize) -> Result<Vec<u8>, String> {
    let Some(mut pipe) = pipe else {
        return Ok(Vec::new());
    };
    let mut buf = Vec::new();
    let mut tmp = [0u8; 8192];
    loop {
        let n = pipe
            .read(&mut tmp)
            .map_err(|e| format!("failed to read helper output: {e}"))?;
        if n == 0 {
            break;
        }
        if buf.len().saturating_add(n) > limit {
            return Err("helper output exceeded size limit".to_string());
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    Ok(buf)
}

/// Temporary file that is deleted on drop. Used for stdin audio/video snapshots.
pub struct TempMediaFile {
    pub path: PathBuf,
}

impl TempMediaFile {
    pub fn write(bytes: &[u8], ext: &str) -> Result<Self, String> {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let safe_ext: String = ext
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(8)
            .collect();
        let name = format!("peek-media-{}-{n}.{safe_ext}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, bytes).map_err(|e| format!("failed to write temp media: {e}"))?;
        Ok(Self { path })
    }
}

impl Drop for TempMediaFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Spawn a long-running playback helper. The caller must kill it on stop.
pub fn spawn_player(bin: &Path, args: &[&OsStr]) -> Result<Child, String> {
    Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to start {}: {e}", bin.display()))
}
