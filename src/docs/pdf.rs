//! PDF page tree, text extraction and optional raster helpers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::inflate::inflate_zlib_or_raw;
use super::limits::{
    MAX_INPUT_BYTES, MAX_PDF_PAGES, MAX_STREAM_BYTES, MAX_TOOL_OUTPUT_BYTES, PDF_BASE_DPI,
};
use super::tools::{remove_quietly, run_tool, tool_available, write_temp_file};

#[derive(Debug, Clone)]
pub struct PdfDoc {
    pub pages: Vec<PdfPage>,
    pub encrypted: bool,
    pub warning: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PdfPage {
    pub text: String,
}

#[derive(Debug, Clone)]
struct PdfObject {
    data: Vec<u8>,
    stream: Option<Vec<u8>>,
}

pub fn load_pdf_bytes(bytes: &[u8]) -> Result<PdfDoc, String> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(format!(
            "PDF больше лимита {} МиБ",
            MAX_INPUT_BYTES / (1024 * 1024)
        ));
    }
    if !bytes.starts_with(b"%PDF") {
        return Err("файл не похож на PDF".into());
    }
    if find_slice(bytes, b"/Encrypt").is_some() {
        return Ok(PdfDoc {
            pages: vec![PdfPage {
                text: "PDF зашифрован. Peek не открывает защищённые документы.".into(),
            }],
            encrypted: true,
            warning: Some("зашифрованный PDF".into()),
        });
    }

    let objects = parse_objects(bytes)?;
    let mut pages = extract_pages(&objects);
    if pages.is_empty() {
        pages.push(PdfPage {
            text: String::new(),
        });
    }
    if pages.len() > MAX_PDF_PAGES {
        pages.truncate(MAX_PDF_PAGES);
    }

    let mut warning = None;
    let empty_text = pages.iter().all(|p| p.text.trim().is_empty());
    if empty_text {
        warning = Some(
            "встроенный разбор PDF не извлёк текст; для поиска и текстового режима нужен pdftotext (poppler) или mutool".into(),
        );
    }

    Ok(PdfDoc {
        pages,
        encrypted: false,
        warning,
    })
}

pub fn extract_text_with_tools(path: &Path, page_count_hint: usize) -> Result<Vec<String>, String> {
    let path_str = path.to_string_lossy();
    if tool_available("pdftotext") {
        let out = capped_tool_output(
            "pdftotext",
            run_tool(
                "pdftotext",
                &["-layout", "-enc", "UTF-8", "--", path_str.as_ref(), "-"],
            )?,
        )?;
        let text = String::from_utf8_lossy(&out);
        let mut pages: Vec<String> = text.split('\u{000C}').map(|s| s.to_string()).collect();
        if pages.last().is_some_and(|p| p.trim().is_empty()) {
            pages.pop();
        }
        if pages.is_empty() {
            pages.push(String::new());
        }
        if pages.len() > MAX_PDF_PAGES {
            pages.truncate(MAX_PDF_PAGES);
        }
        let _ = page_count_hint;
        return Ok(pages);
    }
    if tool_available("mutool") {
        let out = capped_tool_output(
            "mutool",
            run_tool("mutool", &["draw", "-F", "txt", "--", path_str.as_ref()])?,
        )?;
        let text = String::from_utf8_lossy(&out).into_owned();
        let pages: Vec<String> = text
            .split('\u{000C}')
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !pages.is_empty() {
            return Ok(pages);
        }
        return Ok(vec![text]);
    }
    Err("pdftotext и mutool не найдены в PATH".into())
}

fn capped_tool_output(bin: &str, out: Vec<u8>) -> Result<Vec<u8>, String> {
    if out.len() > MAX_TOOL_OUTPUT_BYTES {
        return Err(format!(
            "{bin}: вывод превышает лимит {MAX_TOOL_OUTPUT_BYTES} байт"
        ));
    }
    Ok(out)
}

