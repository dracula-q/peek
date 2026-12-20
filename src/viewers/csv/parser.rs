use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone)]
pub struct CsvData {
    pub delimiter: u8,
    pub has_header: bool,
    pub raw_rows: Vec<Vec<String>>,
    pub num_cols: usize,
    pub col_widths: Vec<usize>,
}

impl CsvData {
    pub fn parse(content: &str, force_tsv: bool, has_header: bool) -> Self {
        let delimiter = if force_tsv {
            b'\t'
        } else {
            detect_delimiter(content)
        };

        let mut reader = csv::ReaderBuilder::new()
            .delimiter(delimiter)
            .has_headers(false)
            .flexible(true)
            .from_reader(content.as_bytes());

        let mut raw_rows: Vec<Vec<String>> = Vec::new();
        let mut num_cols = 0usize;

        for rec in reader.records().flatten() {
            let row: Vec<String> = rec.iter().map(ToString::to_string).collect();
            num_cols = num_cols.max(row.len());
            raw_rows.push(row);
        }

        // Normalize row lengths
        for row in &mut raw_rows {
            if row.len() < num_cols {
                row.resize(num_cols, String::new());
            }
        }

        // Compute display widths sampled from up to first 500 rows for instant startup
        let mut col_widths = vec![4usize; num_cols];
        for row in raw_rows.iter().take(500) {
            for (c, cell) in row.iter().enumerate() {
                let first_line = cell.lines().next().unwrap_or("");
                col_widths[c] = col_widths[c].max(first_line.width().min(36));
            }
        }
        // Account for leading space + sort arrow (" ▲") so header names stay unclipped
        for w in &mut col_widths {
            *w = (*w + 3).clamp(8, 40);
        }

        Self {
            delimiter,
            has_header,
            raw_rows,
            num_cols,
            col_widths,
        }
    }

    pub fn headers(&self) -> Vec<String> {
        if self.has_header
            && let Some(first) = self.raw_rows.first()
        {
            return first.clone();
        }
        (0..self.num_cols).map(|i| format!("col_{}", i + 1)).collect()
    }

    pub fn data_rows(&self) -> &[Vec<String>] {
        if self.has_header && !self.raw_rows.is_empty() {
            &self.raw_rows[1..]
        } else {
            &self.raw_rows[..]
        }
    }

    pub fn delimiter_label(&self) -> &'static str {
        match self.delimiter {
            b',' => "comma",
            b'\t' => "tab",
            b';' => "semicolon",
            b'|' => "pipe",
            _ => "custom",
        }
    }
}

/// Auto-detect delimiter among `,`, `\t`, `;`, `|` by checking consistency and frequency across
/// the first 20 non-empty lines while respecting quoted fields.
pub fn detect_delimiter(content: &str) -> u8 {
    let lines: Vec<&str> = content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(20)
        .collect();
    if lines.is_empty() {
        return b',';
    }

    let candidates = *b",\t;|";
    let mut best = b',';
    let mut best_score = 0i64;

    for &cand in &candidates {
        let counts: Vec<usize> = lines
            .iter()
            .map(|l| count_unquoted_byte(l, cand))
            .collect();
        let total: usize = counts.iter().sum();
        if total == 0 {
            continue;
        }
        let first = counts[0];
        if first == 0 {
            continue;
        }
        let matching_lines = counts.iter().filter(|&&c| c == first).count();
        // High bonus for consistent column counts across all sampled lines
        let consistency = (matching_lines as i64 * 100) / (counts.len() as i64);
        let score = consistency * 10 + (first as i64).min(50) * 5;
        if score > best_score {
            best_score = score;
            best = cand;
        }
    }

    best
}

fn count_unquoted_byte(line: &str, delim: u8) -> usize {
    let mut in_quotes = false;
    let mut count = 0usize;
    for &b in line.as_bytes() {
        if b == b'"' {
            in_quotes = !in_quotes;
        } else if b == delim && !in_quotes {
            count += 1;
        }
    }
    count
}

pub fn is_null_like(s: &str) -> bool {
    let t = s.trim();
    t.is_empty()
        || t.eq_ignore_ascii_case("null")
        || t.eq_ignore_ascii_case("n/a")
        || t.eq_ignore_ascii_case("nan")
        || t.eq_ignore_ascii_case("none")
        || t == "-"
}

/// Parse numeric values including signed/unsigned currency (`$`, `€`, `-$50.25`),
/// percent suffixes (`%`), and thousands separators (`1,234.56`).
pub fn parse_numeric(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(v) = t.parse::<f64>()
        && v.is_finite()
    {
        return Some(v);
    }
    let (neg, rest) = if let Some(r) = t.strip_prefix('-') {
        (true, r.trim_start())
    } else if let Some(r) = t.strip_prefix('+') {
        (false, r.trim_start())
    } else {
        (false, t)
    };
    let stripped = rest
        .trim_start_matches(['$', '€', '£', '¥'])
        .trim_end_matches('%')
        .trim();
    if stripped.is_empty() {
        return None;
    }
    let no_commas = stripped.replace(',', "");
    let val = no_commas.parse::<f64>().ok().filter(|v| v.is_finite())?;
    Some(if neg { -val } else { val })
}

pub fn format_csv_row(row: &[String], delimiter: u8) -> String {
    let mut wtr = csv::WriterBuilder::new()
        .delimiter(delimiter)
        .from_writer(Vec::new());
    let _ = wtr.write_record(row);
    let bytes = wtr.into_inner().unwrap_or_default();
    String::from_utf8_lossy(&bytes)
        .trim_end_matches(['\r', '\n'])
        .to_string()
}
