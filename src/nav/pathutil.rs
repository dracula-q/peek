//! Path helpers that keep navigation inside a project root.

use std::path::{Component, Path, PathBuf};

/// Normalize `.` / `..` without touching the filesystem. `None` if the result
/// would escape above a relative start (leading `..` after reduction).
pub fn lexical_normalize(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::Normal(s) => out.push(s),
        }
    }
    Some(out)
}

/// Join `rel` under `root` and reject paths that escape `root`.
pub fn resolve_under_root(root: &Path, rel: &Path) -> Option<PathBuf> {
    if rel.is_absolute() {
        let norm = lexical_normalize(rel)?;
        let root_norm = lexical_normalize(root).unwrap_or_else(|| root.to_path_buf());
        if norm.starts_with(&root_norm) {
            return Some(norm);
        }
        return None;
    }
    let joined = root.join(rel);
    let norm = lexical_normalize(&joined)?;
    let root_norm = lexical_normalize(root).unwrap_or_else(|| root.to_path_buf());
    if norm.starts_with(&root_norm) {
        Some(norm)
    } else {
        None
    }
}

/// Relative path from `root` to `path` using `/` separators. Empty if equal.
pub fn relative_slash(root: &Path, path: &Path) -> Option<String> {
    let root_norm = lexical_normalize(root).unwrap_or_else(|| root.to_path_buf());
    let path_norm = lexical_normalize(path).unwrap_or_else(|| path.to_path_buf());
    let rel = path_norm.strip_prefix(&root_norm).ok()?;
    let mut parts = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

/// Walk parents looking for `.git`, then `Cargo.toml` / `.gitignore`.
/// Falls back to `start` when it is a directory, otherwise its parent.
pub fn find_project_root(start: &Path) -> PathBuf {
    let start_dir = if start.is_dir() {
        start.to_path_buf()
    } else {
        start
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| start.to_path_buf())
    };
    let mut fallback_marker: Option<PathBuf> = None;
    let mut cur = start_dir.clone();
    loop {
        if cur.join(".git").exists() {
            return cur;
        }
        if fallback_marker.is_none()
            && (cur.join("Cargo.toml").is_file() || cur.join(".gitignore").is_file())
        {
            fallback_marker = Some(cur.clone());
        }
        if !cur.pop() {
            break;
        }
    }
    fallback_marker.unwrap_or(start_dir)
}

/// True when any path component is `.git`.
pub fn is_git_dir_component(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, Component::Normal(s) if s == ".git"))
}

/// Read at most `max` bytes. Returns `(bytes, truncated)`.
pub fn read_capped(path: &Path, max: usize) -> std::io::Result<(Vec<u8>, bool)> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut buf = vec![0u8; max.saturating_add(1)];
    let mut filled = 0usize;
    loop {
        if filled >= buf.len() {
            break;
        }
        let n = file.read(&mut buf[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    let truncated = filled > max;
    buf.truncate(filled.min(max));
    Ok((buf, truncated))
}

/// NUL in the first sniff window means binary.
pub fn looks_binary(bytes: &[u8]) -> bool {
    let window = &bytes[..bytes.len().min(super::limits::BINARY_SNIFF_BYTES)];
    window.contains(&0)
}
