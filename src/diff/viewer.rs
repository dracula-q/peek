//! Interactive TUI for file diff, git status, blame and history.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use crate::limits::Limits;
use crate::theme::Theme;
use crate::viewers::ViewerAction;

use super::algo::{AlignKind, AlignRow, DiffStats, compute_alignment};
use super::git::{
    BlameLine, GitFileChange, HistoryEntry, blame_file, file_history, load_worktree_or_empty,
    parent_rev, rel_to_root, repo_root, show_blob, status_changes, validate_rev,
};
use super::io::{LoadedText, load_path, loaded_from_bytes};
use super::limits::DEFAULT_CONTEXT;
use super::structural::{StructChange, compare_texts, format_change_line};

#[derive(Debug, Clone)]
pub enum DiffRequest {
    Files {
        old: PathBuf,
        new: PathBuf,
    },
    Git {
        cwd: PathBuf,
    },
    Blame {
        path: PathBuf,
    },
    History {
        path: PathBuf,
        commit: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Orientation {
    SideBySide,
    Unified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Diff,
    GitList,
    HistoryList,
    Blame,
    Message,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffPane {
    Text,
    Structural,
}

#[derive(Debug, Clone)]
enum VisRow {
    Align(usize),
    Fold { id: usize, hidden: usize },
    Unified { align: usize, side: UnifiedSide },
    Struct(usize),
    Blame(usize),
    Git(usize),
    History(usize),
}

#[derive(Debug, Clone, Copy)]
enum UnifiedSide {
    Left,
    Right,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GitCompare {
    HeadWorktree,
    HeadIndex,
    IndexWorktree,
}

pub struct DiffViewer {
    request: DiffRequest,
    screen: Screen,
    message: String,
    orientation: Orientation,
    pane: DiffPane,
    fold: bool,
    expanded_folds: Vec<bool>,
    old_title: String,
    new_title: String,
    old_text: String,
    new_text: String,
    old_path: Option<PathBuf>,
    new_path: Option<PathBuf>,
    rows: Vec<AlignRow>,
    stats: DiffStats,
    struct_changes: Vec<StructChange>,
    struct_available: bool,
    struct_equal: bool,
    vis: Vec<VisRow>,
    cursor: usize,
    scroll_y: usize,
    scroll_x: usize,
    last_height: usize,
    #[allow(dead_code)]
    last_area: Rect,
    search_mode: bool,
    search_query: String,
    matches: Vec<usize>,
    current_match: Option<usize>,
    git_cwd: PathBuf,
    git_files: Vec<GitFileChange>,
    git_selected: usize,
    git_compare: GitCompare,
    history: Vec<HistoryEntry>,
    history_selected: usize,
    history_path: Option<PathBuf>,
    blame: Vec<BlameLine>,
    blame_path: Option<PathBuf>,
    binary_note: Option<String>,
}

impl DiffViewer {
    pub fn open(request: DiffRequest) -> Self {
        let mut viewer = Self::blank(request.clone());
        viewer.reload_from_request();
        viewer
    }

    /// Same shape as the core fallback constructor so the integrator can swap types.
    pub fn from_paths(old: &Path, new: &Path, limits: &Limits) -> Self {
        let cap = limits
            .large_file_bytes
            .min(super::limits::MAX_DIFF_FILE_BYTES);
        for path in [old, new] {
            if let Ok(meta) = std::fs::metadata(path)
                && meta.is_file()
                && meta.len() > cap
            {
                let mut viewer = Self::blank(DiffRequest::Files {
                    old: old.to_path_buf(),
                    new: new.to_path_buf(),
                });
                viewer.set_message(format!(
                    "{} is {} bytes; diff limit is {cap} bytes",
                    path.display(),
                    meta.len()
                ));
                return viewer;
            }
        }
        Self::open(DiffRequest::Files {
            old: old.to_path_buf(),
            new: new.to_path_buf(),
        })
    }

    pub fn from_texts(
        old_title: impl Into<String>,
        old_text: impl Into<String>,
        new_title: impl Into<String>,
        new_text: impl Into<String>,
    ) -> Self {
        let mut viewer = Self::blank(DiffRequest::Files {
            old: PathBuf::from("old"),
            new: PathBuf::from("new"),
        });
        viewer.old_title = old_title.into();
        viewer.new_title = new_title.into();
        viewer.old_text = old_text.into();
        viewer.new_text = new_text.into();
        viewer.old_path = None;
        viewer.new_path = None;
        viewer.screen = Screen::Diff;
        viewer.rebuild_diff();
        viewer
    }

    fn blank(request: DiffRequest) -> Self {
        Self {
            request,
            screen: Screen::Message,
            message: String::new(),
            orientation: Orientation::SideBySide,
            pane: DiffPane::Text,
            fold: true,
            expanded_folds: Vec::new(),
            old_title: String::new(),
            new_title: String::new(),
            old_text: String::new(),
            new_text: String::new(),
            old_path: None,
            new_path: None,
            rows: Vec::new(),
            stats: DiffStats::default(),
            struct_changes: Vec::new(),
            struct_available: false,
            struct_equal: false,
            vis: Vec::new(),
            cursor: 0,
            scroll_y: 0,
            scroll_x: 0,
            last_height: 24,
            last_area: Rect::default(),
            search_mode: false,
            search_query: String::new(),
            matches: Vec::new(),
            current_match: None,
            git_cwd: PathBuf::from("."),
            git_files: Vec::new(),
            git_selected: 0,
            git_compare: GitCompare::HeadWorktree,
            history: Vec::new(),
            history_selected: 0,
            history_path: None,
            blame: Vec::new(),
            blame_path: None,
            binary_note: None,
        }
    }

    pub fn reload(&mut self) {
        self.reload_from_request();
    }

    fn reload_from_request(&mut self) {
        match self.request.clone() {
            DiffRequest::Files { old, new } => self.load_files(&old, &new),
            DiffRequest::Git { cwd } => self.load_git_list(&cwd),
            DiffRequest::Blame { path } => self.load_blame(&path),
            DiffRequest::History { path, commit } => self.load_history(&path, commit.as_deref()),
        }
    }

    fn load_files(&mut self, old: &Path, new: &Path) {
        self.old_path = Some(old.to_path_buf());
        self.new_path = Some(new.to_path_buf());
        match (load_path(old), load_path(new)) {
            (Ok(a), Ok(b)) => self.apply_loaded(a, b),
            (Err(e), _) | (_, Err(e)) => self.set_message(e),
        }
    }

    fn apply_loaded(&mut self, old: LoadedText, new: LoadedText) {
        self.old_title = old.title;
        self.new_title = new.title;
        if old.binary || new.binary {
            self.binary_note = Some(format!(
                "binary files differ or cannot be shown as text ({} bytes vs {} bytes)",
                old.bytes, new.bytes
            ));
            self.old_text.clear();
            self.new_text.clear();
            self.rows.clear();
            self.stats = DiffStats::default();
            self.struct_available = false;
            self.screen = Screen::Diff;
            self.rebuild_vis();
            return;
        }
        self.binary_note = None;
        self.old_text = old.text;
        self.new_text = new.text;
        self.screen = Screen::Diff;
        self.rebuild_diff();
    }

    fn rebuild_diff(&mut self) {
        let (rows, stats) = compute_alignment(&self.old_text, &self.new_text);
        self.rows = rows;
        self.stats = stats;
        self.struct_changes.clear();
        self.struct_available = false;
        self.struct_equal = false;
        match compare_texts(
            &self.old_text,
            &self.new_text,
            self.old_path.as_deref(),
            self.new_path.as_deref(),
        ) {
            Ok(Some(changes)) => {
                self.struct_available = true;
                self.struct_equal = changes.is_empty();
                self.struct_changes = changes;
                if self.struct_equal {
                    self.pane = DiffPane::Structural;
                }
            }
            Ok(None) => {
                self.pane = DiffPane::Text;
            }
            Err(err) => {
                self.struct_available = false;
                self.pane = DiffPane::Text;
                self.message = format!("structural parse skipped: {err}");
            }
        }
        self.expanded_folds.clear();
        self.cursor = 0;
        self.scroll_y = 0;
        self.rebuild_vis();
        if !self.vis_is_hunk(self.cursor) {
            self.jump_next_hunk(true);
        }
        if !self.search_query.is_empty() {
            self.recompute_matches();
        }
    }

    fn load_git_list(&mut self, cwd: &Path) {
        self.git_cwd = cwd.to_path_buf();
        match status_changes(cwd) {
            Ok(files) => {
                self.git_files = files;
                self.git_selected = 0;
                if self.git_files.is_empty() {
                    self.set_message("working tree clean (no uncommitted changes)".into());
                } else {
                    self.screen = Screen::GitList;
                    self.rebuild_vis();
                }
            }
            Err(e) => self.set_message(e.message()),
        }
    }

    fn open_git_file(&mut self, idx: usize) {
        let Some(change) = self.git_files.get(idx).cloned() else {
            return;
        };
        let root = match repo_root(&self.git_cwd) {
            Ok(r) => r,
            Err(e) => {
                self.set_message(e.message());
                return;
            }
        };
        let rel = PathBuf::from(&change.path);
        let abs = root.join(&rel);
        let (old_bytes, new_bytes, old_title, new_title) = match self.git_compare {
            GitCompare::HeadWorktree => {
                let old = if change.is_untracked() {
                    None
                } else {
                    show_blob(
                        &root,
                        "HEAD",
                        change.orig_path.as_deref().map(Path::new).unwrap_or(&rel),
                    )
                    .ok()
                    .flatten()
                };
                let new = if change.is_deleted_worktree() && change.unstaged == 'D' {
                    Vec::new()
                } else {
                    load_worktree_or_empty(&abs)
                };
                (
                    old.unwrap_or_default(),
                    new,
                    format!("HEAD:{}", change.path),
                    format!("worktree:{}", change.path),
                )
            }
            GitCompare::HeadIndex => {
                let old = show_blob(&root, "HEAD", &rel)
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                let new = show_blob(&root, ":0", &rel)
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                (
                    old,
                    new,
                    format!("HEAD:{}", change.path),
                    format!("index:{}", change.path),
                )
            }
            GitCompare::IndexWorktree => {
                let old = show_blob(&root, ":0", &rel)
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                let new = load_worktree_or_empty(&abs);
                (
                    old,
                    new,
                    format!("index:{}", change.path),
                    format!("worktree:{}", change.path),
                )
            }
        };
        self.old_path = Some(PathBuf::from(&change.path));
        self.new_path = Some(abs);
        match (
            loaded_from_bytes(old_title, &old_bytes),
            loaded_from_bytes(new_title, &new_bytes),
        ) {
            (Ok(a), Ok(b)) => {
                self.apply_loaded(a, b);
            }
            (Err(e), _) | (_, Err(e)) => self.set_message(e),
        }
    }

    fn load_blame(&mut self, path: &Path) {
        self.blame_path = Some(path.to_path_buf());
        let cwd = path.parent().unwrap_or_else(|| Path::new("."));
        match blame_file(cwd, path) {
            Ok(lines) => {
                self.blame = lines;
                self.screen = Screen::Blame;
                self.cursor = 0;
                self.scroll_y = 0;
                self.rebuild_vis();
            }
            Err(e) => self.set_message(e.message()),
        }
    }

    fn load_history(&mut self, path: &Path, commit: Option<&str>) {
        self.history_path = Some(path.to_path_buf());
        let cwd = path.parent().unwrap_or_else(|| Path::new("."));
        if let Some(rev) = commit {
            if let Err(e) = validate_rev(rev) {
                self.set_message(e);
                return;
            }
            self.open_history_commit(path, rev, false);
            return;
        }
        match file_history(cwd, path) {
            Ok(entries) => {
                self.history = entries;
                self.history_selected = 0;
                if self.history.is_empty() {
                    self.set_message("no git history for this file".into());
                } else {
                    self.screen = Screen::HistoryList;
                    self.rebuild_vis();
                }
            }
            Err(e) => self.set_message(e.message()),
        }
    }

    fn open_history_commit(&mut self, path: &Path, rev: &str, vs_parent: bool) {
        let cwd = path.parent().unwrap_or_else(|| Path::new("."));
        let root = match repo_root(cwd) {
            Ok(r) => r,
            Err(e) => {
                self.set_message(e.message());
                return;
            }
        };
        let rel = rel_to_root(&root, path);
        let new_bytes = if vs_parent {
            show_blob(&root, rev, &rel)
                .ok()
                .flatten()
                .unwrap_or_default()
        } else {
            load_worktree_or_empty(path)
        };
        let old_rev = if vs_parent {
            match parent_rev(rev) {
                Ok(p) => p,
                Err(e) => {
                    self.set_message(e);
                    return;
                }
            }
        } else {
            rev.to_string()
        };
        let old_bytes = show_blob(&root, &old_rev, &rel)
            .ok()
            .flatten()
            .unwrap_or_default();
        let old_title = format!("{old_rev}:{}", rel.display());
        let new_title = if vs_parent {
            format!("{rev}:{}", rel.display())
        } else {
            format!("worktree:{}", rel.display())
        };
        self.old_path = Some(path.to_path_buf());
        self.new_path = Some(path.to_path_buf());
        match (
            loaded_from_bytes(old_title, &old_bytes),
            loaded_from_bytes(new_title, &new_bytes),
        ) {
            (Ok(a), Ok(b)) => self.apply_loaded(a, b),
            (Err(e), _) | (_, Err(e)) => self.set_message(e),
        }
    }

    fn set_message(&mut self, msg: String) {
        self.message = msg;
        self.screen = Screen::Message;
        self.vis.clear();
        self.cursor = 0;
        self.scroll_y = 0;
    }

    fn rebuild_vis(&mut self) {
        self.vis.clear();
        match self.screen {
            Screen::Message => {}
            Screen::GitList => {
                for i in 0..self.git_files.len() {
                    self.vis.push(VisRow::Git(i));
                }
            }
            Screen::HistoryList => {
                for i in 0..self.history.len() {
                    self.vis.push(VisRow::History(i));
                }
            }
            Screen::Blame => {
                for i in 0..self.blame.len() {
                    self.vis.push(VisRow::Blame(i));
                }
            }
            Screen::Diff => {
                if self.pane == DiffPane::Structural && self.struct_available {
                    if self.struct_changes.is_empty() {
                        self.vis.push(VisRow::Struct(usize::MAX));
                    } else {
                        for i in 0..self.struct_changes.len() {
                            self.vis.push(VisRow::Struct(i));
                        }
                    }
                } else if self.orientation == Orientation::Unified {
                    self.build_unified_vis();
                } else {
                    self.build_side_vis();
                }
            }
        }
        if self.cursor >= self.vis.len() {
            self.cursor = self.vis.len().saturating_sub(1);
        }
        self.ensure_cursor_visible();
    }

    fn build_side_vis(&mut self) {
        let folds = self.fold_regions();
        if self.expanded_folds.len() != folds.len() {
            self.expanded_folds = vec![false; folds.len()];
        }
        let mut fold_i = 0usize;
        let mut i = 0usize;
        while i < self.rows.len() {
            if fold_i < folds.len() && folds[fold_i].0 == i {
                let (start, end) = folds[fold_i];
                let hidden = end - start;
                if self.fold && !self.expanded_folds[fold_i] && hidden > 0 {
                    self.vis.push(VisRow::Fold { id: fold_i, hidden });
                    i = end;
                    fold_i += 1;
                    continue;
                }
                fold_i += 1;
            }
            self.vis.push(VisRow::Align(i));
            i += 1;
        }
    }

    fn build_unified_vis(&mut self) {
        let folds = self.fold_regions();
        if self.expanded_folds.len() != folds.len() {
            self.expanded_folds = vec![false; folds.len()];
        }
        let mut fold_i = 0usize;
        let mut i = 0usize;
        while i < self.rows.len() {
            if fold_i < folds.len() && folds[fold_i].0 == i {
                let (start, end) = folds[fold_i];
                let hidden = end - start;
                if self.fold && !self.expanded_folds[fold_i] && hidden > 0 {
                    self.vis.push(VisRow::Fold { id: fold_i, hidden });
                    i = end;
                    fold_i += 1;
                    continue;
                }
                fold_i += 1;
            }
            match self.rows[i].kind {
                AlignKind::Equal => self.vis.push(VisRow::Unified {
                    align: i,
                    side: UnifiedSide::Both,
                }),
                AlignKind::Delete => self.vis.push(VisRow::Unified {
                    align: i,
                    side: UnifiedSide::Left,
                }),
                AlignKind::Insert => self.vis.push(VisRow::Unified {
                    align: i,
                    side: UnifiedSide::Right,
                }),
                AlignKind::Replace => {
                    self.vis.push(VisRow::Unified {
                        align: i,
                        side: UnifiedSide::Left,
                    });
                    self.vis.push(VisRow::Unified {
                        align: i,
                        side: UnifiedSide::Right,
                    });
                }
            }
            i += 1;
        }
    }

    fn fold_regions(&self) -> Vec<(usize, usize)> {
        let mut regions = Vec::new();
        let n = self.rows.len();
        let mut i = 0usize;
        while i < n {
            if self.rows[i].kind != AlignKind::Equal {
                i += 1;
                continue;
            }
            let start = i;
            while i < n && self.rows[i].kind == AlignKind::Equal {
                i += 1;
            }
            let end = i;
            let at_start = start == 0;
            let at_end = end == n;
            let keep_head = if at_start { 0 } else { DEFAULT_CONTEXT };
            let keep_tail = if at_end { 0 } else { DEFAULT_CONTEXT };
            let hide_start = start + keep_head;
            let hide_end = end.saturating_sub(keep_tail);
            if hide_end > hide_start + 1 {
                regions.push((hide_start, hide_end));
            }
        }
        regions
    }

    fn ensure_cursor_visible(&mut self) {
        let vh = self.last_height.max(1);
        if self.cursor < self.scroll_y {
            self.scroll_y = self.cursor;
        } else if self.cursor >= self.scroll_y + vh {
            self.scroll_y = self.cursor + 1 - vh;
        }
    }

    fn move_cursor(&mut self, delta: isize) {
        if self.vis.is_empty() {
            return;
        }
        let max = self.vis.len() - 1;
        let next = if delta < 0 {
            self.cursor.saturating_sub(delta.unsigned_abs())
        } else {
            (self.cursor + delta as usize).min(max)
        };
        self.cursor = next;
        self.sync_list_selection();
        self.ensure_cursor_visible();
    }

    fn sync_list_selection(&mut self) {
        match self.vis.get(self.cursor) {
            Some(VisRow::Git(i)) => self.git_selected = *i,
            Some(VisRow::History(i)) => self.history_selected = *i,
            _ => {}
        }
    }

    fn jump_next_hunk(&mut self, forward: bool) {
        if self.screen != Screen::Diff || self.vis.is_empty() {
            return;
        }
        let n = self.vis.len();
        if forward {
            for step in 1..=n {
                let idx = (self.cursor + step) % n;
                if self.vis_is_hunk(idx) {
                    self.cursor = idx;
                    self.ensure_cursor_visible();
                    return;
                }
            }
        } else {
            for step in 1..=n {
                let idx = (self.cursor + n - step) % n;
                if self.vis_is_hunk(idx) {
                    self.cursor = idx;
                    self.ensure_cursor_visible();
                    return;
                }
            }
        }
    }

    fn vis_is_hunk(&self, idx: usize) -> bool {
        match self.vis.get(idx) {
            Some(VisRow::Align(i)) => self.rows.get(*i).is_some_and(|r| r.hunk.is_some()),
            Some(VisRow::Unified { align, .. }) => {
                self.rows.get(*align).is_some_and(|r| r.hunk.is_some())
            }
            Some(VisRow::Struct(i)) => *i != usize::MAX,
            _ => false,
        }
    }

    fn current_copy_text(&self) -> Option<(String, String)> {
        match self.screen {
            Screen::Blame => self.blame.get(self.cursor).map(|b| {
                (
                    format!("blame {}", b.short),
                    format!("{} {} {}", b.hash, b.author, b.text),
                )
            }),
            Screen::GitList => self
                .git_files
                .get(self.git_selected)
                .map(|f| ("path".into(), f.path.clone())),
            Screen::HistoryList => self.history.get(self.history_selected).map(|h| {
                (
                    format!("commit {}", h.short),
                    format!("{} {}", h.hash, h.subject),
                )
            }),
            Screen::Diff => match self.vis.get(self.cursor) {
                Some(VisRow::Align(i)) | Some(VisRow::Unified { align: i, .. }) => {
                    let row = self.rows.get(*i)?;
                    let text = row
                        .right
                        .clone()
                        .or_else(|| row.left.clone())
                        .unwrap_or_default();
                    Some((format!("diff line {}", self.cursor + 1), text))
                }
                Some(VisRow::Struct(i)) if *i != usize::MAX => self
                    .struct_changes
                    .get(*i)
                    .map(|c| ("struct change".into(), format_change_line(c))),
                _ => None,
            },
            Screen::Message => Some(("message".into(), self.message.clone())),
        }
    }

    fn recompute_matches(&mut self) {
        self.matches.clear();
        self.current_match = None;
        if self.search_query.is_empty() {
            return;
        }
        let needle = self.search_query.to_lowercase();
        for (i, row) in self.vis.iter().enumerate() {
            if self.vis_text(row).to_lowercase().contains(&needle) {
                self.matches.push(i);
            }
        }
        if !self.matches.is_empty() {
            let next = self
                .matches
                .iter()
                .position(|&i| i >= self.cursor)
                .unwrap_or(0);
            self.current_match = Some(next);
            self.cursor = self.matches[next];
            self.ensure_cursor_visible();
        }
    }

    fn vis_text(&self, row: &VisRow) -> String {
        match row {
            VisRow::Align(i) => {
                let r = &self.rows[*i];
                format!(
                    "{} {}",
                    r.left.as_deref().unwrap_or(""),
                    r.right.as_deref().unwrap_or("")
                )
            }
            VisRow::Unified { align, side } => {
                let r = &self.rows[*align];
                match side {
                    UnifiedSide::Left => r.left.clone().unwrap_or_default(),
                    UnifiedSide::Right => r.right.clone().unwrap_or_default(),
                    UnifiedSide::Both => r.right.clone().or(r.left.clone()).unwrap_or_default(),
                }
            }
            VisRow::Fold { hidden, .. } => format!("fold {hidden}"),
            VisRow::Struct(i) if *i == usize::MAX => {
                "structurally identical (key order ignored)".into()
            }
            VisRow::Struct(i) => self
                .struct_changes
                .get(*i)
                .map(format_change_line)
                .unwrap_or_default(),
            VisRow::Blame(i) => self
                .blame
                .get(*i)
                .map(|b| format!("{} {} {}", b.short, b.author, b.text))
                .unwrap_or_default(),
            VisRow::Git(i) => self
                .git_files
                .get(*i)
                .map(GitFileChange::label)
                .unwrap_or_default(),
            VisRow::History(i) => self
                .history
                .get(*i)
                .map(|h| format!("{} {} {} {}", h.short, h.date, h.author, h.subject))
                .unwrap_or_default(),
        }
    }

    fn go_back(&mut self) -> bool {
        match (&self.request, self.screen) {
            (DiffRequest::Git { cwd }, Screen::Diff) => {
                self.load_git_list(&cwd.clone());
                true
            }
            (DiffRequest::History { path, commit: None }, Screen::Diff) => {
                self.load_history(&path.clone(), None);
                true
            }
            _ => false,
        }
    }

    pub fn goto_line(&mut self, line_1based: usize) {
        if line_1based == 0 {
            return;
        }
        match self.screen {
            Screen::Diff if self.pane == DiffPane::Text => {
                if let Some(idx) = self.vis.iter().position(|row| match row {
                    VisRow::Align(i) | VisRow::Unified { align: i, .. } => {
                        let r = &self.rows[*i];
                        r.right_no == Some(line_1based) || r.left_no == Some(line_1based)
                    }
                    _ => false,
                }) {
                    self.cursor = idx;
                    self.ensure_cursor_visible();
                }
            }
            Screen::Blame => {
                if line_1based <= self.blame.len() {
                    self.cursor = line_1based - 1;
                    self.ensure_cursor_visible();
                }
            }
            _ => {
                if line_1based <= self.vis.len() {
                    self.cursor = line_1based - 1;
                    self.ensure_cursor_visible();
                }
            }
        }
    }

    pub fn goto_anchor(&mut self, name: &str) {
        if name.is_empty() {
            return;
        }
        self.search_query = name.to_string();
        self.recompute_matches();
    }

    pub fn tick(&mut self) {}

    pub fn shutdown(&mut self) {}

    pub fn is_capturing_input(&self) -> bool {
        self.search_mode
    }

    pub fn current_line(&self) -> usize {
        match self.screen {
            Screen::Blame => self
                .blame
                .get(self.cursor)
                .map(|b| b.final_line.max(1))
                .unwrap_or(1),
            Screen::Diff => match self.vis.get(self.cursor) {
                Some(VisRow::Align(i) | VisRow::Unified { align: i, .. }) => self.rows[*i]
                    .right_no
                    .or(self.rows[*i].left_no)
                    .unwrap_or(1),
                _ => self.cursor + 1,
            },
            _ => self.cursor + 1,
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, _theme: &Theme) -> ViewerAction {
        if self.search_mode {
            match key.code {
                KeyCode::Esc => self.search_mode = false,
                KeyCode::Enter => {
                    self.search_mode = false;
                    self.recompute_matches();
                }
                KeyCode::Backspace => {
                    self.search_query.pop();
                    self.recompute_matches();
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.search_query.push(c);
                    self.recompute_matches();
                }
                _ => {}
            }
            return ViewerAction::None;
        }

        let half = (self.last_height / 2).max(1);
        match (key.code, key.modifiers) {
            (KeyCode::Char('j') | KeyCode::Down, KeyModifiers::NONE) => self.move_cursor(1),
            (KeyCode::Char('k') | KeyCode::Up, KeyModifiers::NONE) => self.move_cursor(-1),
            (KeyCode::Char('h') | KeyCode::Left, KeyModifiers::NONE) => {
                self.scroll_x = self.scroll_x.saturating_sub(4);
            }
            (KeyCode::Char('l') | KeyCode::Right, KeyModifiers::NONE) => {
                self.scroll_x = self.scroll_x.saturating_add(4);
            }
            (KeyCode::Char('0') | KeyCode::Home, KeyModifiers::NONE) => self.scroll_x = 0,
            (KeyCode::Char('d'), KeyModifiers::CONTROL) | (KeyCode::PageDown, _) => {
                self.move_cursor(half as isize);
            }
            (KeyCode::Char('u'), KeyModifiers::CONTROL) | (KeyCode::PageUp, _) => {
                self.move_cursor(-(half as isize));
            }
            (KeyCode::Char('g'), KeyModifiers::NONE) => {
                self.cursor = 0;
                self.scroll_y = 0;
            }
            (KeyCode::Char('G'), _) => {
                if !self.vis.is_empty() {
                    self.cursor = self.vis.len() - 1;
                    self.ensure_cursor_visible();
                }
            }
            (KeyCode::Char('/'), KeyModifiers::NONE) => {
                self.search_mode = true;
            }
            (KeyCode::Char('n'), KeyModifiers::NONE) => {
                if !self.matches.is_empty() {
                    let next = self
                        .current_match
                        .map(|i| (i + 1) % self.matches.len())
                        .unwrap_or(0);
                    self.current_match = Some(next);
                    self.cursor = self.matches[next];
                    self.ensure_cursor_visible();
                } else {
                    self.jump_next_hunk(true);
                }
            }
            (KeyCode::Char('N'), _) => {
                if !self.matches.is_empty() {
                    let prev = self
                        .current_match
                        .map(|i| (i + self.matches.len() - 1) % self.matches.len())
                        .unwrap_or(0);
                    self.current_match = Some(prev);
                    self.cursor = self.matches[prev];
                    self.ensure_cursor_visible();
                } else {
                    self.jump_next_hunk(false);
                }
            }
            (KeyCode::Char('}'), _) => self.jump_next_hunk(true),
            (KeyCode::Char('{'), _) => self.jump_next_hunk(false),
            (KeyCode::Tab, _) | (KeyCode::Char('v'), KeyModifiers::NONE) => {
                if self.screen == Screen::Diff && self.pane == DiffPane::Text {
                    self.orientation = match self.orientation {
                        Orientation::SideBySide => Orientation::Unified,
                        Orientation::Unified => Orientation::SideBySide,
                    };
                    self.rebuild_vis();
                    return ViewerAction::Status(match self.orientation {
                        Orientation::SideBySide => "orientation: side-by-side".into(),
                        Orientation::Unified => "orientation: unified".into(),
                    });
                }
            }
            (KeyCode::Char('t'), KeyModifiers::NONE) => {
                if self.screen == Screen::Diff && self.struct_available {
                    self.pane = match self.pane {
                        DiffPane::Text => DiffPane::Structural,
                        DiffPane::Structural => DiffPane::Text,
                    };
                    self.rebuild_vis();
                    return ViewerAction::Status(match self.pane {
                        DiffPane::Text => "view: text diff".into(),
                        DiffPane::Structural => "view: structural JSON/YAML".into(),
                    });
                }
            }
            (KeyCode::Char('z'), KeyModifiers::NONE) => {
                if self.screen == Screen::Diff {
                    if let Some(VisRow::Fold { id, .. }) = self.vis.get(self.cursor).cloned() {
                        if let Some(flag) = self.expanded_folds.get_mut(id) {
                            *flag = true;
                        }
                    } else {
                        self.fold = !self.fold;
                    }
                    self.rebuild_vis();
                }
            }
            (KeyCode::Char('Z'), _) => {
                self.fold = false;
                self.expanded_folds.fill(true);
                self.rebuild_vis();
            }
            (KeyCode::Char('s'), KeyModifiers::NONE) => {
                if matches!(self.request, DiffRequest::Git { .. }) {
                    self.git_compare = match self.git_compare {
                        GitCompare::HeadWorktree => GitCompare::HeadIndex,
                        GitCompare::HeadIndex => GitCompare::IndexWorktree,
                        GitCompare::IndexWorktree => GitCompare::HeadWorktree,
                    };
                    if self.screen == Screen::Diff {
                        self.open_git_file(self.git_selected);
                    }
                    return ViewerAction::Status(format!(
                        "git compare: {}",
                        self.git_compare_label()
                    ));
                }
            }
            (KeyCode::Enter, _) => {
                if self.screen == Screen::GitList {
                    self.open_git_file(self.git_selected);
                } else if self.screen == Screen::HistoryList {
                    if let (Some(path), Some(entry)) = (
                        self.history_path.clone(),
                        self.history.get(self.history_selected).cloned(),
                    ) {
                        self.open_history_commit(&path, &entry.hash, false);
                    }
                } else if let Some(VisRow::Fold { id, .. }) = self.vis.get(self.cursor).cloned()
                    && let Some(flag) = self.expanded_folds.get_mut(id)
                {
                    *flag = true;
                    self.rebuild_vis();
                }
            }
            (KeyCode::Char('p'), KeyModifiers::NONE) => {
                if self.screen == Screen::HistoryList
                    && let (Some(path), Some(entry)) = (
                        self.history_path.clone(),
                        self.history.get(self.history_selected).cloned(),
                    )
                {
                    self.open_history_commit(&path, &entry.hash, true);
                }
            }
            (KeyCode::Char('r'), KeyModifiers::NONE) => {
                self.reload();
                return ViewerAction::Status("reloaded".into());
            }
            (KeyCode::Char('y'), KeyModifiers::NONE) => {
                if let Some((label, text)) = self.current_copy_text() {
                    return ViewerAction::Copy { label, text };
                }
            }
            (KeyCode::Esc, _) => {
                if !self.search_query.is_empty() {
                    self.search_query.clear();
                    self.matches.clear();
                    self.current_match = None;
                } else if self.go_back() {
                    return ViewerAction::Status("back".into());
                }
            }
            _ => {}
        }
        ViewerAction::None
    }

    fn git_compare_label(&self) -> &'static str {
        match self.git_compare {
            GitCompare::HeadWorktree => "HEAD ↔ worktree",
            GitCompare::HeadIndex => "HEAD ↔ index",
            GitCompare::IndexWorktree => "index ↔ worktree",
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, area: Rect) -> ViewerAction {
        match mouse.kind {
            MouseEventKind::ScrollDown => self.move_cursor(3),
            MouseEventKind::ScrollUp => self.move_cursor(-3),
            MouseEventKind::Down(_) if mouse.row >= area.y && mouse.row < area.y + area.height => {
                let clicked = self.scroll_y + (mouse.row - area.y) as usize;
                if clicked < self.vis.len() {
                    self.cursor = clicked;
                    self.sync_list_selection();
                    if self.screen == Screen::GitList {
                        self.open_git_file(self.git_selected);
                    } else if let Some(VisRow::Fold { id, .. }) = self.vis.get(self.cursor).cloned()
                        && let Some(flag) = self.expanded_folds.get_mut(id)
                    {
                        *flag = true;
                        self.rebuild_vis();
                    }
                }
            }
            _ => {}
        }
        ViewerAction::None
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, theme: &Theme) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        self.last_area = area;
        let (content, search) = if self.search_mode {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(1), Constraint::Length(1)])
                .split(area);
            (chunks[0], Some(chunks[1]))
        } else {
            (area, None)
        };
        self.last_height = content.height as usize;
        self.ensure_cursor_visible();

        match self.screen {
            Screen::Message => self.render_message(frame, content, theme),
            Screen::Diff if self.binary_note.is_some() => {
                self.render_message(frame, content, theme)
            }
            Screen::Diff
                if self.orientation == Orientation::SideBySide && self.pane == DiffPane::Text =>
            {
                self.render_side_by_side(frame, content, theme);
            }
            _ => self.render_list(frame, content, theme),
        }

        if let Some(search_area) = search {
            let line = Line::from(vec![
                Span::styled("/", Style::default().fg(theme.accent).bg(theme.bg)),
                Span::styled(
                    self.search_query.clone(),
                    Style::default().fg(theme.fg).bg(theme.bg),
                ),
            ]);
            frame.render_widget(Paragraph::new(line), search_area);
        }
    }

    fn render_message(&self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let text = self
            .binary_note
            .clone()
            .unwrap_or_else(|| self.message.clone());
        let para = Paragraph::new(text).style(Style::default().fg(theme.warning).bg(theme.bg));
        frame.render_widget(para, area);
    }

    fn render_list(&self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let mut lines = Vec::new();
        let end = (self.scroll_y + area.height as usize).min(self.vis.len());
        for idx in self.scroll_y..end {
            let selected = idx == self.cursor;
            lines.push(self.render_list_row(idx, selected, area.width as usize, theme));
        }
        frame.render_widget(
            Paragraph::new(lines).style(Style::default().fg(theme.fg).bg(theme.bg)),
            area,
        );
    }

    fn render_list_row(
        &self,
        idx: usize,
        selected: bool,
        width: usize,
        theme: &Theme,
    ) -> Line<'static> {
        let base = if selected {
            theme.selection_style()
        } else {
            Style::default().fg(theme.fg).bg(theme.bg)
        };
        let text = match self.vis.get(idx) {
            Some(VisRow::Fold { hidden, .. }) => {
                format!("    ··· {hidden} unchanged lines ···")
            }
            Some(VisRow::Unified { align, side }) => {
                let row = &self.rows[*align];
                match side {
                    UnifiedSide::Both => format!(
                        "  {:>4} {}",
                        row.right_no.or(row.left_no).unwrap_or(0),
                        row.right.as_deref().or(row.left.as_deref()).unwrap_or("")
                    ),
                    UnifiedSide::Left => format!(
                        "- {:>4} {}",
                        row.left_no.unwrap_or(0),
                        row.left.as_deref().unwrap_or("")
                    ),
                    UnifiedSide::Right => format!(
                        "+ {:>4} {}",
                        row.right_no.unwrap_or(0),
                        row.right.as_deref().unwrap_or("")
                    ),
                }
            }
            Some(other) => self.vis_text(other),
            None => String::new(),
        };
        let style = if selected {
            base
        } else {
            match self.vis.get(idx) {
                Some(VisRow::Unified { align, side }) => match (self.rows[*align].kind, side) {
                    (AlignKind::Delete, _) | (_, UnifiedSide::Left)
                        if self.rows[*align].kind != AlignKind::Equal =>
                    {
                        Style::default().fg(theme.error).bg(theme.bg)
                    }
                    (AlignKind::Insert, _) | (_, UnifiedSide::Right)
                        if self.rows[*align].kind != AlignKind::Equal =>
                    {
                        Style::default().fg(theme.success).bg(theme.bg)
                    }
                    (AlignKind::Replace, UnifiedSide::Left) => {
                        Style::default().fg(theme.error).bg(theme.bg)
                    }
                    (AlignKind::Replace, UnifiedSide::Right) => {
                        Style::default().fg(theme.success).bg(theme.bg)
                    }
                    _ => base,
                },
                Some(VisRow::Struct(i)) if *i != usize::MAX => {
                    match self.struct_changes.get(*i).map(|c| c.kind) {
                        Some(super::structural::StructKind::Added) => {
                            Style::default().fg(theme.success).bg(theme.bg)
                        }
                        Some(super::structural::StructKind::Removed) => {
                            Style::default().fg(theme.error).bg(theme.bg)
                        }
                        Some(_) => Style::default().fg(theme.warning).bg(theme.bg),
                        None => base,
                    }
                }
                Some(VisRow::Fold { .. }) => Style::default().fg(theme.muted).bg(theme.bg),
                _ => base,
            }
        };
        let clipped = clip_display(&text, self.scroll_x, width);
        Line::from(Span::styled(clipped, style))
    }

    fn render_side_by_side(&self, frame: &mut Frame, area: Rect, theme: &Theme) {
        if area.width < 8 {
            self.render_list(frame, area, theme);
            return;
        }
        let mid = area.width / 2;
        let left = Rect {
            x: area.x,
            y: area.y,
            width: mid.saturating_sub(1),
            height: area.height,
        };
        let sep = Rect {
            x: area.x + mid.saturating_sub(1),
            y: area.y,
            width: 1,
            height: area.height,
        };
        let right = Rect {
            x: area.x + mid,
            y: area.y,
            width: area.width.saturating_sub(mid),
            height: area.height,
        };

        let mut left_lines = Vec::new();
        let mut right_lines = Vec::new();
        let end = (self.scroll_y + area.height as usize).min(self.vis.len());
        for idx in self.scroll_y..end {
            let selected = idx == self.cursor;
            let (l, r) = self.side_pair(
                idx,
                selected,
                left.width as usize,
                right.width as usize,
                theme,
            );
            left_lines.push(l);
            right_lines.push(r);
        }
        frame.render_widget(Paragraph::new(left_lines), left);
        frame.render_widget(Paragraph::new(right_lines), right);
        let sep_lines: Vec<Line> = (0..area.height)
            .map(|_| {
                Line::from(Span::styled(
                    "│",
                    Style::default().fg(theme.border).bg(theme.bg),
                ))
            })
            .collect();
        frame.render_widget(Paragraph::new(sep_lines), sep);

        // titles overlay first line if space: already encoded in status
        let _ = (self.old_title.as_str(), self.new_title.as_str());
    }

    fn side_pair(
        &self,
        idx: usize,
        selected: bool,
        left_w: usize,
        right_w: usize,
        theme: &Theme,
    ) -> (Line<'static>, Line<'static>) {
        match self.vis.get(idx) {
            Some(VisRow::Fold { hidden, .. }) => {
                let text = format!("··· {hidden} unchanged ···");
                let style = if selected {
                    theme.selection_style()
                } else {
                    Style::default().fg(theme.muted).bg(theme.bg)
                };
                (
                    Line::from(Span::styled(clip_display(&text, 0, left_w), style)),
                    Line::from(Span::styled(clip_display(&text, 0, right_w), style)),
                )
            }
            Some(VisRow::Align(i)) => {
                let row = &self.rows[*i];
                (
                    self.side_cell(
                        row.left_no,
                        row.left.as_deref(),
                        &row.intra_left,
                        row.kind,
                        true,
                        selected,
                        left_w,
                        theme,
                    ),
                    self.side_cell(
                        row.right_no,
                        row.right.as_deref(),
                        &row.intra_right,
                        row.kind,
                        false,
                        selected,
                        right_w,
                        theme,
                    ),
                )
            }
            _ => (Line::from(""), Line::from("")),
        }
    }

    fn side_cell(
        &self,
        no: Option<usize>,
        text: Option<&str>,
        intra: &[super::algo::IntraSpan],
        kind: AlignKind,
        left: bool,
        selected: bool,
        width: usize,
        theme: &Theme,
    ) -> Line<'static> {
        let gutter = match no {
            Some(n) => format!("{n:>4} "),
            None => "     ".to_string(),
        };
        let mark = match (kind, left, text.is_some()) {
            (AlignKind::Delete, true, _) | (AlignKind::Replace, true, _) => '-',
            (AlignKind::Insert, false, _) | (AlignKind::Replace, false, _) => '+',
            _ => ' ',
        };
        let body = text.unwrap_or("");
        let prefix = format!("{gutter}{mark}");
        let prefix_w = prefix.width();
        let avail = width.saturating_sub(prefix_w);
        let mut spans = vec![Span::styled(
            prefix,
            if selected {
                theme.selection_style()
            } else {
                Style::default().fg(theme.muted).bg(theme.bg)
            },
        )];
        if intra.is_empty() {
            let fg = match (kind, left) {
                (AlignKind::Delete, true) | (AlignKind::Replace, true) => theme.error,
                (AlignKind::Insert, false) | (AlignKind::Replace, false) => theme.success,
                _ => theme.fg,
            };
            let style = if selected {
                theme.selection_style()
            } else {
                Style::default().fg(fg).bg(theme.bg)
            };
            spans.push(Span::styled(
                clip_display(body, self.scroll_x, avail),
                style,
            ));
        } else {
            spans.extend(intra_spans(
                body,
                intra,
                self.scroll_x,
                avail,
                selected,
                theme,
                left,
            ));
        }
        Line::from(spans)
    }

