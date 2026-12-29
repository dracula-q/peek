//! Fold consecutive duplicate log lines.

use super::ring::LogLine;

/// One visible row after optional repeat folding.
#[derive(Debug, Clone)]
pub struct FoldedRow {
    /// Index of the first source line in the filtered slice.
    pub src_index: usize,
    pub count: usize,
    pub line: LogLine,
}

/// Fold consecutive lines that share the same display text.
pub fn fold_repeats(lines: &[LogLine], enabled: bool) -> Vec<FoldedRow> {
    if !enabled {
        return lines
            .iter()
            .enumerate()
            .map(|(src_index, line)| FoldedRow {
                src_index,
                count: 1,
                line: line.clone(),
            })
            .collect();
    }
    let mut out: Vec<FoldedRow> = Vec::new();
    for (src_index, line) in lines.iter().enumerate() {
        if let Some(last) = out.last_mut()
            && last.line.parsed.display == line.parsed.display
        {
            last.count = last.count.saturating_add(1);
            continue;
        }
        out.push(FoldedRow {
            src_index,
            count: 1,
            line: line.clone(),
        });
    }
    out
}
