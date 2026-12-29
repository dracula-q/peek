//! Fuzzy subsequence matching and ranking for the file finder.

use super::limits::MAX_FUZZY_RESULTS;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyHit {
    pub index: usize,
    pub score: i32,
}

/// Case-insensitive subsequence match. Empty query matches everything.
pub fn fuzzy_match(query: &str, candidate: &str) -> bool {
    fuzzy_score(query, candidate).is_some()
}

/// Higher score is better. `None` means no match.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q: Vec<char> = query.trim().chars().flat_map(char::to_lowercase).collect();
    if q.is_empty() {
        return Some(0);
    }
    let chars: Vec<char> = candidate.chars().collect();
    let lower: Vec<char> = chars.iter().copied().flat_map(char::to_lowercase).collect();
    if lower.len() != chars.len() {
        // Rare non-1:1 lowercase mapping: fall back to substring / greedy scan on the original lowercased string.
        return fuzzy_score_simple(query, candidate);
    }

    let mut qi = 0usize;
    let mut score = 0i32;
    let mut last: Option<usize> = None;
    let mut first_hit: Option<usize> = None;

    for (i, &lc) in lower.iter().enumerate() {
        if qi >= q.len() {
            break;
        }
        if lc != q[qi] {
            continue;
        }
        if first_hit.is_none() {
            first_hit = Some(i);
        }
        score += 8;
        if let Some(prev) = last {
            if i == prev + 1 {
                score += 16;
            } else {
                score -= (i - prev - 1) as i32;
            }
        }
        if i == 0 || is_boundary(chars.get(i.wrapping_sub(1)).copied(), chars[i]) {
            score += 12;
        }
        if chars[i].is_uppercase() && qi > 0 {
            score += 4;
        }
        last = Some(i);
        qi += 1;
    }
    if qi != q.len() {
        return None;
    }
    if let Some(start) = first_hit {
        score -= start as i32;
    }
    // Prefer shorter candidates and filename hits.
    score -= (candidate.len() as i32) / 8;
    if let Some(name) = candidate.rsplit(['/', '\\']).next()
        && fuzzy_score_simple(query, name).is_some()
    {
        score += 20;
    }
    Some(score)
}

fn fuzzy_score_simple(query: &str, candidate: &str) -> Option<i32> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let c = candidate.to_lowercase();
    if let Some(pos) = c.find(&q) {
        return Some(40 - pos as i32 - (c.len() as i32) / 8);
    }
    let mut it = c.chars();
    let mut gaps = 0i32;
    for qc in q.chars() {
        loop {
            match it.next() {
                Some(cc) if cc == qc => break,
                Some(_) => gaps += 1,
                None => return None,
            }
        }
    }
    Some(10 - gaps)
}

fn is_boundary(prev: Option<char>, cur: char) -> bool {
    match prev {
        None => true,
        Some(p) => {
            matches!(p, '/' | '\\' | '_' | '-' | '.' | ' ')
                || (p.is_lowercase() && cur.is_uppercase())
        }
    }
}

/// Rank `items` by fuzzy score against `query`. Empty query keeps original order.
pub fn rank<'a, T, F>(query: &str, items: &'a [T], text: F) -> Vec<FuzzyHit>
where
    F: Fn(&'a T) -> &'a str,
{
    rank_limited(query, items, text, MAX_FUZZY_RESULTS)
}

pub fn rank_limited<'a, T, F>(query: &str, items: &'a [T], text: F, limit: usize) -> Vec<FuzzyHit>
where
    F: Fn(&'a T) -> &'a str,
{
    let q = query.trim();
    if q.is_empty() {
        return items
            .iter()
            .enumerate()
            .take(limit)
            .map(|(index, _)| FuzzyHit { index, score: 0 })
            .collect();
    }
    let mut hits: Vec<FuzzyHit> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            fuzzy_score(q, text(item)).map(|score| FuzzyHit { index, score })
        })
        .collect();
    hits.sort_by(|a, b| b.score.cmp(&a.score).then(a.index.cmp(&b.index)));
    hits.truncate(limit);
    hits
}
