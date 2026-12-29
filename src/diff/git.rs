//! Local git access via `Command` argument arrays. Never uses a shell.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::limits::{MAX_GIT_OUTPUT_BYTES, MAX_HISTORY_COMMITS};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitError {
    NotFound,
    NotRepo,
    Failed(String),
    TooLarge,
}

impl GitError {
    pub fn message(&self) -> String {
        match self {
            GitError::NotFound => {
                "git not found in PATH (install git to use --git / --blame / --history)".into()
            }
            GitError::NotRepo => "not a git repository".into(),
            GitError::Failed(s) => s.clone(),
            GitError::TooLarge => {
                format!("git output exceeded {MAX_GIT_OUTPUT_BYTES} bytes; refuse to load more")
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct GitFileChange {
    pub path: String,
    pub orig_path: Option<String>,
    pub staged: char,
    pub unstaged: char,
}

impl GitFileChange {
    pub fn label(&self) -> String {
        let mut tag = String::new();
        tag.push(self.staged);
        tag.push(self.unstaged);
        if let Some(orig) = &self.orig_path {
            format!("{tag} {orig} -> {}", self.path)
        } else {
            format!("{tag} {}", self.path)
        }
    }

    pub fn is_untracked(&self) -> bool {
        self.staged == '?' && self.unstaged == '?'
    }

    pub fn is_deleted_worktree(&self) -> bool {
        self.unstaged == 'D' || self.staged == 'D'
    }
}

#[derive(Debug, Clone)]
pub struct BlameLine {
    pub hash: String,
    pub short: String,
    pub author: String,
    pub date: String,
    pub orig_line: usize,
    pub final_line: usize,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub hash: String,
    pub short: String,
    pub author: String,
    pub date: String,
    pub subject: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GutterKind {
    Added,
    Removed,
    Changed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GutterMark {
    pub line: usize,
    pub kind: GutterKind,
}

pub fn git_available() -> bool {
    find_in_path("git")
}

fn find_in_path(bin: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| dir.join(bin).is_file())
}

pub fn validate_rev(rev: &str) -> Result<&str, String> {
    let rev = rev.trim();
    if rev.is_empty() {
        return Err("empty git revision".into());
    }
    if rev.starts_with('-') {
        return Err("git revision must not start with '-'".into());
    }
    if rev.contains('\0') || rev.contains('\n') || rev.contains('\r') {
        return Err("git revision contains illegal characters".into());
    }
    if !rev.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '/' | '_' | '.' | '-' | '^' | '~' | '@' | '{' | '}' | ':')
    }) {
        return Err("git revision contains unsupported characters".into());
    }
    Ok(rev)
}

pub fn run_git(cwd: &Path, args: &[&str]) -> Result<Vec<u8>, GitError> {
    if !git_available() {
        return Err(GitError::NotFound);
    }
    let mut child = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_PAGER", "cat")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                GitError::NotFound
            } else {
                GitError::Failed(format!("failed to spawn git: {e}"))
            }
        })?;

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    if let Some(mut out) = child.stdout.take()
        && let Err(e) = read_capped(&mut out, &mut stdout)
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    if let Some(mut err) = child.stderr.take() {
        let _ = read_capped(&mut err, &mut stderr);
    }
    let status = child
        .wait()
        .map_err(|e| GitError::Failed(format!("git wait failed: {e}")))?;
    if !status.success() {
        let err = String::from_utf8_lossy(&stderr);
        let msg = err.trim();
        if msg.contains("not a git repository") {
            return Err(GitError::NotRepo);
        }
        if msg.is_empty() {
            return Err(GitError::Failed(format!(
                "git {} failed with {status}",
                args.first().copied().unwrap_or("?")
            )));
        }
        return Err(GitError::Failed(msg.to_string()));
    }
    Ok(stdout)
}

