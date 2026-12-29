//! Line and intra-line diff without extra crates.

use super::limits::{LCS_CELL_BUDGET, MAX_INTRA_LINE_CHARS};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    Equal,
    Delete,
    Insert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignKind {
    Equal,
    Delete,
    Insert,
    Replace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntraSpan {
    pub start: usize,
    pub end: usize,
    pub changed: bool,
}

#[derive(Debug, Clone)]
pub struct AlignRow {
    pub kind: AlignKind,
    pub left_no: Option<usize>,
    pub right_no: Option<usize>,
    pub left: Option<String>,
    pub right: Option<String>,
    pub intra_left: Vec<IntraSpan>,
    pub intra_right: Vec<IntraSpan>,
    pub hunk: Option<usize>,
}

#[derive(Debug, Clone, Default)]
pub struct DiffStats {
    pub added: usize,
    pub deleted: usize,
    pub replaced: usize,
    pub hunks: usize,
}

/// Split text into lines the same way a viewer shows them (`str::lines`).
pub fn split_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        Vec::new()
    } else {
        text.lines().map(ToOwned::to_owned).collect()
    }
}

pub fn diff_lines(old: &[String], new: &[String]) -> Vec<Edit> {
    let mut prefix = 0usize;
    let max_pref = old.len().min(new.len());
    while prefix < max_pref && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < old.len() - prefix
        && suffix < new.len() - prefix
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid = &old[prefix..old.len() - suffix];
    let new_mid = &new[prefix..new.len() - suffix];

    let mut edits = Vec::with_capacity(old.len() + new.len());
    edits.extend(std::iter::repeat_n(Edit::Equal, prefix));
    edits.extend(diff_middle(old_mid, new_mid));
    edits.extend(std::iter::repeat_n(Edit::Equal, suffix));
    edits
}

fn diff_middle(old: &[String], new: &[String]) -> Vec<Edit> {
    if old.is_empty() {
        return vec![Edit::Insert; new.len()];
    }
    if new.is_empty() {
        return vec![Edit::Delete; old.len()];
    }
    let cells = old.len().saturating_mul(new.len());
    if cells <= LCS_CELL_BUDGET {
        return lcs_diff(old, new);
    }
    patience_diff(old, new)
}

fn lcs_diff<T: Eq>(old: &[T], new: &[T]) -> Vec<Edit> {
    let n = old.len();
    let m = new.len();
    let mut dp = vec![0u32; (n + 1) * (m + 1)];
    let idx = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[idx(i, j)] = if old[i] == new[j] {
                dp[idx(i + 1, j + 1)] + 1
            } else {
                dp[idx(i + 1, j)].max(dp[idx(i, j + 1)])
            };
        }
    }
    let mut i = 0usize;
    let mut j = 0usize;
    let mut out = Vec::with_capacity(n + m);
    while i < n && j < m {
        if old[i] == new[j] {
            out.push(Edit::Equal);
            i += 1;
            j += 1;
        } else if dp[idx(i + 1, j)] >= dp[idx(i, j + 1)] {
            out.push(Edit::Delete);
            i += 1;
        } else {
            out.push(Edit::Insert);
            j += 1;
        }
    }
    while i < n {
        out.push(Edit::Delete);
        i += 1;
    }
    while j < m {
        out.push(Edit::Insert);
        j += 1;
    }
    out
}

