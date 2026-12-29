use regex::Regex;

use super::parser::parse_numeric;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareOp {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
    Contains,
    NotContains,
}

#[derive(Debug, Clone)]
pub enum RowFilter {
    All,
    Substring(String),
    Regex(Regex),
    ColumnExpr {
        col_idx: usize,
        op: CompareOp,
        rhs_raw: String,
        rhs_num: Option<f64>,
        rhs_regex: Option<Regex>,
    },
    And(Vec<RowFilter>),
}

impl RowFilter {
    /// Parse a user filter query against column headers.
    /// Supports:
    /// - empty -> All
    /// - `/regex/` -> Regex across row
    /// - `col > 500`, `status == active`, `name ~ foo`, `score >= 90`
    /// - compound `expr1 && expr2`
    /// - plain substring across any cell
    pub fn parse(query: &str, headers: &[String]) -> Result<Self, String> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(RowFilter::All);
        }

        if q.contains("&&") {
            let mut parts = Vec::new();
            for part in q.split("&&") {
                let sub = Self::parse_single(part.trim(), headers)?;
                if !matches!(sub, RowFilter::All) {
                    parts.push(sub);
                }
            }
            return Ok(match parts.len() {
                0 => RowFilter::All,
                1 => parts.into_iter().next().unwrap_or(RowFilter::All),
                _ => RowFilter::And(parts),
            });
        }

        Self::parse_single(q, headers)
    }

    fn parse_single(q: &str, headers: &[String]) -> Result<Self, String> {
        if q.is_empty() {
            return Ok(RowFilter::All);
        }

        // `/regex/` syntax
        if q.len() >= 2 && q.starts_with('/') && q.ends_with('/') {
            let pat = &q[1..q.len() - 1];
            let re =
                Regex::new(&format!("(?i){pat}")).map_err(|e| format!("Invalid regex: {e}"))?;
            return Ok(RowFilter::Regex(re));
        }

        // Column expression: try operators in longest-first order
        let ops: [(&str, CompareOp); 9] = [
            (">=", CompareOp::Ge),
            ("<=", CompareOp::Le),
            ("==", CompareOp::Eq),
            ("!=", CompareOp::Ne),
            ("!~", CompareOp::NotContains),
            (">", CompareOp::Gt),
            ("<", CompareOp::Lt),
            ("=", CompareOp::Eq),
            ("~", CompareOp::Contains),
        ];

        for (sym, op) in ops {
            if let Some(pos) = q.find(sym) {
                let lhs = q[..pos].trim();
                let rhs = q[pos + sym.len()..].trim();
                if !lhs.is_empty()
                    && !rhs.is_empty()
                    && let Some(col_idx) = resolve_column(lhs, headers)
                {
                    let rhs_clean = unquote(rhs);
                    let rhs_num = parse_numeric(&rhs_clean);
                    let rhs_regex = if matches!(op, CompareOp::Contains | CompareOp::NotContains) {
                        Regex::new(&format!("(?i){}", rhs_clean)).ok()
                    } else {
                        None
                    };
                    return Ok(RowFilter::ColumnExpr {
                        col_idx,
                        op,
                        rhs_raw: rhs_clean,
                        rhs_num,
                        rhs_regex,
                    });
                }
            }
        }

        Ok(RowFilter::Substring(q.to_lowercase()))
    }

    pub fn matches(&self, row: &[String]) -> bool {
        match self {
            RowFilter::All => true,
            RowFilter::Substring(needle) => {
                row.iter().any(|cell| cell.to_lowercase().contains(needle))
            }
            RowFilter::Regex(re) => row.iter().any(|cell| re.is_match(cell)),
            RowFilter::ColumnExpr {
                col_idx,
                op,
                rhs_raw,
                rhs_num,
                rhs_regex,
            } => {
                let val = row.get(*col_idx).map(String::as_str).unwrap_or("").trim();
                match op {
                    CompareOp::Eq => {
                        if let (Some(a), Some(b)) = (parse_numeric(val), *rhs_num) {
                            (a - b).abs() < 1e-9
                        } else {
                            val.eq_ignore_ascii_case(rhs_raw)
                        }
                    }
                    CompareOp::Ne => {
                        if let (Some(a), Some(b)) = (parse_numeric(val), *rhs_num) {
                            (a - b).abs() >= 1e-9
                        } else {
                            !val.eq_ignore_ascii_case(rhs_raw)
                        }
                    }
                    CompareOp::Gt => {
                        compare_ordered(val, rhs_raw, *rhs_num).is_some_and(|ord| ord.is_gt())
                    }
                    CompareOp::Ge => {
                        compare_ordered(val, rhs_raw, *rhs_num).is_some_and(|ord| ord.is_ge())
                    }
                    CompareOp::Lt => {
                        compare_ordered(val, rhs_raw, *rhs_num).is_some_and(|ord| ord.is_lt())
                    }
                    CompareOp::Le => {
                        compare_ordered(val, rhs_raw, *rhs_num).is_some_and(|ord| ord.is_le())
                    }
                    CompareOp::Contains => {
                        if let Some(re) = rhs_regex {
                            re.is_match(val)
                        } else {
                            val.to_lowercase().contains(&rhs_raw.to_lowercase())
                        }
                    }
                    CompareOp::NotContains => {
                        if let Some(re) = rhs_regex {
                            !re.is_match(val)
                        } else {
                            !val.to_lowercase().contains(&rhs_raw.to_lowercase())
                        }
                    }
                }
            }
            RowFilter::And(subs) => subs.iter().all(|f| f.matches(row)),
        }
    }
}

fn resolve_column(name: &str, headers: &[String]) -> Option<usize> {
    // Exact case-insensitive match first
    if let Some(idx) = headers.iter().position(|h| h.eq_ignore_ascii_case(name)) {
        return Some(idx);
    }
    // 1-based column shorthand like `#2` or `c2`
    if let Some(rest) = name.strip_prefix('#').or_else(|| name.strip_prefix('$'))
        && let Ok(n) = rest.parse::<usize>()
        && n >= 1
        && n <= headers.len()
    {
        return Some(n - 1);
    }
    None
}

fn unquote(s: &str) -> String {
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

fn compare_ordered(lhs: &str, rhs_raw: &str, rhs_num: Option<f64>) -> Option<std::cmp::Ordering> {
    if let (Some(a), Some(b)) = (parse_numeric(lhs), rhs_num) {
        return a.partial_cmp(&b);
    }
    if lhs.is_empty() {
        return None;
    }
    Some(lhs.to_lowercase().cmp(&rhs_raw.to_lowercase()))
}