pub fn pdf_page_count_with_tools(path: &Path) -> Option<usize> {
    let path_str = path.to_string_lossy();
    if tool_available("pdfinfo")
        && let Ok(out) = run_tool("pdfinfo", &["--", path_str.as_ref()])
    {
        let text = String::from_utf8_lossy(&out);
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("Pages:") {
                if let Ok(n) = rest.trim().parse::<usize>() {
                    return Some(n.min(MAX_PDF_PAGES));
                }
            }
        }
    }
    None
}

pub fn render_pdf_page_png(
    pdf_path: &Path,
    page_1based: usize,
    dpi: u32,
) -> Result<Vec<u8>, String> {
    let dpi = dpi.clamp(super::limits::PDF_MIN_DPI, super::limits::PDF_MAX_DPI);
    let page = page_1based.max(1);
    let pdf = pdf_path.to_string_lossy();
    let tmp_base = write_temp_file("page", "", b"")?;
    remove_quietly(&tmp_base);
    let prefix = tmp_base.to_string_lossy().into_owned();

    let result = if tool_available("pdftoppm") {
        let page_s = page.to_string();
        let dpi_s = dpi.to_string();
        run_tool(
            "pdftoppm",
            &[
                "-png",
                "-r",
                &dpi_s,
                "-f",
                &page_s,
                "-l",
                &page_s,
                "-singlefile",
                "--",
                pdf.as_ref(),
                prefix.as_str(),
            ],
        )
        .and_then(|_| {
            let png_path = PathBuf::from(format!("{prefix}.png"));
            let bytes = std::fs::read(&png_path)
                .map_err(|e| format!("не удалось прочитать растр PDF: {e}"))?;
            remove_quietly(&png_path);
            Ok(bytes)
        })
    } else if tool_available("mutool") {
        let out_path = PathBuf::from(format!("{prefix}.png"));
        let out_s = out_path.to_string_lossy().into_owned();
        let page_s = page.to_string();
        let dpi_s = dpi.to_string();
        run_tool(
            "mutool",
            &[
                "draw",
                "-F",
                "png",
                "-r",
                &dpi_s,
                "-o",
                out_s.as_str(),
                "--",
                pdf.as_ref(),
                page_s.as_str(),
            ],
        )
        .and_then(|_| {
            let bytes = std::fs::read(&out_path)
                .map_err(|e| format!("не удалось прочитать растр PDF: {e}"))?;
            remove_quietly(&out_path);
            Ok(bytes)
        })
    } else {
        Err("для графических страниц PDF нужны pdftoppm (poppler) или mutool в PATH".into())
    };

    remove_quietly(Path::new(&format!("{prefix}.png")));
    result
}

pub fn default_dpi_for_zoom(zoom_percent: u32) -> u32 {
    let dpi = PDF_BASE_DPI.saturating_mul(zoom_percent.max(25)) / 100;
    dpi.clamp(super::limits::PDF_MIN_DPI, super::limits::PDF_MAX_DPI)
}

pub fn ensure_pdf_path(
    path: Option<&Path>,
    bytes: &[u8],
    owned_temp: &mut Option<PathBuf>,
) -> Result<PathBuf, String> {
    if let Some(p) = path {
        return Ok(p.to_path_buf());
    }
    if let Some(existing) = owned_temp {
        return Ok(existing.clone());
    }
    let tmp = write_temp_file("src", ".pdf", bytes)?;
    *owned_temp = Some(tmp.clone());
    Ok(tmp)
}

fn parse_objects(data: &[u8]) -> Result<HashMap<u32, PdfObject>, String> {
    let mut objects = HashMap::new();
    let mut i = 0usize;
    while i < data.len() {
        if let Some((id, _gen, obj_kw)) = read_obj_header(data, i) {
            let body_start = obj_kw;
            if let Some(end) = find_endobj(data, body_start) {
                let raw = &data[body_start..end];
                let (dict, stream) = split_stream(raw)?;
                objects.insert(id, PdfObject { data: dict, stream });
                i = end + 6;
                continue;
            }
        }
        i += 1;
        if objects.len() > 100_000 {
            return Err("PDF содержит слишком много объектов".into());
        }
    }
    Ok(objects)
}

