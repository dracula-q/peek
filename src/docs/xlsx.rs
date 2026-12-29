//! XLSX workbook reader: shared strings, sheets, cell grid.

use super::limits::{MAX_CELL_CHARS, MAX_SHEET_COLS, MAX_SHEET_ROWS, MAX_SHEETS, MAX_XML_BYTES};
use super::sheet::{Sheet, Workbook, col_letters_to_index};
use super::xml::{XmlEvent, parse_xml};
use super::zip::ZipArchive;

pub fn load_xlsx(bytes: &[u8]) -> Result<Workbook, String> {
    let archive = ZipArchive::parse(bytes)?;
    if !archive.contains("xl/workbook.xml") {
        return Err("в архиве нет xl/workbook.xml — это не XLSX".into());
    }
    let workbook_xml = read_xml(&archive, "xl/workbook.xml")?;
    let rels = load_workbook_rels(&archive)?;
    let shared = if archive.contains("xl/sharedStrings.xml") {
        parse_shared_strings(&read_xml(&archive, "xl/sharedStrings.xml")?)?
    } else {
        Vec::new()
    };
    let sheet_infos = parse_workbook_sheets(&workbook_xml)?;
    let mut sheets = Vec::new();
    let mut warning = None;
    for (idx, (name, rid)) in sheet_infos.into_iter().enumerate() {
        if idx >= MAX_SHEETS {
            warning = Some(format!("показаны первые {MAX_SHEETS} листов"));
            break;
        }
        let target = rels
            .iter()
            .find(|(id, _)| id == &rid)
            .map(|(_, t)| t.clone())
            .unwrap_or_else(|| format!("worksheets/sheet{}.xml", idx + 1));
        let path = normalize_xl_target(&target);
        if !archive.contains(&path) {
            warning = Some(format!("лист {name}: нет файла {path}"));
            sheets.push(Sheet::empty(name));
            continue;
        }
        let xml = read_xml(&archive, &path)?;
        let (sheet, warn) = parse_sheet(&name, &xml, &shared)?;
        if warn.is_some() {
            warning = warn;
        }
        sheets.push(sheet);
    }
    if sheets.is_empty() {
        sheets.push(Sheet::empty("Sheet1".into()));
    }
    Ok(Workbook { sheets, warning })
}

