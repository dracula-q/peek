//! Hex dump helpers and windowed reads for large binary files.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use super::limits::{HEX_LINE_BYTES, HEX_WINDOW_BYTES};

pub fn format_hex_line(offset: u64, chunk: &[u8]) -> String {
    let mut hex = String::new();
    let mut ascii = String::new();
    for i in 0..HEX_LINE_BYTES {
        if i == 8 {
            hex.push(' ');
        }
        if i < chunk.len() {
            hex.push_str(&format!("{:02X} ", chunk[i]));
            let b = chunk[i];
            ascii.push(if (0x20..=0x7E).contains(&b) {
                b as char
            } else {
                '.'
            });
        } else {
            hex.push_str("   ");
            ascii.push(' ');
        }
    }
    format!("{offset:08X}  {hex} |{ascii}|")
}

pub fn read_window(path: &Path, start: u64, len: usize) -> Result<Vec<u8>, String> {
    let mut file = File::open(path).map_err(|e| format!("open binary: {e}"))?;
    file.seek(SeekFrom::Start(start))
        .map_err(|e| format!("seek binary: {e}"))?;
    let mut buf = vec![0u8; len.min(HEX_WINDOW_BYTES)];
    let n = file
        .read(&mut buf)
        .map_err(|e| format!("read binary: {e}"))?;
    buf.truncate(n);
    Ok(buf)
}

pub fn file_len(path: &Path) -> Result<u64, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("stat binary: {e}"))?;
    Ok(meta.len())
}

pub fn window_start_for(offset: u64, file_len: u64) -> u64 {
    let half = (HEX_WINDOW_BYTES as u64) / 2;
    let start = offset.saturating_sub(half);
    let max_start = file_len.saturating_sub(HEX_WINDOW_BYTES as u64);
    start.min(max_start)
}

/// Search ASCII or hex needle. Returns first matching offset at or after `from`.
pub fn search_file(path: &Path, needle: &[u8], from: u64) -> Result<Option<u64>, String> {
    if needle.is_empty() {
        return Ok(None);
    }
    let mut file = File::open(path).map_err(|e| format!("open binary: {e}"))?;
    let len = file
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("seek binary: {e}"))?;
    if from >= len {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(from))
        .map_err(|e| format!("seek binary: {e}"))?;
    let overlap = needle.len().saturating_sub(1);
    let mut buf = vec![0u8; 64 * 1024];
    let mut carry = Vec::new();
    let mut pos = from;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("read binary: {e}"))?;
        if n == 0 {
            break;
        }
        let mut hay = carry.clone();
        hay.extend_from_slice(&buf[..n]);
        if let Some(i) = find_slice(&hay, needle) {
            let abs = pos - carry.len() as u64 + i as u64;
            return Ok(Some(abs));
        }
        if hay.len() > overlap {
            carry = hay[hay.len() - overlap..].to_vec();
        } else {
            carry = hay;
        }
        pos += n as u64;
    }
    Ok(None)
}

pub fn parse_search_needle(query: &str) -> Vec<u8> {
    let q = query.trim();
    if let Some(hex) = q.strip_prefix("0x").or_else(|| q.strip_prefix("0X")) {
        return parse_hex_bytes(hex).unwrap_or_else(|| q.as_bytes().to_vec());
    }
    if q.chars()
        .all(|c| c.is_ascii_hexdigit() || c.is_ascii_whitespace())
        && q.chars().any(|c| c.is_ascii_hexdigit())
        && q.len() >= 2
    {
        if let Some(b) = parse_hex_bytes(q) {
            return b;
        }
    }
    q.as_bytes().to_vec()
}

fn parse_hex_bytes(s: &str) -> Option<Vec<u8>> {
    let compact: String = s.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if compact.is_empty() || compact.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::new();
    let bytes = compact.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let h = std::str::from_utf8(&bytes[i..i + 2]).ok()?;
        out.push(u8::from_str_radix(h, 16).ok()?);
        i += 2;
    }
    Some(out)
}

fn find_slice(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}
