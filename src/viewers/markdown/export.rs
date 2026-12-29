use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::checkbox::safe_write_if_unchanged;
use super::links::find_bin;
use super::parser::{InlineSpan, ListMarker, MdBlock, ParsedMarkdown};
use super::safety::{
    EXPORT_TIMEOUT, MAX_EXPORT_BYTES, is_safe_href, refuse_symlink_write_target,
    run_command_timeout, write_private_file,
};

pub fn export_html_document(doc: &ParsedMarkdown, title: &str) -> String {
    let mut body = String::new();
    if let Some(fm) = &doc.frontmatter {
        body.push_str("<details class=\"frontmatter\"><summary>YAML frontmatter</summary><pre>");
        body.push_str(&escape_html(&fm.raw));
        body.push_str("</pre></details>\n");
    }
    for block in &doc.blocks {
        render_block_html(block, doc, &mut body);
    }
    if !doc.footnotes.is_empty() {
        body.push_str("<section class=\"footnotes\"><hr/>\n");
        for note in &doc.footnotes {
            body.push_str(&format!(
                "<p id=\"fn-{}\"><sup>{}</sup> {}</p>\n",
                escape_html(&note.label),
                escape_html(&note.label),
                escape_html(&note.text)
            ));
        }
        body.push_str("</section>\n");
    }
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\"/>\n<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\"/>\n<meta name=\"referrer\" content=\"no-referrer\"/>\n<title>{}</title>\n<style>\nbody{{font-family:sans-serif;max-width:52rem;margin:2rem auto;line-height:1.5;}}\npre{{background:#f4f4f4;padding:0.75rem;overflow:auto;}}\ncode{{font-family:monospace;}}\ntable{{border-collapse:collapse;}}\nth,td{{border:1px solid #ccc;padding:0.3rem 0.5rem;}}\nblockquote{{border-left:3px solid #888;margin-left:0;padding-left:0.8rem;color:#444;}}\n.task{{list-style:none;}}\n</style>\n</head>\n<body>\n{}\n</body>\n</html>\n",
        escape_html(title),
        body
    )
}

fn render_block_html(block: &MdBlock, doc: &ParsedMarkdown, out: &mut String) {
    match block {
        MdBlock::Heading {
            level,
            spans,
            toc_idx,
        } => {
            let slug = doc
                .toc
                .get(*toc_idx)
                .map(|t| t.slug.as_str())
                .unwrap_or("section");
            out.push_str(&format!(
                "<h{level} id=\"{}\">{}</h{level}>\n",
                escape_html(slug),
                spans_html(spans)
            ));
        }
        MdBlock::Paragraph { spans } => {
            out.push_str("<p>");
            out.push_str(&spans_html(spans));
            out.push_str("</p>\n");
        }
        MdBlock::ListItem {
            depth,
            marker,
            spans,
            ..
        } => {
            let indent = "  ".repeat(*depth);
            let bullet = match marker {
                ListMarker::Bullet => "•".to_string(),
                ListMarker::Ordered(n) => format!("{n}."),
                ListMarker::Task(true) => "☑".to_string(),
                ListMarker::Task(false) => "☐".to_string(),
            };
            out.push_str(&format!(
                "<p class=\"li\">{indent}{bullet} {}</p>\n",
                spans_html(spans)
            ));
        }
        MdBlock::BlockQuote { paragraphs, .. } => {
            out.push_str("<blockquote>\n");
            for para in paragraphs {
                out.push_str("<p>");
                out.push_str(&spans_html(para));
                out.push_str("</p>\n");
            }
            out.push_str("</blockquote>\n");
        }
        MdBlock::Table { headers, rows, .. } => {
            out.push_str("<table>\n");
            if !headers.is_empty() {
                out.push_str("<tr>");
                for cell in headers {
                    out.push_str("<th>");
                    out.push_str(&spans_html(cell));
                    out.push_str("</th>");
                }
                out.push_str("</tr>\n");
            }
            for row in rows {
                out.push_str("<tr>");
                for cell in row {
                    out.push_str("<td>");
                    out.push_str(&spans_html(cell));
                    out.push_str("</td>");
                }
                out.push_str("</tr>\n");
            }
            out.push_str("</table>\n");
        }
        MdBlock::CodeBlock { block_idx } => {
            if let Some(cb) = doc.code_blocks.get(*block_idx) {
                out.push_str(&format!(
                    "<pre><code class=\"language-{}\">{}</code></pre>\n",
                    escape_html(cb.lang.trim()),
                    escape_html(&cb.code)
                ));
            }
        }
        MdBlock::Image { image_idx } => {
            if let Some(img) = doc.images.get(*image_idx) {
                let url = img.url.trim();
                let lower = url.to_ascii_lowercase();
                if lower.starts_with("http://") || lower.starts_with("https://") {
                    out.push_str(&format!(
                        "<p>[remote image not fetched: {}]</p>\n",
                        escape_html(url)
                    ));
                } else {
                    // Never emit a live src: HTML/PDF engines would otherwise read local files.
                    out.push_str(&format!(
                        "<p>[local image not embedded: {}]</p>\n",
                        escape_html(if img.alt.is_empty() { url } else { &img.alt })
                    ));
                }
            }
        }
        MdBlock::DisplayMath { diagram_idx } => {
            if let Some(d) = doc.diagrams.get(*diagram_idx) {
                out.push_str(&format!(
                    "<pre class=\"math\">{}</pre>\n",
                    escape_html(&d.source)
                ));
            }
        }
        MdBlock::Rule => out.push_str("<hr/>\n"),
    }
}

