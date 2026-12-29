//! Instant preview: capped read, binary sniff, no full load of large files.

use std::path::Path;

use super::limits::{MAX_PREVIEW_BYTES, MAX_PREVIEW_LINES};
use super::pathutil::{looks_binary, read_capped};

#[derive(Debug, Clone)]
pub struct Preview {
    pub path: std::path::PathBuf,
    pub lines: Vec<String>,
    pub truncated: bool,
    pub binary: bool,
    pub error: Option<String>,
    pub byte_len: u64,
    pub format_label: String,
}

impl Preview {
    pub fn empty() -> Self {
        Self {
            path: std::path::PathBuf::new(),
            lines: Vec::new(),
            truncated: false,
            binary: false,
            error: None,
            byte_len: 0,
            format_label: String::new(),
        }
    }

    pub fn status_line(&self) -> String {
        if let Some(err) = &self.error {
            return err.clone();
        }
        if self.binary {
            return format!("binary {} bytes", self.byte_len);
        }
        let more = if self.truncated { " truncated" } else { "" };
        format!("{} lines  {} bytes{more}", self.lines.len(), self.byte_len)
    }
}

pub fn load_preview(path: &Path) -> Preview {
    load_preview_limited(path, MAX_PREVIEW_BYTES, MAX_PREVIEW_LINES)
}

pub fn load_preview_limited(path: &Path, max_bytes: usize, max_lines: usize) -> Preview {
    let mut preview = Preview::empty();
    preview.path = path.to_path_buf();
    preview.format_label = label_for_path(path);
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(err) => {
            preview.error = Some(format!("preview failed: {err}"));
            return preview;
        }
    };
    if meta.is_dir() {
        preview.error = Some("directory".into());
        preview.format_label = "DIR".into();
        return preview;
    }
    preview.byte_len = meta.len();
    let (bytes, truncated_bytes) = match read_capped(path, max_bytes) {
        Ok(v) => v,
        Err(err) => {
            preview.error = Some(format!("preview failed: {err}"));
            return preview;
        }
    };
    if looks_binary(&bytes) {
        preview.binary = true;
        preview.truncated = truncated_bytes || meta.len() > bytes.len() as u64;
        return preview;
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<String> = text.lines().map(|l| l.replace('\t', "    ")).collect();
    let truncated_lines = lines.len() > max_lines;
    if truncated_lines {
        lines.truncate(max_lines);
    }
    preview.lines = lines;
    preview.truncated = truncated_bytes || truncated_lines || meta.len() > max_bytes as u64;
    preview
}

fn label_for_path(path: &Path) -> String {
    if path.is_dir() {
        return "DIR".into();
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "md" | "markdown" => "MD".into(),
        "rs" => "RUST".into(),
        "py" => "PY".into(),
        "js" | "mjs" | "cjs" | "jsx" => "JS".into(),
        "ts" | "tsx" => "TS".into(),
        "go" => "GO".into(),
        "json" => "JSON".into(),
        "toml" => "TOML".into(),
        "yaml" | "yml" => "YAML".into(),
        "csv" => "CSV".into(),
        "" => "FILE".into(),
        other => other.to_ascii_uppercase(),
    }
}
