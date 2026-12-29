//! Gitignore-style matcher: nested `.gitignore`, `.git/info/exclude`, negation,
//! directory-only rules, `*`, `**`, `?` and character classes.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::limits::{MAX_GITIGNORE_BYTES, MAX_GITIGNORE_RULES};
use super::pathutil::{is_git_dir_component, read_capped, relative_slash};

#[derive(Debug, Clone)]
struct Rule {
    pattern: String,
    negated: bool,
    dir_only: bool,
    anchored: bool,
}

#[derive(Debug, Default)]
pub struct IgnoreIndex {
    root: PathBuf,
    layers: HashMap<PathBuf, Vec<Rule>>,
    loaded: HashSet<PathBuf>,
    rule_count: usize,
}

impl IgnoreIndex {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let mut idx = Self {
            root: root.into(),
            layers: HashMap::new(),
            loaded: HashSet::new(),
            rule_count: 0,
        };
        idx.load_root();
        idx
    }

    fn load_root(&mut self) {
        let root = self.root.clone();
        self.load_dir(&root);
        let exclude = root.join(".git").join("info").join("exclude");
        if exclude.is_file() {
            self.load_file(&root, &exclude);
        }
    }

    /// Load `.gitignore` in `dir` once.
    pub fn load_dir(&mut self, dir: &Path) {
        if !self.loaded.insert(dir.to_path_buf()) {
            return;
        }
        let file = dir.join(".gitignore");
        if file.is_file() {
            self.load_file(dir, &file);
        }
        self.layers.entry(dir.to_path_buf()).or_default();
    }

    fn load_file(&mut self, base: &Path, file: &Path) {
        let Ok((bytes, _)) = read_capped(file, MAX_GITIGNORE_BYTES) else {
            return;
        };
        let text = String::from_utf8_lossy(&bytes);
        let mut rules = self.layers.remove(base).unwrap_or_default();
        for raw in text.lines() {
            if self.rule_count >= MAX_GITIGNORE_RULES {
                break;
            }
            if let Some(rule) = parse_rule(raw) {
                rules.push(rule);
                self.rule_count += 1;
            }
        }
        self.layers.insert(base.to_path_buf(), rules);
    }

    /// `rel` is relative to the project root, `/`-separated, no leading slash.
    /// `is_dir` selects directory-only rules.
    pub fn is_ignored(&mut self, rel: &str, is_dir: bool) -> bool {
        let rel = rel.trim_matches('/');
        if rel.is_empty() {
            return false;
        }
        if rel == ".git"
            || rel.starts_with(".git/")
            || rel.contains("/.git/")
            || rel.ends_with("/.git")
        {
            return true;
        }
        self.ensure_ancestors(rel);
        let mut ignored = false;
        let mut matched = false;
        for base in self.bases_for(rel) {
            let Some(rules) = self.layers.get(&base) else {
                continue;
            };
            let prefix = relative_slash(&self.root, &base).unwrap_or_default();
            let local = strip_prefix_rel(rel, &prefix);
            if local.is_empty() {
                continue;
            }
            for rule in rules {
                if rule_matches(rule, local, is_dir) {
                    ignored = !rule.negated;
                    matched = true;
                }
            }
        }
        matched && ignored
    }

    fn ensure_ancestors(&mut self, rel: &str) {
        let root = self.root.clone();
        self.load_dir(&root);
        let mut acc = root;
        let parts: Vec<&str> = rel.split('/').collect();
        // Load gitignore in every ancestor directory of the path.
        for part in parts.iter().take(parts.len().saturating_sub(1)) {
            acc = acc.join(part);
            self.load_dir(&acc);
        }
    }

    fn bases_for(&self, rel: &str) -> Vec<PathBuf> {
        let mut bases = vec![self.root.clone()];
        let mut acc = self.root.clone();
        let parts: Vec<&str> = rel.split('/').collect();
        for part in parts.iter().take(parts.len().saturating_sub(1)) {
            acc = acc.join(part);
            bases.push(acc.clone());
        }
        bases
    }

    /// Convenience for absolute paths under the index root.
    pub fn is_ignored_path(&mut self, path: &Path, is_dir: bool) -> bool {
        if is_git_dir_component(path) {
            return true;
        }
        let Some(rel) = relative_slash(&self.root, path) else {
            return false;
        };
        self.is_ignored(&rel, is_dir)
    }
}

fn strip_prefix_rel<'a>(rel: &'a str, prefix: &str) -> &'a str {
    if prefix.is_empty() {
        return rel;
    }
    rel.strip_prefix(prefix)
        .and_then(|s| s.strip_prefix('/'))
        .unwrap_or("")
}

fn parse_rule(raw: &str) -> Option<Rule> {
    let mut line = raw;
    if line.ends_with('\r') {
        line = &line[..line.len() - 1];
    }
    // Trailing spaces are ignored unless escaped.
    let trimmed_end = trim_unescaped_trailing_spaces(line);
    if trimmed_end.is_empty() || trimmed_end.starts_with('#') {
        return None;
    }
    let mut s = trimmed_end;
    let mut negated = false;
    if let Some(rest) = s.strip_prefix('!') {
        negated = true;
        s = rest;
    } else if let Some(rest) = s.strip_prefix("\\!") {
        s = rest;
        // keep literal bang via reconstruction
        let mut pattern = String::from("!");
        pattern.push_str(s);
        return finish_rule(pattern, false);
    } else if let Some(rest) = s.strip_prefix("\\#") {
        let mut pattern = String::from("#");
        pattern.push_str(rest);
        return finish_rule(pattern, false);
    }
    finish_rule(s.to_string(), negated)
}