fn spans_html(spans: &[InlineSpan]) -> String {
    let mut out = String::new();
    for span in spans {
        let mut text = escape_html(&span.text);
        if span.style.code || span.style.math {
            text = format!("<code>{text}</code>");
        }
        if span.style.bold {
            text = format!("<strong>{text}</strong>");
        }
        if span.style.italic {
            text = format!("<em>{text}</em>");
        }
        if span.style.strikethrough {
            text = format!("<del>{text}</del>");
        }
        if let Some(label) = &span.style.footnote {
            text = format!(
                "<sup><a href=\"#fn-{}\">{text}</a></sup>",
                escape_html(label)
            );
        } else if let Some(url) = &span.style.link_url {
            let safe = sanitize_href(url);
            text = format!("<a href=\"{}\">{text}</a>", escape_html(&safe));
        }
        out.push_str(&text);
    }
    out
}

fn sanitize_href(url: &str) -> String {
    if is_safe_href(url) {
        url.trim().to_string()
    } else {
        "#".to_string()
    }
}

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn default_export_path(source: Option<&Path>, ext: &str) -> PathBuf {
    if let Some(path) = source {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("document.md");
        let file = format!("{name}.peek.{ext}");
        path.parent().unwrap_or_else(|| Path::new(".")).join(file)
    } else {
        std::env::temp_dir().join(format!("peek-export-{}.{ext}", std::process::id()))
    }
}

pub fn write_export_file(path: &Path, contents: &str) -> Result<(), String> {
    if contents.len() > MAX_EXPORT_BYTES {
        return Err("export exceeds 32 MiB".to_string());
    }
    refuse_symlink_write_target(path)?;
    if path.exists() {
        let current = fs::read_to_string(path).unwrap_or_default();
        safe_write_if_unchanged(path, &current, contents)
    } else {
        if let Some(dir) = path.parent()
            && !dir.as_os_str().is_empty()
            && !dir.exists()
        {
            return Err("export directory does not exist".to_string());
        }
        write_private_file(path, contents.as_bytes())
    }
}

/// Local non-browser tools allowed for explicit PDF export.
pub fn pdf_export_candidates() -> &'static [&'static str] {
    &["pandoc", "weasyprint"]
}

pub fn export_pdf_from_html(html_path: &Path, pdf_path: &Path) -> Result<String, String> {
    refuse_symlink_write_target(html_path)?;
    refuse_symlink_write_target(pdf_path)?;
    if !html_path.is_file() {
        return Err("HTML export source is missing".to_string());
    }

    for name in pdf_export_candidates() {
        let Some(bin) = find_bin(name) else {
            continue;
        };
        let mut cmd = Command::new(bin);
        if *name == "pandoc" {
            cmd.arg("--sandbox")
                .arg("-f")
                .arg("html")
                .arg("-o")
                .arg(pdf_path)
                .arg(html_path);
        } else {
            cmd.arg(html_path).arg(pdf_path);
        }
        run_command_timeout(&mut cmd, name, EXPORT_TIMEOUT)?;
        return Ok((*name).to_string());
    }
    Err("PDF export needs pandoc or weasyprint in PATH".to_string())
}
