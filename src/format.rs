use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    Markdown,
    Csv,
    Tsv,
    Json,
    Jsonl,
    Yaml,
    Toml,
    Image,
    Text,
}

impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Format::Markdown => "MD",
            Format::Csv => "CSV",
            Format::Tsv => "TSV",
            Format::Json => "JSON",
            Format::Jsonl => "JSONL",
            Format::Yaml => "YAML",
            Format::Toml => "TOML",
            Format::Image => "IMG",
            Format::Text => "TEXT",
        }
    }

    pub fn syntax_extension(self) -> &'static str {
        match self {
            Format::Markdown => "md",
            Format::Csv => "csv",
            Format::Tsv => "tsv",
            Format::Json | Format::Jsonl => "json",
            Format::Yaml => "yaml",
            Format::Toml => "toml",
            Format::Image => "img",
            Format::Text => "txt",
        }
    }

    /// Detect whether a file path or leading bytes represent a supported image format.
    pub fn is_image_path(path: &Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff"
                )
            })
    }

    /// Sniff common image magic bytes so binary image files or piped image streams are detected.
    pub fn is_image_bytes(bytes: &[u8]) -> bool {
        // PNG
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return true;
        }
        // JPEG
        if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return true;
        }
        // GIF
        if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            return true;
        }
        // WEBP
        if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            return true;
        }
        // BMP
        if bytes.starts_with(b"BM") && bytes.len() >= 26 {
            return true;
        }
        // TIFF
        if bytes.starts_with(b"II*\x00") || bytes.starts_with(b"MM\x00*") {
            return true;
        }
        false
    }

    pub fn detect(path: Option<&Path>, content: &str) -> Self {
        if let Some(p) = path {
            if Self::is_image_path(p) {
                return Format::Image;
            }
            if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                match ext.to_ascii_lowercase().as_str() {
                    "md" | "markdown" | "mdown" | "mkd" | "mdx" => return Format::Markdown,
                    "csv" => return Format::Csv,
                    "tsv" | "tab" => return Format::Tsv,
                    "json" | "jsonc" => return Format::Json,
                    "jsonl" | "ndjson" => return Format::Jsonl,
                    "yaml" | "yml" => return Format::Yaml,
                    "toml" => return Format::Toml,
                    // Recognized source code & plain text extensions go directly to syntax-highlighted TextViewer
                    "txt" | "log" | "rs" | "py" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs"
                    | "go" | "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" | "java" | "kt" | "cs"
                    | "rb" | "php" | "lua" | "sh" | "bash" | "zsh" | "fish" | "sql" | "html"
                    | "htm" | "css" | "scss" | "xml" | "svg" | "diff" | "patch" | "ini"
                    | "conf" | "cfg" | "env" | "zig" | "nix" | "hs" | "ex" | "exs" | "vim"
                    | "dockerfile" | "makefile" => return Format::Text,
                    _ => {}
                }
            }
            if let Some(name) = p.file_name().and_then(|n| n.to_str())
                && matches!(
                    name.to_ascii_lowercase().as_str(),
                    "makefile" | "dockerfile" | "justfile" | "cmakelists.txt" | ".bashrc"
                        | ".zshrc" | ".gitignore"
                )
            {
                return Format::Text;
            }
        }
        Self::sniff(content)
    }

    /// Sniff document format from text content when extension is absent or unrecognized.
    pub fn sniff(content: &str) -> Self {
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return Format::Text;
        }

        // 1. JSON: single valid JSON value (object or array)
        if (trimmed.starts_with('{') || trimmed.starts_with('['))
            && serde_json::from_str::<serde_json::Value>(trimmed).is_ok()
        {
            return Format::Json;
        }

        // 2. JSONL / NDJSON: >= 2 non-empty lines, each valid JSON object/array
        let non_empty_lines: Vec<&str> = trimmed
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .take(10)
            .collect();
        if non_empty_lines.len() >= 2
            && non_empty_lines.iter().all(|l| {
                (l.starts_with('{') || l.starts_with('['))
                    && serde_json::from_str::<serde_json::Value>(l).is_ok()
            })
        {
            return Format::Jsonl;
        }

        // 3. Markdown heuristics: headings, fenced code blocks, callouts, links, task lists
        let mut md_score = 0usize;
        for line in trimmed.lines().take(40) {
            let l = line.trim_start();
            if l.starts_with("# ")
                || l.starts_with("## ")
                || l.starts_with("### ")
                || l.starts_with("```")
                || l.starts_with("- [ ] ")
                || l.starts_with("- [x] ")
                || l.starts_with("- [X] ")
                || l.starts_with("> [!")
            {
                md_score += 3;
            } else if l.contains("](") {
                md_score += 2;
            }
        }
        if md_score >= 3 {
            return Format::Markdown;
        }

        // 4. TOML heuristics: [section] headers + key = value, valid TOML parse
        let has_toml_markers = trimmed.lines().take(30).any(|l| {
            let l = l.trim();
            (l.starts_with('[') && l.ends_with(']') && !l.starts_with("[[["))
                || (l.contains(" = ") && !l.starts_with('#'))
        });
        if has_toml_markers && toml::from_str::<toml::Value>(trimmed).is_ok() {
            return Format::Toml;
        }

        // 5. TSV / CSV heuristics: consistent column counts across first few lines
        if non_empty_lines.len() >= 2 {
            let tab_counts: Vec<usize> = non_empty_lines
                .iter()
                .map(|l| l.matches('\t').count())
                .collect();
            if tab_counts[0] >= 1 && tab_counts.iter().all(|&c| c == tab_counts[0]) {
                return Format::Tsv;
            }

            let comma_counts: Vec<usize> = non_empty_lines
                .iter()
                .map(|l| count_unquoted(l, ','))
                .collect();
            if comma_counts[0] >= 1 && comma_counts.iter().all(|&c| c == comma_counts[0]) {
                return Format::Csv;
            }

            let semi_counts: Vec<usize> = non_empty_lines
                .iter()
                .map(|l| count_unquoted(l, ';'))
                .collect();
            if semi_counts[0] >= 1 && semi_counts.iter().all(|&c| c == semi_counts[0]) {
                return Format::Csv;
            }
        }

        // 6. YAML heuristics: `key: value` lines or `---` doc marker, parses as YAML mapping/sequence
        let has_yaml_markers = trimmed.starts_with("---")
            || trimmed.lines().take(25).any(|l| {
                let l = l.trim();
                !l.starts_with('#')
                    && l.contains(": ")
                    && !l.starts_with("http://")
                    && !l.starts_with("https://")
            });
        if has_yaml_markers
            && let Ok(val) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(trimmed)
            && matches!(
                val,
                serde_yaml_ng::Value::Mapping(_) | serde_yaml_ng::Value::Sequence(_)
            )
        {
            return Format::Yaml;
        }

        Format::Text
    }
}

fn count_unquoted(line: &str, delim: char) -> usize {
    let mut in_quotes = false;
    let mut count = 0usize;
    for ch in line.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == delim && !in_quotes {
            count += 1;
        }
    }
    count
}