fn read_capped(reader: &mut impl Read, buf: &mut Vec<u8>) -> Result<(), GitError> {
    let mut tmp = [0u8; 8192];
    loop {
        let n = reader
            .read(&mut tmp)
            .map_err(|e| GitError::Failed(format!("git read failed: {e}")))?;
        if n == 0 {
            break;
        }
        if buf.len() + n > MAX_GIT_OUTPUT_BYTES {
            return Err(GitError::TooLarge);
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    Ok(())
}

pub fn repo_root(cwd: &Path) -> Result<PathBuf, GitError> {
    let out = run_git(cwd, &["rev-parse", "--show-toplevel"])?;
    let s = String::from_utf8_lossy(&out).trim().to_string();
    if s.is_empty() {
        return Err(GitError::NotRepo);
    }
    Ok(PathBuf::from(s))
}

pub fn rel_to_root(root: &Path, path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    abs.strip_prefix(root)
        .map(Path::to_path_buf)
        .unwrap_or_else(|_| path.to_path_buf())
}

pub fn status_changes(cwd: &Path) -> Result<Vec<GitFileChange>, GitError> {
    let _ = repo_root(cwd)?;
    let out = run_git(cwd, &["status", "--porcelain=v1", "-z", "-u"])?;
    Ok(parse_porcelain_z(&out))
}

pub fn parse_porcelain_z(bytes: &[u8]) -> Vec<GitFileChange> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == 0 {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i] != 0 {
            i += 1;
        }
        let entry = &bytes[start..i];
        if i < bytes.len() && bytes[i] == 0 {
            i += 1;
        }
        if entry.len() < 4 {
            continue;
        }
        let staged = entry[0] as char;
        let unstaged = entry[1] as char;
        // "XY PATH" — third byte is space
        let path = String::from_utf8_lossy(&entry[3..]).into_owned();
        let rename = matches!(staged, 'R' | 'C') || matches!(unstaged, 'R' | 'C');
        if rename {
            let start2 = i;
            while i < bytes.len() && bytes[i] != 0 {
                i += 1;
            }
            let new_path = String::from_utf8_lossy(&bytes[start2..i]).into_owned();
            if i < bytes.len() && bytes[i] == 0 {
                i += 1;
            }
            out.push(GitFileChange {
                path: new_path,
                orig_path: Some(path),
                staged,
                unstaged,
            });
        } else {
            out.push(GitFileChange {
                path,
                orig_path: None,
                staged,
                unstaged,
            });
        }
    }
    out
}

pub fn show_blob(cwd: &Path, rev: &str, rel_path: &Path) -> Result<Option<Vec<u8>>, GitError> {
    let rev = validate_rev(rev).map_err(GitError::Failed)?;
    let spec = format!("{rev}:{}", path_for_git(rel_path));
    match run_git(cwd, &["show", &spec]) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(GitError::Failed(msg))
            if msg.contains("does not exist")
                || msg.contains("exists on disk, but not in")
                || msg.contains("bad revision")
                || msg.contains("invalid object")
                || (msg.contains("path") && msg.contains("does not exist")) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

fn path_for_git(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

pub fn blame_file(cwd: &Path, path: &Path) -> Result<Vec<BlameLine>, GitError> {
    let root = repo_root(cwd)?;
    let rel = rel_to_root(&root, path);
    let rel_s = path_for_git(&rel);
    let out = run_git(&root, &["blame", "--line-porcelain", "--", &rel_s])?;
    parse_blame_porcelain(&out)
}

pub fn parse_blame_porcelain(bytes: &[u8]) -> Result<Vec<BlameLine>, GitError> {
    let text = String::from_utf8_lossy(bytes);
    let mut lines = text.lines();
    let mut out = Vec::new();
    while let Some(header) = lines.next() {
        if header.is_empty() {
            continue;
        }
        let mut parts = header.split_whitespace();
        let hash = parts.next().unwrap_or("").to_string();
        if hash.len() < 7 {
            return Err(GitError::Failed("unexpected git blame output".into()));
        }
        let orig_line = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let final_line = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let mut author = String::new();
        let mut date = String::new();
        let mut content = String::new();
        for meta in lines.by_ref() {
            if let Some(rest) = meta.strip_prefix('\t') {
                content = rest.to_string();
                break;
            }
            if let Some(rest) = meta.strip_prefix("author ") {
                author = rest.to_string();
            } else if let Some(rest) = meta.strip_prefix("author-time ")
                && let Ok(ts) = rest.parse::<i64>()
            {
                date = format_unix_date(ts);
            }
        }
        let short = hash.chars().take(8).collect();
        out.push(BlameLine {
            hash,
            short,
            author,
            date,
            orig_line,
            final_line,
            text: content,
        });
    }
    Ok(out)
}

fn format_unix_date(ts: i64) -> String {
    // UTC date without extra crates: days since epoch.
    let days = ts.div_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m as u32, d as u32)
}

pub fn file_history(cwd: &Path, path: &Path) -> Result<Vec<HistoryEntry>, GitError> {
    let root = repo_root(cwd)?;
    let rel = rel_to_root(&root, path);
    let rel_s = path_for_git(&rel);
    let n = MAX_HISTORY_COMMITS.to_string();
    let out = run_git(
        &root,
        &[
            "log",
            "--follow",
            "-n",
            &n,
            "--format=%H%x00%h%x00%an%x00%ad%x00%s",
            "--date=short",
            "--",
            &rel_s,
        ],
    )?;
    Ok(parse_history(&out))
}

pub fn parse_history(bytes: &[u8]) -> Vec<HistoryEntry> {
    let text = String::from_utf8_lossy(bytes);
    let mut out = Vec::new();
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split('\0');
        let hash = parts.next().unwrap_or("").to_string();
        let short = parts.next().unwrap_or("").to_string();
        let author = parts.next().unwrap_or("").to_string();
        let date = parts.next().unwrap_or("").to_string();
        let subject = parts.next().unwrap_or("").to_string();
        if hash.is_empty() {
            continue;
        }
        out.push(HistoryEntry {
            hash,
            short,
            author,
            date,
            subject,
        });
    }
    out
}

