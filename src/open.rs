//! Document sources and open requests shared by the host and role viewers.

use std::path::{Component, Path, PathBuf};

use crate::format::Format;

/// Where a document comes from. Roles open nested archive members through the
/// same viewers as ordinary files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocSource {
    Path(PathBuf),
    Directory(PathBuf),
    Memory {
        title: String,
        bytes: Vec<u8>,
        base_dir: Option<PathBuf>,
    },
    Nested {
        archive: PathBuf,
        inner: String,
    },
    StdinSnapshot(Vec<u8>),
    StdinFollow,
    Clipboard,
}

/// Request to open or preview a document. Integrator and App honour `new_tab`,
/// `preview`, `line`, `column` and `anchor`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    pub source: DocSource,
    pub format: Option<Format>,
    /// 1-based line to jump to after open.
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub anchor: Option<String>,
    pub new_tab: bool,
    /// Instant preview without pinning a tab (nav sidebar).
    pub preview: bool,
}

impl OpenRequest {
    pub fn path(path: impl Into<PathBuf>) -> Self {
        Self {
            source: DocSource::Path(path.into()),
            format: None,
            line: None,
            column: None,
            anchor: None,
            new_tab: true,
            preview: false,
        }
    }

    pub fn directory(path: impl Into<PathBuf>) -> Self {
        Self {
            source: DocSource::Directory(path.into()),
            format: Some(Format::Directory),
            line: None,
            column: None,
            anchor: None,
            new_tab: true,
            preview: false,
        }
    }

    pub fn with_line(mut self, line: usize) -> Self {
        self.line = Some(line.max(1));
        self
    }

    pub fn with_anchor(mut self, anchor: impl Into<String>) -> Self {
        self.anchor = Some(anchor.into());
        self
    }

    pub fn preview(mut self) -> Self {
        self.preview = true;
        self.new_tab = false;
        self
    }
}

/// Normalize an archive member path and reject zip-slip (`..`, absolute, empty).
pub fn normalize_archive_inner(inner: &str) -> Result<String, String> {
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return Err("empty archive member path".into());
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return Err("archive member path must be relative".into());
    }
    let path = Path::new(trimmed);
    let mut parts: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Normal(s) => {
                let Some(name) = s.to_str() else {
                    return Err("archive member path is not valid UTF-8".into());
                };
                if name == ".." {
                    return Err("archive member path escapes archive root".into());
                }
                parts.push(name.to_string());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                return Err("archive member path escapes archive root".into());
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err("archive member path must be relative".into());
            }
        }
    }
    if parts.is_empty() {
        return Err("empty archive member path".into());
    }
    Ok(parts.join("/"))
}

/// True when `url` is safe to hand to a system browser (http/https only).
pub fn is_http_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Classify a Markdown-style target: local path, in-document anchor, or http(s).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    Anchor(String),
    Local {
        path: PathBuf,
        anchor: Option<String>,
    },
    Http(String),
    Rejected(String),
}

pub fn resolve_link(base_dir: Option<&Path>, raw: &str) -> LinkTarget {
    let raw = raw.trim();
    if raw.is_empty() {
        return LinkTarget::Rejected("empty link".into());
    }
    if let Some(anchor) = raw.strip_prefix('#') {
        return LinkTarget::Anchor(anchor.to_string());
    }
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("javascript:") || lower.starts_with("data:") {
        return LinkTarget::Rejected(format!("blocked URL scheme: {raw}"));
    }
    if is_http_url(raw) {
        return LinkTarget::Http(raw.to_string());
    }
    if lower.starts_with("file:") {
        let rest = raw
            .trim_start_matches("file://")
            .trim_start_matches("file:");
        return split_local(base_dir, rest);
    }
    if lower.contains("://") {
        return LinkTarget::Rejected(format!("unsupported URL scheme: {raw}"));
    }
    split_local(base_dir, raw)
}

fn split_local(base_dir: Option<&Path>, raw: &str) -> LinkTarget {
    let (path_part, anchor) = match raw.split_once('#') {
        Some((p, a)) => (p, Some(a.to_string())),
        None => (raw, None),
    };
    if path_part.is_empty() {
        return match anchor {
            Some(a) => LinkTarget::Anchor(a),
            None => LinkTarget::Rejected("empty local path".into()),
        };
    }
    let path = PathBuf::from(path_part);
    let resolved = if path.is_absolute() {
        path
    } else if let Some(base) = base_dir {
        base.join(path)
    } else {
        path
    };
    LinkTarget::Local {
        path: resolved,
        anchor,
    }
}
