use std::io::Write;
use std::process::{Command, Stdio};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyBackend {
    WlCopy,
    Xclip,
    Xsel,
    Osc52,
}

impl CopyBackend {
    pub fn label(self) -> &'static str {
        match self {
            CopyBackend::WlCopy => "wl-copy",
            CopyBackend::Xclip => "xclip",
            CopyBackend::Xsel => "xsel",
            CopyBackend::Osc52 => "OSC 52",
        }
    }
}

/// Copy text to clipboard using Wayland `wl-copy`, then X11 `xclip`/`xsel`,
/// falling back to the OSC 52 escape sequence.
pub fn copy_to_clipboard(text: &str) -> Result<CopyBackend, String> {
    if try_wl_copy(text).is_ok() {
        return Ok(CopyBackend::WlCopy);
    }
    if try_xclip(text).is_ok() {
        return Ok(CopyBackend::Xclip);
    }
    if try_xsel(text).is_ok() {
        return Ok(CopyBackend::Xsel);
    }
    write_osc52(text)?;
    Ok(CopyBackend::Osc52)
}

fn try_xclip(text: &str) -> Result<(), String> {
    if std::env::var_os("DISPLAY").is_none() {
        return Err("DISPLAY not set".into());
    }
    pipe_to_clipboard_helper("xclip", &["-selection", "clipboard"], text)
}

fn try_xsel(text: &str) -> Result<(), String> {
    if std::env::var_os("DISPLAY").is_none() {
        return Err("DISPLAY not set".into());
    }
    pipe_to_clipboard_helper("xsel", &["--clipboard", "--input"], text)
}

fn pipe_to_clipboard_helper(bin: &str, args: &[&str], text: &str) -> Result<(), String> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{bin} exited with {status}"))
    }
}

fn try_wl_copy(text: &str) -> Result<(), String> {
    // Only attempt wl-copy if a Wayland display is active
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return Err("WAYLAND_DISPLAY not set".into());
    }

    let mut child = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| e.to_string())?;
    }

    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("wl-copy exited with {status}"))
    }
}

pub fn format_osc52(text: &str) -> String {
    let encoded = STANDARD.encode(text.as_bytes());
    format!("\x1b]52;c;{encoded}\x07")
}

fn write_osc52(text: &str) -> Result<(), String> {
    let seq = format_osc52(text);
    // Prefer /dev/tty so OSC 52 works even if stdout was redirected
    if let Ok(mut tty) = std::fs::OpenOptions::new().write(true).open("/dev/tty") {
        tty.write_all(seq.as_bytes())
            .and_then(|_| tty.flush())
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(seq.as_bytes())
        .and_then(|_| stdout.flush())
        .map_err(|e| e.to_string())
}
