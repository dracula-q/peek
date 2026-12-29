//! DOCX text, tables and embedded pictures.

use super::limits::{MAX_CELL_CHARS, MAX_IMAGE_BYTES, MAX_XML_BYTES};
use super::xml::{XmlEvent, parse_xml};
use super::zip::{ZipArchive, check_total_budget};

#[derive(Debug, Clone)]
pub struct DocxDoc {
    pub blocks: Vec<DocxBlock>,
    pub warning: Option<String>,
}

#[derive(Debug, Clone)]
pub enum DocxBlock {
    Heading { level: u8, text: String },
    Paragraph { text: String },
    Table { rows: Vec<Vec<String>> },
    Image { name: String, bytes: Vec<u8> },
}

pub fn load_docx(bytes: &[u8]) -> Result<DocxDoc, String> {
    let archive = ZipArchive::parse(bytes)?;
    if !archive.contains("word/document.xml") {
        return Err("в архиве нет word/document.xml — это не DOCX".into());
    }
    let xml_bytes = archive.read("word/document.xml")?;
    if xml_bytes.len() > MAX_XML_BYTES {
        return Err("document.xml превышает лимит XML".into());
    }
    let xml = String::from_utf8_lossy(&xml_bytes);
    let events = parse_xml(&xml)?;
    let rels = load_rels(&archive)?;
    let mut blocks = parse_document(&events);
    let mut used = xml_bytes.len();
    let mut warning = None;

    let mut image_names: Vec<String> = archive
        .names()
        .filter(|n| n.starts_with("word/media/"))
        .map(ToString::to_string)
        .collect();
    image_names.sort();
    for name in image_names {
        match archive.read(&name) {
            Ok(img) => {
                if img.len() > MAX_IMAGE_BYTES {
                    warning = Some(format!("картинка {name} пропущена: слишком большая"));
                    continue;
                }
                used = check_total_budget(used, img.len())?;
                let short = name.rsplit('/').next().unwrap_or(&name).to_string();
                blocks.push(DocxBlock::Image {
                    name: short,
                    bytes: img,
                });
            }
            Err(err) => {
                warning = Some(err);
            }
        }
    }

    if blocks.is_empty() {
        blocks.push(DocxBlock::Paragraph {
            text: "(пустой документ)".into(),
        });
    }

    let _ = rels;
    Ok(DocxDoc { blocks, warning })
}

fn load_rels(archive: &ZipArchive<'_>) -> Result<Vec<(String, String)>, String> {
    let Some(bytes) = archive.read_optional("word/_rels/document.xml.rels")? else {
        return Ok(Vec::new());
    };
    let xml = String::from_utf8_lossy(&bytes);
    let events = parse_xml(&xml)?;
    let mut rels = Vec::new();
    for ev in events {
        if let XmlEvent::Start { name, attrs, .. } = ev {
            if XmlEvent::local_name(&name) == "Relationship" {
                let id = XmlEvent::attr(&attrs, "Id").unwrap_or("").to_string();
                let target = XmlEvent::attr(&attrs, "Target").unwrap_or("").to_string();
                if !id.is_empty() {
                    rels.push((id, target));
                }
            }
        }
    }
    Ok(rels)
}

fn parse_document(events: &[XmlEvent]) -> Vec<DocxBlock> {
    let mut blocks = Vec::new();
    let mut i = 0usize;
    while i < events.len() {
        match &events[i] {
            XmlEvent::Start { name, empty, .. }
                if XmlEvent::local_name(name) == "tbl" && !empty =>
            {
                let (table, next) = parse_table(events, i + 1);
                blocks.push(DocxBlock::Table { rows: table });
                i = next;
                continue;
            }
            XmlEvent::Start { name, empty, .. } if XmlEvent::local_name(name) == "p" && !empty => {
                let (block, next) = parse_paragraph(events, i + 1);
                if let Some(block) = block {
                    blocks.push(block);
                }
                i = next;
                continue;
            }
            _ => i += 1,
        }
    }
    blocks
}

fn parse_paragraph(events: &[XmlEvent], mut i: usize) -> (Option<DocxBlock>, usize) {
    let mut text = String::new();
    let mut style = String::new();
    let mut depth = 1i32;
    while i < events.len() && depth > 0 {
        match &events[i] {
            XmlEvent::Start { name, attrs, empty } => {
                let local = XmlEvent::local_name(name);
                if local == "p" && !empty {
                    depth += 1;
                }
                if local == "pStyle" {
                    if let Some(val) = XmlEvent::attr(attrs, "val") {
                        style = val.to_string();
                    }
                }
                if local == "tab" {
                    text.push('\t');
                }
                if local == "br" || local == "cr" {
                    text.push('\n');
                }
                if *empty && local == "p" {
                    depth -= 1;
                }
            }
            XmlEvent::End { name } => {
                if XmlEvent::local_name(name) == "p" {
                    depth -= 1;
                    if depth == 0 {
                        i += 1;
                        break;
                    }
                }
            }
            XmlEvent::Text(t) => text.push_str(t),
        }
        i += 1;
    }
    let text = collapse_ws_keep_newlines(&text);
    if text.is_empty() {
        return (None, i);
    }
    if let Some(level) = heading_level(&style) {
        (Some(DocxBlock::Heading { level, text }), i)
    } else {
        (Some(DocxBlock::Paragraph { text }), i)
    }
}

