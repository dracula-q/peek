use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

const DEBOUNCE: Duration = Duration::from_millis(120);

/// Watches parent directories of opened files so atomic editor saves (Neovim/VSCode)
/// reliably emit reload notifications, with per-file debouncing.
pub struct FileWatcher {
    _watcher: Option<RecommendedWatcher>,
    rx: Receiver<notify::Result<Event>>,
    watched_files: HashSet<PathBuf>,
    watched_dirs: HashSet<PathBuf>,
    pending: HashMap<PathBuf, Instant>,
    pub enabled: bool,
}

impl FileWatcher {
    pub fn new(paths: &[PathBuf], enabled: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut watched_files = HashSet::new();
        let mut watched_dirs = HashSet::new();

        for path in paths {
            let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
            if let Some(parent) = canon.parent() {
                watched_dirs.insert(parent.to_path_buf());
            }
            watched_files.insert(canon);
        }

        let watcher = if !watched_dirs.is_empty() {
            match notify::recommended_watcher(move |res| {
                let _ = tx.send(res);
            }) {
                Ok(mut w) => {
                    for dir in &watched_dirs {
                        let _ = w.watch(dir, RecursiveMode::NonRecursive);
                    }
                    Some(w)
                }
                Err(_) => None,
            }
        } else {
            None
        };

        Self {
            _watcher: watcher,
            rx,
            watched_files,
            watched_dirs,
            pending: HashMap::new(),
            enabled,
        }
    }

    pub fn has_watched_files(&self) -> bool {
        !self.watched_files.is_empty()
    }

    pub fn toggle(&mut self) -> bool {
        self.enabled = !self.enabled;
        if !self.enabled {
            self.pending.clear();
        }
        self.enabled
    }

    /// Poll channel non-blockingly and return canonical paths whose debounce window has elapsed.
    pub fn poll_reloads(&mut self) -> Vec<PathBuf> {
        let now = Instant::now();
        while let Ok(res) = self.rx.try_recv() {
            if !self.enabled {
                continue;
            }
            if let Ok(event) = res {
                let relevant = matches!(
                    event.kind,
                    EventKind::Modify(_) | EventKind::Create(_) | EventKind::Any
                );
                if !relevant {
                    continue;
                }
                for p in event.paths {
                    let canon = std::fs::canonicalize(&p).unwrap_or(p);
                    if self.watched_files.contains(&canon) {
                        self.pending.insert(canon, now);
                    }
                }
            }
        }

        if !self.enabled {
            self.pending.clear();
            return Vec::new();
        }

        let mut ready = Vec::new();
        self.pending.retain(|path, ts| {
            if now.duration_since(*ts) >= DEBOUNCE {
                ready.push(path.clone());
                false
            } else {
                true
            }
        });
        ready
    }

    pub fn matches_path(watched: &Path, target: &Path) -> bool {
        let a = std::fs::canonicalize(watched).unwrap_or_else(|_| watched.to_path_buf());
        let b = std::fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
        a == b
    }

    pub fn watched_dir_count(&self) -> usize {
        self.watched_dirs.len()
    }

    /// Watch an additional file opened after startup (Ctrl-o, links, restore).
    pub fn add_path(&mut self, path: &Path) {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if self.watched_files.contains(&canon) {
            return;
        }
        if let Some(parent) = canon.parent() {
            let dir = parent.to_path_buf();
            if self.watched_dirs.insert(dir.clone())
                && let Some(w) = self._watcher.as_mut()
            {
                let _ = w.watch(&dir, RecursiveMode::NonRecursive);
            }
        }
        self.watched_files.insert(canon);
        if self._watcher.is_none() && !self.watched_dirs.is_empty() {
            // Watcher failed at startup or there were no files; leave poll as no-op.
        }
    }
}