    pub fn status_left(&self) -> String {
        match self.screen {
            Screen::Message => "DIFF".into(),
            Screen::GitList => format!("GIT  {} files", self.git_files.len()),
            Screen::HistoryList => format!("HISTORY  {} commits", self.history.len()),
            Screen::Blame => format!(
                "BLAME  {}",
                self.blame_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .unwrap_or("file")
            ),
            Screen::Diff => {
                let orient = match self.orientation {
                    Orientation::SideBySide => "side-by-side",
                    Orientation::Unified => "unified",
                };
                let pane = match self.pane {
                    DiffPane::Text => "text",
                    DiffPane::Structural => "struct",
                };
                format!(
                    "DIFF {orient}/{pane}  +{} -{} ~{}  {} ↔ {}",
                    self.stats.added,
                    self.stats.deleted,
                    self.stats.replaced,
                    self.old_title,
                    self.new_title
                )
            }
        }
    }

    pub fn status_right(&self) -> String {
        match self.screen {
            Screen::Diff => format!(
                "hunks {}  fold:{}  line {}",
                self.stats.hunks,
                if self.fold { "on" } else { "off" },
                self.current_line()
            ),
            Screen::GitList => self.git_compare_label().to_string(),
            _ => format!("line {}", self.current_line()),
        }
    }