fn read_xml(archive: &ZipArchive<'_>, name: &str) -> Result<String, String> {
    let bytes = archive.read(name)?;
    if bytes.len() > MAX_XML_BYTES {
        return Err(format!("{name} превышает лимит XML"));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn normalize_xl_target(target: &str) -> String {
    let t = target.trim_start_matches('/');
    if t.starts_with("xl/") {
        t.to_string()
    } else {
        format!("xl/{t}")
    }
}

fn load_workbook_rels(archive: &ZipArchive<'_>) -> Result<Vec<(String, String)>, String> {
    let Some(bytes) = archive.read_optional("xl/_rels/workbook.xml.rels")? else {
        return Ok(Vec::new());
    };
    let xml = String::from_utf8_lossy(&bytes);
    let events = parse_xml(&xml)?;
    let mut rels = Vec::new();
    for ev in events {
        if let XmlEvent::Start { name, attrs, .. } = ev {
            if XmlEvent::local_name(&name) == "Relationship" {
                rels.push((
                    XmlEvent::attr(&attrs, "Id").unwrap_or("").to_string(),
                    XmlEvent::attr(&attrs, "Target").unwrap_or("").to_string(),
                ));
            }
        }
    }
    Ok(rels)
}

fn parse_workbook_sheets(xml: &str) -> Result<Vec<(String, String)>, String> {
    let events = parse_xml(xml)?;
    let mut sheets = Vec::new();
    for ev in events {
        if let XmlEvent::Start { name, attrs, .. } = ev {
            if XmlEvent::local_name(&name) == "sheet" {
                let sheet_name = XmlEvent::attr(&attrs, "name")
                    .unwrap_or("Sheet")
                    .to_string();
                let rid = XmlEvent::attr(&attrs, "id")
                    .or_else(|| XmlEvent::attr(&attrs, "r:id"))
                    .unwrap_or("")
                    .to_string();
                sheets.push((sheet_name, rid));
            }
        }
    }
    Ok(sheets)
}

fn parse_shared_strings(xml: &str) -> Result<Vec<String>, String> {
    let events = parse_xml(xml)?;
    let mut strings = Vec::new();
    let mut in_si = false;
    let mut current = String::new();
    for ev in events {
        match ev {
            XmlEvent::Start { name, empty, .. } if XmlEvent::local_name(&name) == "si" => {
                in_si = true;
                current.clear();
                if empty {
                    strings.push(String::new());
                    in_si = false;
                }
            }
            XmlEvent::End { name } if XmlEvent::local_name(&name) == "si" => {
                strings.push(clip_cell(&current));
                in_si = false;
            }
            XmlEvent::Text(t) if in_si => current.push_str(&t),
            _ => {}
        }
    }
    Ok(strings)
}

fn parse_sheet(
    name: &str,
    xml: &str,
    shared: &[String],
) -> Result<(Sheet, Option<String>), String> {
    let events = parse_xml(xml)?;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut warning = None;
    let mut i = 0usize;
    while i < events.len() {
        match &events[i] {
            XmlEvent::Start { name, attrs, empty } if XmlEvent::local_name(name) == "c" => {
                let cell_ref = XmlEvent::attr(attrs, "r").unwrap_or("").to_string();
                let cell_type = XmlEvent::attr(attrs, "t").unwrap_or("").to_string();
                let (value, next) = if *empty {
                    (String::new(), i + 1)
                } else {
                    read_cell_value(&events, i + 1, &cell_type, shared)
                };
                if let Some((col, row)) = split_cell_ref(&cell_ref) {
                    if row >= MAX_SHEET_ROWS || col >= MAX_SHEET_COLS {
                        warning = Some(format!(
                            "лист обрезан по лимиту {MAX_SHEET_ROWS}×{MAX_SHEET_COLS}"
                        ));
                    } else {
                        ensure_cell(&mut rows, row, col);
                        rows[row][col] = value;
                    }
                }
                i = next;
                continue;
            }
            _ => i += 1,
        }
    }
    Ok((
        Sheet {
            name: name.to_string(),
            rows,
        },
        warning,
    ))
}

fn read_cell_value(
    events: &[XmlEvent],
    mut i: usize,
    cell_type: &str,
    shared: &[String],
) -> (String, usize) {
    let mut raw = String::new();
    let mut inline = String::new();
    while i < events.len() {
        match &events[i] {
            XmlEvent::Text(t) => {
                raw.push_str(t);
                inline.push_str(t);
            }
            XmlEvent::End { name } if XmlEvent::local_name(name) == "c" => {
                i += 1;
                break;
            }
            _ => {}
        }
        i += 1;
    }
    let value = match cell_type {
        "s" => raw
            .trim()
            .parse::<usize>()
            .ok()
            .and_then(|idx| shared.get(idx).cloned())
            .unwrap_or(raw),
        "inlineStr" | "str" => inline,
        "b" => {
            if raw.trim() == "1" {
                "TRUE".into()
            } else {
                "FALSE".into()
            }
        }
        _ => raw.trim().to_string(),
    };
    (clip_cell(&value), i)
}

fn split_cell_ref(r: &str) -> Option<(usize, usize)> {
    let mut letters = String::new();
    let mut digits = String::new();
    for ch in r.chars() {
        if ch.is_ascii_alphabetic() {
            letters.push(ch);
        } else if ch.is_ascii_digit() {
            digits.push(ch);
        }
    }
    let col = col_letters_to_index(&letters)?;
    let row = digits.parse::<usize>().ok()?.checked_sub(1)?;
    Some((col, row))
}

fn ensure_cell(rows: &mut Vec<Vec<String>>, row: usize, col: usize) {
    while rows.len() <= row {
        rows.push(Vec::new());
    }
    while rows[row].len() <= col {
        rows[row].push(String::new());
    }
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

pub fn sample_xlsx_bytes() -> Vec<u8> {
    let workbook = r#"<?xml version="1.0"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Sales" sheetId="1" r:id="rId1"/>
    <sheet name="Notes" sheetId="2" r:id="rId2"/>
  </sheets>
</workbook>"#;
    let rels = r#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
</Relationships>"#;
    let shared = r#"<?xml version="1.0"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="3" uniqueCount="3">
  <si><t>item</t></si>
  <si><t>qty</t></si>
  <si><t>apple</t></si>
</sst>"#;
    let sheet1 = r#"<?xml version="1.0"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
    <row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2"><v>7</v></c></row>
  </sheetData>
</worksheet>"#;
    let sheet2 = r#"<?xml version="1.0"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>second-sheet</t></is></c></row>
  </sheetData>
</worksheet>"#;
    super::zip::build_store_zip(&[
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/sharedStrings.xml", shared.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet1.as_bytes()),
        ("xl/worksheets/sheet2.xml", sheet2.as_bytes()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_two_sheets_and_shared_strings() {
        let wb = load_xlsx(&sample_xlsx_bytes()).unwrap();
        assert_eq!(wb.sheets.len(), 2);
        assert_eq!(wb.sheets[0].name, "Sales");
        assert_eq!(wb.sheets[0].cell(0, 0), "item");
        assert_eq!(wb.sheets[0].cell(1, 0), "apple");
        assert_eq!(wb.sheets[0].cell(1, 1), "7");
        assert_eq!(wb.sheets[1].cell(0, 0), "second-sheet");
    }
}