fn patience_diff(old: &[String], new: &[String]) -> Vec<Edit> {
    use std::collections::HashMap;

    let mut old_pos: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut new_pos: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, line) in old.iter().enumerate() {
        old_pos.entry(line.as_str()).or_default().push(i);
    }
    for (j, line) in new.iter().enumerate() {
        new_pos.entry(line.as_str()).or_default().push(j);
    }

    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for (i, line) in old.iter().enumerate() {
        if old_pos.get(line.as_str()).map(Vec::len) == Some(1)
            && new_pos.get(line.as_str()).map(Vec::len) == Some(1)
        {
            pairs.push((i, new_pos[line.as_str()][0]));
        }
    }
    pairs.sort_unstable_by_key(|p| p.0);

    let anchors = lis_pairs(&pairs);
    if anchors.is_empty() {
        let cells = old.len().saturating_mul(new.len());
        if cells <= LCS_CELL_BUDGET.saturating_mul(4) && old.len() <= 8_000 && new.len() <= 8_000 {
            return lcs_diff(old, new);
        }
        let mut out = vec![Edit::Delete; old.len()];
        out.extend(std::iter::repeat_n(Edit::Insert, new.len()));
        return out;
    }

    let mut out = Vec::new();
    let mut i = 0usize;
    let mut j = 0usize;
    for (ai, aj) in anchors {
        out.extend(diff_middle(&old[i..ai], &new[j..aj]));
        out.push(Edit::Equal);
        i = ai + 1;
        j = aj + 1;
    }
    out.extend(diff_middle(&old[i..], &new[j..]));
    out
}

