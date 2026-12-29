use std::path::Path;
use std::sync::OnceLock;

use ratatui::style::{Color, Modifier, Style};
use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, Theme as SyntectTheme, ThemeSet};
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;

struct HighlighterAssets {
    syntax_set: SyntaxSet,
    theme_set: ThemeSet,
}

static ASSETS: OnceLock<HighlighterAssets> = OnceLock::new();

fn assets() -> &'static HighlighterAssets {
    ASSETS.get_or_init(|| HighlighterAssets {
        syntax_set: SyntaxSet::load_defaults_newlines(),
        theme_set: ThemeSet::load_defaults(),
    })
}

fn select_syntect_theme(is_light: bool) -> Option<&'static SyntectTheme> {
    let ts = &assets().theme_set;
    if is_light {
        ts.themes
            .get("InspiredGitHub")
            .or_else(|| ts.themes.get("Solarized (light)"))
            .or_else(|| ts.themes.values().next())
    } else {
        ts.themes
            .get("base16-ocean.dark")
            .or_else(|| ts.themes.get("Solarized (dark)"))
            .or_else(|| ts.themes.values().next())
    }
}

/// Normalize common Markdown fence language aliases to tokens syntect recognizes.
fn normalize_lang(lang: &str) -> &str {
    let token = lang
        .split(|c: char| c.is_whitespace() || c == ',' || c == '{')
        .next()
        .unwrap_or("")
        .trim();
    match token.to_ascii_lowercase().as_str() {
        "rs" | "rust" => "rs",
        "ts" | "tsx" | "typescript" => "js", // syntect default set has JS; maps cleanly
        "js" | "jsx" | "mjs" | "cjs" | "javascript" => "js",
        "py" | "python" | "python3" => "py",
        "sh" | "bash" | "zsh" | "fish" | "shell" => "sh",
        "yml" | "yaml" => "yaml",
        "json" | "jsonc" | "jsonl" | "ndjson" => "json",
        "toml" => "toml",
        "sql" | "postgres" | "postgresql" | "sqlite" => "sql",
        "md" | "markdown" => "md",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" => "cpp",
        "go" | "golang" => "go",
        "html" | "htm" => "html",
        "css" | "scss" => "css",
        "xml" | "svg" => "xml",
        "diff" | "patch" => "diff",
        "dockerfile" | "docker" => "Dockerfile",
        "makefile" | "make" => "Makefile",
        "java" => "java",
        "kt" | "kts" => "java",
        "cs" => "cs",
        "rb" | "ruby" => "rb",
        "php" => "php",
        "lua" => "lua",
        "hs" | "haskell" => "hs",
        "r" => "r",
        "tex" | "latex" => "tex",
        "ini" | "conf" | "cfg" | "env" => "ini",
        _ => token,
    }
}

