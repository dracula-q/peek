//! ODS spreadsheet reader (content.xml tables).

use super::limits::{
    MAX_CELL_CHARS, MAX_ODS_REPEAT, MAX_SHEET_COLS, MAX_SHEET_ROWS, MAX_SHEETS, MAX_XML_BYTES,
};
use super::sheet::{Sheet, Workbook};
use super::xml::{XmlEvent, parse_xml};
use super::zip::ZipArchive;

pub fn load_ods(bytes: &[u8]) -> Result<Workbook, String> {
    let archive = ZipArchive::parse(bytes)?;
    if !archive.contains("content.xml") {
        return Err("в архиве нет content.xml — это не ODS".into());
    }
    let xml_bytes = archive.read("content.xml")?;
    if xml_bytes.len() > MAX_XML_BYTES {
        return Err("content.xml превышает лимит XML".into());
    }
    let xml = String::from_utf8_lossy(&xml_bytes);
    parse_ods_content(&xml)
}

fn parse_ods_content(xml: &str) -> Result<Workbook, String> {
    let events = parse_xml(xml)?;
    let mut sheets = Vec::new();
    let mut warning = None;
    let mut i = 0usize;
    while i < events.len() {
        match &events[i] {
            XmlEvent::Start { name, attrs, empty } if XmlEvent::local_name(name) == "table" => {
                if sheets.len() >= MAX_SHEETS {
                    warning = Some(format!("показаны первые {MAX_SHEETS} листов"));
                    break;
                }
                let sheet_name = XmlEvent::attr(attrs, "name").unwrap_or("Sheet").to_string();
                if *empty {
                    sheets.push(Sheet::empty(sheet_name));
                    i += 1;
                    continue;
                }
                let (sheet, next, warn) = parse_table(&events, i + 1, sheet_name)?;
                if warn.is_some() {
                    warning = warn;
                }
                sheets.push(sheet);
                i = next;
                continue;
            }
            _ => i += 1,
        }
    }
    if sheets.is_empty() {
        return Err("в ODS не найдено таблиц".into());
    }
    Ok(Workbook { sheets, warning })
}

fn parse_table(
    events: &[XmlEvent],
    mut i: usize,
    name: String,
) -> Result<(Sheet, usize, Option<String>), String> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut warning = None;
    while i < events.len() {
        match &events[i] {
            XmlEvent::Start { name, attrs, empty } if XmlEvent::local_name(name) == "table-row" => {
                let repeat = repeat_attr(attrs, "number-rows-repeated");
                if repeat > MAX_ODS_REPEAT {
                    warning = Some("повтор строк ODS ограничен для защиты памяти".into());
                }
                let repeat = repeat.min(MAX_ODS_REPEAT);
                let (row, next) = if *empty {
                    (Vec::new(), i + 1)
                } else {
                    parse_row(events, i + 1, &mut warning)
                };
                for _ in 0..repeat {
                    if rows.len() >= MAX_SHEET_ROWS {
                        warning = Some(format!("лист обрезан по лимиту {MAX_SHEET_ROWS} строк"));
                        break;
                    }
                    if row.iter().all(|c| c.is_empty()) && repeat > 1 && rows.len() > 0 {
                        // keep sparse trailing repeats from exploding the grid
                        if rows.len() + repeat > MAX_SHEET_ROWS {
                            break;
                        }
                    }
                    rows.push(row.clone());
                }
                i = next;
                continue;
            }
            XmlEvent::End { name } if XmlEvent::local_name(name) == "table" => {
                i += 1;
                break;
            }
            _ => i += 1,
        }
    }
    while rows.last().is_some_and(|r| r.iter().all(|c| c.is_empty())) {
        rows.pop();
    }
    Ok((Sheet { name, rows }, i, warning))
}

