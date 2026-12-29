//! Lightweight Markdown rendering for notebook cells. Does not execute HTML or code.

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

pub fn markdown_to_plain_lines(source: &str) -> Vec<String> {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    let parser = Parser::new_ext(source, options);
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut heading: Option<u8> = None;
    let mut in_code = false;
    let mut list_prefix: Option<String> = None;

    let flush = |lines: &mut Vec<String>, current: &mut String| {
        lines.push(std::mem::take(current));
    };

    for event in parser {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                if !current.is_empty() {
                    flush(&mut lines, &mut current);
                }
                heading = Some(heading_num(level));
            }
            Event::End(TagEnd::Heading(_)) => {
                let level = heading.take().unwrap_or(1);
                let text = current.trim().to_string();
                current.clear();
                lines.push(format!("{} {text}", "#".repeat(level as usize)));
            }
            Event::Start(Tag::Paragraph) => {}
            Event::End(TagEnd::Paragraph) => {
                flush(&mut lines, &mut current);
            }
            Event::Start(Tag::CodeBlock(_)) => {
                if !current.is_empty() {
                    flush(&mut lines, &mut current);
                }
                in_code = true;
                lines.push("```".into());
            }
            Event::End(TagEnd::CodeBlock) => {
                if !current.is_empty() {
                    flush(&mut lines, &mut current);
                }
                in_code = false;
                lines.push("```".into());
            }
            Event::Start(Tag::Item) => {
                if !current.is_empty() {
                    flush(&mut lines, &mut current);
                }
                list_prefix = Some("• ".into());
            }
            Event::End(TagEnd::Item) => {
                let prefix = list_prefix.take().unwrap_or_default();
                let text = current.trim().to_string();
                current.clear();
                lines.push(format!("{prefix}{text}"));
            }
            Event::Start(Tag::BlockQuote(_)) => {
                if !current.is_empty() {
                    flush(&mut lines, &mut current);
                }
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                if !current.is_empty() {
                    let text = current.trim().to_string();
                    current.clear();
                    lines.push(format!("│ {text}"));
                }
            }
            Event::Text(t) | Event::Code(t) => {
                if in_code {
                    for (i, part) in t.split('\n').enumerate() {
                        if i > 0 {
                            flush(&mut lines, &mut current);
                        }
                        current.push_str(part);
                    }
                } else {
                    current.push_str(&t);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if in_code {
                    flush(&mut lines, &mut current);
                } else {
                    current.push(' ');
                }
            }
            Event::Rule => {
                if !current.is_empty() {
                    flush(&mut lines, &mut current);
                }
                lines.push("────────".into());
            }
            Event::TaskListMarker(done) => {
                current.push_str(if done { "[x] " } else { "[ ] " });
            }
            Event::Html(_) | Event::InlineHtml(_) => {
                current.push_str("[html omitted]");
            }
            _ => {}
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn heading_num(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_heading_and_omits_html() {
        let lines = markdown_to_plain_lines("# Title\n\nHello <b>x</b>\n");
        let joined = lines.join("\n");
        assert!(joined.contains("# Title"));
        assert!(joined.contains("Hello"));
        assert!(!joined.contains("<b>"));
    }
}
