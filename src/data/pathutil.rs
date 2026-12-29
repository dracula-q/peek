//! Path helpers: zip-slip rejection and inner-archive name normalisation.

use std::io::Write;
use std::path::{Component, Path, PathBuf};

/// Normalise an archive member name and reject zip-slip / absolute escapes.
pub fn normalize_inner(inner: &str) -> Result<String, String> {
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return Err("empty archive member name".into());
    }
    if trimmed.contains('\0') {
        return Err("archive member name contains NUL".into());
    }
    let unified = trimmed.replace('\\', "/");
    if unified.starts_with('/') || unified.starts_with("//") {
        return Err("absolute archive member path rejected".into());
    }
    if unified.len() >= 2 && unified.as_bytes()[1] == b':' {
        return Err("drive-letter archive member path rejected".into());
    }

    let mut parts: Vec<&str> = Vec::new();
    for raw in unified.split('/') {
        if raw.is_empty() || raw == "." {
            continue;
        }
        if raw == ".." {
            if parts.pop().is_none() {
                return Err("zip-slip: archive member escapes archive root".into());
            }
            continue;
        }
        parts.push(raw);
    }
    if parts.is_empty() {
        return Err("archive member resolves to empty path".into());
    }
    Ok(parts.join("/"))
}

/// True when `inner` is a safe relative member path.
pub fn is_safe_inner(inner: &str) -> bool {
    normalize_inner(inner).is_ok()
}

/// Reject a filesystem path that would escape `root` after join.
pub fn join_under(root: &Path, inner: &str) -> Result<PathBuf, String> {
    let norm = normalize_inner(inner)?;
    let mut out = root.to_path_buf();
    for part in norm.split('/') {
        out.push(part);
    }
    let root_can = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    if let Ok(can) = out.canonicalize()
        && !can.starts_with(&root_can)
    {
        return Err("path escapes destination root".into());
    }
    // Also reject `..` components even if the file does not exist yet.
    for c in Path::new(&norm).components() {
        if matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return Err("path escapes destination root".into());
        }
    }
    Ok(out)
}

/// Create a new regular file. Refuses existing paths, including dangling
/// symlinks, and uses `create_new` so a concurrent writer cannot be overwritten.
pub fn write_new_regular_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    refuse_existing_save_target(path)?;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    let mut file = match opts.open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            refuse_existing_save_target(path)?;
            return Err(format!("refusing to overwrite existing {}", path.display()));
        }
        Err(err) => return Err(format!("save failed: {err}")),
    };
    if let Err(err) = file.write_all(bytes) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(format!("save failed: {err}"));
    }
    if let Err(err) = file.sync_all() {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(format!("save failed: {err}"));
    }
    Ok(())
}

fn refuse_existing_save_target(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err("refusing to write through a symlink".into());
            }
            Err(format!("refusing to overwrite existing {}", path.display()))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("stat failed: {err}")),
    }
}

/// Safe default filename for "save separately" next to a source document.
pub fn sanitize_save_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("empty save name".into());
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\0') {
        return Err("save name must be a single file name".into());
    }
    if trimmed == "." || trimmed == ".." {
        return Err("invalid save name".into());
    }
    Ok(trimmed.to_string())
}

pub fn looks_like_env_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == ".env" || lower.starts_with(".env.")
}