fn read_obj_header(data: &[u8], start: usize) -> Option<(u32, u32, usize)> {
    if start > 0 && data[start - 1].is_ascii_digit() {
        return None;
    }
    let mut i = start;
    let id = parse_uint(data, &mut i)?;
    skip_ws(data, &mut i);
    let generation = parse_uint(data, &mut i)?;
    skip_ws(data, &mut i);
    if data.get(i..i + 3) == Some(b"obj")
        && data
            .get(i + 3)
            .is_none_or(|b| b.is_ascii_whitespace() || *b == b'<' || *b == b'[')
    {
        Some((id, generation, i + 3))
    } else {
        None
    }
}

fn find_endobj(data: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    while i + 6 <= data.len() {
        if data[i..].starts_with(b"endobj") {
            return Some(i);
        }
        if data[i..].starts_with(b"stream") {
            if let Some(stream_kw) = Some(i) {
                let mut s = stream_kw + 6;
                if data.get(s) == Some(&b'\r') {
                    s += 1;
                }
                if data.get(s) == Some(&b'\n') {
                    s += 1;
                }
                if let Some(end) = find_slice(&data[s..], b"endstream") {
                    i = s + end + 9;
                    continue;
                }
            }
        }
        i += 1;
    }
    None
}

fn split_stream(raw: &[u8]) -> Result<(Vec<u8>, Option<Vec<u8>>), String> {
    let Some(pos) = find_slice(raw, b"stream") else {
        return Ok((raw.to_vec(), None));
    };
    let dict = raw[..pos].to_vec();
    let mut s = pos + 6;
    if raw.get(s) == Some(&b'\r') {
        s += 1;
    }
    if raw.get(s) == Some(&b'\n') {
        s += 1;
    }
    let stream = if let Some(len) = dict_direct_length(&dict) {
        let end = s.saturating_add(len).min(raw.len());
        raw[s..end].to_vec()
    } else {
        let end = find_slice(&raw[s..], b"endstream").unwrap_or(raw.len().saturating_sub(s));
        let mut stream = raw[s..s + end].to_vec();
        if stream.ends_with(b"\r\n") {
            stream.truncate(stream.len() - 2);
        } else if stream.ends_with(b"\n") || stream.ends_with(b"\r") {
            stream.truncate(stream.len() - 1);
        }
        stream
    };
    let decoded = decode_stream(&dict, &stream)?;
    Ok((dict, Some(decoded)))
}

