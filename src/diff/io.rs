//! Bounded local file reads. No network, no shell.

use std::fs;
use std::path::Path;

use super::limits::{BINARY_SNIFF_BYTES, MAX_DIFF_FILE_BYTES, MAX_DIFF_LINES};

#[derive(Debug, Clone)]
pub struct LoadedText {
    pub title: String,
    pub text: String,
    pub binary: bool,
    pub bytes: u64,
}

pub fn is_binary_bytes(bytes: &[u8]) -> bool {
    let n = bytes.len().min(BINARY_SNIFF_BYTES);
    bytes[..n].contains(&0)
}

pub fn load_path(path: &Path) -> Result<LoadedText, String> {
    let title = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| path.display().to_string());

    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.is_dir() {
        return Err(format!("{} is a directory", path.display()));
    }
    if meta.len() > MAX_DIFF_FILE_BYTES {
        return Err(format!(
            "{} is {} bytes; diff limit is {} bytes",
            path.display(),
            meta.len(),
            MAX_DIFF_FILE_BYTES
        ));
    }
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    loaded_from_bytes(title, &bytes)
}

pub fn loaded_from_bytes(title: String, bytes: &[u8]) -> Result<LoadedText, String> {
    if bytes.len() as u64 > MAX_DIFF_FILE_BYTES {
        return Err(format!(
            "{title} is {} bytes; diff limit is {} bytes",
            bytes.len(),
            MAX_DIFF_FILE_BYTES
        ));
    }
    if is_binary_bytes(bytes) {
        return Ok(LoadedText {
            title,
            text: String::new(),
            binary: true,
            bytes: bytes.len() as u64,
        });
    }
    let text = String::from_utf8(bytes.to_vec()).map_err(|_| {
        format!("{title} is not valid UTF-8; open it as hex/binary instead of a text diff")
    })?;
    let lines = if text.is_empty() {
        0
    } else {
        text.lines().count()
    };
    if lines > MAX_DIFF_LINES {
        return Err(format!(
            "{title} has {lines} lines; diff limit is {MAX_DIFF_LINES}"
        ));
    }
    Ok(LoadedText {
        title,
        text,
        binary: false,
        bytes: bytes.len() as u64,
    })
}

pub fn empty_loaded(title: impl Into<String>) -> LoadedText {
    LoadedText {
        title: title.into(),
        text: String::new(),
        binary: false,
        bytes: 0,
    }
}
