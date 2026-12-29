//! Optional local helpers. Commands are argv arrays; missing tools return a message.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::compat::run_capture_timeout;
use super::limits::{MAX_TOOL_OUTPUT_BYTES, TOOL_TIMEOUT_SECS};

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

pub fn tool_available(bin: &str) -> bool {
    find_in_path(bin).is_some()
}

pub fn run_tool(bin: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    run_tool_with_limits(
        bin,
        args,
        MAX_TOOL_OUTPUT_BYTES,
        Duration::from_secs(TOOL_TIMEOUT_SECS),
    )
}

/// Capture helper stdout with concurrent pipe readers, a wall-clock timeout and
/// a hard byte cap. Stderr is drained past its stored cap so a noisy helper
/// cannot fill the pipe and stall the process.
fn run_tool_with_limits(
    bin: &str,
    args: &[&str],
    max_stdout: usize,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    if find_in_path(bin).is_none() {
        return Err(format!(
            "утилита `{bin}` не найдена в PATH; установите её локально или используйте текстовый режим"
        ));
    }

    match run_capture_timeout(bin, args, max_stdout, timeout) {
        Ok(output) if output.status_ok => {
            if output.stdout.len() > max_stdout {
                return Err(tool_output_limit_error(bin, max_stdout));
            }
            Ok(output.stdout)
        }
        Ok(output) => {
            if output.stderr.is_empty() {
                Err(format!("{bin} завершился с ошибкой"))
            } else {
                Err(format!("{bin}: {}", output.stderr))
            }
        }
        Err(err) => Err(map_capture_error(bin, err, max_stdout, timeout)),
    }
}

fn tool_output_limit_error(bin: &str, max_stdout: usize) -> String {
    format!("{bin}: вывод превышает лимит {max_stdout} байт")
}

/// Test helper: same capture path as [`run_tool`], with a caller-chosen timeout.
#[cfg(test)]
pub fn run_tool_with_timeout(
    bin: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    run_tool_with_limits(bin, args, MAX_TOOL_OUTPUT_BYTES, timeout)
}

fn map_capture_error(bin: &str, err: String, max_stdout: usize, timeout: Duration) -> String {
    if err.contains("output exceeded") {
        return tool_output_limit_error(bin, max_stdout);
    }
    if err.contains("время ожидания") {
        return format!(
            "{bin}: превышено время ожидания {} с",
            timeout.as_secs().max(1)
        );
    }
    if err.contains("failed to start") {
        return format!("не удалось запустить {bin}: {err}");
    }
    err
}

pub fn write_temp_file(prefix: &str, suffix: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let mut dir = std::env::temp_dir();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    dir.push(format!(
        "peek-docs-{prefix}-{}-{nanos}{suffix}",
        std::process::id()
    ));
    std::fs::write(&dir, bytes).map_err(|e| format!("не удалось записать временный файл: {e}"))?;
    Ok(dir)
}

pub fn remove_quietly(path: &Path) {
    let _ = std::fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn rejects_path_like_tool_names() {
        assert!(find_in_path("../pdftotext").is_none());
        assert!(find_in_path("/bin/sh").is_none());
    }

    #[test]
    fn run_tool_reads_stdout_larger_than_pipe_buffer() {
        assert!(
            find_in_path("head").is_some(),
            "head is required for helper capture regression"
        );
        let started = Instant::now();
        let out = run_tool("head", &["-c", "262144", "/dev/zero"])
            .expect("256 KiB stdout must not stall the helper");
        assert_eq!(out.len(), 262144);
        assert!(out.iter().all(|&b| b == 0));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "256 KiB capture waited too long: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn run_tool_drains_stderr_larger_than_pipe_buffer() {
        assert!(
            find_in_path("python3").is_some(),
            "python3 is required for helper capture regression"
        );
        let script = "import sys; sys.stderr.buffer.write(b'e'*200000); sys.stdout.write('ok')";
        let started = Instant::now();
        let out =
            run_tool("python3", &["-c", script]).expect("helper with large stderr must finish");
        assert_eq!(out, b"ok");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "stderr drain waited too long: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn run_tool_times_out_and_kills_hung_helper() {
        assert!(
            find_in_path("sleep").is_some(),
            "sleep is required for helper timeout regression"
        );
        let started = Instant::now();
        let err = run_tool_with_limits("sleep", &["30"], 1024, Duration::from_millis(250))
            .expect_err("hung helper must time out");
        assert!(
            err.contains("время ожидания") || err.contains("sleep"),
            "{err}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "timeout waited too long: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn run_tool_rejects_stdout_over_limit() {
        assert!(
            find_in_path("head").is_some(),
            "head is required for helper capture regression"
        );
        let over = (MAX_TOOL_OUTPUT_BYTES + 1).to_string();
        let started = Instant::now();
        let err = run_tool("head", &["-c", over.as_str(), "/dev/zero"])
            .expect_err("stdout over limit must fail");
        assert!(
            err.contains("лимит") || err.contains("limit") || err.contains("exceeded"),
            "{err}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "limit rejection waited too long: {:?}",
            started.elapsed()
        );
    }
}
