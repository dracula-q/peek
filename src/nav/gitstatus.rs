//! Optional Git status via `git` on PATH. Arguments are passed as an array;
//! no shell interpolation. Missing git or a non-repo is a soft failure.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitMark {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflict,
    Staged,
}

impl GitMark {
    pub fn badge(self) -> &'static str {
        match self {
            GitMark::Modified => "M",
            GitMark::Added => "A",
            GitMark::Deleted => "D",
            GitMark::Renamed => "R",
            GitMark::Untracked => "?",
            GitMark::Conflict => "U",
            GitMark::Staged => "S",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct GitStatusMap {
    pub marks: HashMap<String, GitMark>,
    pub available: bool,
    pub message: Option<String>,
}

impl GitStatusMap {
    pub fn mark_for(&self, rel: &str) -> Option<GitMark> {
        let rel = rel.trim_matches('/');
        if let Some(m) = self.marks.get(rel) {
            return Some(*m);
        }
        // Directory inherits a child mark so collapsed folders still show dirtiness.
        let prefix = format!("{rel}/");
        let mut found: Option<GitMark> = None;
        for (path, mark) in &self.marks {
            if path.starts_with(&prefix) {
                found = Some(merge_mark(found, *mark));
            }
        }
        found
    }
}

fn merge_mark(current: Option<GitMark>, next: GitMark) -> GitMark {
    match (current, next) {
        (Some(GitMark::Conflict), _) | (_, GitMark::Conflict) => GitMark::Conflict,
        (Some(GitMark::Modified), _) | (_, GitMark::Modified) => GitMark::Modified,
        (Some(a), _) => a,
        (None, m) => m,
    }
}

pub fn git_available() -> bool {
    which("git").is_some()
}

fn which(bin: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths).find_map(|dir| {
        let candidate = dir.join(bin);
        candidate.is_file().then_some(candidate)
    })
}

/// Load porcelain status for `root`. Never uses a shell.
pub fn load_git_status(root: &Path) -> GitStatusMap {
    if !git_available() {
        return GitStatusMap {
            marks: HashMap::new(),
            available: false,
            message: Some("git not found in PATH; status badges disabled".into()),
        };
    }
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=normal",
        ])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    let output = match output {
        Ok(o) => o,
        Err(err) => {
            return GitStatusMap {
                marks: HashMap::new(),
                available: false,
                message: Some(format!("failed to run git: {err}")),
            };
        }
    };
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let msg = if err.contains("not a git repository") {
            "not a git repository".to_string()
        } else {
            format!("git status failed: {}", err.trim())
        };
        return GitStatusMap {
            marks: HashMap::new(),
            available: false,
            message: Some(msg),
        };
    }
    GitStatusMap {
        marks: parse_porcelain_z(&output.stdout),
        available: true,
        message: None,
    }
}

/// Parse `git status --porcelain=v1 -z` bytes.
/// Rename/copy records are `XY DEST NUL ORIG NUL`.
pub fn parse_porcelain_z(bytes: &[u8]) -> HashMap<String, GitMark> {
    let mut marks = HashMap::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = &bytes[i..];
        let Some(nul) = rest.iter().position(|&b| b == 0) else {
            break;
        };
        let rec = &rest[..nul];
        i += nul + 1;
        if rec.len() < 4 {
            continue;
        }
        let x = rec[0] as char;
        let y = rec[1] as char;
        // rec[2] is space
        let path = String::from_utf8_lossy(&rec[3..]).replace('\\', "/");
        let mark = classify(x, y);
        if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
            // Second path follows.
            if i < bytes.len() {
                let rest2 = &bytes[i..];
                if let Some(nul2) = rest2.iter().position(|&b| b == 0) {
                    i += nul2 + 1;
                }
            }
            marks.insert(path, GitMark::Renamed);
        } else if !path.is_empty() {
            marks.insert(path.trim_end_matches('/').to_string(), mark);
        }
    }
    marks
}

fn classify(x: char, y: char) -> GitMark {
    if x == '?' && y == '?' {
        return GitMark::Untracked;
    }
    if x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D') {
        return GitMark::Conflict;
    }
    if x == 'D' || y == 'D' {
        return GitMark::Deleted;
    }
    if x == 'A' || y == 'A' {
        return GitMark::Added;
    }
    if x == 'R' || y == 'R' {
        return GitMark::Renamed;
    }
    if x != ' ' && x != '?' && y == ' ' {
        return GitMark::Staged;
    }
    GitMark::Modified
}