fn lis_pairs(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    if pairs.is_empty() {
        return Vec::new();
    }
    let n = pairs.len();
    let mut pred = vec![None; n];
    let mut tails: Vec<usize> = Vec::new();
    for i in 0..n {
        let key = pairs[i].1;
        let mut lo = 0usize;
        let mut hi = tails.len();
        while lo < hi {
            let mid = (lo + hi) / 2;
            if pairs[tails[mid]].1 < key {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo > 0 {
            pred[i] = Some(tails[lo - 1]);
        }
        if lo == tails.len() {
            tails.push(i);
        } else {
            tails[lo] = i;
        }
    }
    let mut idx = *tails.last().unwrap();
    let mut out = Vec::new();
    loop {
        out.push(pairs[idx]);
        match pred[idx] {
            Some(p) => idx = p,
            None => break,
        }
    }
    out.reverse();
    out
}

pub fn align_rows(old: &[String], new: &[String], edits: &[Edit]) -> (Vec<AlignRow>, DiffStats) {
    let mut rows = Vec::new();
    let mut stats = DiffStats::default();
    let mut oi = 0usize;
    let mut ni = 0usize;
    let mut k = 0usize;
    while k < edits.len() {
        match edits[k] {
            Edit::Equal => {
                rows.push(AlignRow {
                    kind: AlignKind::Equal,
                    left_no: Some(oi + 1),
                    right_no: Some(ni + 1),
                    left: Some(old[oi].clone()),
                    right: Some(new[ni].clone()),
                    intra_left: Vec::new(),
                    intra_right: Vec::new(),
                    hunk: None,
                });
                oi += 1;
                ni += 1;
                k += 1;
            }
            Edit::Delete | Edit::Insert => {
                let start = rows.len();
                let mut dels = Vec::new();
                let mut ins = Vec::new();
                while k < edits.len() && edits[k] != Edit::Equal {
                    match edits[k] {
                        Edit::Delete => {
                            dels.push(oi);
                            oi += 1;
                        }
                        Edit::Insert => {
                            ins.push(ni);
                            ni += 1;
                        }
                        Edit::Equal => break,
                    }
                    k += 1;
                }
                let paired = dels.len().min(ins.len());
                for p in 0..paired {
                    let (il, ir) = intra_line_spans(&old[dels[p]], &new[ins[p]]);
                    rows.push(AlignRow {
                        kind: AlignKind::Replace,
                        left_no: Some(dels[p] + 1),
                        right_no: Some(ins[p] + 1),
                        left: Some(old[dels[p]].clone()),
                        right: Some(new[ins[p]].clone()),
                        intra_left: il,
                        intra_right: ir,
                        hunk: None,
                    });
                    stats.replaced += 1;
                }
                for &d in dels.iter().skip(paired) {
                    rows.push(AlignRow {
                        kind: AlignKind::Delete,
                        left_no: Some(d + 1),
                        right_no: None,
                        left: Some(old[d].clone()),
                        right: None,
                        intra_left: Vec::new(),
                        intra_right: Vec::new(),
                        hunk: None,
                    });
                    stats.deleted += 1;
                }
                for &ins_i in ins.iter().skip(paired) {
                    rows.push(AlignRow {
                        kind: AlignKind::Insert,
                        left_no: None,
                        right_no: Some(ins_i + 1),
                        left: None,
                        right: Some(new[ins_i].clone()),
                        intra_left: Vec::new(),
                        intra_right: Vec::new(),
                        hunk: None,
                    });
                    stats.added += 1;
                }
                let _ = start;
            }
        }
    }

    let mut hunk = None;
    let mut in_hunk = false;
    for row in &mut rows {
        if row.kind == AlignKind::Equal {
            in_hunk = false;
            row.hunk = None;
        } else {
            if !in_hunk {
                let next = hunk.map(|h| h + 1).unwrap_or(0);
                hunk = Some(next);
                stats.hunks += 1;
                in_hunk = true;
            }
            row.hunk = hunk;
        }
    }
    (rows, stats)
}

pub fn intra_line_spans(old: &str, new: &str) -> (Vec<IntraSpan>, Vec<IntraSpan>) {
    let old_chars: Vec<char> = old.chars().collect();
    let new_chars: Vec<char> = new.chars().collect();
    if old_chars.len() > MAX_INTRA_LINE_CHARS || new_chars.len() > MAX_INTRA_LINE_CHARS {
        return (
            vec![IntraSpan {
                start: 0,
                end: old_chars.len(),
                changed: true,
            }],
            vec![IntraSpan {
                start: 0,
                end: new_chars.len(),
                changed: true,
            }],
        );
    }
    let edits = lcs_diff(&old_chars, &new_chars);
    (
        spans_from_edits(&edits, true),
        spans_from_edits(&edits, false),
    )
}

fn spans_from_edits(edits: &[Edit], left: bool) -> Vec<IntraSpan> {
    let mut spans = Vec::new();
    let mut pos = 0usize;
    let mut i = 0usize;
    while i < edits.len() {
        match edits[i] {
            Edit::Equal => {
                let start = pos;
                while i < edits.len() && edits[i] == Edit::Equal {
                    pos += 1;
                    i += 1;
                }
                spans.push(IntraSpan {
                    start,
                    end: pos,
                    changed: false,
                });
            }
            Edit::Delete if left => {
                let start = pos;
                while i < edits.len() && edits[i] == Edit::Delete {
                    pos += 1;
                    i += 1;
                }
                spans.push(IntraSpan {
                    start,
                    end: pos,
                    changed: true,
                });
            }
            Edit::Insert if !left => {
                let start = pos;
                while i < edits.len() && edits[i] == Edit::Insert {
                    pos += 1;
                    i += 1;
                }
                spans.push(IntraSpan {
                    start,
                    end: pos,
                    changed: true,
                });
            }
            Edit::Delete => {
                while i < edits.len() && edits[i] == Edit::Delete {
                    i += 1;
                }
            }
            Edit::Insert => {
                while i < edits.len() && edits[i] == Edit::Insert {
                    i += 1;
                }
            }
        }
    }
    spans
}

pub fn compute_alignment(old_text: &str, new_text: &str) -> (Vec<AlignRow>, DiffStats) {
    let old = split_lines(old_text);
    let new = split_lines(new_text);
    let edits = diff_lines(&old, &new);
    align_rows(&old, &new, &edits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_is_all_equal() {
        let a = split_lines("a\nb\nc\n");
        let edits = diff_lines(&a, &a);
        assert!(edits.iter().all(|e| *e == Edit::Equal));
        assert_eq!(edits.len(), 3);
    }

    #[test]
    fn detects_insert_delete_replace() {
        let old = split_lines("a\nb\nc\n");
        let new = split_lines("a\nx\nc\nd\n");
        let (rows, stats) = compute_alignment("a\nb\nc\n", "a\nx\nc\nd\n");
        assert_eq!(stats.replaced, 1);
        assert_eq!(stats.added, 1);
        assert_eq!(stats.hunks, 2);
        assert!(rows.iter().any(|r| r.kind == AlignKind::Replace));
        let _ = (old, new);
    }

    #[test]
    fn intra_line_marks_changed_chars() {
        let (l, r) = intra_line_spans("hello world", "hello rust");
        assert!(l.iter().any(|s| s.changed));
        assert!(r.iter().any(|s| s.changed));
        assert!(l.iter().any(|s| !s.changed));
    }
}
