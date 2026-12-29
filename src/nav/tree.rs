//! Expandable file tree model used by the directory viewer and the sidebar.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::gitignore::IgnoreIndex;
use super::gitstatus::{GitMark, GitStatusMap, load_git_status};
use super::walk::{DirEntry, WalkOptions, list_children};

#[derive(Debug, Clone)]
pub struct TreeRow {
    pub path: PathBuf,
    pub rel: String,
    pub name: String,
    pub is_dir: bool,
    pub depth: usize,
    pub expanded: bool,
    pub ignored: bool,
    pub git: Option<GitMark>,
}

pub struct FileTree {
    pub root: PathBuf,
    ignore: IgnoreIndex,
    opts: WalkOptions,
    expanded: HashSet<PathBuf>,
    rows: Vec<TreeRow>,
    pub selected: usize,
    pub scroll: usize,
    git: GitStatusMap,
    pub truncated: bool,
    pub last_error: Option<String>,
}

impl FileTree {
    pub fn open(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let mut tree = Self {
            ignore: IgnoreIndex::new(&root),
            root,
            opts: WalkOptions::default(),
            expanded: HashSet::new(),
            rows: Vec::new(),
            selected: 0,
            scroll: 0,
            git: GitStatusMap::default(),
            truncated: false,
            last_error: None,
        };
        tree.reload();
        tree
    }

    pub fn show_hidden(&self) -> bool {
        self.opts.show_hidden
    }

    pub fn show_ignored(&self) -> bool {
        self.opts.show_ignored
    }

    pub fn git_message(&self) -> Option<&str> {
        self.git.message.as_deref()
    }

    pub fn git_available(&self) -> bool {
        self.git.available
    }

    pub fn rows(&self) -> &[TreeRow] {
        &self.rows
    }

    pub fn selected_row(&self) -> Option<&TreeRow> {
        self.rows.get(self.selected)
    }

    pub fn reload(&mut self) {
        self.ignore = IgnoreIndex::new(&self.root);
        self.git = load_git_status(&self.root);
        self.rebuild();
    }

    pub fn toggle_hidden(&mut self) {
        self.opts.show_hidden = !self.opts.show_hidden;
        self.rebuild();
    }

    pub fn toggle_ignored(&mut self) {
        self.opts.show_ignored = !self.opts.show_ignored;
        self.rebuild();
    }

    pub fn move_sel(&mut self, delta: isize) {
        if self.rows.is_empty() {
            self.selected = 0;
            return;
        }
        let max = self.rows.len() as isize - 1;
        let next = (self.selected as isize + delta).clamp(0, max) as usize;
        self.selected = next;
    }

    pub fn select_first(&mut self) {
        self.selected = 0;
    }

    pub fn select_last(&mut self) {
        self.selected = self.rows.len().saturating_sub(1);
    }

    pub fn expand_selected(&mut self) {
        let Some(row) = self.rows.get(self.selected).cloned() else {
            return;
        };
        if row.is_dir {
            let path = row.path.clone();
            self.expanded.insert(path.clone());
            self.rebuild();
            self.reselect(&path);
        }
    }

    pub fn collapse_selected(&mut self) {
        let Some(row) = self.rows.get(self.selected).cloned() else {
            return;
        };
        if row.is_dir && self.expanded.contains(&row.path) {
            self.expanded.remove(&row.path);
            self.rebuild();
            self.reselect(&row.path);
            return;
        }
        if let Some(parent) = row.path.parent()
            && parent != self.root
            && parent.starts_with(&self.root)
        {
            self.expanded.remove(parent);
            self.rebuild();
            self.reselect(parent);
        }
    }

    pub fn toggle_selected(&mut self) {
        let Some(row) = self.rows.get(self.selected) else {
            return;
        };
        if !row.is_dir {
            return;
        }
        if self.expanded.contains(&row.path) {
            self.collapse_selected();
        } else {
            self.expand_selected();
        }
    }

    pub fn reveal(&mut self, path: &Path) {
        if !path.starts_with(&self.root) {
            return;
        }
        let mut cur = path.parent();
        while let Some(dir) = cur {
            if dir == self.root {
                break;
            }
            if dir.starts_with(&self.root) {
                self.expanded.insert(dir.to_path_buf());
            }
            cur = dir.parent();
        }
        self.rebuild();
        self.reselect(path);
    }

    fn reselect(&mut self, path: &Path) {
        if let Some(idx) = self.rows.iter().position(|r| r.path == path) {
            self.selected = idx;
        } else {
            self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        }
    }

    fn rebuild(&mut self) {
        let keep = self.selected_row().map(|r| r.path.clone());
        self.rows.clear();
        self.truncated = false;
        self.last_error = None;
        let (children, errors) =
            list_children(&self.root, &self.root, &mut self.ignore, &self.opts);
        if errors > 0 {
            self.last_error = Some(format!("{errors} entries unreadable"));
        }
        for child in children {
            self.push_entry(child, 0);
            if self.rows.len() >= self.opts.max_entries {
                self.truncated = true;
                break;
            }
        }
        if let Some(path) = keep {
            self.reselect(&path);
        } else {
            self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        }
    }

    fn push_entry(&mut self, entry: DirEntry, depth: usize) {
        if self.rows.len() >= self.opts.max_entries {
            self.truncated = true;
            return;
        }
        let expanded = entry.is_dir && self.expanded.contains(&entry.path);
        let git = self.git.mark_for(&entry.rel);
        let path = entry.path.clone();
        let is_dir = entry.is_dir;
        let symlink = entry.is_symlink;
        self.rows.push(TreeRow {
            path: entry.path,
            rel: entry.rel,
            name: entry.name,
            is_dir: entry.is_dir,
            depth,
            expanded,
            ignored: entry.ignored,
            git,
        });
        if expanded && is_dir && !symlink && depth + 1 <= self.opts.max_depth {
            let (children, _) = list_children(&self.root, &path, &mut self.ignore, &self.opts);
            for child in children {
                self.push_entry(child, depth + 1);
                if self.rows.len() >= self.opts.max_entries {
                    self.truncated = true;
                    break;
                }
            }
        }
    }
}