    pub fn help_bindings(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("j / k, ↑ / ↓", "Move down / up (sides scroll together)"),
            ("h / l, 0", "Horizontal scroll"),
            ("Ctrl-d / Ctrl-u", "Half-page down / up"),
            ("g / G", "Top / bottom"),
            ("} / {", "Next / previous change hunk"),
            ("Tab / v", "Toggle side-by-side / unified"),
            ("t", "Toggle text diff / structural JSON·YAML"),
            ("z / Z / Enter", "Toggle fold, expand all, expand fold"),
            ("/, n / N", "Search; n/N also jump hunks if no search"),
            ("y", "Copy current line, path, hash or change"),
            ("Enter", "Open git file or history commit vs worktree"),
            ("p", "History: diff commit versus its parent"),
            ("s", "Git: cycle HEAD/index/worktree comparison"),
            ("r", "Reload files or git state"),
            ("Esc", "Back to git/history list, or clear search"),
        ]
    }

    pub fn stats(&self) -> &DiffStats {
        &self.stats
    }

    pub fn orientation_is_side_by_side(&self) -> bool {
        self.orientation == Orientation::SideBySide
    }

    pub fn structural_available(&self) -> bool {
        self.struct_available
    }

    pub fn structural_equal(&self) -> bool {
        self.struct_equal
    }

    pub fn visible_row_count(&self) -> usize {
        self.vis.len()
    }

    pub fn screen_name(&self) -> &'static str {
        match self.screen {
            Screen::Diff => "diff",
            Screen::GitList => "git",
            Screen::HistoryList => "history",
            Screen::Blame => "blame",
            Screen::Message => "message",
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

fn clip_display(s: &str, col_offset: usize, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let mut cols = 0usize;
    let mut started = false;
    let mut out = String::new();
    let mut used = 0usize;
    for ch in s.chars() {
        let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if !started {
            if cols + w <= col_offset {
                cols += w;
                continue;
            }
            started = true;
        }
        if used + w > width {
            break;
        }
        out.push(ch);
        used += w;
        cols += w;
    }
    out
}

fn intra_spans(
    body: &str,
    intra: &[super::algo::IntraSpan],
    col_offset: usize,
    width: usize,
    selected: bool,
    theme: &Theme,
    left: bool,
) -> Vec<Span<'static>> {
    let chars: Vec<char> = body.chars().collect();
    let mut spans = Vec::new();
    for span in intra {
        let slice: String = chars[span.start.min(chars.len())..span.end.min(chars.len())]
            .iter()
            .collect();
        let style = if selected {
            theme.selection_style()
        } else if span.changed {
            Style::default()
                .fg(if left { theme.error } else { theme.success })
                .bg(theme.search_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.fg).bg(theme.bg)
        };
        spans.push(Span::styled(slice, style));
    }
    // Apply horizontal clip on the concatenated text while keeping a single visible slice.
    let joined: String = spans.iter().map(|s| s.content.as_ref()).collect();
    let clipped = clip_display(&joined, col_offset, width);
    if clipped == joined {
        spans
    } else {
        vec![Span::styled(
            clipped,
            if selected {
                theme.selection_style()
            } else {
                Style::default().fg(theme.fg).bg(theme.bg)
            },
        )]
    }
}
