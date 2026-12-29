//! Directory listing and project file index with gitignore, depth and entry caps.
//! Directory symlinks are not followed.

use std::fs;
use std::path::{Path, PathBuf};

use super::gitignore::IgnoreIndex;
use super::limits::{MAX_TREE_DEPTH, MAX_TREE_ENTRIES};
use super::pathutil::{is_git_dir_component, relative_slash};

#[derive(Debug, Clone)]
pub struct DirEntry {
    pub path: PathBuf,
    pub rel: String,
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub ignored: bool,
}

#[derive(Debug, Clone)]
pub struct WalkOptions {
    pub show_hidden: bool,
    pub show_ignored: bool,
    pub max_entries: usize,
    pub max_depth: usize,
}

impl Default for WalkOptions {
    fn default() -> Self {
        Self {
            show_hidden: true,
            show_ignored: false,
            max_entries: MAX_TREE_ENTRIES,
            max_depth: MAX_TREE_DEPTH,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct IndexResult {
    pub files: Vec<DirEntry>,
    pub truncated: bool,
    pub skipped_errors: usize,
}

/// Immediate children of `dir`, sorted directories first then names.
pub fn list_children(
    root: &Path,
    dir: &Path,
    ignore: &mut IgnoreIndex,
    opts: &WalkOptions,
) -> (Vec<DirEntry>, usize) {
    ignore.load_dir(dir);
    let mut errors = 0usize;
    let mut out = Vec::new();
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(_) => return (out, 1),
    };
    for ent in rd {
        let ent = match ent {
            Ok(e) => e,
            Err(_) => {
                errors += 1;
                continue;
            }
        };
        let path = ent.path();
        let name = ent.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        if !opts.show_hidden && name.starts_with('.') {
            continue;
        }
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => {
                errors += 1;
                continue;
            }
        };
        let is_symlink = meta.file_type().is_symlink();
        let is_dir = if is_symlink {
            fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false)
        } else {
            meta.is_dir()
        };
        // Do not descend through directory symlinks; still list the link itself.
        let rel = relative_slash(root, &path).unwrap_or_else(|| name.clone());
        let ignored = ignore.is_ignored(&rel, is_dir);
        if ignored && !opts.show_ignored {
            continue;
        }
        out.push(DirEntry {
            path,
            rel,
            name,
            is_dir,
            is_symlink,
            ignored,
        });
        if out.len() >= opts.max_entries {
            break;
        }
    }
    out.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a
            .name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then(a.name.cmp(&b.name)),
    });
    (out, errors)
}

/// Collect files (not directories) under `root` for fuzzy find and search.
pub fn index_files(root: &Path, ignore: &mut IgnoreIndex, opts: &WalkOptions) -> IndexResult {
    let mut result = IndexResult::default();
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > opts.max_depth {
            result.truncated = true;
            continue;
        }
        if is_git_dir_component(&dir) {
            continue;
        }
        let (children, errors) = list_children(root, &dir, ignore, opts);
        result.skipped_errors += errors;
        for child in children.into_iter().rev() {
            if child.is_dir {
                if child.is_symlink {
                    continue;
                }
                stack.push((child.path.clone(), depth + 1));
            } else {
                result.files.push(child);
                if result.files.len() >= opts.max_entries {
                    result.truncated = true;
                    result.files.sort_by(|a, b| a.rel.cmp(&b.rel));
                    return result;
                }
            }
        }
    }
    result.files.sort_by(|a, b| a.rel.cmp(&b.rel));
    result
}
