//! Optional local helpers: PATH lookup and `Command` with argument arrays.
//! Never interpolates untrusted input into a shell.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::limits::{CMD_TIMEOUT_SECS, MAX_CMD_OUTPUT_BYTES, MAX_CMD_STDERR_BYTES};

pub fn find_in_path(bin: &str) -> Option<PathBuf> {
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

pub fn first_available(bins: &[&str]) -> Option<(String, PathBuf)> {
    for bin in bins {
        if let Some(path) = find_in_path(bin) {
            return Some(((*bin).to_string(), path));
        }
    }
    None
}

/// Prefix `./` when a path would otherwise look like a CLI flag.
pub fn safe_cli_path(path: &Path) -> PathBuf {
    let s = path.as_os_str().to_string_lossy();
    if s.starts_with('-') {
        PathBuf::from(format!("./{s}"))
    } else {
        path.to_path_buf()
    }
}

#[derive(Debug)]
pub struct CmdOutput {
    pub status_ok: bool,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

pub fn default_timeout() -> Duration {
    Duration::from_secs(CMD_TIMEOUT_SECS)
}

pub fn run_capture(bin: &str, args: &[&str], max_stdout: usize) -> Result<CmdOutput, String> {
    run_capture_timeout(bin, args, max_stdout, default_timeout())
}

/// Capture helper stdout/stderr with concurrent readers, a wall-clock timeout
/// and a hard memory cap. Extra stderr is drained so a noisy helper cannot
/// fill the pipe and stall the process.
pub fn run_capture_timeout(
    bin: &str,
    args: &[&str],
    max_stdout: usize,
    timeout: Duration,
) -> Result<CmdOutput, String> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to start {bin}: {e}"))?;

    let stdout_cap = max_stdout.min(MAX_CMD_OUTPUT_BYTES);
    let stdout_overflow = Arc::new(AtomicBool::new(false));
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stdout_flag = Arc::clone(&stdout_overflow);
    let stderr_flag = Arc::new(AtomicBool::new(false));
    let out_thread = thread::spawn(move || read_capped(stdout, stdout_cap, stdout_flag, false));
    let err_thread =
        thread::spawn(move || read_capped(stderr, MAX_CMD_STDERR_BYTES, stderr_flag, true));

    let status = match wait_timeout(&mut child, timeout, bin, &stdout_overflow) {
        Ok(status) => status,
        Err(err) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = out_thread.join();
            let _ = err_thread.join();
            return Err(err);
        }
    };

    let stdout_bytes = match out_thread.join() {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(err)) => {
            if stdout_overflow.load(Ordering::Relaxed) {
                return Err(format!("{bin} output exceeded {stdout_cap} bytes limit"));
            }
            return Err(err);
        }
        Err(_) => return Err(format!("{bin} stdout thread panicked")),
    };
    let stderr_bytes = match err_thread.join() {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(err)) => return Err(err),
        Err(_) => return Err(format!("{bin} stderr thread panicked")),
    };

    if stdout_overflow.load(Ordering::Relaxed) {
        return Err(format!("{bin} output exceeded {stdout_cap} bytes limit"));
    }

    Ok(CmdOutput {
        status_ok: status.success(),
        stdout: stdout_bytes,
        stderr: String::from_utf8_lossy(&stderr_bytes).trim().to_string(),
    })
}

fn wait_timeout(
    child: &mut Child,
    timeout: Duration,
    bin: &str,
    stdout_overflow: &AtomicBool,
) -> Result<std::process::ExitStatus, String> {
    let start = Instant::now();
    loop {
        if stdout_overflow.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{bin} output exceeded size limit"));
        }
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {
                if start.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "{bin}: превышено время ожидания {} с",
                        timeout.as_secs().max(1)
                    ));
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(err) => return Err(format!("{bin} wait failed: {err}")),
        }
    }
}

/// Read a pipe up to `limit` stored bytes. When `drain_overflow` is true, extra
/// bytes are discarded so the writer cannot block on a full pipe.
fn read_capped(
    pipe: Option<impl Read>,
    limit: usize,
    overflow: Arc<AtomicBool>,
    drain_overflow: bool,
) -> Result<Vec<u8>, String> {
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
            overflow.store(true, Ordering::Relaxed);
            let room = limit.saturating_sub(buf.len());
            if room > 0 {
                buf.extend_from_slice(&tmp[..room]);
            }
            if !drain_overflow {
                // Keep draining stdout after the cap so wait/kill can finish
                // without unbounded allocation.
                drain_rest(&mut pipe)?;
                break;
            }
            continue;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    Ok(buf)
}

fn drain_rest(pipe: &mut impl Read) -> Result<(), String> {
    let mut tmp = [0u8; 8192];
    loop {
        let n = pipe
            .read(&mut tmp)
            .map_err(|e| format!("failed to drain helper output: {e}"))?;
        if n == 0 {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn run_capture_reads_stdout_while_stderr_exceeds_pipe_buffer() {
        assert!(
            find_in_path("python3").is_some(),
            "python3 is required for helper capture regression"
        );
        let script = "import sys; sys.stderr.buffer.write(b'e'*200000); sys.stdout.write('ok')";
        let started = Instant::now();
        let out = run_capture_timeout("python3", &["-c", script], 1024, Duration::from_secs(5))
            .expect("helper with large stderr must finish");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(out.status_ok);
        assert_eq!(out.stdout, b"ok");
        assert!(out.stderr.len() <= MAX_CMD_STDERR_BYTES);
    }

    #[test]
    fn run_capture_times_out_and_kills_hung_helper() {
        let started = Instant::now();
        let err = run_capture_timeout("sleep", &["30"], 1024, Duration::from_millis(250))
            .expect_err("hung helper must time out");
        assert!(
            err.contains("время ожидания") || err.contains("timed out") || err.contains("sleep"),
            "{err}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "timeout waited too long: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn run_capture_rejects_stdout_over_limit() {
        assert!(
            find_in_path("python3").is_some(),
            "python3 is required for helper capture regression"
        );
        let script = "import sys; sys.stdout.buffer.write(b'x'*8192)";
        let err = run_capture_timeout("python3", &["-c", script], 128, Duration::from_secs(5))
            .expect_err("stdout over limit must fail");
        assert!(err.contains("limit") || err.contains("exceeded"), "{err}");
    }
}