fn dict_direct_length(dict: &[u8]) -> Option<usize> {
    let pos = find_slice(dict, b"/Length")?;
    let mut i = pos + 7;
    skip_ws(dict, &mut i);
    let start = i;
    let n = parse_uint(dict, &mut i)? as usize;
    skip_ws(dict, &mut i);
    // Indirect `/Length 4 0 R` is resolved later via endstream fallback.
    if dict.get(i) == Some(&b'R') || (i > start && dict.get(i).is_some_and(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some(n)
}

fn decode_stream(dict: &[u8], stream: &[u8]) -> Result<Vec<u8>, String> {
    if stream.len() > MAX_STREAM_BYTES {
        return Err("PDF stream превышает лимит размера".into());
    }
    let dict_s = String::from_utf8_lossy(dict);
    if dict_s.contains("/FlateDecode") {
        inflate_zlib_or_raw(stream, MAX_STREAM_BYTES)
    } else if dict_s.contains("/ASCIIHexDecode") {
        decode_ascii_hex(stream)
    } else {
        Ok(stream.to_vec())
    }
}

fn decode_ascii_hex(stream: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut high: Option<u8> = None;
    for &b in stream {
        if b == b'>' {
            break;
        }
        if b.is_ascii_whitespace() {
            continue;
        }
        let v = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            b'A'..=b'F' => b - b'A' + 10,
            _ => return Err("invalid ASCIIHex stream".into()),
        };
        if let Some(h) = high {
            out.push((h << 4) | v);
            high = None;
        } else {
            high = Some(v);
        }
        if out.len() > MAX_STREAM_BYTES {
            return Err("ASCIIHex stream превышает лимит".into());
        }
    }
    if let Some(h) = high {
        out.push(h << 4);
    }
    Ok(out)
}

fn extract_pages(objects: &HashMap<u32, PdfObject>) -> Vec<PdfPage> {
    let mut page_ids = Vec::new();
    if let Some(catalog_id) = objects.iter().find_map(|(id, obj)| {
        let s = String::from_utf8_lossy(&obj.data);
        if s.contains("/Type /Catalog") || s.contains("/Type/Catalog") {
            Some(*id)
        } else {
            None
        }
    }) {
        if let Some(pages_id) = dict_ref(&objects[&catalog_id].data, b"/Pages") {
            walk_pages(objects, pages_id, &mut page_ids, 0);
        }
    }
    if page_ids.is_empty() {
        let mut ids: Vec<u32> = objects
            .iter()
            .filter_map(|(id, obj)| {
                let s = String::from_utf8_lossy(&obj.data);
                if (s.contains("/Type /Page") || s.contains("/Type/Page"))
                    && !s.contains("/Type /Pages")
                    && !s.contains("/Type/Pages")
                {
                    Some(*id)
                } else {
                    None
                }
            })
            .collect();
        ids.sort_unstable();
        page_ids = ids;
    }

    page_ids
        .into_iter()
        .take(MAX_PDF_PAGES)
        .map(|id| {
            let text = objects
                .get(&id)
                .map(|page| page_text(objects, page))
                .unwrap_or_default();
            PdfPage { text }
        })
        .collect()
}

fn walk_pages(objects: &HashMap<u32, PdfObject>, id: u32, out: &mut Vec<u32>, depth: usize) {
    if depth > 64 || out.len() >= MAX_PDF_PAGES {
        return;
    }
    let Some(obj) = objects.get(&id) else {
        return;
    };
    let dict = String::from_utf8_lossy(&obj.data);
    if dict.contains("/Type /Pages") || dict.contains("/Type/Pages") || dict.contains("/Kids") {
        for kid in dict_ref_array(&obj.data, b"/Kids") {
            walk_pages(objects, kid, out, depth + 1);
        }
    } else {
        out.push(id);
    }
}

fn page_text(objects: &HashMap<u32, PdfObject>, page: &PdfObject) -> String {
    let mut content = Vec::new();
    for cid in content_ids(&page.data) {
        if let Some(obj) = objects.get(&cid) {
            if let Some(stream) = &obj.stream {
                content.extend_from_slice(stream);
                content.push(b'\n');
            }
        }
    }
    if content.is_empty() {
        if let Some(stream) = &page.stream {
            content.extend_from_slice(stream);
        }
    }
    extract_text_from_content(&content)
}

fn content_ids(dict: &[u8]) -> Vec<u32> {
    if let Some(id) = dict_ref(dict, b"/Contents") {
        return vec![id];
    }
    dict_ref_array(dict, b"/Contents")
}

pub fn extract_text_from_content(content: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0usize;
    let mut stack_strings: Vec<String> = Vec::new();
    let mut last_was_text = false;
    while i < content.len() {
        skip_ws_and_comments(content, &mut i);
        if i >= content.len() {
            break;
        }
        match content[i] {
            b'(' => {
                if let Some((s, next)) = parse_literal_string(content, i) {
                    stack_strings.push(s);
                    i = next;
                } else {
                    i += 1;
                }
            }
            b'<' if content.get(i + 1) != Some(&b'<') => {
                if let Some((s, next)) = parse_hex_string(content, i) {
                    stack_strings.push(s);
                    i = next;
                } else {
                    i += 1;
                }
            }
            b'[' => {
                i += 1;
                let mut acc = String::new();
                while i < content.len() && content[i] != b']' {
                    skip_ws_and_comments(content, &mut i);
                    if i >= content.len() || content[i] == b']' {
                        break;
                    }
                    if content[i] == b'(' {
                        if let Some((s, next)) = parse_literal_string(content, i) {
                            acc.push_str(&s);
                            i = next;
                            continue;
                        }
                    } else if content[i] == b'<' {
                        if let Some((s, next)) = parse_hex_string(content, i) {
                            acc.push_str(&s);
                            i = next;
                            continue;
                        }
                    }
                    i += 1;
                }
                if i < content.len() && content[i] == b']' {
                    i += 1;
                }
                stack_strings.push(acc);
            }
            b'/' => {
                i += 1;
                while i < content.len() && !is_delim(content[i]) {
                    i += 1;
                }
            }
            _ => {
                if content[i].is_ascii_alphabetic() || content[i] == b'\'' || content[i] == b'"' {
                    let start = i;
                    while i < content.len()
                        && (content[i].is_ascii_alphabetic()
                            || content[i] == b'*'
                            || content[i] == b'\''
                            || content[i] == b'"'
                            || content[i].is_ascii_digit())
                    {
                        i += 1;
                    }
                    let op = &content[start..i];
                    match op {
                        b"Tj" | b"'" => {
                            if op == b"'" && last_was_text {
                                out.push('\n');
                            }
                            if let Some(s) = stack_strings.pop() {
                                out.push_str(&s);
                                last_was_text = true;
                            }
                        }
                        b"TJ" => {
                            if let Some(s) = stack_strings.pop() {
                                out.push_str(&s);
                                last_was_text = true;
                            }
                        }
                        b"\"" => {
                            if last_was_text {
                                out.push('\n');
                            }
                            if let Some(s) = stack_strings.pop() {
                                out.push_str(&s);
                                last_was_text = true;
                            }
                        }
                        b"T*" | b"ET" => {
                            if last_was_text {
                                out.push('\n');
                                last_was_text = false;
                            }
                            stack_strings.clear();
                        }
                        b"Td" | b"TD" => {
                            if last_was_text {
                                out.push('\n');
                                last_was_text = false;
                            }
                        }
                        _ => {
                            stack_strings.clear();
                        }
                    }
                } else {
                    i += 1;
                }
            }
        }
    }
    out
}

fn parse_literal_string(data: &[u8], start: usize) -> Option<(String, usize)> {
    let mut i = start + 1;
    let mut depth = 1i32;
    let mut raw = Vec::new();
    while i < data.len() {
        match data[i] {
            b'\\' => {
                i += 1;
                if i >= data.len() {
                    break;
                }
                match data[i] {
                    b'n' => raw.push(b'\n'),
                    b'r' => raw.push(b'\r'),
                    b't' => raw.push(b'\t'),
                    b'b' => raw.push(0x08),
                    b'f' => raw.push(0x0C),
                    b'(' | b')' | b'\\' => raw.push(data[i]),
                    b'\n' => {}
                    b'\r' => {
                        if data.get(i + 1) == Some(&b'\n') {
                            i += 1;
                        }
                    }
                    b'0'..=b'7' => {
                        let mut val = data[i] - b'0';
                        for _ in 0..2 {
                            if let Some(d) = data.get(i + 1).copied() {
                                if (b'0'..=b'7').contains(&d) {
                                    val = (val << 3) + (d - b'0');
                                    i += 1;
                                } else {
                                    break;
                                }
                            }
                        }
                        raw.push(val);
                    }
                    other => raw.push(other),
                }
            }
            b'(' => {
                depth += 1;
                raw.push(b'(');
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    let text = decode_pdf_bytes(&raw);
                    return Some((text, i + 1));
                }
                raw.push(b')');
            }
            other => raw.push(other),
        }
        i += 1;
    }
    None
}

