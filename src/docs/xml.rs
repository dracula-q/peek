//! Small XML pull parser for office documents. Not a general XML engine.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XmlEvent {
    Start {
        name: String,
        attrs: Vec<(String, String)>,
        empty: bool,
    },
    End {
        name: String,
    },
    Text(String),
}

impl XmlEvent {
    pub fn local_name(name: &str) -> &str {
        name.rsplit_once(':')
            .map(|(_, local)| local)
            .unwrap_or(name)
    }

    pub fn attr<'a>(attrs: &'a [(String, String)], key: &str) -> Option<&'a str> {
        attrs.iter().find_map(|(k, v)| {
            if k == key || Self::local_name(k) == key {
                Some(v.as_str())
            } else {
                None
            }
        })
    }
}

pub fn parse_xml(input: &str) -> Result<Vec<XmlEvent>, String> {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut events = Vec::new();
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if input[i..].starts_with("<!--") {
                i = find_after(input, i + 4, "-->")?;
                continue;
            }
            if input[i..].starts_with("<![CDATA[") {
                let start = i + 9;
                let end = input[start..]
                    .find("]]>")
                    .ok_or_else(|| "unterminated CDATA".to_string())?;
                events.push(XmlEvent::Text(input[start..start + end].to_string()));
                i = start + end + 3;
                continue;
            }
            if input[i..].starts_with("<?") {
                i = find_after(input, i + 2, "?>")?;
                continue;
            }
            if input[i..].starts_with("<!") {
                i = skip_decl(input, i)?;
                continue;
            }
            if input[i..].starts_with("</") {
                let end = input[i + 2..]
                    .find('>')
                    .ok_or_else(|| "unterminated end tag".to_string())?;
                let name = input[i + 2..i + 2 + end].trim().to_string();
                events.push(XmlEvent::End { name });
                i = i + 2 + end + 1;
                continue;
            }
            let (event, next) = parse_start(input, i)?;
            events.push(event);
            i = next;
        } else {
            let next = input[i..].find('<').map(|p| i + p).unwrap_or(input.len());
            let raw = &input[i..next];
            if !raw.is_empty() {
                events.push(XmlEvent::Text(decode_entities(raw)));
            }
            i = next;
        }
    }
    Ok(events)
}

fn find_after(input: &str, from: usize, pat: &str) -> Result<usize, String> {
    input[from..]
        .find(pat)
        .map(|p| from + p + pat.len())
        .ok_or_else(|| format!("unterminated XML construct, expected {pat}"))
}

fn skip_decl(input: &str, start: usize) -> Result<usize, String> {
    let mut i = start + 2;
    let bytes = input.as_bytes();
    let mut bracket = 0i32;
    while i < bytes.len() {
        match bytes[i] {
            b'[' => bracket += 1,
            b']' => bracket -= 1,
            b'>' if bracket <= 0 => return Ok(i + 1),
            _ => {}
        }
        i += 1;
    }
    Err("unterminated XML declaration".into())
}

fn parse_start(input: &str, start: usize) -> Result<(XmlEvent, usize), String> {
    let bytes = input.as_bytes();
    let mut i = start + 1;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/'
    {
        i += 1;
    }
    if i == start + 1 {
        return Err("empty XML start tag".into());
    }
    let name = input[start + 1..i].to_string();
    let mut attrs = Vec::new();
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return Err("unterminated XML start tag".into());
        }
        if bytes[i] == b'>' {
            return Ok((
                XmlEvent::Start {
                    name,
                    attrs,
                    empty: false,
                },
                i + 1,
            ));
        }
        if bytes[i] == b'/' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'>' {
                return Ok((
                    XmlEvent::Start {
                        name,
                        attrs,
                        empty: true,
                    },
                    i + 2,
                ));
            }
            return Err("invalid XML empty tag".into());
        }
        let key_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let key = input[key_start..i].to_string();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                return Err("unterminated XML attribute".into());
            }
            let quote = bytes[i];
            if quote == b'"' || quote == b'\'' {
                i += 1;
                let val_start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                if i >= bytes.len() {
                    return Err("unterminated XML attribute value".into());
                }
                value = decode_entities(&input[val_start..i]);
                i += 1;
            } else {
                let val_start = i;
                while i < bytes.len()
                    && !bytes[i].is_ascii_whitespace()
                    && bytes[i] != b'>'
                    && bytes[i] != b'/'
                {
                    i += 1;
                }
                value = decode_entities(&input[val_start..i]);
            }
        }
        if !key.is_empty() {
            attrs.push((key, value));
        }
    }
}

pub fn decode_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        if let Some(semi) = rest.find(';') {
            let ent = &rest[1..semi];
            if let Some(ch) = decode_entity(ent) {
                out.push(ch);
                rest = &rest[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

fn decode_entity(ent: &str) -> Option<char> {
    match ent {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
            } else if let Some(dec) = ent.strip_prefix('#') {
                dec.parse::<u32>().ok().and_then(char::from_u32)
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_docx_like_xml() {
        let xml = r#"<w:p><w:r><w:t xml:space="preserve">A &amp; B</w:t></w:r></w:p>"#;
        let events = parse_xml(xml).unwrap();
        let texts: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                XmlEvent::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec!["A & B"]);
    }

    #[test]
    fn local_name_strips_prefix() {
        assert_eq!(XmlEvent::local_name("w:t"), "t");
        assert_eq!(XmlEvent::local_name("table-cell"), "table-cell");
    }
}
