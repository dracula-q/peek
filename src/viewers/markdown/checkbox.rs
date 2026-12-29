use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::parser::TaskMark;
use super::safety::refuse_symlink_write_target;

pub use super::safety::MAX_MARKDOWN_BYTES;

fn marker_replacement(marker: &str) -> Option<&'static str> {
    match marker {
        "[ ]" => Some("[x]"),
        "[x]" | "[X]" => Some("[ ]"),
        other if other.starts_with('[') && other.ends_with(']') && other.len() >= 3 => {
            let inner = &other[1..other.len() - 1];
            if inner.chars().all(|c| c.is_whitespace()) {
                Some("[x]")
            } else {
                Some("[ ]")
            }
        }
        _ => None,
    }
}

fn find_nth_task_range(source: &str, n: usize) -> Option<std::ops::Range<usize>> {
    let mut seen = 0usize;
    let bytes = source.as_bytes();
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        if bytes[i] == b'[' && bytes[i + 2] == b']' {
            let inner = bytes[i + 1];
            if inner == b' ' || inner == b'x' || inner == b'X' || inner == b'\t' {
                if seen == n {
                    return Some(i..i + 3);
                }
                seen += 1;
                i += 3;
                continue;
            }
        }
        i += 1;
    }
    None
}

/// Toggle a GFM task marker in source (`[ ]` ↔ `[x]`). Returns the new source.
pub fn toggle_task_in_source(source: &str, task: &TaskMark) -> Result<String, String> {
    toggle_task_at(source, task, None)
}

pub fn toggle_task_at(
    source: &str,
    task: &TaskMark,
    task_idx: Option<usize>,
) -> Result<String, String> {
    let range = if task.range.end <= source.len()
        && task.range.start < task.range.end
        && source.is_char_boundary(task.range.start)
        && source.is_char_boundary(task.range.end)
        && marker_replacement(&source[task.range.clone()]).is_some()
    {
        task.range.clone()
    } else if let Some(idx) = task_idx {
        find_nth_task_range(source, idx)
            .ok_or_else(|| "checkbox marker not found in source".to_string())?
    } else {
        return Err("checkbox range is outside the document".to_string());
    };
    let marker = &source[range.clone()];
    let replacement = marker_replacement(marker)
        .ok_or_else(|| format!("unexpected checkbox marker {marker:?}"))?;
    let mut out = String::with_capacity(source.len() + 1);
    out.push_str(&source[..range.start]);
    out.push_str(replacement);
    out.push_str(&source[range.end..]);
    Ok(out)
}

/// Write `new_content` only if the file still equals `expected_before`.
/// Uses a same-directory temp file, fsync, then rename.
pub fn safe_write_if_unchanged(
    path: &Path,
    expected_before: &str,
    new_content: &str,
) -> Result<(), String> {
    if new_content.len() > MAX_MARKDOWN_BYTES {
        return Err("refusing to write Markdown larger than 16 MiB".to_string());
    }
    refuse_symlink_write_target(path)?;
    let meta = fs::symlink_metadata(path).map_err(|e| format!("stat failed: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err("refusing to write through a symlink".to_string());
    }
    if !meta.is_file() {
        return Err("checkbox save target is not a regular file".to_string());
    }
    let current = fs::read_to_string(path).map_err(|e| format!("read failed: {e}"))?;
    if current != expected_before {
        return Err("file changed on disk; checkbox was not saved".to_string());
    }

    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = unique_temp_path(dir, path);
    let write_res = (|| -> Result<(), String> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&tmp)
            .map_err(|e| format!("temp create failed: {e}"))?;
        file.write_all(new_content.as_bytes())
            .map_err(|e| format!("temp write failed: {e}"))?;
        file.sync_all()
            .map_err(|e| format!("temp fsync failed: {e}"))?;
        refuse_symlink_write_target(path)?;
        let current_again = fs::read_to_string(path).map_err(|e| format!("read failed: {e}"))?;
        if current_again != expected_before {
            return Err("file changed on disk; checkbox was not saved".to_string());
        }
        fs::rename(&tmp, path).map_err(|e| format!("rename failed: {e}"))?;
        let _ = fs::set_permissions(path, meta.permissions());
        if let Ok(dir_file) = File::open(dir) {
            let _ = dir_file.sync_all();
        }
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

fn unique_temp_path(dir: &Path, path: &Path) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let stem = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("peek-md");
    dir.join(format!(".{stem}.peek-md-{nanos}.tmp"))
}