fn parse_hex_string(data: &[u8], start: usize) -> Option<(String, usize)> {
    let mut i = start + 1;
    let mut hex = Vec::new();
    while i < data.len() && data[i] != b'>' {
        if !data[i].is_ascii_whitespace() {
            hex.push(data[i]);
        }
        i += 1;
    }
    if i >= data.len() {
        return None;
    }
    if hex.len() % 2 == 1 {
        hex.push(b'0');
    }
    let mut raw = Vec::new();
    for chunk in hex.chunks(2) {
        let s = std::str::from_utf8(chunk).ok()?;
        raw.push(u8::from_str_radix(s, 16).ok()?);
    }
    Some((decode_pdf_bytes(&raw), i + 1))
}

fn decode_pdf_bytes(raw: &[u8]) -> String {
    if raw.starts_with(&[0xFE, 0xFF]) {
        let mut u16s = Vec::new();
        for chunk in raw[2..].chunks(2) {
            if chunk.len() == 2 {
                u16s.push(u16::from_be_bytes([chunk[0], chunk[1]]));
            }
        }
        String::from_utf16_lossy(&u16s)
    } else {
        raw.iter().map(|&b| b as char).collect()
    }
}

fn dict_ref(dict: &[u8], key: &[u8]) -> Option<u32> {
    let pos = find_slice(dict, key)?;
    let mut i = pos + key.len();
    skip_ws(dict, &mut i);
    let id = parse_uint(dict, &mut i)?;
    skip_ws(dict, &mut i);
    let _gen = parse_uint(dict, &mut i)?;
    skip_ws(dict, &mut i);
    if dict.get(i) == Some(&b'R') {
        Some(id)
    } else {
        None
    }
}

