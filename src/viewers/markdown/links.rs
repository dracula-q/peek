use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::safety::{has_control_chars, is_shell_binary, percent_decode_strict};

/// Inclusive-exclusive display-column span of a clickable target on a visual line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HitSpan {
    pub col_start: usize,
    pub col_end: usize,
    pub kind: HitKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HitKind {
    Link(String),
    Footnote(String),
    Checkbox { task_idx: usize },
    CopyCode { block_idx: usize },
    FoldHeading { toc_idx: usize },
    FrontmatterToggle,
    DiagramToggle { diagram_idx: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedLink {
    Anchor {
        name: String,
    },
    Local {
        path: PathBuf,
        anchor: Option<String>,
    },
    Http {
        url: String,
    },
    Rejected {
        reason: String,
    },
}

/// GitHub-like heading slug: lowercase, spaces to `-`, keep letters/digits/unicode, drop punctuation.
pub fn slugify_heading(text: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in text.trim().chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
            prev_dash = false;
        } else if ch == ' ' || ch == '-' || ch == '_' {
            if !out.is_empty() && !prev_dash {
                out.push('-');
                prev_dash = true;
            }
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

fn split_anchor(url: &str) -> (&str, Option<&str>) {
    if let Some(idx) = url.find('#') {
        let (path, frag) = url.split_at(idx);
        let anchor = &frag[1..];
        (
            path,
            if anchor.is_empty() {
                None
            } else {
                Some(anchor)
            },
        )
    } else {
        (url, None)
    }
}

fn looks_like_windows_drive(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// Resolve a Markdown href against the source document directory.
pub fn resolve_link(
    url: &str,
    base_dir: Option<&Path>,
    current_file: Option<&Path>,
) -> ResolvedLink {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return ResolvedLink::Rejected {
            reason: "empty link".to_string(),
        };
    }
    if has_control_chars(trimmed) {
        return ResolvedLink::Rejected {
            reason: "link contains control characters".to_string(),
        };
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("javascript:")
        || lower.starts_with("data:")
        || lower.starts_with("vbscript:")
        || lower.starts_with("about:")
    {
        return ResolvedLink::Rejected {
            reason: format!("blocked scheme in {trimmed}"),
        };
    }

    if lower.starts_with("http://") || lower.starts_with("https://") {
        return ResolvedLink::Http {
            url: trimmed.to_string(),
        };
    }

    if trimmed.starts_with('#') {
        let name = trimmed.trim_start_matches('#').to_string();
        if name.is_empty() {
            return ResolvedLink::Rejected {
                reason: "empty anchor".to_string(),
            };
        }
        return ResolvedLink::Anchor { name };
    }

    let without_file = if lower.starts_with("file://") {
        trimmed[7..].to_string()
    } else if lower.starts_with("mailto:") {
        return ResolvedLink::Rejected {
            reason: "mailto links are not opened".to_string(),
        };
    } else {
        trimmed.to_string()
    };

    let (path_part, anchor) = split_anchor(&without_file);
    if path_part.is_empty() {
        if let Some(name) = anchor {
            return ResolvedLink::Anchor {
                name: name.to_string(),
            };
        }
        return ResolvedLink::Rejected {
            reason: "empty path".to_string(),
        };
    }

    let decoded = match percent_decode_strict(path_part) {
        Ok(value) => value,
        Err(reason) => {
            return ResolvedLink::Rejected { reason };
        }
    };
    let path = Path::new(&decoded);
    let resolved = if path.is_absolute() || looks_like_windows_drive(&decoded) {
        path.to_path_buf()
    } else if let Some(dir) = base_dir {
        dir.join(path)
    } else if let Some(file) = current_file.and_then(Path::parent) {
        file.join(path)
    } else {
        path.to_path_buf()
    };

    ResolvedLink::Local {
        path: resolved,
        anchor: anchor.map(ToString::to_string),
    }
}

/// Hit-test a visual line. `display_col` is relative to the start of the rendered line.
pub fn hit_test_line(hits: &[HitSpan], display_col: usize) -> Option<&HitSpan> {
    hits.iter()
        .find(|h| display_col >= h.col_start && display_col < h.col_end)
}

pub fn find_bin(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.contains('/') || name.contains('\\') || has_control_chars(name) {
        return None;
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let cand = dir.join(name);
        if !cand.is_file() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let Ok(meta) = cand.metadata() else {
                continue;
            };
            if meta.permissions().mode() & 0o111 == 0 {
                continue;
            }
        }
        return Some(cand);
    }
    None
}

/// Open an http(s) URL with the system handler. Never uses a shell.
/// Only `http://` and `https://` are accepted. Call only on explicit user action.
pub fn open_http_url(url: &str) -> Result<(), String> {
    if has_control_chars(url) {
        return Err("URL contains control characters".to_string());
    }
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("only http(s) URLs can be opened in a browser".to_string());
    }

    if let Some(browser) = std::env::var_os("BROWSER") {
        let browser = browser.to_string_lossy();
        let bin = browser.split_whitespace().next().unwrap_or("").trim();
        if !bin.is_empty() {
            if has_control_chars(bin) || is_shell_binary(bin) {
                return Err("BROWSER must be a non-shell binary".to_string());
            }
            Command::new(bin)
                .arg(trimmed)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("BROWSER spawn failed: {e}"))?;
            return Ok(());
        }
    }

    let opener = find_bin("xdg-open")
        .ok_or_else(|| "xdg-open not found in PATH; set BROWSER to a binary".to_string())?;
    Command::new(opener)
        .arg(trimmed)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("xdg-open failed: {e}"))?;
    Ok(())
}

pub fn heading_matches_anchor(slug: &str, text: &str, anchor: &str) -> bool {
    let want = anchor.trim().trim_start_matches('#');
    if want.is_empty() {
        return false;
    }
    slug == want
        || slug.eq_ignore_ascii_case(want)
        || slugify_heading(text) == slugify_heading(want)
        || text.eq_ignore_ascii_case(want)
}
