//! Session state: recent paths, bookmarks, last positions, closed-tab stack.
//! Never stores file bodies, clipboard payloads, or secrets.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const MAX_RECENT: usize = 50;
const MAX_CLOSED: usize = 20;
const MAX_BOOKMARKS: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecentEntry {
    pub path: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Bookmark {
    pub path: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Position {
    pub line: usize,
    pub scroll: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClosedTab {
    pub path: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Session {
    #[serde(default)]
    pub recent: Vec<RecentEntry>,
    #[serde(default)]
    pub bookmarks: Vec<Bookmark>,
    #[serde(default)]
    pub positions: std::collections::BTreeMap<String, Position>,
    #[serde(default)]
    pub closed: Vec<ClosedTab>,
}

impl Session {
    pub fn remember_open(&mut self, path: &Path, line: usize) {
        let key = path_key(path);
        self.recent.retain(|e| e.path != key);
        self.recent.insert(
            0,
            RecentEntry {
                path: key,
                line: line.max(1),
            },
        );
        self.recent.truncate(MAX_RECENT);
    }

    pub fn remember_position(&mut self, path: &Path, line: usize, scroll: usize) {
        self.positions.insert(
            path_key(path),
            Position {
                line: line.max(1),
                scroll,
            },
        );
    }

    pub fn position_for(&self, path: &Path) -> Option<&Position> {
        self.positions.get(&path_key(path))
    }

    pub fn toggle_bookmark(&mut self, path: &Path, line: usize) -> bool {
        let key = path_key(path);
        let line = line.max(1);
        if let Some(idx) = self
            .bookmarks
            .iter()
            .position(|b| b.path == key && b.line == line)
        {
            self.bookmarks.remove(idx);
            false
        } else {
            self.bookmarks.push(Bookmark { path: key, line });
            if self.bookmarks.len() > MAX_BOOKMARKS {
                self.bookmarks.remove(0);
            }
            true
        }
    }

    pub fn bookmarks_for<'a>(&'a self, path: &Path) -> Vec<&'a Bookmark> {
        let key = path_key(path);
        self.bookmarks.iter().filter(|b| b.path == key).collect()
    }

    pub fn push_closed(&mut self, path: &Path, line: usize) {
        self.closed.push(ClosedTab {
            path: path_key(path),
            line: line.max(1),
        });
        if self.closed.len() > MAX_CLOSED {
            self.closed.remove(0);
        }
    }

    pub fn pop_closed(&mut self) -> Option<ClosedTab> {
        self.closed.pop()
    }
}

pub fn path_key(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .display()
        .to_string()
}

pub fn state_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("PEEK_STATE_DIR")
        && !override_dir.is_empty()
    {
        return PathBuf::from(override_dir);
    }
    if let Some(xdg) = std::env::var_os("XDG_STATE_HOME") {
        return PathBuf::from(xdg).join("peek");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".config").join("peek");
    }
    PathBuf::from(".config").join("peek")
}

pub fn state_path() -> PathBuf {
    state_dir().join("session.json")
}

pub fn load() -> Session {
    load_from(&state_path())
}

pub fn load_from(path: &Path) -> Session {
    let Ok(text) = fs::read_to_string(path) else {
        return Session::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn save(session: &Session) -> Result<(), String> {
    save_to(&state_path(), session)
}

pub fn save_to(path: &Path, session: &Session) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let json = serde_json::to_string_pretty(session).map_err(|e| e.to_string())?;
    // Guard: refuse to persist anything that looks like a file body dump.
    if json.contains("\"raw_content\"") || json.contains("\"clipboard_bytes\"") {
        return Err("refusing to persist document content".into());
    }
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let mut file = opts.open(path).map_err(|e| e.to_string())?;
    file.write_all(json.as_bytes()).map_err(|e| e.to_string())?;
    file.write_all(b"\n").map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}