/// Detect the syntax highlighting token and short display badge from a file path or shebang line.
pub fn detect_code_language(path: Option<&Path>, content: &str) -> (String, String) {
    if let Some(p) = path {
        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
            match name.to_ascii_lowercase().as_str() {
                "makefile" | "gnumakefile" => return ("Makefile".into(), "MAKE".into()),
                "dockerfile" => return ("Dockerfile".into(), "DOCKER".into()),
                "cmakelists.txt" => return ("cmake".into(), "CMAKE".into()),
                ".bashrc" | ".zshrc" | ".profile" => return ("sh".into(), "SHELL".into()),
                _ => {}
            }
        }
        if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
            let low = ext.to_ascii_lowercase();
            let badge = match low.as_str() {
                "rs" => "RUST",
                "py" | "pyi" => "PYTHON",
                "ts" | "tsx" => "TS",
                "js" | "jsx" | "mjs" | "cjs" => "JS",
                "go" => "GO",
                "c" | "h" => "C",
                "cpp" | "cc" | "cxx" | "hpp" => "C++",
                "java" => "JAVA",
                "kt" | "kts" => "KOTLIN",
                "cs" => "C#",
                "rb" => "RUBY",
                "php" => "PHP",
                "lua" => "LUA",
                "sh" | "bash" | "zsh" => "SHELL",
                "fish" => "FISH",
                "sql" => "SQL",
                "html" | "htm" => "HTML",
                "css" | "scss" => "CSS",
                "xml" | "svg" => "XML",
                "diff" | "patch" => "DIFF",
                "ini" | "conf" | "cfg" | "env" => "CONF",
                "md" | "markdown" => "MD",
                "json" | "jsonc" => "JSON",
                "yaml" | "yml" => "YAML",
                "toml" => "TOML",
                "log" => "LOG",
                "txt" => "TEXT",
                _ => {
                    // Check if syntect recognizes this extension natively
                    let assets = assets();
                    if assets.syntax_set.find_syntax_by_extension(&low).is_some() {
                        return (low.clone(), low.to_ascii_uppercase());
                    }
                    "TEXT"
                }
            };
            return (low, badge.to_string());
        }
    }

    // Fallback: inspect shebang line (e.g. `#!/usr/bin/env python3`, `#!/bin/bash`, `#!/usr/bin/env fish`)
    if let Some(first_line) = content.lines().next()
        && first_line.starts_with("#!")
    {
        let low = first_line.to_ascii_lowercase();
        if low.contains("python") {
            return ("py".into(), "PYTHON".into());
        }
        if low.contains("fish") {
            return ("sh".into(), "FISH".into());
        }
        if low.contains("bash") || low.contains("zsh") || low.contains("/sh") {
            return ("sh".into(), "SHELL".into());
        }
        if low.contains("node") || low.contains("deno") || low.contains("bun") {
            return ("js".into(), "JS".into());
        }
        if low.contains("ruby") {
            return ("rb".into(), "RUBY".into());
        }
    }

    ("txt".into(), "TEXT".into())
}

/// Highlight code into styled spans per line (preserving empty lines cleanly).
pub fn highlight_code(
    code: &str,
    lang: &str,
    is_light: bool,
    bg_override: Color,
) -> Vec<Vec<(Style, String)>> {
    let assets = assets();
    let norm = normalize_lang(lang);
    let syntax = assets
        .syntax_set
        .find_syntax_by_token(norm)
        .or_else(|| assets.syntax_set.find_syntax_by_name(norm))
        .or_else(|| assets.syntax_set.find_syntax_by_extension(norm))
        .unwrap_or_else(|| assets.syntax_set.find_syntax_plain_text());

    let Some(syntect_theme) = select_syntect_theme(is_light) else {
        return code
            .lines()
            .map(|l| vec![(Style::default().bg(bg_override), l.to_string())])
            .collect();
    };
    let mut highlighter = HighlightLines::new(syntax, syntect_theme);

    let mut out = Vec::new();
    for line in LinesWithEndings::from(code) {
        let mut styled_line = Vec::new();
        match highlighter.highlight_line(line, &assets.syntax_set) {
            Ok(ranges) => {
                for (st, segment) in ranges {
                    let clean = segment.trim_end_matches(['\r', '\n']);
                    if clean.is_empty() {
                        continue;
                    }
                    let expanded = if clean.contains('\t') {
                        clean.replace('\t', "    ")
                    } else {
                        clean.to_string()
                    };
                    let mut style = Style::default()
                        .fg(Color::Rgb(
                            st.foreground.r,
                            st.foreground.g,
                            st.foreground.b,
                        ))
                        .bg(bg_override);
                    if st.font_style.contains(FontStyle::BOLD) {
                        style = style.add_modifier(Modifier::BOLD);
                    }
                    if st.font_style.contains(FontStyle::ITALIC) {
                        style = style.add_modifier(Modifier::ITALIC);
                    }
                    if st.font_style.contains(FontStyle::UNDERLINE) {
                        style = style.add_modifier(Modifier::UNDERLINED);
                    }
                    styled_line.push((style, expanded));
                }
            }
            Err(_) => {
                let clean = line.trim_end_matches(['\r', '\n']);
                if !clean.is_empty() {
                    styled_line.push((Style::default().bg(bg_override), clean.to_string()));
                }
            }
        }
        out.push(styled_line);
    }

    if out.is_empty() {
        out.push(Vec::new());
    }
    out
}