fn parse_table(events: &[XmlEvent], mut i: usize) -> (Vec<Vec<String>>, usize) {
    let mut rows = Vec::new();
    let mut depth = 1i32;
    while i < events.len() && depth > 0 {
        match &events[i] {
            XmlEvent::Start { name, empty, .. }
                if XmlEvent::local_name(name) == "tbl" && !empty =>
            {
                depth += 1;
            }
            XmlEvent::End { name } if XmlEvent::local_name(name) == "tbl" => {
                depth -= 1;
                if depth == 0 {
                    i += 1;
                    break;
                }
            }
            XmlEvent::Start { name, empty, .. } if XmlEvent::local_name(name) == "tr" && !empty => {
                let (row, next) = parse_row(events, i + 1);
                rows.push(row);
                i = next;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    (rows, i)
}

fn parse_row(events: &[XmlEvent], mut i: usize) -> (Vec<String>, usize) {
    let mut cells = Vec::new();
    while i < events.len() {
        match &events[i] {
            XmlEvent::Start { name, empty, .. } if XmlEvent::local_name(name) == "tc" && !empty => {
                let (cell, next) = parse_cell(events, i + 1);
                cells.push(cell);
                i = next;
                continue;
            }
            XmlEvent::End { name } if XmlEvent::local_name(name) == "tr" => {
                i += 1;
                break;
            }
            _ => i += 1,
        }
    }
    (cells, i)
}

fn parse_cell(events: &[XmlEvent], mut i: usize) -> (String, usize) {
    let mut text = String::new();
    while i < events.len() {
        match &events[i] {
            XmlEvent::Text(t) => text.push_str(t),
            XmlEvent::Start { name, empty, .. } if XmlEvent::local_name(name) == "tab" => {
                text.push('\t');
                let _ = empty;
            }
            XmlEvent::End { name } if XmlEvent::local_name(name) == "p" => {
                if !text.ends_with(' ') && !text.is_empty() {
                    text.push(' ');
                }
            }
            XmlEvent::End { name } if XmlEvent::local_name(name) == "tc" => {
                i += 1;
                break;
            }
            _ => {}
        }
        i += 1;
    }
    let mut cell = collapse_ws_keep_newlines(&text);
    if cell.len() > MAX_CELL_CHARS {
        cell.truncate(MAX_CELL_CHARS);
        cell.push('…');
    }
    (cell, i)
}

fn heading_level(style: &str) -> Option<u8> {
    let s = style.to_ascii_lowercase();
    for level in 1..=6 {
        if s == format!("heading{level}") || s == format!("заголовок{level}") {
            return Some(level);
        }
    }
    if s == "title" {
        return Some(1);
    }
    None
}

fn collapse_ws_keep_newlines(text: &str) -> String {
    let mut out = String::new();
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let collapsed: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
        out.push_str(&collapsed);
    }
    out.trim().to_string()
}

pub fn sample_docx_bytes() -> Vec<u8> {
    let document = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Отчёт Peek</w:t></w:r></w:p>
    <w:p><w:r><w:t>Абзац с текстом и таблицей.</w:t></w:r></w:p>
    <w:tbl>
      <w:tr>
        <w:tc><w:p><w:r><w:t>Имя</w:t></w:r></w:p></w:tc>
        <w:tc><w:p><w:r><w:t>Значение</w:t></w:r></w:p></w:tc>
      </w:tr>
      <w:tr>
        <w:tc><w:p><w:r><w:t>alpha</w:t></w:r></w:p></w:tc>
        <w:tc><w:p><w:r><w:t>42</w:t></w:r></w:p></w:tc>
      </w:tr>
    </w:tbl>
  </w:body>
</w:document>"#;
    super::zip::build_store_zip(&[
        (
            "[Content_Types].xml",
            br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"></Types>"#,
        ),
        ("word/document.xml", document.as_bytes()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_heading_paragraph_table() {
        let doc = load_docx(&sample_docx_bytes()).unwrap();
        let dump = format!("{:?}", doc.blocks);
        assert!(dump.contains("Отчёт Peek"));
        assert!(dump.contains("alpha"));
        assert!(dump.contains("42"));
        assert!(
            doc.blocks
                .iter()
                .any(|b| matches!(b, DocxBlock::Heading { .. }))
        );
        assert!(
            doc.blocks
                .iter()
                .any(|b| matches!(b, DocxBlock::Table { .. }))
        );
    }
}
