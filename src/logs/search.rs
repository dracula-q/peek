//! Bounded search over the in-memory ring and over a file streamed in windows.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use regex::RegexBuilder;

use super::limits::LogLimits;
use super::parse::{decode_line_bytes, strip_ansi};
use super::ring::LogRing;

/// Compiled query. A leading `~` in the user prompt selects regex mode.
#[derive(Debug, Clone)]
pub enum Matcher {
    Literal { needle_lower: String },
    Regex(regex::Regex),
}

impl Matcher {
    pub fn compile(query: &str) -> Result<Self, String> {
        let query = query.trim();
        if query.is_empty() {
            return Err("empty search".into());
        }
        if let Some(pattern) = query.strip_prefix('~') {
            let re = RegexBuilder::new(pattern)
                .case_insensitive(true)
                .size_limit(1 << 20)
                .dfa_size_limit(1 << 20)
                .build()
                .map_err(|e| format!("invalid regex: {e}"))?;
            return Ok(Matcher::Regex(re));
        }
        Ok(Matcher::Literal {
            needle_lower: query.to_lowercase(),
        })
    }

    pub fn is_match(&self, line: &str) -> bool {
        let display = strip_ansi(line);
        match self {
            Matcher::Literal { needle_lower } => display.to_lowercase().contains(needle_lower),
            Matcher::Regex(re) => re.is_match(&display),
        }
    }
}

/// One search hit. Preview is truncated; the file is not retained.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub line_no: u64,
    pub offset: u64,
    pub preview: String,
}

/// Search retained ring lines. Indices are 0-based ring positions.
pub fn search_ring(ring: &LogRing, matcher: &Matcher) -> Vec<usize> {
    ring.iter()
        .enumerate()
        .filter(|(_, line)| matcher.is_match(&line.parsed.display))
        .map(|(i, _)| i)
        .collect()
}

/// Stream `path` and collect at most `limits.max_search_hits` matches.
pub fn search_file_bounded(
    path: &Path,
    query: &str,
    limits: &LogLimits,
) -> Result<Vec<SearchHit>, String> {
    let matcher = Matcher::compile(query)?;
    search_file_with(path, &matcher, limits).map_err(|e| e.to_string())
}

pub fn search_file_with(
    path: &Path,
    matcher: &Matcher,
    limits: &LogLimits,
) -> io::Result<Vec<SearchHit>> {
    let mut search = FileSearch::start(path, matcher.clone(), limits.clone())?;
    while !search.done {
        search.advance(limits.tick_budget.max(limits.read_chunk))?;
    }
    Ok(search.hits)
}

/// Incremental file scan so the TUI can search a huge log without freezing.
#[derive(Debug)]
pub struct FileSearch {
    path: PathBuf,
    matcher: Matcher,
    limits: LogLimits,
    pos: u64,
    file_len: u64,
    partial: Vec<u8>,
    line_no: u64,
    line_off: u64,
    pub hits: Vec<SearchHit>,
    pub done: bool,
}

impl FileSearch {
    pub fn start(path: &Path, matcher: Matcher, limits: LogLimits) -> io::Result<Self> {
        let file_len = std::fs::metadata(path)?.len();
        Ok(Self {
            path: path.to_path_buf(),
            matcher,
            limits,
            pos: 0,
            file_len,
            partial: Vec::new(),
            line_no: 1,
            line_off: 0,
            hits: Vec::new(),
            done: file_len == 0,
        })
    }

    pub fn advance(&mut self, budget: usize) -> io::Result<bool> {
        if self.done {
            return Ok(true);
        }
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(self.pos))?;
        let mut remaining = budget.max(1);
        let chunk_len = self.limits.read_chunk.max(1);
        let mut buf = vec![0u8; chunk_len];
        while remaining > 0
            && self.pos < self.file_len
            && self.hits.len() < self.limits.max_search_hits
        {
            let want = remaining
                .min(chunk_len)
                .min((self.file_len - self.pos) as usize);
            let n = file.read(&mut buf[..want])?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                self.pos += 1;
                if b == b'\n' {
                    self.emit_partial();
                    continue;
                }
                self.partial.push(b);
                if self.partial.len() >= self.limits.max_line_bytes {
                    self.emit_partial();
                }
            }
            remaining = remaining.saturating_sub(n);
        }
        if self.pos >= self.file_len || self.hits.len() >= self.limits.max_search_hits {
            if !self.partial.is_empty() {
                self.emit_partial();
            }
            self.done = true;
        }
        Ok(self.done)
    }

    fn emit_partial(&mut self) {
        let line = decode_line_bytes(&self.partial);
        self.partial.clear();
        if self.hits.len() < self.limits.max_search_hits && self.matcher.is_match(&line) {
            self.hits.push(SearchHit {
                line_no: self.line_no,
                offset: self.line_off,
                preview: truncate_preview(&line, self.limits.hit_preview_bytes),
            });
        }
        self.line_no = self.line_no.saturating_add(1);
        self.line_off = self.pos;
    }
}

fn truncate_preview(line: &str, max: usize) -> String {
    if line.len() <= max {
        return line.to_string();
    }
    let mut end = max;
    while end > 0 && !line.is_char_boundary(end) {
        end -= 1;
    }
    line[..end].to_string()
}
