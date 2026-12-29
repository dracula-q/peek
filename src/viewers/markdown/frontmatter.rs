/// YAML frontmatter extracted from a leading `---` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frontmatter {
    pub raw: String,
    pub body_start: usize,
}

/// Split a leading YAML frontmatter block. Returns `(frontmatter, body, body_offset)`.
/// Documents that do not start with `---` are returned unchanged.
pub fn split_frontmatter(input: &str) -> (Option<Frontmatter>, &str, usize) {
    let bytes = input.as_bytes();
    if !(bytes.starts_with(b"---\n") || bytes.starts_with(b"---\r\n") || input == "---") {
        return (None, input, 0);
    }

    let after_open = if bytes.starts_with(b"---\r\n") { 5 } else { 4 };
    if after_open > input.len() {
        return (None, input, 0);
    }
    let rest = &input[after_open..];
    let mut search_from = 0usize;
    while search_from <= rest.len() {
        let slice = &rest[search_from..];
        let line_end = slice.find('\n').map(|i| i + 1).unwrap_or(slice.len());
        let line = &slice[..line_end];
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed == "---" || trimmed == "..." {
            let close_at = after_open + search_from;
            let raw = input[after_open..close_at]
                .trim_end_matches(['\r', '\n'])
                .to_string();
            let mut body_start = close_at + trimmed.len();
            if input[body_start..].starts_with("\r\n") {
                body_start += 2;
            } else if input[body_start..].starts_with('\n') {
                body_start += 1;
            }
            let body = &input[body_start..];
            return (Some(Frontmatter { raw, body_start }), body, body_start);
        }
        if line_end == 0 {
            break;
        }
        search_from += line_end;
        if search_from >= rest.len() {
            break;
        }
    }
    (None, input, 0)
}

pub fn frontmatter_preview_lines(raw: &str, max_lines: usize) -> Vec<String> {
    raw.lines()
        .take(max_lines)
        .map(ToString::to_string)
        .collect()
}