fn parse_row(
    events: &[XmlEvent],
    mut i: usize,
    warning: &mut Option<String>,
) -> (Vec<String>, usize) {
    let mut row = Vec::new();
    while i < events.len() {
        match &events[i] {
            XmlEvent::Start { name, attrs, empty }
                if XmlEvent::local_name(name) == "table-cell"
                    || XmlEvent::local_name(name) == "covered-table-cell" =>
            {
                let repeat = repeat_attr(attrs, "number-columns-repeated").min(MAX_ODS_REPEAT);
                let value = cell_value(attrs);
                let (text, next) = if *empty {
                    (value, i + 1)
                } else {
                    let (inner, next) = read_cell_text(events, i + 1);
                    (if inner.is_empty() { value } else { inner }, next)
                };
                for _ in 0..repeat {
                    if row.len() >= MAX_SHEET_COLS {
                        *warning = Some(format!("лист обрезан по лимиту {MAX_SHEET_COLS} колонок"));
                        break;
                    }
                    row.push(clip_cell(&text));
                }
                i = next;
                continue;
            }
            XmlEvent::End { name } if XmlEvent::local_name(name) == "table-row" => {
                i += 1;
                break;
            }
            _ => i += 1,
        }
    }
    while row.last().is_some_and(|c| c.is_empty()) {
        row.pop();
    }
    (row, i)
}

fn read_cell_text(events: &[XmlEvent], mut i: usize) -> (String, usize) {
    let mut text = String::new();
    while i < events.len() {
        match &events[i] {
            XmlEvent::Text(t) => text.push_str(t),
            XmlEvent::End { name }
                if XmlEvent::local_name(name) == "table-cell"
                    || XmlEvent::local_name(name) == "covered-table-cell" =>
            {
                i += 1;
                break;
            }
            XmlEvent::Start { name, .. } if XmlEvent::local_name(name) == "s" => {
                text.push(' ');
            }
            XmlEvent::Start { name, .. } if XmlEvent::local_name(name) == "tab" => {
                text.push('\t');
            }
            XmlEvent::Start { name, .. } if XmlEvent::local_name(name) == "line-break" => {
                text.push('\n');
            }
            _ => {}
        }
        i += 1;
    }
    (text.trim().to_string(), i)
}

fn cell_value(attrs: &[(String, String)]) -> String {
    if let Some(v) = XmlEvent::attr(attrs, "value") {
        return v.to_string();
    }
    if let Some(v) = XmlEvent::attr(attrs, "date-value") {
        return v.to_string();
    }
    if let Some(v) = XmlEvent::attr(attrs, "boolean-value") {
        return v.to_string();
    }
    if let Some(v) = XmlEvent::attr(attrs, "string-value") {
        return v.to_string();
    }
    String::new()
}

fn repeat_attr(attrs: &[(String, String)], key: &str) -> usize {
    XmlEvent::attr(attrs, key)
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1)
}

fn clip_cell(s: &str) -> String {
    if s.chars().count() > MAX_CELL_CHARS {
        let mut t: String = s.chars().take(MAX_CELL_CHARS).collect();
        t.push('…');
        t
    } else {
        s.to_string()
    }
}

pub fn sample_ods_bytes() -> Vec<u8> {
    let content = r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content
    xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
    xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
    xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
  <office:body>
    <office:spreadsheet>
      <table:table table:name="Лист1">
        <table:table-row>
          <table:table-cell office:value-type="string"><text:p>товар</text:p></table:table-cell>
          <table:table-cell office:value-type="string"><text:p>цена</text:p></table:table-cell>
        </table:table-row>
        <table:table-row>
          <table:table-cell office:value-type="string"><text:p>груша</text:p></table:table-cell>
          <table:table-cell office:value-type="float" office:value="12"><text:p>12</text:p></table:table-cell>
        </table:table-row>
      </table:table>
      <table:table table:name="Лист2">
        <table:table-row>
          <table:table-cell><text:p>второй</text:p></table:table-cell>
        </table:table-row>
      </table:table>
    </office:spreadsheet>
  </office:body>
</office:document-content>"#;
    super::zip::build_store_zip(&[
        (
            "mimetype",
            b"application/vnd.oasis.opendocument.spreadsheet",
        ),
        ("content.xml", content.as_bytes()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ods_sheets() {
        let wb = load_ods(&sample_ods_bytes()).unwrap();
        assert_eq!(wb.sheets.len(), 2);
        assert_eq!(wb.sheets[0].name, "Лист1");
        assert_eq!(wb.sheets[0].cell(0, 0), "товар");
        assert_eq!(wb.sheets[0].cell(1, 0), "груша");
        assert_eq!(wb.sheets[1].cell(0, 0), "второй");
    }
}
