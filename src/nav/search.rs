//! Project content search with regex, gitignore and extra exclusion globs.
//! Files are read with a size cap; binary files are skipped.

use std::path::{Path, PathBuf};

use regex::RegexBuilder;

use super::gitignore::{IgnoreIndex, exclusion_matches};
use super::limits::{
    MAX_SEARCH_FILE_BYTES, MAX_SEARCH_FILES, MAX_SEARCH_MATCHES, MAX_SNIPPET_CHARS,
};
use super::pathutil::{looks_binary, read_capped};
use super::walk::{WalkOptions, index_files};

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub path: PathBuf,
    pub rel: String,
    /// 1-based line.
    pub line: usize,
    /// 1-based column (byte-insensitive char index + 1).
    pub column: usize,
    pub snippet: String,
}

#[derive(Debug, Clone)]
pub struct SearchOptions {
    pub regex: bool,
    pub case_sensitive: bool,
    pub exclusions: Vec<String>,
    pub max_matches: usize,
    pub max_files: usize,
    pub max_file_bytes: u64,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            regex: true,
            case_sensitive: false,
            exclusions: Vec::new(),
            max_matches: MAX_SEARCH_MATCHES,
            max_files: MAX_SEARCH_FILES,
            max_file_bytes: MAX_SEARCH_FILE_BYTES,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SearchResult {
    pub hits: Vec<SearchHit>,
    pub files_scanned: usize,
    pub files_skipped: usize,
    pub truncated: bool,
    pub error: Option<String>,
}

pub fn parse_exclusions(raw: &str) -> Vec<String> {
    raw.split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

pub fn search_project(root: &Path, query: &str, opts: &SearchOptions) -> SearchResult {
    let mut result = SearchResult::default();
    let query = query.trim();
    if query.is_empty() {
        result.error = Some("empty search query".into());
        return result;
    }
    let pattern = if opts.regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    let re = match RegexBuilder::new(&pattern)
        .case_insensitive(!opts.case_sensitive)
        .size_limit(1 << 20)
        .dfa_size_limit(1 << 20)
        .build()
    {
        Ok(re) => re,
        Err(err) => {
            result.error = Some(format!("invalid regex: {err}"));
            return result;
        }
    };

    let mut ignore = IgnoreIndex::new(root);
    let walk_opts = WalkOptions {
        show_hidden: true,
        show_ignored: false,
        max_entries: opts.max_files.saturating_mul(2).max(opts.max_files),
        ..WalkOptions::default()
    };
    let index = index_files(root, &mut ignore, &walk_opts);
    if index.truncated {
        result.truncated = true;
    }

    for entry in index.files {
        if result.hits.len() >= opts.max_matches {
            result.truncated = true;
            break;
        }
        if result.files_scanned >= opts.max_files {
            result.truncated = true;
            break;
        }
        if excluded(&entry.rel, false, &opts.exclusions) {
            result.files_skipped += 1;
            continue;
        }
        let meta = match std::fs::metadata(&entry.path) {
            Ok(m) => m,
            Err(_) => {
                result.files_skipped += 1;
                continue;
            }
        };
        if meta.len() > opts.max_file_bytes {
            result.files_skipped += 1;
            continue;
        }
        let cap = opts.max_file_bytes.min(usize::MAX as u64) as usize;
        let (bytes, _) = match read_capped(&entry.path, cap) {
            Ok(v) => v,
            Err(_) => {
                result.files_skipped += 1;
                continue;
            }
        };
        if looks_binary(&bytes) {
            result.files_skipped += 1;
            continue;
        }
        result.files_scanned += 1;
        let text = String::from_utf8_lossy(&bytes);
        for (idx, line) in text.lines().enumerate() {
            if let Some(m) = re.find(line) {
                let column = line[..m.start()].chars().count() + 1;
                result.hits.push(SearchHit {
                    path: entry.path.clone(),
                    rel: entry.rel.clone(),
                    line: idx + 1,
                    column,
                    snippet: clip_snippet(line),
                });
                if result.hits.len() >= opts.max_matches {
                    result.truncated = true;
                    break;
                }
            }
        }
    }
    result
}

fn excluded(rel: &str, is_dir: bool, exclusions: &[String]) -> bool {
    exclusions
        .iter()
        .any(|pat| exclusion_matches(pat, rel, is_dir))
}

fn clip_snippet(line: &str) -> String {
    let trimmed = line.trim_end();
    if trimmed.chars().count() <= MAX_SNIPPET_CHARS {
        return trimmed.to_string();
    }
    trimmed.chars().take(MAX_SNIPPET_CHARS).collect::<String>() + "…"
}