fn finish_rule(mut pattern: String, negated: bool) -> Option<Rule> {
    if pattern.is_empty() {
        return None;
    }
    let dir_only = pattern.ends_with('/');
    if dir_only {
        pattern.pop();
    }
    if pattern.is_empty() {
        return None;
    }
    let anchored = pattern.starts_with('/') || pattern.contains('/');
    if let Some(rest) = pattern.strip_prefix('/') {
        pattern = rest.to_string();
    }
    if pattern.is_empty() {
        return None;
    }
    Some(Rule {
        pattern,
        negated,
        dir_only,
        anchored,
    })
}

fn trim_unescaped_trailing_spaces(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == b' ' {
        let mut slashes = 0usize;
        let mut i = end - 1;
        while i > 0 && bytes[i - 1] == b'\\' {
            slashes += 1;
            i -= 1;
        }
        if slashes % 2 == 1 {
            break;
        }
        end -= 1;
    }
    &line[..end]
}

fn rule_matches(rule: &Rule, local: &str, is_dir: bool) -> bool {
    if rule.dir_only && !is_dir {
        // A directory-only rule still ignores files under that directory when the
        // directory itself matched earlier; for the file path we also test parents.
        if parent_dir_match(rule, local) {
            return true;
        }
        return false;
    }
    if rule.anchored {
        glob_match(&rule.pattern, local)
    } else {
        // Unanchored: match basename or any trailing segment path.
        if glob_match(&rule.pattern, local) {
            return true;
        }
        if let Some(base) = local.rsplit('/').next()
            && glob_match(&rule.pattern, base)
        {
            return true;
        }
        for (i, _) in local.match_indices('/') {
            if glob_match(&rule.pattern, &local[i + 1..]) {
                return true;
            }
        }
        false
    }
}

fn parent_dir_match(rule: &Rule, local: &str) -> bool {
    let mut rest = local;
    while let Some((parent, _)) = rest.rsplit_once('/') {
        if rule.anchored {
            if glob_match(&rule.pattern, parent) {
                return true;
            }
        } else if glob_match(&rule.pattern, parent)
            || parent
                .rsplit('/')
                .next()
                .is_some_and(|b| glob_match(&rule.pattern, b))
        {
            return true;
        }
        rest = parent;
    }
    false
}

/// Gitignore glob: `*` `**` `?` `[class]` and backslash escapes. `/` is literal
/// except when consumed by `**`.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    glob_inner(pattern.as_bytes(), text.as_bytes())
}

fn glob_inner(p: &[u8], t: &[u8]) -> bool {
    glob_rec(p, 0, t, 0)
}

fn glob_rec(p: &[u8], mut pi: usize, t: &[u8], mut ti: usize) -> bool {
    while pi < p.len() {
        if p[pi] == b'\\' && pi + 1 < p.len() {
            if ti >= t.len() || t[ti] != p[pi + 1] {
                return false;
            }
            pi += 2;
            ti += 1;
            continue;
        }
        if pi + 1 < p.len() && p[pi] == b'*' && p[pi + 1] == b'*' {
            // `**` optionally followed by `/`
            let mut next = pi + 2;
            let slash = next < p.len() && p[next] == b'/';
            if slash {
                next += 1;
            }
            if next >= p.len() {
                return true;
            }
            // `**/` can match zero directories.
            if slash && glob_rec(p, next, t, ti) {
                return true;
            }
            let mut k = ti;
            while k <= t.len() {
                if glob_rec(p, next, t, k) {
                    return true;
                }
                if k == t.len() {
                    break;
                }
                k += 1;
            }
            return false;
        }
        if p[pi] == b'*' {
            pi += 1;
            if pi >= p.len() {
                return !t[ti..].contains(&b'/');
            }
            let mut k = ti;
            loop {
                if glob_rec(p, pi, t, k) {
                    return true;
                }
                if k >= t.len() || t[k] == b'/' {
                    return false;
                }
                k += 1;
            }
        }
        if p[pi] == b'?' {
            if ti >= t.len() || t[ti] == b'/' {
                return false;
            }
            pi += 1;
            ti += 1;
            continue;
        }
        if p[pi] == b'[' {
            if ti >= t.len() || t[ti] == b'/' {
                return false;
            }
            match match_class(p, pi, t[ti]) {
                Some((ok, next_pi)) => {
                    if !ok {
                        return false;
                    }
                    pi = next_pi;
                    ti += 1;
                    continue;
                }
                None => {
                    // Unclosed class: treat `[` as literal.
                }
            }
        }
        if ti >= t.len() || t[ti] != p[pi] {
            return false;
        }
        pi += 1;
        ti += 1;
    }
    ti == t.len()
}

fn match_class(p: &[u8], start: usize, ch: u8) -> Option<(bool, usize)> {
    let mut i = start + 1;
    if i >= p.len() {
        return None;
    }
    let mut negated = false;
    if p[i] == b'!' || p[i] == b'^' {
        negated = true;
        i += 1;
    }
    let mut matched = false;
    let mut first = true;
    while i < p.len() {
        if p[i] == b']' && !first {
            return Some((matched != negated, i + 1));
        }
        first = false;
        let lo = p[i];
        if i + 2 < p.len() && p[i + 1] == b'-' && p[i + 2] != b']' {
            let hi = p[i + 2];
            if ch >= lo.min(hi) && ch <= lo.max(hi) {
                matched = true;
            }
            i += 3;
        } else {
            if ch == lo {
                matched = true;
            }
            i += 1;
        }
    }
    None
}

/// User exclusion globs for project search (`*.lock`, `target/**`, `vendor`).
pub fn exclusion_matches(pattern: &str, rel: &str, is_dir: bool) -> bool {
    let Some(rule) = parse_rule(pattern) else {
        return false;
    };
    rule_matches(&rule, rel.trim_matches('/'), is_dir)
}