pub fn parent_rev(rev: &str) -> Result<String, String> {
    let rev = validate_rev(rev)?;
    Ok(format!("{rev}^"))
}

/// Uncommitted gutter marks for a working-tree file versus HEAD.
pub fn gutter_marks_for_file(path: &Path) -> Result<Vec<GutterMark>, GitError> {
    let cwd = path.parent().unwrap_or_else(|| Path::new("."));
    let root = repo_root(cwd)?;
    let rel = rel_to_root(&root, path);
    let rel_s = path_for_git(&rel);

    // Untracked: every line is added.
    let status = run_git(&root, &["status", "--porcelain=v1", "-z", "--", &rel_s])?;
    let changes = parse_porcelain_z(&status);
    if changes.iter().any(GitFileChange::is_untracked) {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let n = text.lines().count().max(1);
        return Ok((1..=n)
            .map(|line| GutterMark {
                line,
                kind: GutterKind::Added,
            })
            .collect());
    }

    let diff = run_git(&root, &["diff", "-U0", "--no-color", "HEAD", "--", &rel_s])?;
    Ok(parse_unified_gutter(&String::from_utf8_lossy(&diff)))
}

pub fn parse_unified_gutter(diff: &str) -> Vec<GutterMark> {
    let mut marks = Vec::new();
    let mut new_line = 0usize;
    let mut in_hunk = false;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("@@ ") {
            in_hunk = true;
            // @@ -a,b +c,d @@
            if let Some(plus) = rest.split_whitespace().find(|p| p.starts_with('+')) {
                let nums = plus.trim_start_matches('+');
                let start = nums
                    .split(',')
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(1);
                new_line = start;
            }
            continue;
        }
        if !in_hunk {
            continue;
        }
        if line.starts_with('+') && !line.starts_with("+++") {
            marks.push(GutterMark {
                line: new_line.max(1),
                kind: GutterKind::Added,
            });
            new_line += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            marks.push(GutterMark {
                line: new_line.max(1),
                kind: GutterKind::Removed,
            });
        } else if line.starts_with(' ') || line.is_empty() {
            new_line += 1;
        }
    }
    // Promote adjacent delete+add on same new line to Modified.
    let mut merged: Vec<GutterMark> = Vec::new();
    for mark in marks {
        if let Some(last) = merged.last_mut()
            && last.line == mark.line
            && last.kind != mark.kind
        {
            last.kind = GutterKind::Changed;
            continue;
        }
        merged.push(mark);
    }
    merged
}

pub fn load_worktree_or_empty(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_dash_revision() {
        assert!(validate_rev("-n").is_err());
        assert!(validate_rev("HEAD~1").is_ok());
        assert!(validate_rev("abc123").is_ok());
    }

    #[test]
    fn parses_porcelain_rename() {
        let raw = b"R  old.txt\0new.txt\0 M keep.rs\0";
        let v = parse_porcelain_z(raw);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].orig_path.as_deref(), Some("old.txt"));
        assert_eq!(v[0].path, "new.txt");
        assert_eq!(v[1].path, "keep.rs");
    }

    #[test]
    fn parses_unified_gutter() {
        let diff = "\
diff --git a/f b/f
--- a/f
+++ b/f
@@ -1,0 +2,2 @@
+a
+b
@@ -5 +7 @@
-old
+new
";
        let marks = parse_unified_gutter(diff);
        assert!(
            marks
                .iter()
                .any(|m| m.line == 2 && m.kind == GutterKind::Added)
        );
        assert!(
            marks
                .iter()
                .any(|m| m.kind == GutterKind::Changed || m.kind == GutterKind::Added)
        );
    }
}