fn dict_ref_array(dict: &[u8], key: &[u8]) -> Vec<u32> {
    let Some(pos) = find_slice(dict, key) else {
        return Vec::new();
    };
    let mut i = pos + key.len();
    skip_ws(dict, &mut i);
    if dict.get(i) != Some(&b'[') {
        return dict_ref(dict, key).into_iter().collect();
    }
    i += 1;
    let mut ids = Vec::new();
    while i < dict.len() && dict[i] != b']' {
        skip_ws(dict, &mut i);
        if dict.get(i) == Some(&b']') {
            break;
        }
        if let Some(id) = parse_uint(dict, &mut i) {
            skip_ws(dict, &mut i);
            let _ = parse_uint(dict, &mut i);
            skip_ws(dict, &mut i);
            if dict.get(i) == Some(&b'R') {
                ids.push(id);
                i += 1;
                continue;
            }
        }
        i += 1;
    }
    ids
}

fn parse_uint(data: &[u8], i: &mut usize) -> Option<u32> {
    let start = *i;
    while *i < data.len() && data[*i].is_ascii_digit() {
        *i += 1;
    }
    if *i == start {
        return None;
    }
    std::str::from_utf8(&data[start..*i]).ok()?.parse().ok()
}

fn skip_ws(data: &[u8], i: &mut usize) {
    while *i < data.len() && data[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

fn skip_ws_and_comments(data: &[u8], i: &mut usize) {
    loop {
        skip_ws(data, i);
        if *i < data.len() && data[*i] == b'%' {
            while *i < data.len() && data[*i] != b'\n' {
                *i += 1;
            }
        } else {
            break;
        }
    }
}

fn is_delim(b: u8) -> bool {
    b.is_ascii_whitespace()
        || matches!(
            b,
            b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
        )
}

fn find_slice(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Minimal one-page PDF used by tests and examples.
pub fn build_simple_pdf(text: &str) -> Vec<u8> {
    let escaped = text
        .replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)");
    let stream = format!("BT /F1 18 Tf 40 100 Td ({escaped}) Tj ET\n");
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 200] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
        format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    let mut out = b"%PDF-1.1\n".to_vec();
    let mut offsets = vec![0usize];
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for off in offsets.iter().skip(1) {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_simple_page_text() {
        let pdf = build_simple_pdf("Hello Peek PDF");
        let doc = load_pdf_bytes(&pdf).unwrap();
        assert_eq!(doc.pages.len(), 1);
        assert!(
            doc.pages[0].text.contains("Hello Peek PDF"),
            "got {:?}",
            doc.pages[0].text
        );
    }

    #[test]
    fn content_tj_and_tj_array() {
        let text = extract_text_from_content(b"BT (Hello) Tj [(, ) 10 (Peek)] TJ ET");
        assert!(text.contains("Hello"));
        assert!(text.contains("Peek"));
    }
}
